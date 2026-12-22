#![forbid(unsafe_code)]

use std::collections::{BTreeSet, HashSet};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::str::FromStr as _;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use airhand_proto::session::{Codec, EncoderInfo};
use anyhow::{Context, Result, anyhow, bail};
use gst::glib;
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use tracing::{debug, info, warn};
use yuvutils_rs::{YuvBiPlanarImageMut, YuvConversionMode, YuvRange, YuvStandardMatrix};

use super::{
    EncodedFrame, VideoEncoder, annexb_nal_types, ensure_av1_temporal_delimiter,
    extract_parameter_sets, is_sync_keyframe_with_headers,
};
#[cfg(test)]
use super::av1_has_sequence_header;
use crate::config::{self, HwEncoderPref};
use crate::host::gpu::{ResolvedLinuxGpu, resolved_linux_target, runtime_overrides_legacy};

const PCI_VENDOR_NVIDIA: &str = "0x10de";
const PCI_VENDOR_INTEL: &str = "0x8086";
const PCI_VENDOR_AMD: &str = "0x1002";

const DRM_MAJOR: u64 = 226;

const BITRATE_DROP_HOLD: Duration = Duration::from_secs(2);
const BITRATE_RAISE_HOLD: Duration = Duration::from_secs(6);
const BITRATE_RETRY_BACKOFF: Duration = Duration::from_secs(5);

const VA_BITRATE_RULE: HysteresisRule = HysteresisRule {
    drop_permille: 1_250,
    raise_permille: 1_300,
    piggyback_permille: 1_000,
};

const NVENC_VBV_RULE: HysteresisRule = HysteresisRule {
    drop_permille: 2_000,
    raise_permille: 2_000,
    piggyback_permille: 1_500,
};

const MIN_DIM: u32 = 64;
const MAX_DIM: u32 = 8192;
const PROBE_WIDTH: u32 = 640;
const PROBE_HEIGHT: u32 = 360;

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(2_500);
const STEADY_FRAME_TIMEOUT: Duration = Duration::from_millis(500);
const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    Vaapi,
    Nvenc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayOwner {
    Vaapi,
    Nvidia,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BitrateDir {
    Drop,
    Raise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RenderNode {
    path: String,
    vendor_label: String,
    has_display: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    backend: Backend,
    codec: Codec,
    factory: String,
    device_path: Option<String>,
    label: String,
    low_power: bool,
}

#[derive(Debug, Default)]
struct ProbeCache {
    h264: Vec<Candidate>,
    h265: Vec<Candidate>,
    av1: Vec<Candidate>,
}

impl ProbeCache {
    fn candidates(&self, codec: Codec) -> &[Candidate] {
        match codec {
            Codec::H264 => &self.h264,
            Codec::H265 => &self.h265,
            Codec::AV1 => &self.av1,
            Codec::AV1High | Codec::Riv | Codec::Unknown(_) => &[],
        }
    }

    fn candidates_mut(&mut self, codec: Codec) -> Option<&mut Vec<Candidate>> {
        match codec {
            Codec::H264 => Some(&mut self.h264),
            Codec::H265 => Some(&mut self.h265),
            Codec::AV1 => Some(&mut self.av1),
            Codec::AV1High | Codec::Riv | Codec::Unknown(_) => None,
        }
    }

    fn has(&self, codec: Codec) -> bool {
        !self.candidates(codec).is_empty()
    }

    fn any_hw(&self) -> bool {
        !self.h264.is_empty() || !self.h265.is_empty() || !self.av1.is_empty()
    }
}

fn broken_factories() -> &'static Mutex<HashSet<String>> {
    static BROKEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    BROKEN.get_or_init(|| Mutex::new(HashSet::new()))
}

fn mark_factory_broken(factory: &str) {
    if let Ok(mut set) = broken_factories().lock() {
        set.insert(factory.to_string());
    }
}

fn is_factory_broken(factory: &str) -> bool {
    broken_factories()
        .lock()
        .is_ok_and(|set| set.contains(factory))
}

fn factory_supports_size(factory_name: &str, w: u32, h: u32) -> bool {
    let Some(factory) = gst::ElementFactory::find(factory_name) else {
        return false;
    };
    let probe_caps = gst::Caps::builder("video/x-raw")
        .field("width", w as i32)
        .field("height", h as i32)
        .build();
    let mut saw_sink_caps = false;
    for tpl in factory.static_pad_templates() {
        if tpl.direction() != gst::PadDirection::Sink {
            continue;
        }
        saw_sink_caps = true;
        if tpl.caps().can_intersect(&probe_caps) {
            return true;
        }
    }
    !saw_sink_caps
}

fn ensure_gst() -> Result<()> {
    static INIT: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    match INIT.get_or_init(|| gst::init().map_err(|e| e.to_string())) {
        Ok(()) => Ok(()),
        Err(msg) => bail!("GStreamer initialization failed: {msg}"),
    }
}

fn is_writable_at_runtime(pspec: &glib::ParamSpec) -> bool {
    let flags = pspec.flags();
    flags.contains(glib::ParamFlags::WRITABLE) && !flags.contains(glib::ParamFlags::CONSTRUCT_ONLY)
}

fn try_set_str(el: &gst::Element, name: &str, raw: &str) -> Result<bool> {
    let Some(pspec) = el.find_property(name) else {
        return Ok(false);
    };
    if !is_writable_at_runtime(&pspec) {
        return Ok(false);
    }
    let value = glib::Value::deserialize_with_pspec(raw, &pspec)
        .map_err(|e| anyhow!("invalid value {raw:?} for property {name}: {e}"))?;
    el.set_property_from_value(name, &value);
    Ok(true)
}

fn try_set_u32(el: &gst::Element, name: &str, val: u32) -> Option<u32> {
    let pspec = el.find_property(name)?;
    if !is_writable_at_runtime(&pspec) {
        return None;
    }
    if let Some(spec) = pspec.downcast_ref::<glib::ParamSpecUInt>() {
        let clamped = val.clamp(spec.minimum(), spec.maximum());
        el.set_property_from_value(name, &clamped.to_value());
        return Some(clamped);
    }
    if let Some(spec) = pspec.downcast_ref::<glib::ParamSpecInt>() {
        let lo = spec.minimum().max(0) as u32;
        let hi = spec.maximum().max(0) as u32;
        let clamped = val.clamp(lo, hi);
        el.set_property_from_value(name, &(clamped as i32).to_value());
        return Some(clamped);
    }
    if let Some(spec) = pspec.downcast_ref::<glib::ParamSpecUInt64>() {
        let clamped = u64::from(val).clamp(spec.minimum(), spec.maximum());
        el.set_property_from_value(name, &clamped.to_value());
        return Some(clamped.min(u64::from(u32::MAX)) as u32);
    }
    None
}

fn try_set_i32(el: &gst::Element, name: &str, val: i32) -> Option<i32> {
    let pspec = el.find_property(name)?;
    if !is_writable_at_runtime(&pspec) {
        return None;
    }
    if let Some(spec) = pspec.downcast_ref::<glib::ParamSpecInt>() {
        let clamped = val.clamp(spec.minimum(), spec.maximum());
        el.set_property_from_value(name, &clamped.to_value());
        return Some(clamped);
    }
    if let Some(spec) = pspec.downcast_ref::<glib::ParamSpecUInt>() {
        let target = val.max(0) as u32;
        let clamped = target.clamp(spec.minimum(), spec.maximum());
        el.set_property_from_value(name, &clamped.to_value());
        return i32::try_from(clamped).ok();
    }
    None
}

fn try_set_bool(el: &gst::Element, name: &str, val: bool) -> bool {
    let Some(pspec) = el.find_property(name) else {
        return false;
    };
    if !is_writable_at_runtime(&pspec) || pspec.value_type() != glib::Type::BOOL {
        return false;
    }
    el.set_property_from_value(name, &val.to_value());
    true
}

fn is_mutable_playing(el: &gst::Element, name: &str) -> bool {
    el.find_property(name)
        .is_some_and(|p| p.flags().contains(gst::PARAM_FLAG_MUTABLE_PLAYING))
}

fn read_str_prop(el: &gst::Element, name: &str) -> Option<String> {
    let pspec = el.find_property(name)?;
    if pspec.value_type() != glib::Type::STRING {
        return None;
    }
    el.property_value(name).get::<Option<String>>().ok()?
}

pub(crate) fn backend_order(pref: HwEncoderPref, owner: DisplayOwner) -> Vec<Backend> {
    match pref {
        HwEncoderPref::Software => Vec::new(),
        HwEncoderPref::Vaapi => vec![Backend::Vaapi],
        HwEncoderPref::Nvenc => vec![Backend::Nvenc],
        HwEncoderPref::Auto => match owner {
            DisplayOwner::Nvidia => vec![Backend::Nvenc, Backend::Vaapi],
            DisplayOwner::Vaapi | DisplayOwner::Unknown => vec![Backend::Vaapi, Backend::Nvenc],
        },
    }
}

fn effective_pref(ignore_legacy_config: bool) -> HwEncoderPref {
    if let Ok(raw) = std::env::var("AIRHAND_HW_ENCODER") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            if let Some(p) = HwEncoderPref::parse(trimmed) {
                return p;
            }
            warn!(
                value = trimmed,
                "ignoring unknown AIRHAND_HW_ENCODER value (expected auto/vaapi/nvenc/software)"
            );
        }
    }
    if ignore_legacy_config {
        HwEncoderPref::Auto
    } else {
        config::settings().hw_encoder
    }
}

fn effective_vaapi_device(ignore_legacy_config: bool) -> Option<String> {
    if let Ok(raw) = std::env::var("AIRHAND_VAAPI_DEVICE") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if ignore_legacy_config {
        None
    } else {
        config::settings().vaapi_device.clone()
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
}

fn vendor_label(vendor_hex: Option<&str>, sysfs_dir: &Path) -> String {
    match vendor_hex {
        Some(PCI_VENDOR_INTEL) => "Intel".into(),
        Some(PCI_VENDOR_AMD) => "AMD".into(),
        Some(PCI_VENDOR_NVIDIA) => "NVIDIA".into(),
        _ => std::fs::read_link(sysfs_dir.join("device/driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "VA-API".into()),
    }
}

fn connected_drm_cards() -> Vec<(PathBuf, Option<String>)> {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut connected_cards = BTreeSet::<String>::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some((card, _)) = name.split_once('-')
            && card.starts_with("card")
            && read_trimmed(&entry.path().join("status")).as_deref() == Some("connected")
        {
            connected_cards.insert(card.to_string());
        }
    }
    let mut out = Vec::new();
    for card in connected_cards {
        let dev_link = Path::new("/sys/class/drm").join(&card).join("device");
        let Ok(canon) = std::fs::canonicalize(&dev_link) else {
            continue;
        };
        let vendor = read_trimmed(&dev_link.join("vendor"));
        out.push((canon, vendor));
    }
    out
}

pub(crate) fn connected_drm_card_paths() -> Vec<(PathBuf, Option<String>)> {
    connected_drm_cards()
}

fn display_owner() -> DisplayOwner {
    static OWNER: OnceLock<DisplayOwner> = OnceLock::new();
    *OWNER.get_or_init(detect_display_owner)
}

fn detect_display_owner() -> DisplayOwner {
    let cards = connected_drm_cards();
    if !cards.is_empty() {
        let any_non_nv = cards
            .iter()
            .any(|(_, v)| v.as_deref() != Some(PCI_VENDOR_NVIDIA));
        if any_non_nv {
            return DisplayOwner::Vaapi;
        }
        return DisplayOwner::Nvidia;
    }
    if let Some(owner) = detect_display_owner_x11() {
        return owner;
    }
    DisplayOwner::Unknown
}

fn detect_display_owner_x11() -> Option<DisplayOwner> {
    use x11rb::protocol::randr::{Connection, ConnectionExt as _};
    let x = crate::host::x11::X11::connect().ok()?;
    if !x.has_extension(x11rb::protocol::randr::X11_EXTENSION_NAME) {
        return None;
    }
    let ver = x.conn.randr_query_version(1, 4).ok()?.reply().ok()?;
    if (ver.major_version, ver.minor_version) < (1, 4) {
        return None;
    }
    let providers = x.conn.randr_get_providers(x.root()).ok()?.reply().ok()?;
    let mut has_nvidia = false;
    let mut has_other = false;
    for provider in providers.providers {
        if let Ok(cookie) = x
            .conn
            .randr_get_provider_info(provider, providers.timestamp)
            && let Ok(info) = cookie.reply()
        {
            let has_active_output = info.outputs.iter().any(|&out| {
                x.conn
                    .randr_get_output_info(out, providers.timestamp)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .is_some_and(|oi| oi.crtc != 0 || oi.connection == Connection::CONNECTED)
            });
            if !has_active_output {
                continue;
            }
            let name = String::from_utf8_lossy(&info.name).to_ascii_lowercase();
            if name.contains("nvidia") {
                has_nvidia = true;
            } else if !name.is_empty() {
                has_other = true;
            }
        }
    }
    if has_nvidia && !has_other {
        Some(DisplayOwner::Nvidia)
    } else if has_other {
        Some(DisplayOwner::Vaapi)
    } else {
        None
    }
}

fn has_nvidia_hint() -> bool {
    if Path::new("/dev/nvidiactl").exists() || Path::new("/dev/dxg").exists() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir("/sys/bus/pci/devices") else {
        return true;
    };
    entries
        .flatten()
        .any(|e| read_trimmed(&e.path().join("vendor")).as_deref() == Some(PCI_VENDOR_NVIDIA))
}

fn validate_vaapi_device(raw: &str) -> Result<(String, String)> {
    let canon =
        std::fs::canonicalize(raw).with_context(|| format!("invalid vaapi_device path {raw:?}"))?;
    let parent = canon.parent().and_then(Path::to_str);
    let name = canon.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let suffix = name.strip_prefix("renderD").unwrap_or("");
    if parent != Some("/dev/dri")
        || suffix.is_empty()
        || !suffix.bytes().all(|b| b.is_ascii_digit())
    {
        bail!("vaapi_device must point to a /dev/dri/renderD<N> node, got {canon:?}");
    }
    let meta =
        std::fs::metadata(&canon).with_context(|| format!("cannot stat vaapi_device {canon:?}"))?;
    if !meta.file_type().is_char_device() {
        bail!("vaapi_device is not a character device: {canon:?}");
    }
    let major = libc::major(meta.rdev()) as u64;
    if major != DRM_MAJOR {
        bail!("vaapi_device {canon:?} has unexpected major number {major} (expected {DRM_MAJOR})");
    }
    let sysfs = Path::new("/sys/class/drm").join(name);
    let vendor = read_trimmed(&sysfs.join("device/vendor"));
    if vendor.as_deref() == Some(PCI_VENDOR_NVIDIA) {
        bail!(
            "refusing NVIDIA render node {canon:?} for VA-API; use hw_encoder = \"nvenc\" instead"
        );
    }
    Ok((
        canon.to_string_lossy().into_owned(),
        vendor_label(vendor.as_deref(), &sysfs),
    ))
}

pub(crate) fn validate_vaapi_render_path(raw: &str) -> Result<(String, String)> {
    validate_vaapi_device(raw)
}

fn discover_vaapi_nodes(device_override: Option<&str>) -> Vec<RenderNode> {
    if let Some(path) = device_override {
        match validate_vaapi_device(path) {
            Ok((canon, vendor_label)) => {
                return vec![RenderNode {
                    path: canon,
                    vendor_label,
                    has_display: true,
                }];
            }
            Err(e) => {
                warn!(path, "ignoring invalid vaapi_device override: {e:#}");
                return Vec::new();
            }
        }
    }

    let connected = connected_drm_cards();
    let mut nodes = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Some(suffix) = name.strip_prefix("renderD") else {
                continue;
            };
            if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let sysfs = entry.path();
            let vendor = read_trimmed(&sysfs.join("device/vendor"));
            if vendor.as_deref() == Some(PCI_VENDOR_NVIDIA) {
                debug!(node = %name, "skipping NVIDIA DRM render node for VA-API");
                continue;
            }
            let dev_path = format!("/dev/dri/{name}");
            if !Path::new(&dev_path).exists() {
                continue;
            }
            let canon = std::fs::canonicalize(sysfs.join("device")).ok();
            let has_display = canon
                .as_ref()
                .is_some_and(|c| connected.iter().any(|(cc, _)| cc == c));
            nodes.push(RenderNode {
                path: dev_path,
                vendor_label: vendor_label(vendor.as_deref(), &sysfs),
                has_display,
            });
        }
    } else if let Ok(entries) = std::fs::read_dir("/dev/dri") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("renderD")
                && let Ok((canon, vendor_label)) =
                    validate_vaapi_device(&format!("/dev/dri/{name}"))
            {
                nodes.push(RenderNode {
                    path: canon,
                    vendor_label,
                    has_display: false,
                });
            }
        }
    }
    nodes.sort_by(|a, b| b.has_display.cmp(&a.has_display).then(a.path.cmp(&b.path)));
    nodes
}

fn codec_label(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 | Codec::Riv | Codec::Unknown(_) => "H.264",
        Codec::H265 => "HEVC",
        Codec::AV1 | Codec::AV1High => "AV1",
    }
}

fn codec_media_type(codec: Codec) -> Option<&'static str> {
    match codec {
        Codec::H264 => Some("video/x-h264"),
        Codec::H265 => Some("video/x-h265"),
        Codec::AV1 => Some("video/x-av1"),
        Codec::AV1High | Codec::Riv | Codec::Unknown(_) => None,
    }
}

fn canonicalize_or_keep(path: String) -> String {
    std::fs::canonicalize(&path)
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or(path)
}

pub(crate) fn parse_va_rate_control_type_node(type_name: &str) -> Option<String> {
    let (_, suffix) = type_name.rsplit_once("_renderD")?;
    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!("/dev/dri/renderD{suffix}"))
}

fn resolve_va_device_path(el: &gst::Element, factory_name: &str) -> Option<String> {
    if let Some(p) = read_str_prop(el, "device-path").filter(|s| !s.is_empty()) {
        return Some(canonicalize_or_keep(p));
    }
    if let Some(p) = el
        .find_property("rate-control")
        .and_then(|pspec| parse_va_rate_control_type_node(pspec.value_type().name()))
    {
        return Some(canonicalize_or_keep(p));
    }
    if let Some(p) = parse_va_factory_node(factory_name) {
        return Some(canonicalize_or_keep(p));
    }
    if el.set_state(gst::State::Ready).is_ok() {
        let path = read_str_prop(el, "device-path")
            .filter(|s| !s.is_empty())
            .map(canonicalize_or_keep);
        let _ = el.set_state(gst::State::Null);
        return path;
    }
    None
}

fn discover_va_candidates(codec: Codec, nodes: &[RenderNode]) -> Vec<Candidate> {
    let Some(media_type) = codec_media_type(codec) else {
        return Vec::new();
    };
    if nodes.is_empty() {
        return Vec::new();
    }
    let factories = gst::ElementFactory::factories_with_type(
        gst::ElementFactoryType::ENCODER | gst::ElementFactoryType::MEDIA_VIDEO,
        gst::Rank::NONE,
    );

    let mut discovered: Vec<(String, Option<String>, bool)> = Vec::new();
    for factory in factories {
        if factory.plugin_name().as_deref() != Some("va") {
            continue;
        }
        let matches_codec = factory.static_pad_templates().iter().any(|tpl| {
            tpl.direction() == gst::PadDirection::Src
                && tpl.caps().iter().any(|s| s.name().as_str() == media_type)
        });
        if !matches_codec {
            continue;
        }
        let name = factory.name().to_string();
        let low_power = name.ends_with("lpenc");
        let dev_path = factory
            .create()
            .build()
            .ok()
            .and_then(|el| resolve_va_device_path(&el, &name));
        discovered.push((name, dev_path, low_power));
    }

    let mut out = Vec::new();
    for node in nodes {
        let mut matched: Vec<(String, bool)> = discovered
            .iter()
            .filter(|(fname, dpath, _)| match dpath {
                Some(p) => p == &node.path,
                None => parse_va_factory_node(fname).is_some_and(|n| n == node.path),
            })
            .map(|(fname, _, lp)| (fname.clone(), *lp))
            .collect();
        matched.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        for (factory, low_power) in matched {
            out.push(Candidate {
                backend: Backend::Vaapi,
                codec,
                factory,
                device_path: Some(node.path.clone()),
                label: format!("VA-API {} ({})", codec_label(codec), node.vendor_label),
                low_power,
            });
        }
    }
    out
}

pub(crate) fn parse_va_factory_node(factory_name: &str) -> Option<String> {
    let rest = factory_name.strip_prefix("varenderD")?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    Some(format!("/dev/dri/renderD{digits}"))
}

pub(crate) fn has_va_factory_for_node(dev_path: &str) -> bool {
    if ensure_gst().is_err() {
        return false;
    }
    let want = canonicalize_or_keep(dev_path.to_string());
    let factories = gst::ElementFactory::factories_with_type(
        gst::ElementFactoryType::ENCODER | gst::ElementFactoryType::MEDIA_VIDEO,
        gst::Rank::NONE,
    );
    for factory in factories {
        if factory.plugin_name().as_deref() != Some("va") {
            continue;
        }
        let supports_any = factory.static_pad_templates().iter().any(|tpl| {
            tpl.direction() == gst::PadDirection::Src
                && tpl.caps().iter().any(|s| {
                    matches!(
                        s.name().as_str(),
                        "video/x-h264" | "video/x-h265" | "video/x-av1"
                    )
                })
        });
        if !supports_any {
            continue;
        }
        let name = factory.name().to_string();
        if let Some(node) = parse_va_factory_node(&name) {
            if canonicalize_or_keep(node) == want {
                return true;
            }
            continue;
        }
        if let Ok(el) = factory.create().build() {
            if let Some(p) = read_str_prop(&el, "device-path").filter(|s| !s.is_empty()) {
                if canonicalize_or_keep(p) == want {
                    return true;
                }
                continue;
            }
            if let Some(p) = el
                .find_property("rate-control")
                .and_then(|pspec| parse_va_rate_control_type_node(pspec.value_type().name()))
            {
                if canonicalize_or_keep(p) == want {
                    return true;
                }
                continue;
            }
        }
        if want == "/dev/dri/renderD128" {
            return true;
        }
    }
    false
}

pub(crate) fn parse_nvenc_factory_device_id(factory_name: &str) -> Option<u32> {
    if factory_name.starts_with("nvautogpu") {
        return None;
    }
    let stem = factory_name.strip_suffix("enc")?;
    let (_, digits) = stem.rsplit_once("device")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

pub(crate) fn has_nvenc_factory_for_device(device_id: u32) -> bool {
    if ensure_gst().is_err() {
        return false;
    }
    Codec::KNOWN
        .iter()
        .any(|&c| !discover_nvenc_candidates(c, Some(device_id)).is_empty())
}

fn discover_nvenc_candidates(codec: Codec, target_device: Option<u32>) -> Vec<Candidate> {
    let Some(media_type) = codec_media_type(codec) else {
        return Vec::new();
    };
    let want_dev = target_device.unwrap_or(0);
    let factories = gst::ElementFactory::factories_with_type(
        gst::ElementFactoryType::ENCODER | gst::ElementFactoryType::MEDIA_VIDEO,
        gst::Rank::NONE,
    );
    let mut ranked: Vec<(bool, String, Option<u32>)> = Vec::new();
    for factory in factories {
        if factory.plugin_name().as_deref() != Some("nvcodec") {
            continue;
        }
        let name = factory.name().to_string();
        if !name.ends_with("enc") || name.starts_with("nvautogpu") {
            continue;
        }
        let matches_codec = factory.static_pad_templates().iter().any(|tpl| {
            tpl.direction() == gst::PadDirection::Src
                && tpl.caps().iter().any(|s| s.name().as_str() == media_type)
        });
        if !matches_codec {
            continue;
        }
        let parsed_id = parse_nvenc_factory_device_id(&name);
        if let Some(id) = parsed_id
            && id != want_dev
        {
            continue;
        }
        let is_legacy_named =
            !name.starts_with("nvcuda") && matches!(codec, Codec::H264 | Codec::H265);
        let built = factory.create().build().ok();
        if is_legacy_named
            && built.as_ref().is_none_or(|el| {
                el.find_property("zero-reorder-delay").is_none()
                    && el.find_property("tune").is_none()
            })
        {
            continue;
        }
        let dev_id = parsed_id.or_else(|| {
            built.as_ref().and_then(|el| {
                el.find_property("cuda-device-id")?;
                let val = el.property_value("cuda-device-id");
                val.get::<u32>()
                    .ok()
                    .or_else(|| val.get::<i32>().ok().and_then(|v| u32::try_from(v).ok()))
            })
        });
        let actual_dev = dev_id.unwrap_or(0);
        if actual_dev != want_dev {
            continue;
        }
        let is_cuda = name.starts_with("nvcuda");
        ranked.push((!is_cuda, name, dev_id));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    ranked.dedup_by(|a, b| a.1 == b.1);
    ranked
        .into_iter()
        .map(|(_, factory, dev_id)| Candidate {
            backend: Backend::Nvenc,
            codec,
            factory,
            device_path: None,
            label: match dev_id.or(Some(want_dev)).filter(|&id| id > 0) {
                Some(id) => format!("NVENC {} (CUDA #{id})", codec_label(codec)),
                None => format!("NVENC {}", codec_label(codec)),
            },
            low_power: false,
        })
        .collect()
}

fn probe_with(
    pref: HwEncoderPref,
    owner: DisplayOwner,
    allow_nvenc_in_auto: bool,
    mut discover: impl FnMut(Backend, Codec) -> Vec<Candidate>,
    mut try_candidate: impl FnMut(&Candidate) -> bool,
) -> ProbeCache {
    let mut cache = ProbeCache::default();
    let order = backend_order(pref, owner);
    if order.is_empty() {
        return cache;
    }

    for (idx, backend) in order.iter().copied().enumerate() {
        if backend == Backend::Nvenc && pref == HwEncoderPref::Auto {
            if idx > 0 && cache.any_hw() {
                debug!(
                    "primary VA-API backend already provides hardware encoding; skipping secondary NVENC probe"
                );
                break;
            }
            if !allow_nvenc_in_auto {
                debug!("no NVIDIA device hint detected in auto mode; skipping NVENC probe");
                continue;
            }
        }

        for codec in [Codec::H264, Codec::H265, Codec::AV1] {
            let candidates = discover(backend, codec);
            for cand in candidates {
                if try_candidate(&cand) {
                    info!(
                        factory = %cand.factory,
                        label = %cand.label,
                        device = ?cand.device_path,
                        ?codec,
                        "Linux hardware encoder available"
                    );
                    if let Some(slot) = cache.candidates_mut(codec) {
                        slot.push(cand);
                    }
                }
            }
        }
    }
    cache
}

type ProbeCacheEntry = (u64, Arc<ProbeCache>);

static CACHE: OnceLock<Mutex<Option<ProbeCacheEntry>>> = OnceLock::new();

pub(crate) fn invalidate_probe_cache() {
    if let Some(m) = CACHE.get() {
        *m.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn build_probe_cache() -> ProbeCache {
    let target = resolved_linux_target();
    if target == ResolvedLinuxGpu::Software {
        info!("Linux hardware encoding disabled by GPU preference");
        return ProbeCache::default();
    }
    if let Err(e) = ensure_gst() {
        warn!("GStreamer unavailable, using software encoding: {e:#}");
        return ProbeCache::default();
    }
    match target {
        ResolvedLinuxGpu::Software => unreachable!(),
        ResolvedLinuxGpu::Vaapi(dev_path) => {
            let va_nodes = discover_vaapi_nodes(Some(&dev_path));
            info!(
                device = %dev_path,
                va_nodes = va_nodes.len(),
                "probing Linux VA-API encoders for selected GPU"
            );
            probe_with(
                HwEncoderPref::Vaapi,
                DisplayOwner::Vaapi,
                false,
                |backend, codec| match backend {
                    Backend::Vaapi => discover_va_candidates(codec, &va_nodes),
                    Backend::Nvenc => Vec::new(),
                },
                |cand| {
                    if is_factory_broken(&cand.factory) {
                        return false;
                    }
                    let opened =
                        LinuxHwEncoder::open_candidate(cand, PROBE_WIDTH, PROBE_HEIGHT, 30, 2_000)
                            .is_ok();
                    opened && !is_factory_broken(&cand.factory)
                },
            )
        }
        ResolvedLinuxGpu::Nvenc(dev_idx) => {
            info!(
                cuda_device = dev_idx,
                "probing Linux NVENC encoders for selected GPU"
            );
            probe_with(
                HwEncoderPref::Nvenc,
                DisplayOwner::Nvidia,
                true,
                |backend, codec| match backend {
                    Backend::Nvenc => discover_nvenc_candidates(codec, Some(dev_idx)),
                    Backend::Vaapi => Vec::new(),
                },
                |cand| {
                    if is_factory_broken(&cand.factory) {
                        return false;
                    }
                    let opened =
                        LinuxHwEncoder::open_candidate(cand, PROBE_WIDTH, PROBE_HEIGHT, 30, 2_000)
                            .is_ok();
                    opened && !is_factory_broken(&cand.factory)
                },
            )
        }
        ResolvedLinuxGpu::Auto => {
            let ignore_legacy = runtime_overrides_legacy();
            let pref = effective_pref(ignore_legacy);
            if pref == HwEncoderPref::Software {
                info!("Linux hardware encoding disabled by configuration");
                return ProbeCache::default();
            }
            let owner = display_owner();
            let device_override = effective_vaapi_device(ignore_legacy);
            let va_nodes = discover_vaapi_nodes(device_override.as_deref());
            let allow_nvenc_in_auto = has_nvidia_hint();
            info!(
                ?pref,
                ?owner,
                va_nodes = va_nodes.len(),
                allow_nvenc_in_auto,
                "probing Linux GStreamer hardware encoders"
            );
            probe_with(
                pref,
                owner,
                allow_nvenc_in_auto,
                |backend, codec| match backend {
                    Backend::Vaapi => discover_va_candidates(codec, &va_nodes),
                    Backend::Nvenc => discover_nvenc_candidates(codec, None),
                },
                |cand| {
                    if is_factory_broken(&cand.factory) {
                        return false;
                    }
                    let opened =
                        LinuxHwEncoder::open_candidate(cand, PROBE_WIDTH, PROBE_HEIGHT, 30, 2_000)
                            .is_ok();
                    opened && !is_factory_broken(&cand.factory)
                },
            )
        }
    }
}

fn probe_cache() -> Arc<ProbeCache> {
    let cell = CACHE.get_or_init(|| Mutex::new(None));
    let mut cur_gen = crate::host::gpu::generation();
    loop {
        if let Some((cached_gen, arc)) =
            cell.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
            && *cached_gen == cur_gen
        {
            return Arc::clone(arc);
        }
        let built = Arc::new(build_probe_cache());
        let now_gen = crate::host::gpu::generation();
        if now_gen != cur_gen {
            cur_gen = now_gen;
            continue;
        }
        *cell.lock().unwrap_or_else(|e| e.into_inner()) = Some((cur_gen, Arc::clone(&built)));
        return built;
    }
}

pub fn has_hardware(codec: Codec) -> bool {
    probe_cache().has(codec)
}

pub(crate) fn nvenc_vbv_kbits(kbps: u32, fps: u8) -> u32 {
    let base = kbps.max(8_000);
    (base.saturating_mul(4) / u32::from(fps.max(1))).clamp(512, 8_192)
}

pub(crate) fn vaapi_bitrate_prop(kbps: u32) -> u32 {
    kbps.max(100)
}

const VA_TARGET_PERCENTAGE: u32 = 67;
const VA_DEFAULT_TARGET_PERCENTAGE: u32 = 66;

pub(crate) fn vaapi_cpb_kbits(bitrate: u32, target_percentage: u32) -> u32 {
    let peak = u64::from(bitrate) * 100 / u64::from(target_percentage.clamp(1, 100));
    u32::try_from(peak.div_ceil(2)).unwrap_or(u32::MAX)
}

fn vaapi_live_update_restarts_gop(bitrate_mutable_playing: bool) -> bool {
    !bitrate_mutable_playing
}

#[derive(Debug, Clone, Copy)]
struct HysteresisRule {
    drop_permille: u64,
    raise_permille: u64,
    piggyback_permille: u64,
}

fn ratio_at_least(hi: u32, lo: u32, permille: u64) -> bool {
    u64::from(hi) * 1000 >= u64::from(lo) * permille
}

#[derive(Debug)]
struct Hysteresis {
    rule: HysteresisRule,
    active: u32,
    target: u32,
    pending: Option<(Instant, BitrateDir)>,
    fail_until: Option<Instant>,
}

impl Hysteresis {
    fn new(rule: HysteresisRule, value: u32) -> Self {
        Self {
            rule,
            active: value,
            target: value,
            pending: None,
            fail_until: None,
        }
    }

    fn set_target(&mut self, value: u32, now: Instant) {
        self.target = value;
        let dir =
            if value < self.active && ratio_at_least(self.active, value, self.rule.drop_permille) {
                Some(BitrateDir::Drop)
            } else if value > self.active
                && ratio_at_least(value, self.active, self.rule.raise_permille)
            {
                Some(BitrateDir::Raise)
            } else {
                None
            };
        match dir {
            Some(d) => match self.pending {
                Some((_, cur)) if cur == d => {}
                _ => self.pending = Some((now, d)),
            },
            None => self.pending = None,
        }
    }

    fn should_apply(&self, force_key: bool, now: Instant) -> Option<u32> {
        if self.target == self.active {
            return None;
        }
        if self.fail_until.is_some_and(|until| now < until) {
            return None;
        }
        let (hi, lo) = (self.target.max(self.active), self.target.min(self.active));
        let piggyback = force_key && ratio_at_least(hi, lo, self.rule.piggyback_permille);
        let sustained = self.pending.is_some_and(|(since, dir)| {
            let hold = match dir {
                BitrateDir::Drop => BITRATE_DROP_HOLD,
                BitrateDir::Raise => BITRATE_RAISE_HOLD,
            };
            now.saturating_duration_since(since) >= hold
        });
        (piggyback || sustained).then_some(self.target)
    }

    fn mark_applied(&mut self, value: u32) {
        self.active = value;
        self.pending = None;
        self.fail_until = None;
    }

    fn mark_failed(&mut self, now: Instant) {
        self.pending = None;
        self.fail_until = Some(now + BITRATE_RETRY_BACKOFF);
    }
}

fn validate_dimensions(w: u32, h: u32) -> Result<()> {
    if !(MIN_DIM..=MAX_DIM).contains(&w)
        || !(MIN_DIM..=MAX_DIM).contains(&h)
        || !w.is_multiple_of(2)
        || !h.is_multiple_of(2)
    {
        bail!(
            "unsupported hardware encode dimensions {w}x{h} (must be even {MIN_DIM}..={MAX_DIM})"
        );
    }
    Ok(())
}

fn build_nv12_video_info(w: u32, h: u32, fps: u8) -> Result<gst_video::VideoInfo> {
    let colorimetry = gst_video::VideoColorimetry::from_str("bt709")
        .map_err(|_| anyhow!("invalid bt709 colorimetry"))?;
    gst_video::VideoInfo::builder(gst_video::VideoFormat::Nv12, w, h)
        .fps(gst::Fraction::new(i32::from(fps.max(1)), 1))
        .colorimetry(&colorimetry)
        .build()
        .map_err(|e| anyhow!("failed to build NV12 VideoInfo for {w}x{h}: {e}"))
}

fn write_bgra_to_nv12_slice(
    video_info: &gst_video::VideoInfo,
    dst: &mut [u8],
    bgra: &[u8],
    uv_scratch: &mut Vec<u8>,
) -> Result<()> {
    let w = video_info.width();
    let h = video_info.height();
    let expected = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| anyhow!("BGRA buffer size overflow"))?;
    if bgra.len() < expected {
        bail!("BGRA buffer too small: {} < {expected}", bgra.len());
    }
    let min_size = video_info.size();
    if dst.len() < min_size {
        bail!(
            "NV12 destination buffer too small: {} < {min_size}",
            dst.len()
        );
    }
    let y_stride = usize::try_from(video_info.stride()[0])
        .map_err(|_| anyhow!("invalid negative Y stride"))?;
    let uv_stride = usize::try_from(video_info.stride()[1])
        .map_err(|_| anyhow!("invalid negative UV stride"))?;
    let uv_offset = video_info.offset()[1];
    let y_stride_u32 = u32::try_from(y_stride).map_err(|_| anyhow!("Y stride overflow"))?;
    let uv_row = (w as usize).div_ceil(2) * 2;
    let uv_row_u32 = u32::try_from(uv_row).map_err(|_| anyhow!("UV row overflow"))?;
    let uv_h = (h as usize).div_ceil(2);
    let y_len = y_stride * (h as usize);
    let uv_need = uv_stride * uv_h;
    if uv_offset < y_len || uv_offset.saturating_add(uv_need) > dst.len() {
        bail!("NV12 VideoInfo plane layout out of bounds");
    }

    let (y_part, uv_part) = dst.split_at_mut(uv_offset);
    let y_plane = &mut y_part[..y_len];
    if uv_stride == uv_row {
        let mut img = YuvBiPlanarImageMut {
            y_plane: yuvutils_rs::BufferStoreMut::Borrowed(y_plane),
            y_stride: y_stride_u32,
            uv_plane: yuvutils_rs::BufferStoreMut::Borrowed(&mut uv_part[..uv_row * uv_h]),
            uv_stride: uv_row_u32,
            width: w,
            height: h,
        };
        yuvutils_rs::bgra_to_yuv_nv12(
            &mut img,
            &bgra[..expected],
            w * 4,
            YuvRange::Limited,
            YuvStandardMatrix::Bt709,
            YuvConversionMode::Balanced,
        )
        .map_err(|e| anyhow!("color conversion failed: {e:?}"))?;
    } else {
        uv_scratch.resize(uv_row * uv_h, 128);
        let mut img = YuvBiPlanarImageMut {
            y_plane: yuvutils_rs::BufferStoreMut::Borrowed(y_plane),
            y_stride: y_stride_u32,
            uv_plane: yuvutils_rs::BufferStoreMut::Borrowed(uv_scratch.as_mut_slice()),
            uv_stride: uv_row_u32,
            width: w,
            height: h,
        };
        yuvutils_rs::bgra_to_yuv_nv12(
            &mut img,
            &bgra[..expected],
            w * 4,
            YuvRange::Limited,
            YuvStandardMatrix::Bt709,
            YuvConversionMode::Balanced,
        )
        .map_err(|e| anyhow!("color conversion failed: {e:?}"))?;
        for (dst_row, src_row) in uv_part[..uv_need]
            .chunks_mut(uv_stride)
            .zip(uv_scratch.chunks(uv_row))
            .take(uv_h)
        {
            dst_row[..uv_row].copy_from_slice(src_row);
        }
    }
    Ok(())
}

struct PipelineGuard {
    pipeline: Option<gst::Pipeline>,
    src: gst_app::AppSrc,
    pool: gst::BufferPool,
    factory: String,
}

impl PipelineGuard {
    fn pipeline(&self) -> &gst::Pipeline {
        self.pipeline.as_ref().expect("pipeline still alive")
    }
}

impl Drop for PipelineGuard {
    fn drop(&mut self) {
        let Some(pipeline) = self.pipeline.take() else {
            return;
        };
        let src = self.src.clone();
        let pool = self.pool.clone();
        let factory = self.factory.clone();
        let (tx, rx) = mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name("airhand-gst-teardown".into())
            .spawn(move || {
                let _ = pool.set_active(false);
                let _ = src.send_event(gst::event::FlushStart::new());
                let _ = pipeline.set_state(gst::State::Null);
                let _ = tx.send(());
            });
        match spawn {
            Ok(_) => {
                if rx.recv_timeout(TEARDOWN_TIMEOUT).is_err() {
                    warn!(
                        factory = %factory,
                        "GStreamer pipeline teardown timed out; blacklisting factory for this process"
                    );
                    mark_factory_broken(&factory);
                }
            }
            Err(e) => {
                warn!(
                    factory = %factory,
                    "failed to spawn GStreamer teardown thread ({e}); blacklisting factory"
                );
                mark_factory_broken(&factory);
            }
        }
    }
}

fn output_caps_candidates(codec: Codec) -> Vec<gst::Caps> {
    match codec {
        Codec::H264 => vec![
            gst::Caps::builder("video/x-h264")
                .field("stream-format", "byte-stream")
                .field("alignment", "au")
                .field("profile", "high")
                .build(),
            gst::Caps::builder("video/x-h264")
                .field("stream-format", "byte-stream")
                .field("alignment", "au")
                .field("profile", "main")
                .build(),
            gst::Caps::builder("video/x-h264")
                .field("stream-format", "byte-stream")
                .field("alignment", "au")
                .build(),
        ],
        Codec::H265 => vec![
            gst::Caps::builder("video/x-h265")
                .field("stream-format", "byte-stream")
                .field("alignment", "au")
                .field("profile", "main")
                .build(),
            gst::Caps::builder("video/x-h265")
                .field("stream-format", "byte-stream")
                .field("alignment", "au")
                .build(),
        ],
        Codec::AV1 => vec![
            gst::Caps::builder("video/x-av1")
                .field("stream-format", "obu-stream")
                .field("profile", "main")
                .build(),
            gst::Caps::builder("video/x-av1")
                .field("stream-format", "obu-stream")
                .build(),
        ],
        Codec::AV1High | Codec::Riv | Codec::Unknown(_) => Vec::new(),
    }
}

fn configure_nvenc(enc: &gst::Element, codec: Codec, fps: u8, kbps: u32) -> Option<u32> {
    let kbps = kbps.max(100);
    if enc.find_property("tune").is_some() {
        let _ = try_set_str(enc, "preset", "p4");
        let _ = try_set_str(enc, "tune", "ultra-low-latency");
    } else if try_set_str(enc, "preset", "low-latency-hq").unwrap_or(false) {
    } else {
        let _ = try_set_str(enc, "preset", "low-latency");
    }
    if !try_set_str(enc, "rate-control", "vbr").unwrap_or(false) {
        let _ = try_set_str(enc, "rc-mode", "vbr");
    }
    let _ = try_set_i32(enc, "gop-size", -1);
    if try_set_u32(enc, "b-frames", 0).is_none() {
        let _ = try_set_u32(enc, "bframes", 0);
    }
    if !try_set_bool(enc, "zero-reorder-delay", true) {
        let _ = try_set_bool(enc, "zerolatency", true);
    }
    if codec != Codec::AV1 {
        let _ = try_set_bool(enc, "repeat-sequence-header", true);
        let _ = try_set_bool(enc, "aud", false);
    }
    let vbv = try_set_u32(enc, "vbv-buffer-size", nvenc_vbv_kbits(kbps, fps));
    let max_kbps = kbps.saturating_mul(3) / 2;
    let _ = try_set_u32(enc, "max-bitrate", max_kbps);
    let _ = try_set_u32(enc, "bitrate", kbps);
    vbv
}

fn configure_vaapi(enc: &gst::Element, codec: Codec, kbps: u32) -> Result<u32> {
    let kbps = kbps.max(100);
    if enc.find_property("b-frames").is_some() && try_set_u32(enc, "b-frames", 0).is_none() {
        bail!("failed to set b-frames=0 on VA-API encoder");
    }
    let _ = try_set_u32(enc, "ref-frames", 1);
    if codec != Codec::AV1 {
        let _ = try_set_bool(enc, "aud", false);
    } else {
        if try_set_u32(enc, "hierarchical-level", 1) != Some(1) {
            bail!("vaav1enc failed to set hierarchical-level=1 for 1-in-1-out");
        }
        if try_set_u32(enc, "gf-group-size", 1) != Some(1) {
            bail!("vaav1enc failed to set gf-group-size=1 for 1-in-1-out");
        }
    }
    let _ = try_set_u32(enc, "key-int-max", 1024);
    let _ = try_set_u32(enc, "target-usage", 4);

    let mut target_percentage = VA_DEFAULT_TARGET_PERCENTAGE;
    if enc.find_property("rate-control").is_some() {
        if try_set_str(enc, "rate-control", "vbr").unwrap_or(false) {
            target_percentage = try_set_u32(enc, "target-percentage", VA_TARGET_PERCENTAGE)
                .unwrap_or(VA_DEFAULT_TARGET_PERCENTAGE);
        } else if try_set_str(enc, "rate-control", "cbr").unwrap_or(false) {
            target_percentage = 100;
        } else {
            bail!("VA-API encoder exposes neither VBR nor CBR rate control");
        }
    }
    let bitrate = vaapi_bitrate_prop(kbps);
    let _ = try_set_u32(enc, "bitrate", bitrate);
    let _ = try_set_u32(enc, "cpb-size", vaapi_cpb_kbits(bitrate, target_percentage));
    Ok(target_percentage)
}

fn create_buffer_pool(video_info: &gst_video::VideoInfo) -> Result<gst::BufferPool> {
    let pool = gst::BufferPool::new();
    let mut cfg = pool.config();
    let caps = video_info
        .to_caps()
        .map_err(|e| anyhow!("failed to create caps for buffer pool: {e}"))?;
    let size = u32::try_from(video_info.size()).map_err(|_| anyhow!("NV12 frame size overflow"))?;
    cfg.set_params(Some(&caps), size, 2, 0);
    pool.set_config(cfg)
        .map_err(|e| anyhow!("failed to configure GStreamer buffer pool: {e}"))?;
    pool.set_active(true)
        .map_err(|e| anyhow!("failed to activate GStreamer buffer pool: {e}"))?;
    Ok(pool)
}

fn pop_bus_error(pipeline: &gst::Pipeline) -> Option<String> {
    let bus = pipeline.bus()?;
    let mut err_msg = None;
    while let Some(msg) = bus.pop() {
        if let gst::MessageView::Error(e) = msg.view() {
            err_msg = Some(format!("{} ({:?})", e.error(), e.debug()));
        }
    }
    err_msg
}

enum Mode {
    Nvenc {
        active_kbps: u32,
        fps: u8,
        vbv: Option<Hysteresis>,
    },
    Vaapi {
        bitrate_mutable_playing: bool,
        target_percentage: u32,
        rate: Hysteresis,
    },
}

pub struct LinuxHwEncoder {
    guard: PipelineGuard,
    src: gst_app::AppSrc,
    sink: gst_app::AppSink,
    enc: gst::Element,
    video_info: gst_video::VideoInfo,
    mode: Mode,
    info: EncoderInfo,
    frame_ns: u64,
    pts_idx: u64,
    need_initial_key: bool,
    uv_scratch: Vec<u8>,
    seq_header: Vec<u8>,
}

impl LinuxHwEncoder {
    pub fn new(codec: Codec, w: u32, h: u32, fps: u8, kbps: u32) -> Result<Self> {
        validate_dimensions(w, h)?;
        let cache = probe_cache();
        let candidates = cache.candidates(codec);
        if candidates.is_empty() {
            bail!("no Linux hardware encoder available for {codec:?}");
        }
        let mut last_err = anyhow!("no Linux hardware encoder accepted {codec:?} at {w}x{h}");
        let mut tried_any = false;
        for cand in candidates {
            if is_factory_broken(&cand.factory) || !factory_supports_size(&cand.factory, w, h) {
                continue;
            }
            tried_any = true;
            match Self::open_candidate(cand, w, h, fps, kbps) {
                Ok(enc) => return Ok(enc),
                Err(e) => {
                    debug!(
                        factory = %cand.factory,
                        ?codec,
                        w,
                        h,
                        "Linux hardware encoder open failed: {e:#}"
                    );
                    last_err = e;
                }
            }
        }
        if !tried_any {
            bail!("no Linux hardware encoder factory supports {codec:?} at {w}x{h}");
        }
        Err(last_err)
    }

    #[cfg(test)]
    pub(crate) fn new_vaapi(
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        device_override: Option<&str>,
    ) -> Result<Self> {
        validate_dimensions(w, h)?;
        ensure_gst()?;
        let nodes = discover_vaapi_nodes(device_override);
        let candidates = discover_va_candidates(codec, &nodes);
        if candidates.is_empty() {
            bail!("no VA-API GStreamer encoder factory found for {codec:?}");
        }
        let mut last_err = anyhow!("no VA-API candidate succeeded for {codec:?}");
        for cand in &candidates {
            match Self::open_candidate(cand, w, h, fps, kbps) {
                Ok(enc) => return Ok(enc),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    #[cfg(test)]
    pub(crate) fn new_nvenc(codec: Codec, w: u32, h: u32, fps: u8, kbps: u32) -> Result<Self> {
        validate_dimensions(w, h)?;
        ensure_gst()?;
        let candidates = discover_nvenc_candidates(codec, None);
        if candidates.is_empty() {
            bail!("no NVENC GStreamer encoder factory found for {codec:?}");
        }
        let mut last_err = anyhow!("no NVENC candidate succeeded for {codec:?}");
        for cand in &candidates {
            match Self::open_candidate(cand, w, h, fps, kbps) {
                Ok(enc) => return Ok(enc),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn open_candidate(cand: &Candidate, w: u32, h: u32, fps: u8, kbps: u32) -> Result<Self> {
        let caps_list = output_caps_candidates(cand.codec);
        if caps_list.is_empty() {
            bail!("unsupported codec {:?}", cand.codec);
        }
        let mut last_err = anyhow!("failed to open {}", cand.factory);
        for out_caps in caps_list {
            match Self::open_with_caps(cand, w, h, fps, kbps, &out_caps) {
                Ok(enc) => return Ok(enc),
                Err(e) => {
                    debug!(
                        factory = %cand.factory,
                        caps = %out_caps,
                        "GStreamer encoder attempt failed: {e:#}"
                    );
                    last_err = e;
                }
            }
        }
        Err(last_err)
    }

    fn open_with_caps(
        cand: &Candidate,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        out_caps: &gst::Caps,
    ) -> Result<Self> {
        let fps = fps.max(1);
        let kbps = kbps.max(100);
        let video_info = build_nv12_video_info(w, h, fps)?;
        let in_caps = video_info
            .to_caps()
            .map_err(|e| anyhow!("failed to build input caps: {e}"))?;

        let src = gst_app::AppSrc::builder()
            .caps(&in_caps)
            .format(gst::Format::Time)
            .is_live(true)
            .block(false)
            .max_buffers(2)
            .build();
        src.set_property("emit-signals", false);

        let enc = gst::ElementFactory::make(&cand.factory)
            .build()
            .with_context(|| format!("failed to instantiate GStreamer element {}", cand.factory))?;

        let mode = match cand.backend {
            Backend::Nvenc => {
                let vbv = configure_nvenc(&enc, cand.codec, fps, kbps);
                Mode::Nvenc {
                    active_kbps: kbps,
                    fps,
                    vbv: vbv.map(|kbits| Hysteresis::new(NVENC_VBV_RULE, kbits)),
                }
            }
            Backend::Vaapi => {
                let target_percentage = configure_vaapi(&enc, cand.codec, kbps)?;
                let bitrate_mutable_playing = is_mutable_playing(&enc, "bitrate");
                Mode::Vaapi {
                    bitrate_mutable_playing,
                    target_percentage,
                    rate: Hysteresis::new(VA_BITRATE_RULE, vaapi_bitrate_prop(kbps)),
                }
            }
        };

        let capsfilter = gst::ElementFactory::make("capsfilter")
            .property("caps", out_caps)
            .build()
            .context("failed to instantiate capsfilter")?;

        let sink = gst_app::AppSink::builder()
            .sync(false)
            .async_(false)
            .enable_last_sample(false)
            .qos(false)
            .drop(false)
            .max_buffers(4)
            .build();
        sink.set_property("emit-signals", false);

        let pipeline = gst::Pipeline::new();
        pipeline
            .add_many([src.upcast_ref(), &enc, &capsfilter, sink.upcast_ref()])
            .context("failed to add elements to GStreamer pipeline")?;
        gst::Element::link_many([src.upcast_ref(), &enc, &capsfilter, sink.upcast_ref()])
            .with_context(|| format!("failed to link pipeline for {}", cand.factory))?;

        let pool = create_buffer_pool(&video_info)?;
        let guard = PipelineGuard {
            pipeline: Some(pipeline),
            src: src.clone(),
            pool,
            factory: cand.factory.clone(),
        };

        guard
            .pipeline()
            .set_state(gst::State::Playing)
            .map_err(|e| {
                let detail = pop_bus_error(guard.pipeline()).unwrap_or_default();
                anyhow!(
                    "failed to start GStreamer pipeline {}: {e:?} {detail}",
                    cand.factory
                )
            })?;

        let mut encoder = Self {
            guard,
            src,
            sink,
            enc,
            video_info,
            mode,
            info: EncoderInfo {
                codec: cand.codec,
                name: cand.label.clone(),
                hardware: true,
                width: w,
                height: h,
                stream: 0,
            },
            frame_ns: 1_000_000_000 / u64::from(fps),
            pts_idx: 0,
            need_initial_key: true,
            uv_scratch: Vec::new(),
            seq_header: Vec::new(),
        };
        encoder
            .smoke_test()
            .with_context(|| format!("{} smoke test", cand.factory))?;
        Ok(encoder)
    }

    fn smoke_test(&mut self) -> Result<()> {
        let len = (self.info.width as usize)
            .checked_mul(self.info.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| anyhow!("frame size overflow"))?;
        let black = vec![0u8; len];
        let frame = self
            .encode_frame(&black, false, true, FIRST_FRAME_TIMEOUT)?
            .ok_or_else(|| anyhow!("encoder produced no output for smoke test frame"))?;
        if frame.data.is_empty() || !frame.key {
            bail!(
                "encoder smoke test frame was not a valid keyframe with headers for {:?}",
                self.info.codec
            );
        }
        self.need_initial_key = true;
        Ok(())
    }

    fn apply_nvenc_bitrate(&mut self, kbps: u32, now: Instant) {
        let Mode::Nvenc {
            active_kbps,
            fps,
            vbv,
        } = &mut self.mode
        else {
            return;
        };
        let kbps = kbps.max(100);
        if kbps == *active_kbps {
            return;
        }
        let max_kbps = kbps.saturating_mul(3) / 2;
        if kbps > *active_kbps {
            let _ = try_set_u32(&self.enc, "max-bitrate", max_kbps);
            let _ = try_set_u32(&self.enc, "bitrate", kbps);
        } else {
            let _ = try_set_u32(&self.enc, "bitrate", kbps);
            let _ = try_set_u32(&self.enc, "max-bitrate", max_kbps);
        }
        *active_kbps = kbps;
        if let Some(vbv) = vbv {
            vbv.set_target(nvenc_vbv_kbits(kbps, *fps), now);
        }
    }

    fn resize_nvenc_vbv(&mut self, force_key: bool, now: Instant) {
        let Mode::Nvenc { vbv: Some(vbv), .. } = &mut self.mode else {
            return;
        };
        let Some(kbits) = vbv.should_apply(force_key, now) else {
            return;
        };
        if try_set_u32(&self.enc, "vbv-buffer-size", kbits).is_some() {
            vbv.mark_applied(kbits);
            debug!(encoder = %self.info.name, kbits, "resized the NVENC VBV");
        } else {
            vbv.mark_failed(now);
        }
    }

    fn apply_vaapi_bitrate(&mut self, kbps: u32) -> Result<bool> {
        let Mode::Vaapi {
            bitrate_mutable_playing,
            target_percentage,
            ..
        } = self.mode
        else {
            return Ok(false);
        };
        let rate = vaapi_bitrate_prop(kbps);
        let cpb = vaapi_cpb_kbits(rate, target_percentage);
        if bitrate_mutable_playing {
            if try_set_u32(&self.enc, "bitrate", rate).is_none() {
                bail!("failed to set VA-API bitrate property");
            }
            let _ = try_set_u32(&self.enc, "cpb-size", cpb);
            Ok(vaapi_live_update_restarts_gop(true))
        } else {
            let pipeline = self.guard.pipeline();
            pipeline
                .set_state(gst::State::Ready)
                .map_err(|e| anyhow!("VA-API Ready transition failed: {e:?}"))?;
            let set_ok = try_set_u32(&self.enc, "bitrate", rate).is_some();
            let _ = try_set_u32(&self.enc, "cpb-size", cpb);
            pipeline.set_state(gst::State::Playing).map_err(|e| {
                let detail = pop_bus_error(pipeline).unwrap_or_default();
                anyhow!("VA-API Playing restore failed: {e:?} {detail}")
            })?;
            if !set_ok {
                bail!("failed to set VA-API bitrate in Ready state");
            }
            Ok(vaapi_live_update_restarts_gop(false))
        }
    }

    fn trigger_force_key(&self) -> Result<()> {
        match self.mode {
            Mode::Nvenc { .. } => {
                let ev = gst_video::UpstreamForceKeyUnitEvent::builder()
                    .all_headers(true)
                    .build();
                if !self.sink.send_event(ev) {
                    bail!("NVENC rejected UpstreamForceKeyUnitEvent");
                }
            }
            Mode::Vaapi { .. } => {
                if !self.src.send_event(gst::event::FlushStart::new()) {
                    bail!("VA-API appsrc rejected FlushStart");
                }
                if !self.src.send_event(gst::event::FlushStop::new(false)) {
                    bail!("VA-API appsrc rejected FlushStop");
                }
            }
        }
        Ok(())
    }

    fn acquire_nv12_buffer(&mut self, bgra: &[u8]) -> Result<gst::Buffer> {
        let params =
            gst::BufferPoolAcquireParams::with_flags(gst::BufferPoolAcquireFlags::DONTWAIT);
        let mut buf = self
            .guard
            .pool
            .acquire_buffer(Some(&params))
            .map_err(|e| anyhow!("failed to acquire NV12 buffer from pool: {e:?}"))?;
        {
            let buf_mut = buf
                .get_mut()
                .ok_or_else(|| anyhow!("acquired pool buffer is unexpectedly shared"))?;
            let mut map = buf_mut
                .map_writable()
                .map_err(|e| anyhow!("failed to map NV12 buffer writable: {e}"))?;
            write_bgra_to_nv12_slice(
                &self.video_info,
                map.as_mut_slice(),
                bgra,
                &mut self.uv_scratch,
            )?;
        }
        let pts = gst::ClockTime::from_nseconds(self.pts_idx.saturating_mul(self.frame_ns));
        let dur = gst::ClockTime::from_nseconds(self.frame_ns);
        self.pts_idx = self.pts_idx.saturating_add(1);
        {
            let buf_mut = buf.get_mut().unwrap();
            buf_mut.set_pts(pts);
            buf_mut.set_duration(dur);
        }
        Ok(buf)
    }

    fn encode_frame(
        &mut self,
        bgra: &[u8],
        send_force_key: bool,
        require_key: bool,
        timeout: Duration,
    ) -> Result<Option<EncodedFrame>> {
        if send_force_key {
            self.trigger_force_key()?;
        }
        let buf = self.acquire_nv12_buffer(bgra)?;
        let pushed_pts = buf.pts();
        self.src.push_buffer(buf).map_err(|e| {
            let detail = pop_bus_error(self.guard.pipeline()).unwrap_or_default();
            anyhow!("appsrc push_buffer failed: {e:?} {detail}")
        })?;

        let sample = self
            .sink
            .try_pull_sample(gst::ClockTime::from_nseconds(timeout.as_nanos() as u64))
            .ok_or_else(|| {
                let detail = pop_bus_error(self.guard.pipeline())
                    .unwrap_or_else(|| "timed out waiting for encoded sample".into());
                anyhow!("hardware encoder produced no output: {detail}")
            })?;

        let out_buf = sample
            .buffer()
            .ok_or_else(|| anyhow!("appsink sample missing buffer"))?;
        if let (Some(expected), Some(got)) = (pushed_pts, out_buf.pts())
            && expected != got
        {
            debug!(
                factory = %self.guard.factory,
                expected_ns = expected.nseconds(),
                got_ns = got.nseconds(),
                "encoded sample PTS differed from pushed PTS"
            );
        }
        let map = out_buf
            .map_readable()
            .map_err(|e| anyhow!("failed to map encoded output buffer: {e}"))?;
        let mut combined = map.as_slice().to_vec();
        drop(map);

        while let Some(extra) = self.sink.try_pull_sample(gst::ClockTime::ZERO) {
            if let Some(eb) = extra.buffer()
                && let Ok(emap) = eb.map_readable()
            {
                combined.extend_from_slice(emap.as_slice());
            }
        }
        if let Some(bus_err) = pop_bus_error(self.guard.pipeline()) {
            bail!("GStreamer bus error: {bus_err}");
        }
        if combined.is_empty() {
            bail!("hardware encoder produced an empty frame");
        }
        let mut data = if self.info.codec == Codec::AV1 {
            ensure_av1_temporal_delimiter(combined)
        } else {
            combined
        };
        if let Some(ps) = extract_parameter_sets(self.info.codec, &data) {
            self.seq_header = ps;
        } else if !self.seq_header.is_empty()
            && !is_sync_keyframe_with_headers(self.info.codec, &data)
        {
            let has_sync = match self.info.codec {
                Codec::H264 => annexb_nal_types(&data, false).any(|t| t == 5),
                Codec::H265 => annexb_nal_types(&data, true).any(|t| (16..=21).contains(&t)),
                Codec::AV1 | Codec::AV1High | Codec::Riv | Codec::Unknown(_) => false,
            };
            if has_sync {
                let mut v = Vec::with_capacity(self.seq_header.len() + data.len());
                v.extend_from_slice(&self.seq_header);
                v.extend_from_slice(&data);
                data = v;
            }
        }
        let key = is_sync_keyframe_with_headers(self.info.codec, &data);
        if require_key && !key {
            self.need_initial_key = true;
            bail!(
                "forced keyframe on {} did not contain sync frame and in-band headers",
                self.guard.factory
            );
        }
        Ok(Some(EncodedFrame {
            data,
            key,
            ltr: None,
        }))
    }
}

impl VideoEncoder for LinuxHwEncoder {
    fn info(&self) -> &EncoderInfo {
        &self.info
    }

    fn set_bitrate(&mut self, kbps: u32) {
        let now = Instant::now();
        match &mut self.mode {
            Mode::Nvenc { .. } => self.apply_nvenc_bitrate(kbps, now),
            Mode::Vaapi { rate, .. } => rate.set_target(vaapi_bitrate_prop(kbps), now),
        }
    }

    fn encode(&mut self, bgra: &[u8], mut force_key: bool) -> Result<Option<EncodedFrame>> {
        if self.need_initial_key {
            force_key = true;
            self.need_initial_key = false;
        }

        let now = Instant::now();
        self.resize_nvenc_vbv(force_key, now);
        let mut gop_restarted_by_bitrate = false;
        let va_apply = match &self.mode {
            Mode::Vaapi { rate, .. } => rate.should_apply(force_key, now),
            Mode::Nvenc { .. } => None,
        };
        if let Some(target_kbps) = va_apply {
            match self.apply_vaapi_bitrate(target_kbps) {
                Ok(restarted) => {
                    gop_restarted_by_bitrate = restarted;
                    if let Mode::Vaapi { rate, .. } = &mut self.mode {
                        rate.mark_applied(target_kbps);
                    }
                    debug!(
                        encoder = %self.info.name,
                        kbps = target_kbps,
                        "applied VA-API bitrate update"
                    );
                }
                Err(e) => {
                    warn!(
                        encoder = %self.info.name,
                        kbps = target_kbps,
                        "VA-API bitrate update failed, backing off retry: {e:#}"
                    );
                    if let Mode::Vaapi { rate, .. } = &mut self.mode {
                        rate.mark_failed(now);
                    }
                }
            }
        }

        let send_force_key = force_key && !gop_restarted_by_bitrate;
        self.encode_frame(bgra, send_force_key, force_key, STEADY_FRAME_TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_order_rules() {
        assert_eq!(
            backend_order(HwEncoderPref::Auto, DisplayOwner::Vaapi),
            vec![Backend::Vaapi, Backend::Nvenc]
        );
        assert_eq!(
            backend_order(HwEncoderPref::Auto, DisplayOwner::Unknown),
            vec![Backend::Vaapi, Backend::Nvenc]
        );
        assert_eq!(
            backend_order(HwEncoderPref::Auto, DisplayOwner::Nvidia),
            vec![Backend::Nvenc, Backend::Vaapi]
        );
        assert_eq!(
            backend_order(HwEncoderPref::Vaapi, DisplayOwner::Nvidia),
            vec![Backend::Vaapi]
        );
        assert_eq!(
            backend_order(HwEncoderPref::Nvenc, DisplayOwner::Vaapi),
            vec![Backend::Nvenc]
        );
        assert!(backend_order(HwEncoderPref::Software, DisplayOwner::Vaapi).is_empty());
    }

    #[test]
    fn parse_va_factory_node_names() {
        assert_eq!(
            parse_va_factory_node("varenderD129h264enc").as_deref(),
            Some("/dev/dri/renderD129")
        );
        assert_eq!(
            parse_va_factory_node("varenderD130h265lpenc").as_deref(),
            Some("/dev/dri/renderD130")
        );
        assert_eq!(parse_va_factory_node("vah264enc"), None);
        assert_eq!(parse_va_factory_node("varenderDh264enc"), None);

        assert_eq!(
            parse_va_rate_control_type_node("GstVaEncoderRateControl_H264_renderD128").as_deref(),
            Some("/dev/dri/renderD128")
        );
        assert_eq!(
            parse_va_rate_control_type_node("GstVaEncoderRateControl_H265_renderD129").as_deref(),
            Some("/dev/dri/renderD129")
        );
        assert_eq!(
            parse_va_rate_control_type_node("GstVaEncoderRateControl"),
            None
        );
    }

    #[test]
    fn av1_obu_and_sync_keyframe_detection() {
        let h264_idr = [
            0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88,
        ];
        assert!(is_sync_keyframe_with_headers(Codec::H264, &h264_idr));
        let h264_pps_slice = [0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x41, 0x9a];
        assert!(!is_sync_keyframe_with_headers(Codec::H264, &h264_pps_slice));
        let h264_idr_no_sps = [0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88];
        assert!(!is_sync_keyframe_with_headers(
            Codec::H264,
            &h264_idr_no_sps
        ));

        let h265_idr = [
            0, 0, 0, 1, 0x40, 0x01, 0, 0, 0, 1, 0x42, 0x01, 0, 0, 0, 1, 0x44, 0x01, 0, 0, 0, 1,
            0x26, 0x01,
        ];
        assert!(is_sync_keyframe_with_headers(Codec::H265, &h265_idr));
        let h265_no_vps = [
            0, 0, 0, 1, 0x42, 0x01, 0, 0, 0, 1, 0x44, 0x01, 0, 0, 0, 1, 0x26, 0x01,
        ];
        assert!(!is_sync_keyframe_with_headers(Codec::H265, &h265_no_vps));

        let key_with_frame = [0x12, 0x00, 0x0a, 0x02, 0xaa, 0xbb, 0x32, 0x02, 0x11, 0x22];
        assert!(av1_has_sequence_header(&key_with_frame));
        assert!(is_sync_keyframe_with_headers(Codec::AV1, &key_with_frame));
        assert_eq!(
            ensure_av1_temporal_delimiter(key_with_frame.to_vec()),
            key_with_frame
        );

        let key = [0x12, 0x00, 0x0a, 0x02, 0x00, 0x00, 0x32, 0x02, 0x10, 0x00];
        assert!(is_sync_keyframe_with_headers(Codec::AV1, &key));
        let key_hdr = [0x12, 0x00, 0x0a, 0x02, 0x00, 0x00, 0x1a, 0x01, 0x10];
        assert!(is_sync_keyframe_with_headers(Codec::AV1, &key_hdr));
        let inter = [0x12, 0x00, 0x0a, 0x02, 0x00, 0x00, 0x32, 0x02, 0x20, 0x00];
        assert!(!is_sync_keyframe_with_headers(Codec::AV1, &inter));
        let shown = [0x12, 0x00, 0x0a, 0x02, 0x00, 0x00, 0x1a, 0x01, 0x80];
        assert!(!is_sync_keyframe_with_headers(Codec::AV1, &shown));
        let late_seq = [0x12, 0x00, 0x32, 0x02, 0x10, 0x00, 0x0a, 0x02, 0x00, 0x00];
        assert!(!is_sync_keyframe_with_headers(Codec::AV1, &late_seq));

        let hdr_only = [0x12, 0x00, 0x0a, 0x02, 0xaa, 0xbb];
        assert!(av1_has_sequence_header(&hdr_only));
        assert!(!is_sync_keyframe_with_headers(Codec::AV1, &hdr_only));

        let no_td = [0x0a, 0x02, 0xaa, 0xbb, 0x32, 0x02, 0x11, 0x22];
        assert_eq!(
            ensure_av1_temporal_delimiter(no_td.to_vec()),
            key_with_frame
        );
        let padded_td = [0x12, 0x80, 0x00, 0x0a, 0x02, 0xaa, 0xbb];
        assert_eq!(ensure_av1_temporal_delimiter(padded_td.to_vec()), padded_td);

        let delta = [0x1a, 0x02, 0x01, 0x02];
        assert!(!av1_has_sequence_header(&delta));
        assert!(!is_sync_keyframe_with_headers(Codec::AV1, &delta));
        assert_eq!(
            ensure_av1_temporal_delimiter(delta.to_vec()),
            [0x12, 0x00, 0x1a, 0x02, 0x01, 0x02]
        );

        assert!(!av1_has_sequence_header(&[0x8a, 0x02, 0xaa, 0xbb]));
        assert!(!av1_has_sequence_header(&[0x0a, 0x04, 0xaa]));
        assert!(!av1_has_sequence_header(&[0x0a, 0x00]));
    }

    #[test]
    fn vaapi_device_and_dimension_validation() {
        assert!(validate_vaapi_device("/etc/passwd").is_err());
        assert!(validate_vaapi_device("127.0.0.1:0").is_err());
        assert!(validate_vaapi_device(":0").is_err());
        assert!(validate_vaapi_device("/dev/null").is_err());
        assert!(validate_dimensions(1280, 720).is_ok());
        assert!(validate_dimensions(0, 720).is_err());
        assert!(validate_dimensions(32, 32).is_err());
        assert!(validate_dimensions(1281, 720).is_err());
        assert!(validate_dimensions(10000, 720).is_err());
    }

    #[test]
    fn bitrate_math_and_va_hysteresis_clock() {
        assert_eq!(nvenc_vbv_kbits(20_000, 60), 1_333);
        assert_eq!(nvenc_vbv_kbits(1_000, 60), 533);
        assert_eq!(vaapi_bitrate_prop(6_000), 6_000);
        assert_eq!(vaapi_bitrate_prop(10), 100);

        for (kbps, pct) in [
            (20_000, 67),
            (5_000, 67),
            (6_001, 67),
            (101, 66),
            (5_000, 100),
        ] {
            let peak = kbps * 100 / pct;
            let cpb = vaapi_cpb_kbits(kbps, pct);
            assert!(
                cpb >= peak / 2 && cpb <= peak / 2 + 1,
                "{kbps} kbps / {pct}%: {cpb}"
            );
        }
        assert_eq!(vaapi_cpb_kbits(20_000, 67), 14_925);
        assert_eq!(vaapi_cpb_kbits(5_000, 100), 2_500);

        let t0 = Instant::now();
        let mut st = Hysteresis::new(VA_BITRATE_RULE, 8_000);
        st.set_target(7_000, t0);
        assert!(st.pending.is_none());
        assert_eq!(st.should_apply(false, t0 + Duration::from_secs(10)), None);
        assert_eq!(st.should_apply(true, t0), Some(7_000));

        st.set_target(5_000, t0);
        assert_eq!(st.should_apply(false, t0 + Duration::from_secs(1)), None);
        assert_eq!(st.should_apply(false, t0 + BITRATE_DROP_HOLD), Some(5_000));
        st.mark_applied(5_000);

        let t1 = t0 + Duration::from_secs(3);
        st.set_target(8_000, t1);
        assert_eq!(st.should_apply(false, t1 + Duration::from_secs(5)), None);
        assert_eq!(st.should_apply(false, t1 + BITRATE_RAISE_HOLD), Some(8_000));

        st.mark_failed(t1);
        assert_eq!(st.should_apply(true, t1 + Duration::from_secs(1)), None);
        assert_eq!(
            st.should_apply(true, t1 + BITRATE_RETRY_BACKOFF),
            Some(8_000)
        );
    }

    #[test]
    fn nvenc_vbv_follows_sustained_bitrate_changes() {
        let vbv = |kbps| nvenc_vbv_kbits(kbps, 60);
        let t0 = Instant::now();
        let mut st = Hysteresis::new(NVENC_VBV_RULE, vbv(20_000));

        st.set_target(vbv(14_000), t0);
        assert!(st.pending.is_none());
        assert_eq!(st.should_apply(false, t0 + Duration::from_secs(60)), None);
        assert_eq!(st.should_apply(true, t0), None);

        st.set_target(vbv(5_000), t0);
        assert_eq!(st.should_apply(false, t0 + Duration::from_secs(1)), None);
        assert_eq!(st.should_apply(true, t0), Some(533));
        assert_eq!(st.should_apply(false, t0 + BITRATE_DROP_HOLD), Some(533));
        st.mark_applied(533);

        let t1 = t0 + Duration::from_secs(3);
        st.set_target(vbv(50_000), t1);
        assert_eq!(st.should_apply(false, t1 + Duration::from_secs(5)), None);
        assert_eq!(st.should_apply(false, t1 + BITRATE_RAISE_HOLD), Some(3_333));

        let mut low = Hysteresis::new(NVENC_VBV_RULE, vbv(1_000));
        low.set_target(vbv(8_000), t0);
        assert_eq!(low.should_apply(true, t0 + Duration::from_secs(60)), None);
    }

    #[test]
    fn probe_policy_skips_secondary_nvenc_and_respects_explicit_nvenc() {
        let mk = |backend, codec, factory: &str| Candidate {
            backend,
            codec,
            factory: factory.into(),
            device_path: None,
            label: factory.into(),
            low_power: false,
        };

        let mut nvenc_probed = false;
        let cache = probe_with(
            HwEncoderPref::Auto,
            DisplayOwner::Vaapi,
            true,
            |b, c| match (b, c) {
                (Backend::Vaapi, Codec::H264) => vec![mk(b, c, "vah264enc")],
                (Backend::Vaapi, Codec::H265) => vec![mk(b, c, "vah265enc")],
                (Backend::Nvenc, Codec::AV1) => vec![mk(b, c, "nvav1enc")],
                _ => Vec::new(),
            },
            |cand| {
                if cand.backend == Backend::Nvenc {
                    nvenc_probed = true;
                }
                true
            },
        );
        assert!(
            !nvenc_probed,
            "secondary NVENC must not be probed when VA-API works"
        );
        assert!(cache.has(Codec::H264));
        assert!(cache.has(Codec::H265));
        assert!(!cache.has(Codec::AV1));

        let cache_nv = probe_with(
            HwEncoderPref::Nvenc,
            DisplayOwner::Unknown,
            false,
            |b, c| match (b, c) {
                (Backend::Nvenc, Codec::H264) => vec![mk(b, c, "nvcudah264enc")],
                (Backend::Nvenc, Codec::H265) => vec![mk(b, c, "nvcudah265enc")],
                _ => Vec::new(),
            },
            |_| true,
        );
        assert!(cache_nv.has(Codec::H264));
        assert!(cache_nv.has(Codec::H265));
        assert!(!cache_nv.has(Codec::AV1));

        let cache_sw = probe_with(
            HwEncoderPref::Software,
            DisplayOwner::Nvidia,
            true,
            |b, c| vec![mk(b, c, "nvcudah264enc")],
            |_| true,
        );
        assert!(!cache_sw.any_hw());
    }

    #[test]
    fn gst_nv12_stride_pool_and_identity_pipeline() {
        ensure_gst().expect("GStreamer must initialize in CI/dev environment");

        let id = gst::ElementFactory::make("identity")
            .build()
            .expect("GStreamer coreelements identity element must exist");
        assert!(!try_set_str(&id, "nonexistent-prop", "foo").unwrap());
        assert_eq!(try_set_u32(&id, "nonexistent-prop", 42), None);
        assert!(!try_set_bool(&id, "nonexistent-prop", true));
        assert!(try_set_bool(&id, "silent", true));

        for (w, h, expected_stride) in [
            (1280u32, 720u32, 1280usize),
            (1366, 768, 1368),
            (1590, 994, 1592),
        ] {
            let vi = build_nv12_video_info(w, h, 30).unwrap();
            assert_eq!(vi.stride()[0] as usize, expected_stride);
            assert_eq!(vi.stride()[1] as usize, expected_stride);
            let caps = vi.to_caps().unwrap();

            let src = gst_app::AppSrc::builder()
                .caps(&caps)
                .format(gst::Format::Time)
                .is_live(true)
                .build();
            let ident = gst::ElementFactory::make("identity").build().unwrap();
            let sink = gst_app::AppSink::builder()
                .sync(false)
                .async_(false)
                .enable_last_sample(false)
                .build();
            let pipeline = gst::Pipeline::new();
            pipeline
                .add_many([src.upcast_ref(), &ident, sink.upcast_ref()])
                .unwrap();
            gst::Element::link_many([src.upcast_ref(), &ident, sink.upcast_ref()]).unwrap();
            let pool = create_buffer_pool(&vi).unwrap();
            let _guard = PipelineGuard {
                pipeline: Some(pipeline.clone()),
                src: src.clone(),
                pool: pool.clone(),
                factory: "identity".into(),
            };
            pipeline.set_state(gst::State::Playing).unwrap();

            let bgra = red_blue_frame(w, h);
            let mut uv_scratch = Vec::new();
            for i in 0..4u64 {
                if i == 2 {
                    assert!(src.send_event(gst::event::FlushStart::new()));
                    assert!(src.send_event(gst::event::FlushStop::new(false)));
                }
                let mut buf = pool.acquire_buffer(None).unwrap();
                let expected_pts = gst::ClockTime::from_mseconds(i * 33);
                {
                    let bm = buf.get_mut().unwrap();
                    let mut map = bm.map_writable().unwrap();
                    write_bgra_to_nv12_slice(&vi, map.as_mut_slice(), &bgra, &mut uv_scratch)
                        .unwrap();
                    drop(map);
                    bm.set_pts(expected_pts);
                    bm.set_duration(gst::ClockTime::from_mseconds(33));
                }
                src.push_buffer(buf).unwrap();
                let sample = sink
                    .try_pull_sample(gst::ClockTime::from_seconds(2))
                    .expect("identity sample");
                let out_buf = sample.buffer().unwrap();
                assert_eq!(out_buf.pts(), Some(expected_pts));
                let out = out_buf.map_readable().unwrap();
                assert_eq!(out.len(), vi.size());
                let y_last = (h as usize - 1) * expected_stride;
                let red_y = out[y_last + (w as usize) / 4];
                let blue_y = out[y_last + (w as usize) * 3 / 4];
                assert!(
                    red_y > 40 && red_y < 90,
                    "{w}x{h} unexpected BT.709 red Y={red_y}"
                );
                assert!(
                    blue_y > 16 && blue_y < 50,
                    "{w}x{h} unexpected BT.709 blue Y={blue_y}"
                );
            }
        }
    }

    fn require_hw() -> bool {
        std::env::var("AIRHAND_REQUIRE_HW_TEST")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    }

    fn pattern_frame(w: u32, h: u32, idx: u32) -> Vec<u8> {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                px[i] = ((x + idx * 17) % 256) as u8;
                px[i + 1] = ((y + idx * 9) % 256) as u8;
                px[i + 2] = (((x / 16 + y / 16 + idx) % 2) * 255) as u8;
                px[i + 3] = 255;
            }
        }
        px
    }

    fn noisy_motion_frames(w: usize, h: usize, count: usize) -> Vec<Vec<u8>> {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let mut v = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let gx = x + i * 8;
                    let o = (y * w + x) * 4;
                    v[o] = (gx & 0xff) as u8;
                    v[o + 1] = ((y + i * 4) & 0xff) as u8;
                    v[o + 2] = (((gx >> 2) + (y >> 2)) & 0xff) as u8;
                    v[o + 3] = 255;
                }
            }
            let (bw, bh) = (w / 6, h / 6);
            let bx = (i * 37) % (w - bw);
            let by = (i * 23) % (h - bh);
            for y in by..by + bh {
                for x in bx..bx + bw {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let o = (y * w + x) * 4;
                    v[o..o + 3].copy_from_slice(&seed.to_le_bytes()[..3]);
                }
            }
            out.push(v);
        }
        out
    }

    fn red_blue_frame(w: u32, h: u32) -> Vec<u8> {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                if x < w / 2 {
                    px[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
                } else {
                    px[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
                }
            }
        }
        px
    }

    fn ffmpeg_format(codec: Codec) -> &'static str {
        match codec {
            Codec::H265 => "hevc",
            Codec::AV1 | Codec::AV1High => "obu",
            Codec::H264 | Codec::Riv | Codec::Unknown(_) => "h264",
        }
    }

    fn ffmpeg_strict_decode_count(codec: Codec, stream: &[u8], tag: &str) -> Option<usize> {
        let path = std::env::temp_dir().join(format!(
            "airhand-linux-hw-{}-{tag}-{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::write(&path, stream).unwrap();
        let out = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-err_detect",
                "explode",
                "-f",
                ffmpeg_format(codec),
                "-i",
            ])
            .arg(&path)
            .args(["-f", "framemd5", "-"])
            .output();
        let _ = std::fs::remove_file(&path);
        let out = out.ok()?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "ffmpeg ({tag}): {stderr}");
        assert!(stderr.is_empty(), "ffmpeg stderr ({tag}): {stderr}");
        let stdout = String::from_utf8(out.stdout).unwrap();
        Some(stdout.lines().filter(|l| !l.starts_with('#')).count())
    }

    fn verify_red_blue_roundtrip(enc: &mut LinuxHwEncoder, tag: &str) {
        let (w, h) = (enc.info.width, enc.info.height);
        let src = red_blue_frame(w, h);
        let ef = enc
            .encode(&src, true)
            .unwrap()
            .expect("red/blue keyframe output");
        assert!(ef.key, "{tag}: expected keyframe with headers");

        let path = std::env::temp_dir().join(format!(
            "airhand-linux-color-{}-{tag}-{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::write(&path, &ef.data).unwrap();
        let out = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                ffmpeg_format(enc.info.codec),
                "-i",
            ])
            .arg(&path)
            .args(["-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
            .output();
        let _ = std::fs::remove_file(&path);
        let Ok(out) = out else {
            return;
        };
        assert!(
            out.status.success(),
            "ffmpeg color decode ({tag}): {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let rgb = out.stdout;
        assert_eq!(rgb.len(), (w * h * 3) as usize);
        let px = |x: u32, y: u32| {
            let i = ((y * w + x) * 3) as usize;
            [rgb[i], rgb[i + 1], rgb[i + 2]]
        };
        let left = px(w / 4, h / 2);
        let right = px(w * 3 / 4, h / 2);
        assert!(
            left[0] > 220 && left[1] < 35 && left[2] < 35,
            "{tag}: left pixel should be red, got {left:?}"
        );
        assert!(
            right[0] < 35 && right[1] < 35 && right[2] > 220,
            "{tag}: right pixel should be blue, got {right:?}"
        );
    }

    fn exercise_encoder(mut enc: LinuxHwEncoder, tag: &str, frames: u32) {
        let (w, h) = (enc.info.width, enc.info.height);
        let codec = enc.info.codec;
        let mut stream = Vec::new();
        for i in 0..frames {
            let force_key = i == 0 || i == 10 || i == 25;
            if i == 10 {
                enc.set_bitrate(2_000);
            }
            let f = enc
                .encode(&pattern_frame(w, h, i), force_key)
                .unwrap()
                .expect("expected 1-in-1-out frame");
            assert!(!f.data.is_empty(), "{tag} frame {i} empty");
            if force_key {
                assert!(f.key, "{tag} frame {i} must be sync keyframe with headers");
            }
            stream.extend_from_slice(&f.data);
        }
        if let Some(n) = ffmpeg_strict_decode_count(codec, &stream, tag) {
            assert_eq!(n, frames as usize, "{tag}: decoded frame count mismatch");
        }
        verify_red_blue_roundtrip(&mut enc, tag);
    }

    #[test]
    #[ignore = "needs a VA-API GPU (AIRHAND_REQUIRE_HW_TEST=1 cargo test -- --ignored)"]
    fn vaapi_codecs_and_strides() {
        ensure_gst().unwrap();
        let nodes = discover_vaapi_nodes(None);
        if nodes.is_empty() {
            assert!(
                !require_hw(),
                "AIRHAND_REQUIRE_HW_TEST=1 but no VA-API render nodes found"
            );
            println!("No VA-API render nodes, skipping");
            return;
        }
        let mut ok_codecs = Vec::new();
        for codec in [Codec::H264, Codec::H265, Codec::AV1] {
            match LinuxHwEncoder::new_vaapi(codec, 1280, 720, 30, 6_000, None) {
                Ok(enc) => {
                    println!("VA-API {codec:?}: {}", enc.info.name);
                    exercise_encoder(enc, &format!("vaapi-{codec:?}-720p"), 35);
                    ok_codecs.push(codec);
                }
                Err(e) => println!("VA-API {codec:?} unavailable: {e:#}"),
            }
        }
        if require_hw() {
            assert!(
                ok_codecs.contains(&Codec::H264),
                "AIRHAND_REQUIRE_HW_TEST=1 but VA-API H.264 failed"
            );
        }
        for &codec in &ok_codecs {
            for (w, h) in [(1366u32, 768u32), (1590, 994), (1728, 1080)] {
                let enc = LinuxHwEncoder::new_vaapi(codec, w, h, 30, 8_000, None)
                    .unwrap_or_else(|e| panic!("VA-API {codec:?} {w}x{h} failed: {e:#}"));
                exercise_encoder(enc, &format!("vaapi-{codec:?}-{w}x{h}"), 12);
            }
            if codec == Codec::AV1 {
                let enc = LinuxHwEncoder::new_vaapi(codec, 2560, 1440, 30, 8_000, None)
                    .unwrap_or_else(|e| panic!("VA-API AV1 2560x1440 failed: {e:#}"));
                exercise_encoder(enc, "vaapi-AV1-2560x1440", 12);
            }
        }
    }

    #[test]
    #[ignore = "needs an NVIDIA GPU (AIRHAND_REQUIRE_HW_TEST=1 cargo test -- --ignored)"]
    fn nvenc_codecs_strides_and_zero_idr_bitrate_drop() {
        ensure_gst().unwrap();
        let mut ok_codecs = Vec::new();
        for codec in [Codec::H264, Codec::H265, Codec::AV1] {
            match LinuxHwEncoder::new_nvenc(codec, 1280, 720, 30, 6_000) {
                Ok(enc) => {
                    println!("NVENC {codec:?}: {}", enc.info.name);
                    exercise_encoder(enc, &format!("nvenc-{codec:?}-720p"), 35);
                    ok_codecs.push(codec);
                }
                Err(e) => println!("NVENC {codec:?} unavailable: {e:#}"),
            }
        }
        if ok_codecs.is_empty() {
            assert!(
                !require_hw(),
                "AIRHAND_REQUIRE_HW_TEST=1 but no NVENC codec succeeded"
            );
            println!("No NVENC hardware encoder available, skipping");
            return;
        }
        for &codec in &ok_codecs {
            for (w, h) in [(1366u32, 768u32), (1590, 994), (1728, 1080)] {
                let enc = LinuxHwEncoder::new_nvenc(codec, w, h, 30, 8_000)
                    .unwrap_or_else(|e| panic!("NVENC {codec:?} {w}x{h} failed: {e:#}"));
                exercise_encoder(enc, &format!("nvenc-{codec:?}-{w}x{h}"), 12);
            }
        }

        let mut enc = LinuxHwEncoder::new_nvenc(Codec::H264, 1280, 720, 60, 20_000).unwrap();
        let frames = noisy_motion_frames(1280, 720, 16);
        let mut before_sizes = Vec::new();
        let mut after_sizes = Vec::new();
        let mut stream = Vec::new();
        for i in 0..120usize {
            if i == 60 {
                enc.set_bitrate(5_000);
            }
            if let Mode::Nvenc { vbv: Some(vbv), .. } = &mut enc.mode
                && let Some((_, dir)) = vbv.pending
            {
                vbv.pending = Some((Instant::now(), dir));
            }
            let ef = enc
                .encode(&frames[i % frames.len()], i == 0)
                .unwrap()
                .expect("1-in-1-out frame");
            if i == 0 {
                assert!(ef.key, "frame 0 must be keyframe");
            } else {
                assert!(
                    !ef.key && !annexb_nal_types(&ef.data, false).any(|t| t == 5),
                    "NVENC bitrate drop must not emit an IDR (unexpected IDR at frame {i})"
                );
            }
            if (20..60).contains(&i) {
                before_sizes.push(ef.data.len());
            } else if (65..120).contains(&i) {
                after_sizes.push(ef.data.len());
            }
            stream.extend_from_slice(&ef.data);
        }
        let avg_before = before_sizes.iter().sum::<usize>() as f64 / before_sizes.len() as f64;
        let avg_after = after_sizes.iter().sum::<usize>() as f64 / after_sizes.len() as f64;
        assert!(
            avg_after * 1.5 < avg_before,
            "expected NVENC bitrate drop to shrink P-frames immediately: before={avg_before:.0}B after={avg_after:.0}B"
        );

        let resized = match &mut enc.mode {
            Mode::Nvenc { vbv: Some(vbv), .. } => {
                let (_, dir) = vbv.pending.expect("20 -> 5 Mbps should start the VBV hold");
                vbv.pending = Some((
                    Instant::now() - BITRATE_DROP_HOLD - Duration::from_millis(50),
                    dir,
                ));
                true
            }
            _ => false,
        };
        if resized {
            let ef = enc
                .encode(&frames[0], false)
                .unwrap()
                .expect("1-in-1-out frame");
            assert!(
                ef.key,
                "resizing the VBV should restart with an IDR and SPS/PPS"
            );
            assert_eq!(
                enc.enc.property::<u32>("vbv-buffer-size"),
                nvenc_vbv_kbits(5_000, 60)
            );
            stream.extend_from_slice(&ef.data);
        }
        if let Some(n) = ffmpeg_strict_decode_count(Codec::H264, &stream, "nvenc-bitrate-drop") {
            assert_eq!(n, 120 + usize::from(resized));
        }
    }

    #[test]
    #[ignore = "needs a VA-API GPU (AIRHAND_REQUIRE_HW_TEST=1 cargo test -- --ignored)"]
    fn vaapi_bitrate_hysteresis_and_av1_ready_cycle() {
        ensure_gst().unwrap();
        let Ok(mut enc) = LinuxHwEncoder::new_vaapi(Codec::H264, 640, 360, 30, 8_000, None) else {
            assert!(
                !require_hw(),
                "AIRHAND_REQUIRE_HW_TEST=1 but VA-API H.264 unavailable"
            );
            return;
        };
        let f0 = enc
            .encode(&pattern_frame(640, 360, 0), true)
            .unwrap()
            .unwrap();
        assert!(f0.key);
        let Mode::Vaapi {
            target_percentage, ..
        } = enc.mode
        else {
            unreachable!()
        };
        if enc.enc.find_property("cpb-size").is_some() {
            assert_eq!(
                enc.enc.property::<u32>("cpb-size"),
                vaapi_cpb_kbits(8_000, target_percentage)
            );
        }

        enc.set_bitrate(7_000);
        let f1 = enc
            .encode(&pattern_frame(640, 360, 1), false)
            .unwrap()
            .unwrap();
        assert!(!f1.key, "small dip must not emit an unsolicited keyframe");

        enc.set_bitrate(5_000);
        let f2 = enc
            .encode(&pattern_frame(640, 360, 2), false)
            .unwrap()
            .unwrap();
        assert!(!f2.key, "transient drop must wait for hold window");

        if let Mode::Vaapi { rate, .. } = &mut enc.mode {
            rate.pending = Some((
                Instant::now() - BITRATE_DROP_HOLD - Duration::from_millis(50),
                BitrateDir::Drop,
            ));
        }
        let f3 = enc
            .encode(&pattern_frame(640, 360, 3), false)
            .unwrap()
            .unwrap();
        assert!(f3.key, "sustained >=1.25x drop should reconfigure with IDR");
        if let Mode::Vaapi { rate, .. } = &enc.mode {
            assert_eq!(rate.active, 5_000);
        }
        if enc.enc.find_property("cpb-size").is_some() {
            assert_eq!(
                enc.enc.property::<u32>("cpb-size"),
                vaapi_cpb_kbits(5_000, target_percentage)
            );
        }

        if let Ok(mut av1) = LinuxHwEncoder::new_vaapi(Codec::AV1, 640, 360, 30, 6_000, None) {
            let mut stream = Vec::new();
            for i in 0..8u32 {
                if i == 4 {
                    av1.set_bitrate(2_000);
                }
                let ef = av1
                    .encode(&pattern_frame(640, 360, i), i == 0 || i == 4)
                    .unwrap()
                    .unwrap();
                if i == 0 || i == 4 {
                    assert!(ef.key, "AV1 frame {i} must be keyframe");
                }
                stream.extend_from_slice(&ef.data);
            }
            if let Some(n) = ffmpeg_strict_decode_count(Codec::AV1, &stream, "vaapi-av1-rate") {
                assert_eq!(n, 8);
            }
        }
    }

    #[test]
    fn nvenc_factory_device_id_parsing() {
        assert_eq!(parse_nvenc_factory_device_id("nvcudah264device1enc"), Some(1));
        assert_eq!(parse_nvenc_factory_device_id("nvav1device2enc"), Some(2));
        assert_eq!(parse_nvenc_factory_device_id("nvh265device0enc"), Some(0));
        assert_eq!(parse_nvenc_factory_device_id("nvcudah264enc"), None);
        assert_eq!(parse_nvenc_factory_device_id("nvh264enc"), None);
        assert_eq!(parse_nvenc_factory_device_id("nvav1enc"), None);
        assert_eq!(parse_nvenc_factory_device_id("nvautogpuh264enc"), None);
        assert_eq!(parse_nvenc_factory_device_id("nvautogpuh264device1enc"), None);
    }

    #[test]
    fn invalidate_probe_cache_resets_cached_entry() {
        let cell = CACHE.get_or_init(|| Mutex::new(None));
        *cell.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((u64::MAX, Arc::new(ProbeCache::default())));
        assert!(cell.lock().unwrap_or_else(|e| e.into_inner()).is_some());
        invalidate_probe_cache();
        assert!(cell.lock().unwrap_or_else(|e| e.into_inner()).is_none());
    }

    #[test]
    fn vaapi_live_bitrate_update_does_not_claim_gop_restart() {
        assert!(!vaapi_live_update_restarts_gop(true));
        assert!(vaapi_live_update_restarts_gop(false));
    }
}
