use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_NO_SUCH_DEVNODE, CR_SUCCESS,
};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, LUID, POINTL};
use windows::Win32::Graphics::Gdi::{
    CDS_TYPE, ChangeDisplaySettingsExW, DEVMODE_DISPLAY_ORIENTATION, DEVMODEW, DISP_CHANGE,
    DISP_CHANGE_SUCCESSFUL, DISPLAYCONFIG_PATH_ACTIVE, DISPLAYCONFIG_PATH_MODE_IDX_INVALID,
    DM_DISPLAYFREQUENCY, DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH, DMDO_90,
    DMDO_DEFAULT, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
};
use windows::core::HSTRING;

use super::Mode;
use super::device::INSTANCE;
use super::plan::{Facts, Target};
use super::vdd_path::{DisplayOrientation, orientation_candidates};

struct Config {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

fn query(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<Config> {
    loop {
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

pub(super) fn primary_mode() -> Option<Mode> {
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
        Some(Mode { width, height, hz })
    })
}

pub(super) fn isolate() -> Result<()> {
    let cfg = query(QDC_ALL_PATHS)?;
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

fn try_change_mode(
    name: &HSTRING,
    base: Option<&DEVMODEW>,
    width: u32,
    height: u32,
    hz: u32,
    orientation: DEVMODE_DISPLAY_ORIENTATION,
) -> DISP_CHANGE {
    let mut dm = base.copied().unwrap_or_default();
    dm.dmSize = size_of::<DEVMODEW>() as u16;
    dm.dmDriverExtra = 0;
    dm.dmPelsWidth = width;
    dm.dmPelsHeight = height;
    dm.Anonymous1.Anonymous2.dmDisplayOrientation = orientation;
    if hz > 0 {
        dm.dmDisplayFrequency = hz;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYORIENTATION | DM_DISPLAYFREQUENCY;
        let r = unsafe { ChangeDisplaySettingsExW(name, Some(&dm), None, CDS_TYPE(0), None) };
        if r == DISP_CHANGE_SUCCESSFUL {
            return r;
        }
    }
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYORIENTATION;
    unsafe { ChangeDisplaySettingsExW(name, Some(&dm), None, CDS_TYPE(0), None) }
}

fn restore_devmode(name: &HSTRING, prev: &DEVMODEW) {
    let orientation = unsafe { prev.Anonymous1.Anonymous2.dmDisplayOrientation };
    let _ = try_change_mode(
        name,
        Some(prev),
        prev.dmPelsWidth,
        prev.dmPelsHeight,
        prev.dmDisplayFrequency,
        orientation,
    );
}

pub(super) fn apply_mode_to(gdi_name: &str, cur_w: u32, cur_h: u32, mode: Mode) -> Result<()> {
    if (cur_w, cur_h) == (mode.width, mode.height) {
        return Ok(());
    }
    let prev = current_devmode(gdi_name);
    let name = HSTRING::from(gdi_name);
    let mut last_err = DISP_CHANGE_SUCCESSFUL;
    for &o in orientation_candidates(mode.width, mode.height) {
        let r = try_change_mode(
            &name,
            prev.as_ref(),
            mode.width,
            mode.height,
            mode.hz,
            to_win32_orientation(o),
        );
        if r == DISP_CHANGE_SUCCESSFUL {
            return Ok(());
        }
        last_err = r;
    }
    if mode.height > mode.width && (cur_w, cur_h) != (mode.height, mode.width) {
        let r1 = try_change_mode(
            &name,
            prev.as_ref(),
            mode.height,
            mode.width,
            mode.hz,
            DMDO_DEFAULT,
        );
        if r1 == DISP_CHANGE_SUCCESSFUL {
            let mid = current_devmode(gdi_name);
            let r2 = try_change_mode(
                &name,
                mid.as_ref().or(prev.as_ref()),
                mode.width,
                mode.height,
                mode.hz,
                DMDO_90,
            );
            if r2 == DISP_CHANGE_SUCCESSFUL {
                return Ok(());
            }
            if let Some(p) = prev.as_ref() {
                restore_devmode(&name, p);
            }
            last_err = r2;
        }
    } else if mode.width >= mode.height
        && cur_h > cur_w
        && (cur_w, cur_h) != (mode.height, mode.width)
    {
        let r1 = try_change_mode(&name, prev.as_ref(), cur_h, cur_w, mode.hz, DMDO_DEFAULT);
        if r1 == DISP_CHANGE_SUCCESSFUL {
            let mid = current_devmode(gdi_name);
            let r2 = try_change_mode(
                &name,
                mid.as_ref().or(prev.as_ref()),
                mode.width,
                mode.height,
                mode.hz,
                DMDO_DEFAULT,
            );
            if r2 == DISP_CHANGE_SUCCESSFUL {
                return Ok(());
            }
            if let Some(p) = prev.as_ref() {
                restore_devmode(&name, p);
            }
            last_err = r2;
        }
    }
    ensure!(
        last_err == DISP_CHANGE_SUCCESSFUL,
        "can't set the virtual display {} to {}x{} ({})",
        gdi_name,
        mode.width,
        mode.height,
        last_err.0
    );
    Ok(())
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
