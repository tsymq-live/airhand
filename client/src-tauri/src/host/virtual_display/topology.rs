use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail, ensure};
use tracing::{info, warn};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_NO_SUCH_DEVNODE, CR_SUCCESS,
};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, LUID, POINTL};
use windows::Win32::Graphics::Gdi::{
    CDS_TYPE, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODE_DISPLAY_ORIENTATION, DEVMODEW,
    DISP_CHANGE, DISP_CHANGE_BADMODE, DISP_CHANGE_SUCCESSFUL, DISPLAYCONFIG_PATH_ACTIVE,
    DISPLAYCONFIG_PATH_MODE_IDX_INVALID, DISPLAYCONFIG_PATH_SOURCE_MODE_IDX_INVALID,
    DM_DISPLAYFREQUENCY, DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION,
    DMDO_90, DMDO_DEFAULT, EDS_ROTATEDMODE, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
    EnumDisplaySettingsExW, EnumDisplaySettingsW,
};
use windows::core::HSTRING;

mod dpi;

use super::Mode;
use super::device::INSTANCE;
use super::plan::{Facts, Target};
use super::vdd_path::{DisplayOrientation, orientation_candidates};

struct Config {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

fn query(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<Config> {
    // 两次调用之间显示器可能变了。一直不稳定时把错误交回管理线程，别卡在这里错过补屏或退出。
    for _ in 0..3 {
        let (mut np, mut nm) = (0u32, 0u32);
        unsafe { GetDisplayConfigBufferSizes(flags, &mut np, &mut nm) }
            .ok()
            .context("GetDisplayConfigBufferSizes")?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        let r = unsafe {
            QueryDisplayConfig(
                flags,
                &mut np,
                paths.as_mut_ptr(),
                &mut nm,
                modes.as_mut_ptr(),
                None,
            )
        };
        if r == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        r.ok().context("QueryDisplayConfig")?;
        paths.truncate(np as usize);
        modes.truncate(nm as usize);
        return Ok(Config { paths, modes });
    }
    anyhow::bail!("QueryDisplayConfig repeatedly returned ERROR_INSUFFICIENT_BUFFER")
}

fn luid_key(l: LUID) -> i64 {
    ((l.HighPart as i64) << 32) | l.LowPart as i64
}

fn wide_str(w: &[u16]) -> String {
    let len = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..len])
}

fn adapter_path(adapter: LUID) -> Option<String> {
    let mut name = DISPLAYCONFIG_ADAPTER_NAME::default();
    name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME;
    name.header.size = size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as u32;
    name.header.adapterId = adapter;
    let r = unsafe { DisplayConfigGetDeviceInfo(&mut name.header) };
    (r == 0).then(|| wide_str(&name.adapterDevicePath))
}

fn source_name(adapter: LUID, id: u32) -> Option<String> {
    let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    name.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    name.header.adapterId = adapter;
    name.header.id = id;
    let r = unsafe { DisplayConfigGetDeviceInfo(&mut name.header) };
    (r == 0).then(|| wide_str(&name.viewGdiDeviceName))
}

/// GDI names (for example `\\.\DISPLAY5`) belonging to Airhand virtual displays.
/// DXGI reports the hardware cursor as visible on some MttVDD versions even though the
/// cursor is already composited into the virtual display image.
pub(super) fn virtual_gdi_names() -> Vec<String> {
    let Ok(cfg) = query(QDC_ONLY_ACTIVE_PATHS) else {
        return Vec::new();
    };
    let mut displays = Displays::new();
    let mut names = Vec::new();
    for p in cfg.paths.iter().filter(|p| active(p)) {
        if displays.is_virtual(p)
            && let Some(name) = source_name(p.sourceInfo.adapterId, p.sourceInfo.id)
            && !names.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&name))
        {
            names.push(name);
        }
    }
    names
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Monitor {
    Airhand,
    Other,
    Missing,
    Unknown,
}

struct Displays {
    airhand_node: Option<u32>,
    adapters: HashMap<i64, bool>,
    monitors: HashMap<Target, Monitor>,
}

impl Displays {
    fn new() -> Self {
        Self {
            airhand_node: super::device::devnode(),
            adapters: HashMap::new(),
            monitors: HashMap::new(),
        }
    }

    fn monitor(&mut self, p: &DISPLAYCONFIG_PATH_INFO) -> Monitor {
        *self
            .monitors
            .entry(target(p))
            .or_insert_with(|| monitor(p.targetInfo.adapterId, p.targetInfo.id, self.airhand_node))
    }

    fn is_virtual(&mut self, p: &DISPLAYCONFIG_PATH_INFO) -> bool {
        let adapter = p.targetInfo.adapterId;
        let dedicated = *self.adapters.entry(luid_key(adapter)).or_insert_with(|| {
            let ours = INSTANCE.replace('\\', "#");
            adapter_path(adapter).is_some_and(|p| p.to_uppercase().contains(&ours))
        });
        dedicated || self.monitor(p) == Monitor::Airhand
    }
}

fn active(p: &DISPLAYCONFIG_PATH_INFO) -> bool {
    p.flags & DISPLAYCONFIG_PATH_ACTIVE != 0
}

fn target(p: &DISPLAYCONFIG_PATH_INFO) -> Target {
    (luid_key(p.targetInfo.adapterId), p.targetInfo.id)
}

fn source(p: &DISPLAYCONFIG_PATH_INFO) -> Target {
    (luid_key(p.sourceInfo.adapterId), p.sourceInfo.id)
}

fn source_mode_idx(p: &DISPLAYCONFIG_PATH_INFO) -> u32 {
    unsafe { p.sourceInfo.Anonymous.modeInfoIdx }
}

fn source_mode(cfg: &Config, p: &DISPLAYCONFIG_PATH_INFO) -> Option<DISPLAYCONFIG_SOURCE_MODE> {
    let m = cfg.modes.get(source_mode_idx(p) as usize)?;
    if m.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
        return None;
    }
    Some(unsafe { m.Anonymous.sourceMode })
}

fn monitor_path(adapter: LUID, id: u32) -> Option<String> {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
    name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
    name.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
    name.header.adapterId = adapter;
    name.header.id = id;
    let r = unsafe { DisplayConfigGetDeviceInfo(&mut name.header) };
    (r == 0).then(|| wide_str(&name.monitorDevicePath))
}

fn monitor(adapter: LUID, id: u32, airhand_node: Option<u32>) -> Monitor {
    let Some(path) = monitor_path(adapter, id) else {
        return Monitor::Unknown;
    };
    if path.is_empty() {
        return Monitor::Missing;
    }
    let Some(instance) = monitor_instance(&path) else {
        return Monitor::Unknown;
    };
    let mut node = 0u32;
    let r = unsafe {
        CM_Locate_DevNodeW(
            &mut node,
            &HSTRING::from(instance),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    };
    match r {
        CR_SUCCESS => {
            let mut parent = 0;
            if airhand_node.is_some()
                && unsafe { CM_Get_Parent(&mut parent, node, 0) } == CR_SUCCESS
                && Some(parent) == airhand_node
            {
                Monitor::Airhand
            } else {
                Monitor::Other
            }
        }
        CR_NO_SUCH_DEVNODE => Monitor::Missing,
        _ => Monitor::Unknown,
    }
}

fn monitor_instance(path: &str) -> Option<String> {
    let (id, _) = path.strip_prefix(r"\\?\")?.rsplit_once("#{")?;
    (!id.is_empty()).then(|| id.replace('#', "\\"))
}

pub(super) fn facts(enabled: bool) -> Result<Facts> {
    let cfg = query(QDC_ALL_PATHS)?;
    let mut displays = Displays::new();
    let mut f = Facts {
        enabled,
        ..Facts::default()
    };
    let mut virtual_connected = HashSet::new();
    let mut virtual_active = HashSet::new();
    for p in &cfg.paths {
        let available = p.targetInfo.targetAvailable.as_bool();
        if !available && !active(p) {
            continue;
        }
        if displays.is_virtual(p) {
            let t = target(p);
            if available {
                virtual_connected.insert(t);
            }
            if active(p) {
                virtual_active.insert(t);
            }
            continue;
        }
        let live = available && displays.monitor(p) != Monitor::Missing;
        if active(p) {
            if live {
                f.physical_active = true;
            } else {
                f.physical_stale = true;
            }
        }
        if live {
            f.physical_connected.push(target(p));
        }
    }
    f.virtual_connected = virtual_connected.len();
    f.virtual_active = virtual_active.len();
    f.physical_connected.sort_unstable();
    f.physical_connected.dedup();
    Ok(f)
}

fn current_devmode(gdi_name: &str) -> Option<DEVMODEW> {
    let mut dm = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let name = HSTRING::from(gdi_name);
    let ok = unsafe { EnumDisplaySettingsW(&name, ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool();
    (ok && dm.dmPelsWidth > 0 && dm.dmPelsHeight > 0).then_some(dm)
}

pub(super) fn primary_mode() -> Option<(Mode, Option<u16>)> {
    let cfg = query(QDC_ONLY_ACTIVE_PATHS).ok()?;
    let mut displays = Displays::new();
    cfg.paths.iter().find_map(|p| {
        if !active(p) || displays.is_virtual(p) {
            return None;
        }
        let m = source_mode(&cfg, p)?;
        if (m.position.x, m.position.y) != (0, 0) {
            return None;
        }
        let (width, height) = source_name(p.sourceInfo.adapterId, p.sourceInfo.id)
            .and_then(|name| current_devmode(&name))
            .map(|dm| (dm.dmPelsWidth, dm.dmPelsHeight))
            .unwrap_or((m.width, m.height));
        let r = p.targetInfo.refreshRate;
        let hz = if r.Denominator > 0 {
            (r.Numerator as f64 / r.Denominator as f64).round() as u32
        } else {
            60
        };
        Some((Mode { width, height, hz }, dpi::current(&p.sourceInfo)))
    })
}

/// 补屏只往空桌面上接。重新查询之后有任何活动路径都不改，避免撤下刚刚恢复的本机屏。
pub(super) fn attach() -> Result<()> {
    let cfg = query(QDC_ALL_PATHS)?;
    if cfg.paths.iter().any(active) {
        return Ok(());
    }
    only_virtual(cfg)
}

/// 只留虚拟显示器在桌面上（防窥或清理拔掉的显示器）。
pub(super) fn isolate() -> Result<()> {
    only_virtual(query(QDC_ALL_PATHS)?)
}

fn only_virtual(cfg: Config) -> Result<()> {
    let mut displays = Displays::new();
    let mut chosen: Vec<DISPLAYCONFIG_PATH_INFO> = Vec::new();
    let mut sources: HashSet<Target> = HashSet::new();
    let mut targets: HashSet<Target> = HashSet::new();
    for p in &cfg.paths {
        if active(p) && displays.is_virtual(p) {
            sources.insert(source(p));
            targets.insert(target(p));
            chosen.push(*p);
        }
    }
    for p in &cfg.paths {
        if active(p)
            || !p.targetInfo.targetAvailable.as_bool()
            || !displays.is_virtual(p)
            || targets.contains(&target(p))
            || sources.contains(&source(p))
        {
            continue;
        }
        let mut q = *p;
        q.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        q.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        q.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        sources.insert(source(&q));
        targets.insert(target(&q));
        chosen.push(q);
    }
    ensure!(!chosen.is_empty(), "the virtual display isn't connected");
    let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = Vec::new();
    let mut x = 0i32;
    for q in &mut chosen {
        unsafe {
            for idx in [
                &mut q.sourceInfo.Anonymous.modeInfoIdx,
                &mut q.targetInfo.Anonymous.modeInfoIdx,
            ] {
                if *idx == DISPLAYCONFIG_PATH_MODE_IDX_INVALID {
                    continue;
                }
                let Some(m) = cfg.modes.get(*idx as usize) else {
                    *idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
                    continue;
                };
                let mut m = *m;
                if m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                    m.Anonymous.sourceMode.position = POINTL { x, y: 0 };
                    x += m.Anonymous.sourceMode.width as i32;
                }
                *idx = modes.len() as u32;
                modes.push(m);
            }
        }
    }
    let r = unsafe {
        SetDisplayConfig(
            Some(&chosen),
            (!modes.is_empty()).then_some(modes.as_slice()),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
        )
    };
    if r == 0 {
        return Ok(());
    }
    for q in &mut chosen {
        q.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        q.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    }
    let again = unsafe {
        SetDisplayConfig(
            Some(&chosen),
            None,
            SDC_APPLY | SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES,
        )
    };
    ensure!(again == 0, "SetDisplayConfig failed ({r}, then {again})");
    Ok(())
}

pub(super) fn restore() -> Result<()> {
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_USE_DATABASE_CURRENT) };
    ensure!(
        r == 0,
        "SetDisplayConfig(SDC_USE_DATABASE_CURRENT) failed ({r})"
    );
    Ok(())
}

pub(super) fn extend_virtual() -> Result<()> {
    let cfg = query(QDC_ALL_PATHS)?;
    let mut displays = Displays::new();
    let mut chosen: Vec<DISPLAYCONFIG_PATH_INFO> = Vec::new();
    let mut sources: HashSet<Target> = HashSet::new();
    let mut targets: HashSet<Target> = HashSet::new();
    for p in &cfg.paths {
        if active(p) {
            sources.insert(source(p));
            targets.insert(target(p));
            chosen.push(*p);
        }
    }
    let mut candidates: Vec<&DISPLAYCONFIG_PATH_INFO> = cfg
        .paths
        .iter()
        .filter(|p| {
            !active(p) && p.targetInfo.targetAvailable.as_bool() && displays.is_virtual(p)
        })
        .collect();
    candidates.sort_by_key(|p| target(p));
    let mut added = false;
    for p in candidates {
        let t = target(p);
        let s = source(p);
        if targets.contains(&t) || sources.contains(&s) {
            continue;
        }
        let mut q = *p;
        q.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        q.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        q.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        sources.insert(s);
        targets.insert(t);
        chosen.push(q);
        added = true;
    }
    if !added {
        return Ok(());
    }
    let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = Vec::new();
    for q in &mut chosen {
        unsafe {
            for idx in [
                &mut q.sourceInfo.Anonymous.modeInfoIdx,
                &mut q.targetInfo.Anonymous.modeInfoIdx,
            ] {
                if *idx == DISPLAYCONFIG_PATH_MODE_IDX_INVALID {
                    continue;
                }
                let Some(m) = cfg.modes.get(*idx as usize) else {
                    *idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
                    continue;
                };
                *idx = modes.len() as u32;
                modes.push(*m);
            }
        }
    }
    let r = unsafe {
        SetDisplayConfig(
            Some(&chosen),
            (!modes.is_empty()).then_some(modes.as_slice()),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
        )
    };
    if r == 0 {
        return Ok(());
    }
    for q in &mut chosen {
        q.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        q.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    }
    let again = unsafe {
        SetDisplayConfig(
            Some(&chosen),
            None,
            SDC_APPLY | SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES,
        )
    };
    ensure!(again == 0, "extend SetDisplayConfig failed ({r}, then {again})");
    Ok(())
}

// Revalidate the source after a mode change. A mirrored source shares its DPI
// with the physical monitor, even if it also has a virtual target.
pub(super) fn apply_scale(name: &str, percent: u16, inherit: bool) -> Result<()> {
    let cfg = query(QDC_ONLY_ACTIVE_PATHS)?;
    let mut displays = Displays::new();
    let vd = cfg.paths.iter().find(|p| {
        active(p) && displays.is_virtual(p)
            && source_name(p.sourceInfo.adapterId, p.sourceInfo.id)
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
    }).context("virtual display is no longer active")?;
    let pos = source_mode(&cfg, vd).context("missing virtual display mode")?.position;
    for other in cfg.paths.iter().filter(|p| active(p) && target(p) != target(vd)) {
        let local = source_mode(&cfg, other).context("missing display mode")?.position;
        ensure!(
            source(other) != source(vd) && (local.x, local.y) != (pos.x, pos.y),
            "virtual display is mirrored"
        );
    }
    dpi::apply(&vd.sourceInfo, Some(percent), inherit)
}

pub(super) fn virtual_sources() -> Vec<(String, u32, u32)> {
    let Ok(cfg) = query(QDC_ONLY_ACTIVE_PATHS) else {
        return Vec::new();
    };
    let mut displays = Displays::new();
    let mut entries: Vec<(Target, String, u32, u32)> = cfg
        .paths
        .iter()
        .filter_map(|p| {
            if !active(p) || !displays.is_virtual(p) {
                return None;
            }
            let m = source_mode(&cfg, p)?;
            let name = source_name(p.sourceInfo.adapterId, p.sourceInfo.id)?;
            let (w, h) = current_devmode(&name)
                .map(|dm| (dm.dmPelsWidth, dm.dmPelsHeight))
                .unwrap_or((m.width, m.height));
            Some((target(p), name, w, h))
        })
        .collect();
    entries.sort_by_key(|e| e.0);
    entries.dedup_by_key(|e| e.0);
    entries
        .into_iter()
        .map(|(_, name, w, h)| (name, w, h))
        .collect()
}

pub(super) fn describe() -> String {
    let cfg = match query(QDC_ALL_PATHS) {
        Ok(cfg) => cfg,
        Err(e) => return format!("{e:#}"),
    };
    let mut displays = Displays::new();
    let mut out = format!("airhand device node: {:?}", displays.airhand_node);
    let mut seen: HashSet<Target> = HashSet::new();
    for p in &cfg.paths {
        let t = target(p);
        let on = cfg.paths.iter().any(|q| target(q) == t && active(q));
        let available = p.targetInfo.targetAvailable.as_bool();
        if (!available && !on) || !seen.insert(t) {
            continue;
        }
        let (adapter, id) = (p.targetInfo.adapterId, p.targetInfo.id);
        let monitor = displays.monitor(p);
        let kind = if displays.is_virtual(p) {
            "virtual"
        } else {
            "local"
        };
        out.push_str(&format!(
            "\n{:x}/{id} {kind}: available {available}, active {on}, adapter {:?}, monitor {:?} ({monitor:?})",
            t.0,
            adapter_path(adapter),
            monitor_path(adapter, id),
        ));
    }
    out
}

pub(super) fn virtual_name() -> Option<String> {
    virtual_sources()
        .into_iter()
        .next()
        .map(|(name, ..)| name.trim_start_matches(r"\\.\").to_string())
}

fn to_win32_orientation(o: DisplayOrientation) -> DEVMODE_DISPLAY_ORIENTATION {
    match o {
        DisplayOrientation::Default => DMDO_DEFAULT,
        DisplayOrientation::Rotate90 => DMDO_90,
    }
}

fn to_ccd_rotation(o: DisplayOrientation) -> DISPLAYCONFIG_ROTATION {
    match o {
        DisplayOrientation::Default => DISPLAYCONFIG_ROTATION_IDENTITY,
        DisplayOrientation::Rotate90 => DISPLAYCONFIG_ROTATION_ROTATE90,
    }
}

fn devmode_matches(gdi_name: &str, width: u32, height: u32) -> bool {
    current_devmode(gdi_name).is_some_and(|dm| dm.dmPelsWidth == width && dm.dmPelsHeight == height)
}

fn try_set_display_config(
    gdi_name: &str,
    width: u32,
    height: u32,
    hz: u32,
    orientation: DisplayOrientation,
) -> Result<bool> {
    let cfg = query(QDC_ONLY_ACTIVE_PATHS | QDC_VIRTUAL_MODE_AWARE)?;
    let Some(path_idx) = cfg.paths.iter().position(|p| {
        active(p)
            && source_name(p.sourceInfo.adapterId, p.sourceInfo.id)
                .is_some_and(|n| n.eq_ignore_ascii_case(gdi_name))
    }) else {
        return Ok(false);
    };
    // With QDC_VIRTUAL_MODE_AWARE, sourceInfo stores (sourceModeInfoIdx:16, cloneGroupId:16)
    // inside the 32-bit Anonymous.modeInfoIdx word.
    let src_idx = (unsafe { cfg.paths[path_idx].sourceInfo.Anonymous.modeInfoIdx } >> 16) & 0xFFFF;
    if src_idx == DISPLAYCONFIG_PATH_SOURCE_MODE_IDX_INVALID {
        return Ok(false);
    }
    if cfg
        .modes
        .get(src_idx as usize)
        .is_none_or(|m| m.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
    {
        return Ok(false);
    }
    let hz_candidates: &[Option<u32>] = if hz > 0 { &[Some(hz), None] } else { &[None] };
    let flag_candidates = [
        SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VIRTUAL_MODE_AWARE | SDC_ALLOW_CHANGES,
        SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VIRTUAL_MODE_AWARE,
    ];
    for &try_hz in hz_candidates {
        for flags in flag_candidates {
            let mut paths = cfg.paths.clone();
            let mut modes = cfg.modes.clone();
            unsafe {
                modes[src_idx as usize].Anonymous.sourceMode.width = width;
                modes[src_idx as usize].Anonymous.sourceMode.height = height;
            }
            let target = &mut paths[path_idx].targetInfo;
            target.rotation = to_ccd_rotation(orientation);
            // Clear both desktopModeInfoIdx and targetModeInfoIdx (0xFFFF each) so Windows picks
            // the matching timing and desktop image mode for the requested dimensions.
            target.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            target.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_UNSPECIFIED;
            target.refreshRate = match try_hz {
                Some(r) => DISPLAYCONFIG_RATIONAL {
                    Numerator: r,
                    Denominator: 1,
                },
                None => DISPLAYCONFIG_RATIONAL {
                    Numerator: 0,
                    Denominator: 0,
                },
            };
            let r = unsafe { SetDisplayConfig(Some(&paths), Some(&modes), flags) };
            if r == 0 && devmode_matches(gdi_name, width, height) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn find_enumerated_devmode(
    name: &HSTRING,
    width: u32,
    height: u32,
    hz: u32,
    orientation: DEVMODE_DISPLAY_ORIENTATION,
) -> Option<DEVMODEW> {
    let mut best: Option<((u8, u8, u8, u32), DEVMODEW)> = None;
    for i in 0u32.. {
        let mut dm = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if !unsafe {
            EnumDisplaySettingsExW(name, ENUM_DISPLAY_SETTINGS_MODE(i), &mut dm, EDS_ROTATEDMODE)
        }
        .as_bool()
        {
            break;
        }
        let dm_orientation = unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation };
        if dm.dmPelsWidth == width && dm.dmPelsHeight == height && dm_orientation == orientation {
            let score = (
                u8::from(dm.dmBitsPerPel == 32),
                u8::from(hz > 0 && dm.dmDisplayFrequency == hz),
                u8::from(dm.dmDisplayFrequency == 60),
                dm.dmDisplayFrequency,
            );
            if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
                best = Some((score, dm));
            }
        }
    }
    best.map(|(_, dm)| dm)
}

fn describe_enumerated_modes(name: &HSTRING) -> String {
    let mut modes = Vec::new();
    let mut seen = HashSet::new();
    let mut extra = 0usize;
    for i in 0u32.. {
        let mut dm = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if !unsafe {
            EnumDisplaySettingsExW(name, ENUM_DISPLAY_SETTINGS_MODE(i), &mut dm, EDS_ROTATEDMODE)
        }
        .as_bool()
        {
            break;
        }
        let o = unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation.0 };
        let key = (dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency, o);
        if seen.insert(key) {
            if modes.len() < 32 {
                modes.push(format!("{}x{}@{}(o={o})", key.0, key.1, key.2));
            } else {
                extra += 1;
            }
        }
    }
    if modes.is_empty() {
        return "none".into();
    }
    let mut out = modes.join(", ");
    if extra > 0 {
        out.push_str(&format!(" (+{extra} more)"));
    }
    out
}

fn try_change_settings(
    gdi_name: &str,
    name: &HSTRING,
    dm: &DEVMODEW,
    width: u32,
    height: u32,
) -> DISP_CHANGE {
    let mut last = DISP_CHANGE_BADMODE;
    for flags in [CDS_UPDATEREGISTRY, CDS_TYPE(0)] {
        let r = unsafe { ChangeDisplaySettingsExW(name, Some(dm), None, flags, None) };
        if r == DISP_CHANGE_SUCCESSFUL {
            if devmode_matches(gdi_name, width, height) {
                return DISP_CHANGE_SUCCESSFUL;
            }
            last = DISP_CHANGE_BADMODE;
        } else {
            last = r;
        }
    }
    last
}

fn try_change_mode(
    gdi_name: &str,
    name: &HSTRING,
    base: Option<&DEVMODEW>,
    width: u32,
    height: u32,
    hz: u32,
    orientation: DEVMODE_DISPLAY_ORIENTATION,
) -> DISP_CHANGE {
    if let Some(mut dm) = find_enumerated_devmode(name, width, height, hz, orientation) {
        if let Some(b) = base
            && b.dmFields.contains(DM_POSITION)
        {
            dm.Anonymous1.Anonymous2.dmPosition = unsafe { b.Anonymous1.Anonymous2.dmPosition };
            dm.dmFields |= DM_POSITION;
        }
        let r = try_change_settings(gdi_name, name, &dm, width, height);
        if r == DISP_CHANGE_SUCCESSFUL {
            return r;
        }
    }
    let mut dm = base.copied().unwrap_or_default();
    dm.dmSize = size_of::<DEVMODEW>() as u16;
    dm.dmDriverExtra = 0;
    dm.dmPelsWidth = width;
    dm.dmPelsHeight = height;
    dm.Anonymous1.Anonymous2.dmDisplayOrientation = orientation;
    let base_fields = dm.dmFields;
    if hz > 0 {
        dm.dmDisplayFrequency = hz;
        dm.dmFields =
            base_fields | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYORIENTATION | DM_DISPLAYFREQUENCY;
        let r = try_change_settings(gdi_name, name, &dm, width, height);
        if r == DISP_CHANGE_SUCCESSFUL {
            return r;
        }
    }
    dm.dmFields =
        (base_fields | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYORIENTATION) & !DM_DISPLAYFREQUENCY;
    try_change_settings(gdi_name, name, &dm, width, height)
}

fn restore_devmode(gdi_name: &str, name: &HSTRING, prev: &DEVMODEW) {
    let r = unsafe { ChangeDisplaySettingsExW(name, Some(prev), None, CDS_TYPE(0), None) };
    if r == DISP_CHANGE_SUCCESSFUL && devmode_matches(gdi_name, prev.dmPelsWidth, prev.dmPelsHeight)
    {
        return;
    }
    let orientation = unsafe { prev.Anonymous1.Anonymous2.dmDisplayOrientation };
    let _ = try_change_mode(
        gdi_name,
        name,
        Some(prev),
        prev.dmPelsWidth,
        prev.dmPelsHeight,
        prev.dmDisplayFrequency,
        orientation,
    );
}

fn try_apply_candidate(
    gdi_name: &str,
    name: &HSTRING,
    prev: Option<&DEVMODEW>,
    width: u32,
    height: u32,
    hz: u32,
    o: DisplayOrientation,
) -> std::result::Result<(), DISP_CHANGE> {
    match try_set_display_config(gdi_name, width, height, hz, o) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(e) => tracing::debug!(gdi_name, width, height, ?o, "SetDisplayConfig failed: {e:#}"),
    }
    let r = try_change_mode(
        gdi_name,
        name,
        prev,
        width,
        height,
        hz,
        to_win32_orientation(o),
    );
    if r == DISP_CHANGE_SUCCESSFUL {
        Ok(())
    } else {
        Err(r)
    }
}

pub(super) fn apply_mode_to(gdi_name: &str, cur_w: u32, cur_h: u32, mode: Mode) -> Result<()> {
    if (cur_w, cur_h) == (mode.width, mode.height) {
        return Ok(());
    }
    let prev = current_devmode(gdi_name);
    let name = HSTRING::from(gdi_name);
    let mut last_err = DISP_CHANGE_BADMODE;
    for &o in orientation_candidates(mode.width, mode.height) {
        match try_apply_candidate(
            gdi_name,
            &name,
            prev.as_ref(),
            mode.width,
            mode.height,
            mode.hz,
            o,
        ) {
            Ok(()) => {
                info!(
                    gdi_name,
                    width = mode.width,
                    height = mode.height,
                    hz = mode.hz,
                    orientation = ?o,
                    "switched virtual display mode"
                );
                return Ok(());
            }
            Err(r) => last_err = r,
        }
    }
    if mode.height > mode.width
        && (cur_w, cur_h) != (mode.height, mode.width)
        && try_apply_candidate(
            gdi_name,
            &name,
            prev.as_ref(),
            mode.height,
            mode.width,
            mode.hz,
            DisplayOrientation::Default,
        )
        .is_ok()
    {
        let mid = current_devmode(gdi_name);
        match try_apply_candidate(
            gdi_name,
            &name,
            mid.as_ref().or(prev.as_ref()),
            mode.width,
            mode.height,
            mode.hz,
            DisplayOrientation::Rotate90,
        ) {
            Ok(()) => {
                info!(
                    gdi_name,
                    width = mode.width,
                    height = mode.height,
                    hz = mode.hz,
                    orientation = ?DisplayOrientation::Rotate90,
                    "switched virtual display mode via landscape intermediate"
                );
                return Ok(());
            }
            Err(r) => {
                if let Some(p) = prev.as_ref() {
                    restore_devmode(gdi_name, &name, p);
                }
                last_err = r;
            }
        }
    } else if mode.width >= mode.height
        && cur_h > cur_w
        && (cur_w, cur_h) != (mode.height, mode.width)
        && try_apply_candidate(
            gdi_name,
            &name,
            prev.as_ref(),
            cur_h,
            cur_w,
            mode.hz,
            DisplayOrientation::Default,
        )
        .is_ok()
    {
        let mid = current_devmode(gdi_name);
        match try_apply_candidate(
            gdi_name,
            &name,
            mid.as_ref().or(prev.as_ref()),
            mode.width,
            mode.height,
            mode.hz,
            DisplayOrientation::Default,
        ) {
            Ok(()) => {
                info!(
                    gdi_name,
                    width = mode.width,
                    height = mode.height,
                    hz = mode.hz,
                    orientation = ?DisplayOrientation::Default,
                    "switched virtual display mode via portrait intermediate"
                );
                return Ok(());
            }
            Err(r) => {
                if let Some(p) = prev.as_ref() {
                    restore_devmode(gdi_name, &name, p);
                }
                last_err = r;
            }
        }
    }
    if let Some(p) = prev.as_ref()
        && !devmode_matches(gdi_name, cur_w, cur_h)
    {
        restore_devmode(gdi_name, &name, p);
    }
    warn!(
        gdi_name,
        target_w = mode.width,
        target_h = mode.height,
        target_hz = mode.hz,
        cur_w,
        cur_h,
        enumerated = %describe_enumerated_modes(&name),
        "can't switch virtual display mode"
    );
    bail!(
        "can't set the virtual display {} to {}x{} (last GDI status {})",
        gdi_name,
        mode.width,
        mode.height,
        last_err.0
    );
}

pub(super) fn apply_mode(mode: Mode) -> Result<bool> {
    let sources = virtual_sources();
    let Some((name, w, h)) = sources.first() else {
        return Ok(false);
    };
    apply_mode_to(name, *w, *h, mode)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_and_physical_targets_on_the_same_gpu() {
        let mut panel = DISPLAYCONFIG_PATH_INFO::default();
        panel.targetInfo.id = 1;
        let mut vdd = panel;
        vdd.targetInfo.id = 2;
        let mut displays = Displays {
            airhand_node: None,
            adapters: HashMap::from([(luid_key(panel.targetInfo.adapterId), false)]),
            monitors: HashMap::from([
                (target(&panel), Monitor::Other),
                (target(&vdd), Monitor::Airhand),
            ]),
        };
        assert!(!displays.is_virtual(&panel));
        assert!(displays.is_virtual(&vdd));
        assert!(!displays.is_virtual(&panel));
    }

    #[test]
    #[ignore]
    fn list_displays() {
        println!("{}", describe());
        let f = super::facts(false).unwrap();
        println!("{f:#?}");
        println!("primary: {:?}", super::primary_mode());
    }

    #[test]
    fn monitor_instance_from_its_interface_path() {
        assert_eq!(
            super::monitor_instance(
                r"\\?\DISPLAY#XMI27B3#5&17d37f5&0&UID4355#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
            )
            .as_deref(),
            Some(r"DISPLAY\XMI27B3\5&17d37f5&0&UID4355")
        );
        assert_eq!(super::monitor_instance(""), None);
        assert_eq!(super::monitor_instance(r"DISPLAY\XMI27B3\1"), None);
        assert_eq!(super::monitor_instance(r"\\?\#{guid}"), None);
    }
}

pub(super) fn position_virtual(name: &str, side: u8) -> Result<()> {
    let mut cfg = query(QDC_ONLY_ACTIVE_PATHS)?;
    let p = cfg.paths.iter().find(|p| {
        source_name(p.sourceInfo.adapterId, p.sourceInfo.id).is_some_and(|n| n.eq_ignore_ascii_case(name))
    }).context("virtual display not active")?;
    let idx = source_mode_idx(p);
    let m = source_mode(&cfg,p).context("missing source mode")?;
    ensure!(cfg.paths.iter().filter(|p| source_mode_idx(p)==idx).count() == 1, "cannot reposition a mirror");
    ensure!((m.position.x,m.position.y)!=(0,0), "cannot reposition the primary display");
    let others: Vec<_> = cfg.paths.iter().filter(|p| source_mode_idx(p)!=idx)
        .filter_map(|p| source_mode(&cfg,p))
        .map(|s| (s.position.x,s.position.y,s.width as i32,s.height as i32)).collect();
    let (x,y) = super::layout::origin(side,(m.width as i32,m.height as i32),&others)
        .context("missing desktop anchor")?;
    if (m.position.x,m.position.y)==(x,y) { return Ok(()); }
    unsafe {
        cfg.modes[idx as usize].Anonymous.sourceMode.position = POINTL { x,y };
        let result = SetDisplayConfig(Some(&cfg.paths),Some(&cfg.modes),
            SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY);
        ensure!(result==0, "cannot position virtual display: {result}");
    }
    Ok(())
}
