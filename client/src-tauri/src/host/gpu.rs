#![cfg_attr(target_os = "linux", forbid(unsafe_code))]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::status::StatusHub;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum GpuPreference {
    #[default]
    Auto,
    Device { id: String },
    Software,
}

impl GpuPreference {
    pub fn parse_config_str(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
            return Self::Auto;
        }
        if matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "software" | "cpu" | "off"
        ) {
            return Self::Software;
        }
        if trimmed.len() > 256 || trimmed.chars().any(|c| c.is_control()) {
            warn!("ignoring invalid GPU id in configuration");
            return Self::Auto;
        }
        Self::Device {
            id: trimmed.to_string(),
        }
    }

    pub fn normalized(self) -> Result<Self> {
        match self {
            Self::Auto => Ok(Self::Auto),
            Self::Software => Ok(Self::Software),
            Self::Device { id } => {
                let trimmed = id.trim();
                if trimmed.is_empty() {
                    bail!("GPU id cannot be empty");
                }
                if trimmed.len() > 256 || trimmed.chars().any(|c| c.is_control()) {
                    bail!("invalid GPU id");
                }
                if trimmed.eq_ignore_ascii_case("auto") {
                    return Ok(Self::Auto);
                }
                if matches!(
                    trimmed.to_ascii_lowercase().as_str(),
                    "software" | "cpu" | "off"
                ) {
                    return Ok(Self::Software);
                }
                Ok(Self::Device {
                    id: trimmed.to_string(),
                })
            }
        }
    }

    pub fn to_config_str(&self) -> &str {
        match self {
            Self::Auto => "auto",
            Self::Software => "software",
            Self::Device { id } => id.as_str(),
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub backend: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub has_display: bool,
    #[serde(default = "default_true")]
    pub has_encoder: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuStatus {
    pub preference: GpuPreference,
    pub gpus: Vec<GpuInfo>,
    #[serde(default)]
    pub env_override: bool,
}

#[cfg(target_os = "linux")]
fn legacy_initial_preference(s: &crate::config::Settings) -> GpuPreference {
    match s.hw_encoder {
        crate::config::HwEncoderPref::Software => GpuPreference::Software,
        _ => match &s.vaapi_device {
            Some(dev) => GpuPreference::Device {
                id: format!("vaapi:{dev}"),
            },
            None => GpuPreference::Auto,
        },
    }
}

#[cfg(not(target_os = "linux"))]
fn legacy_initial_preference(_s: &crate::config::Settings) -> GpuPreference {
    GpuPreference::Auto
}

static PREF: LazyLock<Mutex<GpuPreference>> = LazyLock::new(|| {
    let s = crate::config::settings();
    let pref = if s.gpu != GpuPreference::Auto {
        s.gpu.clone()
    } else {
        legacy_initial_preference(s)
    };
    Mutex::new(pref)
});

static RUNTIME_EXPLICIT: AtomicBool = AtomicBool::new(false);
static GPU_GEN: AtomicU64 = AtomicU64::new(1);

pub fn env_override() -> bool {
    std::env::var("AIRHAND_GPU").is_ok_and(|v| !v.trim().is_empty())
}

pub fn current_preference() -> GpuPreference {
    if let Ok(raw) = std::env::var("AIRHAND_GPU") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return GpuPreference::parse_config_str(trimmed);
        }
    }
    PREF.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn runtime_overrides_legacy() -> bool {
    RUNTIME_EXPLICIT.load(Ordering::Acquire)
        || env_override()
        || current_preference() != GpuPreference::Auto
}

pub fn generation() -> u64 {
    GPU_GEN.load(Ordering::Acquire)
}

pub fn is_software() -> bool {
    matches!(current_preference(), GpuPreference::Software)
}

pub fn set_preference(pref: GpuPreference) -> Result<bool> {
    let pref = pref.normalized()?;
    let changed = {
        let mut cur = PREF.lock().unwrap_or_else(|e| e.into_inner());
        let was_explicit = RUNTIME_EXPLICIT.swap(true, Ordering::AcqRel);
        let diff = *cur != pref;
        *cur = pref;
        #[cfg(target_os = "linux")]
        let legacy_active =
            !was_explicit && crate::config::settings().hw_encoder != crate::config::HwEncoderPref::Auto;
        #[cfg(not(target_os = "linux"))]
        let legacy_active = {
            let _ = was_explicit;
            false
        };
        diff || legacy_active
    };
    if changed {
        GPU_GEN.fetch_add(1, Ordering::AcqRel);
        super::encoder::on_gpu_preference_changed();
    }
    Ok(changed)
}

#[cfg(test)]
pub(crate) fn set_preference_for_test(pref: GpuPreference) {
    let _ = set_preference(pref);
}

pub fn snapshot() -> GpuStatus {
    GpuStatus {
        preference: current_preference(),
        gpus: list_gpus(),
        env_override: env_override(),
    }
}

pub fn save_and_apply(hub: &StatusHub, pref: GpuPreference) -> Result<GpuStatus> {
    if env_override() {
        bail!("GPU selection is overridden by AIRHAND_GPU");
    }
    let pref = pref.normalized()?;
    crate::config::save_gpu(&pref)?;
    set_preference(pref)?;
    let st = snapshot();
    hub.send_modify(|s| s.host.gpu = Some(st.clone()));
    Ok(st)
}

pub fn refresh(hub: &StatusHub) -> GpuStatus {
    let st = snapshot();
    let list_changed = {
        let prev = hub.borrow();
        prev.host
            .gpu
            .as_ref()
            .is_some_and(|old| old.gpus != st.gpus)
    };
    if list_changed {
        GPU_GEN.fetch_add(1, Ordering::AcqRel);
        super::encoder::on_gpu_preference_changed();
    }
    hub.send_modify(|s| s.host.gpu = Some(st.clone()));
    st
}

#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
fn disambiguate_names(items: &mut [GpuInfo]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for item in items.iter() {
        *counts.entry(item.name.clone()).or_insert(0) += 1;
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for item in items.iter_mut() {
        if counts.get(&item.name).copied().unwrap_or(0) > 1 {
            let n = seen.entry(item.name.clone()).or_insert(0);
            *n += 1;
            item.name = format!("{} #{n}", item.name);
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn format_dxgi_gpu_id(vendor_id: u32, device_id: u32, ordinal: u32) -> String {
    format!("dxgi:{vendor_id:04x}:{device_id:04x}:{ordinal}")
}

#[cfg_attr(not(windows), allow(dead_code))]
fn format_vram(bytes: usize) -> Option<String> {
    if bytes == 0 {
        return None;
    }
    let mb = bytes / (1024 * 1024);
    if mb >= 1024 {
        let tenths = (mb * 10 + 512) / 1024;
        if tenths.is_multiple_of(10) {
            Some(format!("{} GB", tenths / 10))
        } else {
            Some(format!("{:.1} GB", tenths as f64 / 10.0))
        }
    } else if mb > 0 {
        Some(format!("{mb} MB"))
    } else {
        None
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn pci_vendor_name(vendor_id: u32) -> &'static str {
    match vendor_id {
        0x10de => "NVIDIA",
        0x8086 => "Intel",
        0x1002 => "AMD",
        0x5143 => "Qualcomm",
        _ => "",
    }
}

/// Returns true when the Windows To Go flag (`PortableOperatingSystem != 0`)
/// blocks hardware encoding for the active GPU configuration.
/// Native NVENC and AMF bypass Media Foundation and remain unaffected; only
/// Media Foundation-backed GPUs (e.g. Intel, Qualcomm, or NVIDIA/AMD without
/// native NVENC/AMF DLLs) lose hardware encoding under Windows To Go.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_to_go_blocks_hw_encode(windows_to_go: bool, gpu: Option<&GpuStatus>) -> bool {
    if !windows_to_go {
        return false;
    }
    let Some(status) = gpu else {
        return false;
    };
    let is_blocked_mf = |g: &GpuInfo| g.backend == "Media Foundation" && !g.has_encoder;
    let auto_blocked =
        || !status.gpus.iter().any(|g| g.has_encoder) && status.gpus.iter().any(is_blocked_mf);
    match &status.preference {
        GpuPreference::Software => false,
        GpuPreference::Device { id } => {
            if let Some(selected) = status.gpus.iter().find(|g| g.id == *id) {
                is_blocked_mf(selected)
            } else {
                // Unknown/unplugged GPU falls back to Auto in resolved_target().
                auto_blocked()
            }
        }
        GpuPreference::Auto => auto_blocked(),
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::collections::HashSet;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };

    #[derive(Debug, Clone)]
    pub(crate) struct WindowsGpuTarget {
        pub id: String,
        pub luid: u64,
        pub vendor_id: u32,
        pub raw_name: String,
    }

    #[derive(Debug, Clone)]
    pub(crate) enum ResolvedWindowsGpu {
        Auto,
        Software,
        Target(WindowsGpuTarget),
    }

    pub(crate) fn enumerate_adapters(check_encoders: bool) -> Vec<(GpuInfo, WindowsGpuTarget)> {
        crate::host::capture::ignore_gpu_preference();
        let enc_luids = check_encoders.then(crate::host::encoder::mf::encoder_luids);
        let mut out = Vec::new();
        let mut seen_luids = HashSet::new();
        let mut ordinals: HashMap<(u32, u32), u32> = HashMap::new();

        unsafe {
            let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
                return out;
            };
            let mut ai = 0u32;
            while let Ok(adapter) = factory.EnumAdapters1(ai) {
                ai += 1;
                let Ok(desc) = adapter.GetDesc1() else {
                    continue;
                };
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
                    || (desc.VendorId == 0x1414 && desc.DeviceId == 0x008c)
                {
                    continue;
                }
                let l = desc.AdapterLuid;
                let luid = ((l.HighPart as u32 as u64) << 32) | l.LowPart as u64;
                if !seen_luids.insert(luid) {
                    continue;
                }
                let ord = ordinals.entry((desc.VendorId, desc.DeviceId)).or_insert(0);
                let id = format_dxgi_gpu_id(desc.VendorId, desc.DeviceId, *ord);
                *ord += 1;

                let raw_name = String::from_utf16_lossy(&desc.Description)
                    .trim_end_matches('\0')
                    .trim()
                    .to_string();
                let display_name = if raw_name.is_empty() {
                    format!("GPU {:04x}:{:04x}", desc.VendorId, desc.DeviceId)
                } else {
                    raw_name.clone()
                };

                let mut has_display = false;
                let mut oi = 0u32;
                while let Ok(output) = adapter.EnumOutputs(oi) {
                    oi += 1;
                    if let Ok(odesc) = output.GetDesc()
                        && odesc.AttachedToDesktop.as_bool()
                    {
                        has_display = true;
                        break;
                    }
                }

                let (backend, has_encoder) = if desc.VendorId == 0x10de
                    && crate::host::encoder::nvenc::dll_available()
                {
                    ("NVENC".into(), true)
                } else if desc.VendorId == 0x1002 && crate::host::encoder::amf::dll_available() {
                    ("AMF".into(), true)
                } else {
                    (
                        "Media Foundation".into(),
                        enc_luids
                            .as_ref()
                            .is_none_or(|(luids, any_without)| luids.contains(&luid) || *any_without),
                    )
                };
                let info = GpuInfo {
                    id: id.clone(),
                    name: display_name,
                    vendor: pci_vendor_name(desc.VendorId).to_string(),
                    backend,
                    detail: format_vram(desc.DedicatedVideoMemory),
                    has_display,
                    has_encoder,
                };
                let target = WindowsGpuTarget {
                    id,
                    luid,
                    vendor_id: desc.VendorId,
                    raw_name,
                };
                out.push((info, target));
            }
        }

        let mut infos: Vec<GpuInfo> = out.iter().map(|(i, _)| i.clone()).collect();
        disambiguate_names(&mut infos);
        for (pair, renamed) in out.iter_mut().zip(infos) {
            pair.0 = renamed;
        }
        out
    }

    pub fn list_gpus() -> Vec<GpuInfo> {
        let mut list: Vec<GpuInfo> = enumerate_adapters(true)
            .into_iter()
            .map(|(i, _)| i)
            .collect();
        list.sort_by(|a, b| b.has_display.cmp(&a.has_display).then(a.id.cmp(&b.id)));
        list
    }

    pub(crate) fn resolved_target() -> ResolvedWindowsGpu {
        match current_preference() {
            GpuPreference::Auto => ResolvedWindowsGpu::Auto,
            GpuPreference::Software => ResolvedWindowsGpu::Software,
            GpuPreference::Device { id } => {
                if let Some((_, target)) = enumerate_adapters(false)
                    .into_iter()
                    .find(|(_, t)| t.id == id)
                {
                    ResolvedWindowsGpu::Target(target)
                } else {
                    warn!(
                        gpu = %id,
                        "selected GPU not found, falling back to automatic selection"
                    );
                    ResolvedWindowsGpu::Auto
                }
            }
        }
    }
}

#[cfg(windows)]
pub(crate) use platform::{ResolvedWindowsGpu, WindowsGpuTarget};

#[cfg(windows)]
pub(crate) fn resolved_windows_target() -> ResolvedWindowsGpu {
    platform::resolved_target()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn select_auto_vdd_gpu<'a, T>(
    adapters: &'a [(String, T)],
    mut probe: impl FnMut(&T, airhand_proto::session::Codec) -> Result<bool>,
) -> Option<&'a str> {
    if adapters.len() < 2 {
        return None;
    }
    for codec in [
        airhand_proto::session::Codec::AV1,
        airhand_proto::session::Codec::H265,
    ] {
        for (name, adapter) in adapters {
            if name.trim().is_empty() {
                continue;
            }
            match probe(adapter, codec) {
                Ok(true) => {
                    tracing::debug!(gpu = name, ?codec, "virtual display GPU probe succeeded");
                    return Some(name.as_str());
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::debug!(gpu = name, ?codec, "virtual display GPU probe failed: {e:#}");
                }
            }
        }
    }
    None
}

#[cfg(windows)]
fn detect_auto_vdd_gpu() -> Result<Option<String>> {
    static PROBE: Mutex<()> = Mutex::new(());
    let _guard = PROBE
        .try_lock()
        .map_err(|_| anyhow::anyhow!("a virtual display GPU probe is still running"))?;
    let adapters = crate::host::capture::hardware_adapters()?;
    Ok(select_auto_vdd_gpu(&adapters, crate::host::encoder::mf::probe_adapter).map(str::to_owned))
}

#[cfg(windows)]
pub(crate) fn preferred_vdd_gpu_name() -> Option<String> {
    match resolved_windows_target() {
        ResolvedWindowsGpu::Target(t) if !t.raw_name.is_empty() => Some(t.raw_name),
        _ => None,
    }
}

#[cfg(windows)]
pub(crate) fn resolve_vdd_gpu_name() -> Option<String> {
    match resolved_windows_target() {
        ResolvedWindowsGpu::Target(t) if !t.raw_name.is_empty() => Some(t.raw_name),
        ResolvedWindowsGpu::Target(_) | ResolvedWindowsGpu::Software => None,
        ResolvedWindowsGpu::Auto => {
            let (tx, rx) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("airhand-display-gpu".into())
                .spawn(move || {
                    let _ = tx.send(detect_auto_vdd_gpu());
                });
            if let Err(e) = spawned {
                warn!("can't spawn virtual display GPU probe thread: {e}");
                return None;
            }
            match rx.recv_timeout(std::time::Duration::from_secs(3)) {
                Ok(Ok(gpu)) => gpu,
                Ok(Err(e)) => {
                    warn!(
                        "can't select the virtual display GPU ({e:#}), using the driver's default"
                    );
                    None
                }
                Err(_) => {
                    warn!(
                        "waiting for the virtual display GPU probe timed out, using the driver's default"
                    );
                    None
                }
            }
        }
    }
}

#[cfg(windows)]
pub fn list_gpus() -> Vec<GpuInfo> {
    platform::list_gpus()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn lookup_pci_device_name(
    pci_ids_text: &str,
    vendor_hex: &str,
    device_hex: &str,
) -> Option<String> {
    let want_vendor = vendor_hex
        .trim()
        .trim_start_matches("0x")
        .to_ascii_lowercase();
    let want_device = device_hex
        .trim()
        .trim_start_matches("0x")
        .to_ascii_lowercase();
    if want_vendor.len() != 4 || want_device.len() != 4 {
        return None;
    }

    let mut in_vendor = false;
    for raw in pci_ids_text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !line.starts_with('\t') {
            if in_vendor {
                return None;
            }
            if let Some(code) = line.get(..4)
                && code.eq_ignore_ascii_case(&want_vendor)
                && line.as_bytes().get(4).is_some_and(u8::is_ascii_whitespace)
            {
                in_vendor = true;
            }
            continue;
        }
        if !in_vendor || line.starts_with("\t\t") {
            continue;
        }
        let rest = &line[1..];
        if let Some(code) = rest.get(..4)
            && code.eq_ignore_ascii_case(&want_device)
            && rest.as_bytes().get(4).is_some_and(u8::is_ascii_whitespace)
        {
            let name = rest[4..].trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_nvidia_proc_info(text: &str) -> (Option<String>, Option<u32>) {
    let mut model = None;
    let mut minor = None;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("Model") && !val.is_empty() {
                model = Some(val.to_string());
            } else if key.eq_ignore_ascii_case("Device Minor")
                && let Ok(m) = val.parse::<u32>()
            {
                minor = Some(m);
            }
        }
    }
    (model, minor)
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    const PCI_VENDOR_NVIDIA: &str = "0x10de";
    const PCI_VENDOR_INTEL: &str = "0x8086";
    const PCI_VENDOR_AMD: &str = "0x1002";

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum ResolvedLinuxGpu {
        Auto,
        Software,
        Vaapi(String),
        Nvenc(u32),
    }

    fn pci_ids_contents() -> Option<&'static str> {
        static IDS: OnceLock<Option<String>> = OnceLock::new();
        IDS.get_or_init(|| {
            for path in [
                "/usr/share/misc/pci.ids",
                "/usr/share/hwdata/pci.ids",
                "/usr/share/pci.ids",
            ] {
                if let Ok(text) = std::fs::read_to_string(path) {
                    return Some(text);
                }
            }
            None
        })
        .as_deref()
    }

    fn read_trimmed(path: &Path) -> Option<String> {
        std::fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_ascii_lowercase())
    }

    fn vendor_short(vendor_hex: Option<&str>) -> String {
        match vendor_hex {
            Some(PCI_VENDOR_NVIDIA) => "NVIDIA".into(),
            Some(PCI_VENDOR_INTEL) => "Intel".into(),
            Some(PCI_VENDOR_AMD) => "AMD".into(),
            _ => String::new(),
        }
    }

    fn pci_friendly_name(
        vendor_hex: Option<&str>,
        device_hex: Option<&str>,
        fallback_vendor: &str,
        fallback_suffix: &str,
    ) -> String {
        if let (Some(v), Some(d), Some(ids)) = (vendor_hex, device_hex, pci_ids_contents())
            && let Some(model) = lookup_pci_device_name(ids, v, d)
        {
            if !fallback_vendor.is_empty()
                && !model
                    .to_ascii_lowercase()
                    .contains(&fallback_vendor.to_ascii_lowercase())
            {
                return format!("{fallback_vendor} {model}");
            }
            return model;
        }
        if !fallback_vendor.is_empty() {
            format!("{fallback_vendor} GPU ({fallback_suffix})")
        } else {
            format!("GPU ({fallback_suffix})")
        }
    }

    #[derive(Debug, Clone)]
    struct NvidiaSlot {
        idx: u32,
        pci_slot: Option<String>,
        canon_pci: Option<PathBuf>,
        name: String,
    }

    fn discover_nvidia_slots() -> Vec<NvidiaSlot> {
        let mut proc_entries = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/proc/driver/nvidia/gpus") {
            for entry in entries.flatten() {
                let bus = entry.file_name().to_string_lossy().into_owned();
                let Ok(info) = std::fs::read_to_string(entry.path().join("information")) else {
                    continue;
                };
                let (model, minor) = parse_nvidia_proc_info(&info);
                proc_entries.push((minor.unwrap_or(u32::MAX), bus, model));
            }
        }
        proc_entries.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        if !proc_entries.is_empty() {
            return proc_entries
                .into_iter()
                .enumerate()
                .map(|(i, (_, bus, model))| {
                    let canon_pci = std::fs::canonicalize(
                        Path::new("/sys/bus/pci/devices").join(&bus),
                    )
                    .ok();
                    let name = model.unwrap_or_else(|| "NVIDIA GPU".to_string());
                    NvidiaSlot {
                        idx: i as u32,
                        pci_slot: Some(bus),
                        canon_pci,
                        name,
                    }
                })
                .collect();
        }

        let mut pci_entries = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/sys/bus/pci/devices") {
            for entry in entries.flatten() {
                let p = entry.path();
                if read_trimmed(&p.join("vendor")).as_deref() != Some(PCI_VENDOR_NVIDIA) {
                    continue;
                }
                let class = read_trimmed(&p.join("class")).unwrap_or_default();
                if !class.starts_with("0x03") {
                    continue;
                }
                let slot = entry.file_name().to_string_lossy().into_owned();
                let dev = read_trimmed(&p.join("device"));
                let canon_pci = std::fs::canonicalize(&p).ok();
                let name = pci_friendly_name(
                    Some(PCI_VENDOR_NVIDIA),
                    dev.as_deref(),
                    "NVIDIA",
                    &slot,
                );
                pci_entries.push((slot, canon_pci, name));
            }
        }
        pci_entries.sort_by(|a, b| a.0.cmp(&b.0));
        if !pci_entries.is_empty() {
            return pci_entries
                .into_iter()
                .enumerate()
                .map(|(i, (slot, canon_pci, name))| NvidiaSlot {
                    idx: i as u32,
                    pci_slot: Some(slot),
                    canon_pci,
                    name,
                })
                .collect();
        }

        if Path::new("/dev/nvidiactl").exists() || Path::new("/dev/dxg").exists() {
            return vec![NvidiaSlot {
                idx: 0,
                pci_slot: None,
                canon_pci: None,
                name: "NVIDIA GPU".into(),
            }];
        }
        Vec::new()
    }

    pub fn list_gpus() -> Vec<GpuInfo> {
        let connected = crate::host::encoder::linux::connected_drm_card_paths();
        let mut list = Vec::new();

        let mut saw_drm = false;
        if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
            let mut render_names = Vec::new();
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(suffix) = name.strip_prefix("renderD") else {
                    continue;
                };
                if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
                    saw_drm = true;
                    render_names.push(name);
                }
            }
            render_names.sort();
            for name in render_names {
                let sysfs = Path::new("/sys/class/drm").join(&name);
                let vendor_hex = read_trimmed(&sysfs.join("device/vendor"));
                if vendor_hex.as_deref() == Some(PCI_VENDOR_NVIDIA) {
                    continue;
                }
                let dev_path = format!("/dev/dri/{name}");
                if !Path::new(&dev_path).exists() {
                    continue;
                }
                let device_hex = read_trimmed(&sysfs.join("device/device"));
                let canon = std::fs::canonicalize(sysfs.join("device")).ok();
                let pci_slot = canon
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|n| n.to_string_lossy().into_owned());
                let id = match &pci_slot {
                    Some(slot) => format!("vaapi:pci:{slot}"),
                    None => format!("vaapi:{dev_path}"),
                };
                let vendor = vendor_short(vendor_hex.as_deref());
                let name_lbl = pci_friendly_name(
                    vendor_hex.as_deref(),
                    device_hex.as_deref(),
                    &vendor,
                    &name,
                );
                let has_display = canon
                    .as_ref()
                    .is_some_and(|c| connected.iter().any(|(cc, _)| cc == c));
                let has_encoder = crate::host::encoder::linux::has_va_factory_for_node(&dev_path);
                list.push(GpuInfo {
                    id,
                    name: name_lbl,
                    vendor,
                    backend: "VA-API".into(),
                    detail: Some(dev_path),
                    has_display,
                    has_encoder,
                });
            }
        }
        if !saw_drm && let Ok(entries) = std::fs::read_dir("/dev/dri") {
            let mut render_names = Vec::new();
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(suffix) = name.strip_prefix("renderD")
                    && !suffix.is_empty()
                    && suffix.bytes().all(|b| b.is_ascii_digit())
                {
                    render_names.push(name);
                }
            }
            render_names.sort();
            for name in render_names {
                let raw = format!("/dev/dri/{name}");
                if let Ok((canon, vendor)) =
                    crate::host::encoder::linux::validate_vaapi_render_path(&raw)
                {
                    let has_encoder =
                        crate::host::encoder::linux::has_va_factory_for_node(&canon);
                    list.push(GpuInfo {
                        id: format!("vaapi:{canon}"),
                        name: format!("{vendor} ({name})"),
                        vendor,
                        backend: "VA-API".into(),
                        detail: Some(canon),
                        has_display: false,
                        has_encoder,
                    });
                }
            }
        }

        for nv in discover_nvidia_slots() {
            let id = match &nv.pci_slot {
                Some(slot) => format!("nvenc:pci:{slot}"),
                None => format!("nvenc:{}", nv.idx),
            };
            let has_display = nv
                .canon_pci
                .as_ref()
                .is_some_and(|c| connected.iter().any(|(cc, _)| cc == c));
            let has_encoder =
                crate::host::encoder::linux::has_nvenc_factory_for_device(nv.idx);
            list.push(GpuInfo {
                id,
                name: nv.name,
                vendor: "NVIDIA".into(),
                backend: "NVENC".into(),
                detail: Some(format!("CUDA #{}", nv.idx)),
                has_display,
                has_encoder,
            });
        }

        disambiguate_names(&mut list);
        list.sort_by(|a, b| b.has_display.cmp(&a.has_display).then(a.id.cmp(&b.id)));
        list
    }

    pub(crate) fn resolved_target() -> ResolvedLinuxGpu {
        match current_preference() {
            GpuPreference::Auto => ResolvedLinuxGpu::Auto,
            GpuPreference::Software => ResolvedLinuxGpu::Software,
            GpuPreference::Device { id } => {
                if let Some(slot) = id.strip_prefix("vaapi:pci:") {
                    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
                        for entry in entries.flatten() {
                            let name = entry.file_name().to_string_lossy().into_owned();
                            if !name.starts_with("renderD") {
                                continue;
                            }
                            let Ok(canon) = std::fs::canonicalize(entry.path().join("device")) else {
                                continue;
                            };
                            if canon.file_name().and_then(|n| n.to_str()) == Some(slot) {
                                let dev = format!("/dev/dri/{name}");
                                if let Ok((path, _)) =
                                    crate::host::encoder::linux::validate_vaapi_render_path(&dev)
                                {
                                    return ResolvedLinuxGpu::Vaapi(path);
                                }
                            }
                        }
                    }
                } else if let Some(path) = id.strip_prefix("vaapi:") {
                    if let Ok((canon, _)) =
                        crate::host::encoder::linux::validate_vaapi_render_path(path)
                    {
                        return ResolvedLinuxGpu::Vaapi(canon);
                    }
                } else if let Some(slot) = id.strip_prefix("nvenc:pci:") {
                    if let Some(nv) = discover_nvidia_slots()
                        .into_iter()
                        .find(|s| s.pci_slot.as_deref() == Some(slot))
                    {
                        return ResolvedLinuxGpu::Nvenc(nv.idx);
                    }
                } else if let Some(raw_idx) = id.strip_prefix("nvenc:")
                    && let Ok(idx) = raw_idx.parse::<u32>()
                {
                    let slots = discover_nvidia_slots();
                    if slots.iter().any(|s| s.idx == idx)
                        || (idx == 0
                            && (Path::new("/dev/nvidiactl").exists()
                                || Path::new("/dev/dxg").exists()))
                    {
                        return ResolvedLinuxGpu::Nvenc(idx);
                    }
                }

                warn!(
                    gpu = %id,
                    "selected GPU not found, falling back to automatic selection"
                );
                ResolvedLinuxGpu::Auto
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) use platform::ResolvedLinuxGpu;

#[cfg(target_os = "linux")]
pub(crate) fn resolved_linux_target() -> ResolvedLinuxGpu {
    platform::resolved_target()
}

#[cfg(target_os = "linux")]
pub fn list_gpus() -> Vec<GpuInfo> {
    platform::list_gpus()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolvedMacosGpu {
    Auto,
    Software,
    RegistryId(u64),
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct MacosEncoderEntry {
    reg_id: Option<u64>,
    raw_name: String,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn clean_macos_encoder_name(raw: &str, reg_id: Option<u64>) -> String {
    let mut s = raw.trim().to_string();
    loop {
        let mut stripped = false;
        for suffix in [
            " (HW)",
            " (Hardware)",
            " H.264",
            " H264",
            " HEVC",
            " H.265",
            " H265",
            " AV1",
        ] {
            if let Some(prefix) = s.strip_suffix(suffix) {
                s = prefix.trim().to_string();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    match reg_id {
        None => {
            if s.is_empty() || s.eq_ignore_ascii_case("apple") {
                "Apple Media Engine".into()
            } else {
                s
            }
        }
        Some(id) => {
            if s.is_empty() {
                format!("GPU 0x{id:x}")
            } else {
                s
            }
        }
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn infer_macos_vendor(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if lower.contains("apple") {
        "Apple".into()
    } else if lower.contains("amd") || lower.contains("radeon") {
        "AMD".into()
    } else if lower.contains("intel") {
        "Intel".into()
    } else if lower.contains("nvidia") {
        "NVIDIA".into()
    } else {
        String::new()
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn build_macos_gpu_list(entries: &[MacosEncoderEntry]) -> Vec<GpuInfo> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut default_entry: Option<&MacosEncoderEntry> = None;

    for entry in entries {
        let reg_id = entry.reg_id.filter(|&id| id > 0);
        if let Some(reg_id) = reg_id {
            if !seen.insert(reg_id) {
                continue;
            }
            let name = clean_macos_encoder_name(&entry.raw_name, Some(reg_id));
            let vendor = infer_macos_vendor(&name);
            out.push(GpuInfo {
                id: format!("vt:{reg_id:x}"),
                name,
                vendor,
                backend: "VideoToolbox".into(),
                detail: None,
                has_display: false,
                has_encoder: true,
            });
        } else if default_entry.is_none() {
            default_entry = Some(entry);
        }
    }

    if out.is_empty()
        && let Some(entry) = default_entry
    {
        let name = clean_macos_encoder_name(&entry.raw_name, None);
        let vendor = infer_macos_vendor(&name);
        out.push(GpuInfo {
            id: "vt:default".into(),
            name,
            vendor,
            backend: "VideoToolbox".into(),
            detail: None,
            has_display: false,
            has_encoder: true,
        });
    }

    disambiguate_names(&mut out);
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn resolve_macos_preference_with(pref: &GpuPreference, gpus: &[GpuInfo]) -> ResolvedMacosGpu {
    match pref {
        GpuPreference::Auto => ResolvedMacosGpu::Auto,
        GpuPreference::Software => ResolvedMacosGpu::Software,
        GpuPreference::Device { id } => {
            if id == "vt:default" && gpus.iter().any(|g| g.id == "vt:default") {
                return ResolvedMacosGpu::Auto;
            }
            if let Some(hex) = id.strip_prefix("vt:")
                && let Ok(reg_id) = u64::from_str_radix(hex, 16)
                && gpus.iter().any(|g| g.id == *id)
            {
                return ResolvedMacosGpu::RegistryId(reg_id);
            }
            warn!(
                gpu = %id,
                "selected GPU not found, falling back to automatic selection"
            );
            ResolvedMacosGpu::Auto
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::ptr::NonNull;

    use objc2_core_foundation::{
        CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
    };
    use objc2_video_toolbox::{
        VTCopyVideoEncoderList, kVTVideoEncoderList_DisplayName,
        kVTVideoEncoderList_EncoderName, kVTVideoEncoderList_GPURegistryID,
        kVTVideoEncoderList_IsHardwareAccelerated,
    };

    pub fn list_gpus() -> Vec<GpuInfo> {
        let mut ptr: *const CFArray = std::ptr::null();
        let status = unsafe { VTCopyVideoEncoderList(None, NonNull::from(&mut ptr)) };
        let Some(p) = (status == 0).then(|| NonNull::new(ptr.cast_mut())).flatten() else {
            return Vec::new();
        };
        let arr: CFRetained<CFArray<CFType>> =
            unsafe { CFRetained::cast_unchecked(CFRetained::from_raw(p)) };

        let mut entries = Vec::new();
        for i in 0..arr.len() {
            let Some(item) = arr.get(i) else {
                continue;
            };
            let Some(dict) = item.downcast_ref::<CFDictionary>() else {
                continue;
            };
            let dict: &CFDictionary<CFString, CFType> = unsafe { dict.cast_unchecked() };
            let hw = dict
                .get(unsafe { kVTVideoEncoderList_IsHardwareAccelerated })
                .and_then(|v| v.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool))
                .unwrap_or(false);
            if !hw {
                continue;
            }
            let reg_id = dict
                .get(unsafe { kVTVideoEncoderList_GPURegistryID })
                .and_then(|v| v.downcast_ref::<CFNumber>().and_then(CFNumber::as_i64))
                .filter(|&id| id > 0)
                .map(|id| id as u64);
            let raw_name = dict
                .get(unsafe { kVTVideoEncoderList_DisplayName })
                .or_else(|| dict.get(unsafe { kVTVideoEncoderList_EncoderName }))
                .and_then(|v| v.downcast_ref::<CFString>().map(|s| s.to_string()))
                .unwrap_or_default();
            entries.push(MacosEncoderEntry { reg_id, raw_name });
        }

        build_macos_gpu_list(&entries)
    }

    pub(crate) fn resolved_target() -> ResolvedMacosGpu {
        resolve_macos_preference_with(&current_preference(), &list_gpus())
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn resolved_macos_target() -> ResolvedMacosGpu {
    platform::resolved_target()
}

#[cfg(target_os = "macos")]
pub fn list_gpus() -> Vec<GpuInfo> {
    platform::list_gpus()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn list_gpus() -> Vec<GpuInfo> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_parsing_and_normalization() {
        assert_eq!(GpuPreference::parse_config_str(""), GpuPreference::Auto);
        assert_eq!(GpuPreference::parse_config_str("  AUTO "), GpuPreference::Auto);
        assert_eq!(
            GpuPreference::parse_config_str("software"),
            GpuPreference::Software
        );
        assert_eq!(
            GpuPreference::parse_config_str(" CPU "),
            GpuPreference::Software
        );
        assert_eq!(
            GpuPreference::parse_config_str("off"),
            GpuPreference::Software
        );
        assert_eq!(
            GpuPreference::parse_config_str("  dxgi:10de:2786:0  "),
            GpuPreference::Device {
                id: "dxgi:10de:2786:0".into()
            }
        );
        assert_eq!(
            GpuPreference::parse_config_str("bad\nid"),
            GpuPreference::Auto
        );
        assert_eq!(
            GpuPreference::parse_config_str(&"a".repeat(300)),
            GpuPreference::Auto
        );

        assert_eq!(
            GpuPreference::Device {
                id: " auto ".into()
            }
            .normalized()
            .unwrap(),
            GpuPreference::Auto
        );
        assert_eq!(
            GpuPreference::Device {
                id: " software ".into()
            }
            .normalized()
            .unwrap(),
            GpuPreference::Software
        );
        assert!(
            GpuPreference::Device { id: "  ".into() }
                .normalized()
                .is_err()
        );
        assert!(
            GpuPreference::Device {
                id: "bad\x00id".into()
            }
            .normalized()
            .is_err()
        );
        assert_eq!(GpuPreference::Auto.to_config_str(), "auto");
        assert_eq!(GpuPreference::Software.to_config_str(), "software");
        assert_eq!(
            GpuPreference::Device {
                id: "vaapi:pci:0000:00:02.0".into()
            }
            .to_config_str(),
            "vaapi:pci:0000:00:02.0"
        );
    }

    #[test]
    fn dxgi_id_and_name_disambiguation() {
        assert_eq!(format_dxgi_gpu_id(0x10de, 0x2786, 0), "dxgi:10de:2786:0");
        assert_eq!(format_dxgi_gpu_id(0x8086, 0x46a6, 1), "dxgi:8086:46a6:1");
        assert_eq!(format_vram(0), None);
        assert_eq!(format_vram(512 * 1024 * 1024), Some("512 MB".into()));
        assert_eq!(format_vram(8 * 1024 * 1024 * 1024), Some("8 GB".into()));

        let mut list = vec![
            GpuInfo {
                id: "dxgi:10de:2684:0".into(),
                name: "NVIDIA GeForce RTX 4090".into(),
                vendor: "NVIDIA".into(),
                backend: "Media Foundation".into(),
                detail: None,
                has_display: true,
                has_encoder: true,
            },
            GpuInfo {
                id: "dxgi:8086:4680:0".into(),
                name: "Intel(R) UHD Graphics 770".into(),
                vendor: "Intel".into(),
                backend: "Media Foundation".into(),
                detail: None,
                has_display: false,
                has_encoder: true,
            },
            GpuInfo {
                id: "dxgi:10de:2684:1".into(),
                name: "NVIDIA GeForce RTX 4090".into(),
                vendor: "NVIDIA".into(),
                backend: "Media Foundation".into(),
                detail: None,
                has_display: false,
                has_encoder: true,
            },
        ];
        disambiguate_names(&mut list);
        assert_eq!(list[0].name, "NVIDIA GeForce RTX 4090 #1");
        assert_eq!(list[1].name, "Intel(R) UHD Graphics 770");
        assert_eq!(list[2].name, "NVIDIA GeForce RTX 4090 #2");
    }

    #[test]
    fn pci_ids_and_nvidia_proc_parsing() {
        let sample_pci_ids = "\
# comment
1002  Advanced Micro Devices, Inc. [AMD/ATI]
\t744c  Navi 31 [Radeon RX 7900 XT/XTX/GRE]
\t\t1002 0e3a  Radeon RX 7900 XTX
10de  NVIDIA Corporation
\t2786  AD106 [GeForce RTX 4060 Ti]
8086  Intel Corporation
\t46a6  Alder Lake-P GT2 [Iris Xe Graphics]
C 00  Unclassified device
";
        assert_eq!(
            lookup_pci_device_name(sample_pci_ids, "0x8086", "0x46a6").as_deref(),
            Some("Alder Lake-P GT2 [Iris Xe Graphics]")
        );
        assert_eq!(
            lookup_pci_device_name(sample_pci_ids, "10de", "2786").as_deref(),
            Some("AD106 [GeForce RTX 4060 Ti]")
        );
        assert_eq!(
            lookup_pci_device_name(sample_pci_ids, "0x1002", "0x744c").as_deref(),
            Some("Navi 31 [Radeon RX 7900 XT/XTX/GRE]")
        );
        assert_eq!(
            lookup_pci_device_name(sample_pci_ids, "0x8086", "0x2786"),
            None
        );

        let nv_proc = "\
Model: \t\t NVIDIA GeForce RTX 4070
IRQ:   \t\t 148
GPU UUID: \t GPU-12345678
Video BIOS: \t 95.04.3e.00.01
Bus Type: \t PCIe
DMA Size: \t 47 bits
DMA Mask: \t 0x7fffffffffff
Bus Location: \t 0000:01:00.0
Device Minor: \t 1
";
        assert_eq!(
            parse_nvidia_proc_info(nv_proc),
            (Some("NVIDIA GeForce RTX 4070".to_string()), Some(1))
        );
    }

    #[test]
    fn macos_gpu_list_and_preference_resolution() {
        let apple_silicon = build_macos_gpu_list(&[
            MacosEncoderEntry {
                reg_id: None,
                raw_name: "Apple H.264 (HW)".into(),
            },
            MacosEncoderEntry {
                reg_id: Some(0),
                raw_name: "Apple HEVC (Hardware)".into(),
            },
        ]);
        assert_eq!(apple_silicon.len(), 1);
        assert_eq!(apple_silicon[0].id, "vt:default");
        assert_eq!(apple_silicon[0].name, "Apple Media Engine");
        assert_eq!(apple_silicon[0].vendor, "Apple");
        assert_eq!(apple_silicon[0].backend, "VideoToolbox");
        assert!(apple_silicon[0].has_encoder);

        let multi_gpu = build_macos_gpu_list(&[
            MacosEncoderEntry {
                reg_id: None,
                raw_name: "Apple H.264".into(),
            },
            MacosEncoderEntry {
                reg_id: Some(0x1000_002b),
                raw_name: "AMD Radeon Pro 5500M HEVC".into(),
            },
            MacosEncoderEntry {
                reg_id: Some(0x1000_001a),
                raw_name: "Intel UHD Graphics 630 H.264 (HW)".into(),
            },
            MacosEncoderEntry {
                reg_id: Some(0x1000_002b),
                raw_name: "AMD Radeon Pro 5500M H.264".into(),
            },
        ]);
        assert_eq!(multi_gpu.len(), 2);
        assert_eq!(multi_gpu[0].id, "vt:1000001a");
        assert_eq!(multi_gpu[0].name, "Intel UHD Graphics 630");
        assert_eq!(multi_gpu[0].vendor, "Intel");
        assert_eq!(multi_gpu[1].id, "vt:1000002b");
        assert_eq!(multi_gpu[1].name, "AMD Radeon Pro 5500M");
        assert_eq!(multi_gpu[1].vendor, "AMD");

        assert_eq!(
            resolve_macos_preference_with(&GpuPreference::Auto, &apple_silicon),
            ResolvedMacosGpu::Auto
        );
        assert_eq!(
            resolve_macos_preference_with(&GpuPreference::Software, &apple_silicon),
            ResolvedMacosGpu::Software
        );
        assert_eq!(
            resolve_macos_preference_with(
                &GpuPreference::Device {
                    id: "vt:default".into()
                },
                &apple_silicon
            ),
            ResolvedMacosGpu::Auto
        );
        assert_eq!(
            resolve_macos_preference_with(
                &GpuPreference::Device {
                    id: "vt:1000002b".into()
                },
                &multi_gpu
            ),
            ResolvedMacosGpu::RegistryId(0x1000_002b)
        );
        assert_eq!(
            resolve_macos_preference_with(
                &GpuPreference::Device {
                    id: "vt:deadbeef".into()
                },
                &multi_gpu
            ),
            ResolvedMacosGpu::Auto
        );
    }

    #[test]
    fn windows_to_go_warning_matches_active_backend() {
        let mk_gpu =
            |id: &str, name: &str, vendor: &str, backend: &str, has_encoder: bool| GpuInfo {
                id: id.into(),
                name: name.into(),
                vendor: vendor.into(),
                backend: backend.into(),
                detail: None,
                has_display: true,
                has_encoder,
            };
        let status = |preference: GpuPreference, gpus: Vec<GpuInfo>| GpuStatus {
            preference,
            gpus,
            env_override: false,
        };

        let intel_blocked = mk_gpu(
            "dxgi:8086:46a6:0",
            "Intel(R) Iris(R) Xe Graphics",
            "Intel",
            "Media Foundation",
            false,
        );
        let intel_ok = mk_gpu(
            "dxgi:8086:46a6:0",
            "Intel(R) Iris(R) Xe Graphics",
            "Intel",
            "Media Foundation",
            true,
        );
        let nvidia_nvenc = mk_gpu(
            "dxgi:10de:2786:0",
            "NVIDIA GeForce RTX 4060 Ti",
            "NVIDIA",
            "NVENC",
            true,
        );
        let nvidia_mf_blocked = mk_gpu(
            "dxgi:10de:2786:0",
            "NVIDIA GeForce RTX 4060 Ti",
            "NVIDIA",
            "Media Foundation",
            false,
        );
        let amd_amf = mk_gpu(
            "dxgi:1002:744c:0",
            "AMD Radeon RX 7900 XT",
            "AMD",
            "AMF",
            true,
        );

        // Disabled Windows To Go flag never warns even with blocked Media Foundation GPU.
        assert!(!windows_to_go_blocks_hw_encode(
            false,
            Some(&status(GpuPreference::Auto, vec![intel_blocked.clone()])),
        ));

        // Missing initial GPU probe avoids a false warning flash before probe completes.
        assert!(!windows_to_go_blocks_hw_encode(true, None));

        // Explicit software encoding preference never warns.
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(
                GpuPreference::Software,
                vec![intel_blocked.clone()],
            )),
        ));

        // Single NVIDIA (native NVENC) is unaffected.
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(GpuPreference::Auto, vec![nvidia_nvenc.clone()])),
        ));
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(
                GpuPreference::Device {
                    id: nvidia_nvenc.id.clone(),
                },
                vec![nvidia_nvenc.clone()],
            )),
        ));

        // Single AMD (native AMF) is unaffected.
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(GpuPreference::Auto, vec![amd_amf.clone()])),
        ));
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(
                GpuPreference::Device {
                    id: amd_amf.id.clone(),
                },
                vec![amd_amf.clone()],
            )),
        ));

        // Dual Intel (blocked MF) + NVIDIA (NVENC): Auto falls back to NVENC; pinning Intel warns.
        let dual_intel_nv = vec![intel_blocked.clone(), nvidia_nvenc.clone()];
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(GpuPreference::Auto, dual_intel_nv.clone())),
        ));
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(
                GpuPreference::Device {
                    id: nvidia_nvenc.id.clone(),
                },
                dual_intel_nv.clone(),
            )),
        ));
        assert!(windows_to_go_blocks_hw_encode(
            true,
            Some(&status(
                GpuPreference::Device {
                    id: intel_blocked.id.clone(),
                },
                dual_intel_nv.clone(),
            )),
        ));
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(
                GpuPreference::Device {
                    id: "dxgi:10de:9999:0".into(),
                },
                dual_intel_nv,
            )),
        ));

        // Dual Intel (blocked MF) + AMD (AMF): Auto falls back to AMF.
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(
                GpuPreference::Auto,
                vec![intel_blocked.clone(), amd_amf],
            )),
        ));

        // Single Intel (blocked MF): Auto, pinned Intel, and pinned unknown ID all warn.
        assert!(windows_to_go_blocks_hw_encode(
            true,
            Some(&status(GpuPreference::Auto, vec![intel_blocked.clone()])),
        ));
        assert!(windows_to_go_blocks_hw_encode(
            true,
            Some(&status(
                GpuPreference::Device {
                    id: intel_blocked.id.clone(),
                },
                vec![intel_blocked.clone()],
            )),
        ));
        assert!(windows_to_go_blocks_hw_encode(
            true,
            Some(&status(
                GpuPreference::Device {
                    id: "dxgi:8086:9999:0".into(),
                },
                vec![intel_blocked],
            )),
        ));

        // Single NVIDIA missing native nvEncodeAPI64.dll (falls back to blocked MF) warns.
        assert!(windows_to_go_blocks_hw_encode(
            true,
            Some(&status(GpuPreference::Auto, vec![nvidia_mf_blocked])),
        ));

        // Intel GPU with available MF encoder does not warn.
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(GpuPreference::Auto, vec![intel_ok])),
        ));

        // Empty GPU list (e.g. headless/software VM) does not warn.
        assert!(!windows_to_go_blocks_hw_encode(
            true,
            Some(&status(GpuPreference::Auto, Vec::new())),
        ));
    }

    #[test]
    fn auto_vdd_gpu_skips_probe_without_multiple_adapters() {
        let single = [("GPU".into(), ())];
        for list in [&single[..], &single[..0]] {
            assert_eq!(
                select_auto_vdd_gpu(list, |_, _| panic!("unexpected probe")),
                None
            );
        }
    }

    #[test]
    fn auto_vdd_gpu_prefers_av1_across_all_gpus_then_hevc() {
        use airhand_proto::session::Codec;

        let adapters = [("RTX 3090".into(), 1), ("RTX 4080".into(), 2)];
        let gpu = select_auto_vdd_gpu(&adapters, |&id, codec| {
            Ok(codec == Codec::H265 || (id == 2 && codec == Codec::AV1))
        });
        assert_eq!(gpu, Some("RTX 4080"));

        let gpu = select_auto_vdd_gpu(&adapters, |&id, codec| {
            if codec == Codec::AV1 {
                anyhow::bail!("registered but unusable");
            }
            Ok(id == 1 && codec == Codec::H265)
        });
        assert_eq!(gpu, Some("RTX 3090"));

        assert_eq!(select_auto_vdd_gpu(&adapters, |_, _| Ok(false)), None);
    }
}
