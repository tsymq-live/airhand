#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
use anyhow::{Context, Result, bail, ensure};
#[cfg(windows)]
use tracing::{info, warn};
#[cfg(windows)]
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
#[cfg(windows)]
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_NO_MORE_ITEMS, HANDLE,
};
#[cfg(windows)]
use windows::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
#[cfg(windows)]
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
#[cfg(windows)]
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
};
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
#[cfg(windows)]
use windows::core::{BOOL, GUID, HSTRING, Owned, PCWSTR, w};
#[cfg(windows)]
use winreg::RegKey;
#[cfg(windows)]
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};

pub const HARDWARE_ID: &str = r"ROOT\USBIP_WIN2\UDE";
pub const RECORD: &str = r"SOFTWARE\AirhandPlus\Usbip";
pub const VERSION: &str = "0.9.8.1";

#[cfg(windows)]
const OFFICIAL_UNINST_KEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{199505b0-b93d-4521-a8c7-897818e0205a}_is1";
#[cfg(windows)]
const OFFICIAL_UNINST_KEY_WOW64: &str =
    r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\{199505b0-b93d-4521-a8c7-897818e0205a}_is1";
#[cfg(windows)]
const FILTER_INF_NAME: &str = "usbip2_filter.inf";
#[cfg(windows)]
const UDE_INF_NAME: &str = "usbip2_ude.inf";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    Done,
    Declined,
    Foreign,
}

pub(crate) fn parse_published_oem_inf(output: &str) -> Option<String> {
    for raw in output.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
        let lower = raw.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("oem").and_then(|s| s.strip_suffix(".inf"))
            && !rest.is_empty()
            && rest.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(lower);
        }
    }
    None
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
fn elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut e as *mut _ as *mut core::ffi::c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && e.TokenIsElevated != 0
    }
}

#[cfg(windows)]
fn official_installed() -> bool {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    [OFFICIAL_UNINST_KEY, OFFICIAL_UNINST_KEY_WOW64]
        .iter()
        .any(|key| {
            hklm.open_subkey_with_flags(key, KEY_READ)
                .and_then(|k| k.get_value::<String, _>("UninstallString"))
                .is_ok_and(|s| !s.is_empty())
        })
}

#[cfg(windows)]
fn recorded_value(name: &str) -> Option<String> {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(RECORD, KEY_READ)
        .and_then(|k| k.get_value::<String, _>(name))
        .ok()
        .filter(|s| !s.is_empty())
}

#[cfg(windows)]
fn string_property(
    set: HDEVINFO,
    data: &SP_DEVINFO_DATA,
    prop: SETUP_DI_REGISTRY_PROPERTY,
) -> Vec<String> {
    let mut buf = vec![0u8; 1024];
    let mut needed = 0u32;
    let ok = unsafe {
        SetupDiGetDeviceRegistryPropertyW(set, data, prop, None, Some(&mut buf), Some(&mut needed))
    };
    if ok.is_err() {
        return Vec::new();
    }
    let units: Vec<u16> = buf[..(needed as usize).min(buf.len())]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    units
        .split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

#[cfg(windows)]
fn instance_id(set: HDEVINFO, data: &SP_DEVINFO_DATA) -> String {
    let mut buf = [0u16; 512];
    let mut needed = 0u32;
    if unsafe { SetupDiGetDeviceInstanceIdW(set, data, Some(&mut buf), Some(&mut needed)) }.is_err()
    {
        return String::new();
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(windows)]
fn find_ude_instances() -> Result<Vec<String>> {
    unsafe {
        let root = HSTRING::from("ROOT");
        let set = Owned::new(SetupDiGetClassDevsW(
            None,
            &root,
            None,
            DIGCF_ALLCLASSES | DIGCF_PRESENT,
        )?);
        let mut out = Vec::new();
        let mut i = 0;
        loop {
            let mut data = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(*set, i, &mut data).is_err() {
                return Ok(out);
            }
            i += 1;
            let ids = string_property(*set, &data, SPDRP_HARDWAREID);
            if ids.iter().any(|id| id.eq_ignore_ascii_case(HARDWARE_ID)) {
                let inst = instance_id(*set, &data);
                if !inst.is_empty() {
                    out.push(inst);
                }
            }
        }
    }
}

#[cfg(windows)]
fn devnode_present(instance: &str) -> bool {
    let id = HSTRING::from(instance);
    let mut node = 0u32;
    unsafe { CM_Locate_DevNodeW(&mut node, &id, CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS }
}

#[cfg(windows)]
fn open_instance(class_guid: &GUID, instance: &str) -> Result<(Owned<HDEVINFO>, SP_DEVINFO_DATA)> {
    unsafe {
        let set = Owned::new(SetupDiCreateDeviceInfoList(Some(class_guid), None)?);
        let mut data = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        SetupDiOpenDeviceInfoW(*set, &HSTRING::from(instance), None, 0, Some(&mut data))
            .context("opening the usbip-win2 device")?;
        Ok((set, data))
    }
}

#[cfg(windows)]
fn remove_device(class_guid: &GUID, instance: &str) -> Result<()> {
    let (set, data) = open_instance(class_guid, instance)?;
    unsafe { SetupDiCallClassInstaller(DIF_REMOVE, *set, Some(&data)) }
        .context("removing the usbip-win2 device")
}

#[cfg(windows)]
fn enable_device(class_guid: &GUID, instance: &str) -> Result<()> {
    let (set, data) = open_instance(class_guid, instance)?;
    let params = SP_PROPCHANGE_PARAMS {
        ClassInstallHeader: SP_CLASSINSTALL_HEADER {
            cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            InstallFunction: DIF_PROPERTYCHANGE,
        },
        StateChange: DICS_ENABLE,
        Scope: DICS_FLAG_GLOBAL,
        HwProfile: 0,
    };
    unsafe {
        SetupDiSetClassInstallParamsW(
            *set,
            Some(&data),
            Some(&params.ClassInstallHeader),
            size_of::<SP_PROPCHANGE_PARAMS>() as u32,
        )?;
        SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, *set, Some(&data))
            .context("enabling the usbip-win2 device")?;
    }
    Ok(())
}

#[cfg(windows)]
fn driver_meta(class_guid: &GUID, instance: &str) -> (Option<String>, Option<String>) {
    let Ok((set, data)) = open_instance(class_guid, instance) else {
        return (None, None);
    };
    let Some(key) = string_property(*set, &data, SPDRP_DRIVER)
        .into_iter()
        .next()
    else {
        return (None, None);
    };
    let Ok(reg) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(
        format!(r"SYSTEM\CurrentControlSet\Control\Class\{key}"),
        KEY_READ,
    ) else {
        return (None, None);
    };
    let ver = reg
        .get_value::<String, _>("DriverVersion")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let inf = reg
        .get_value::<String, _>("InfPath")
        .ok()
        .filter(|s| !s.trim().is_empty());
    (ver, inf)
}

#[cfg(windows)]
fn driver_inf(class_guid: &GUID, instance: &str) -> Option<String> {
    driver_meta(class_guid, instance).1
}

#[cfg(windows)]
fn declined(e: &windows::core::Error) -> bool {
    const NOT_TRUSTED: [u32; 2] = [0xE000_0242, 0xE000_0243];
    e.code() == ERROR_CANCELLED.to_hresult() || NOT_TRUSTED.contains(&(e.code().0 as u32))
}

#[cfg(windows)]
fn pnputil_path() -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join("pnputil.exe")
}

#[cfg(windows)]
fn install_filter_driver(filter_inf: &Path) -> Result<Option<String>> {
    let out = Command::new(pnputil_path())
        .arg("/add-driver")
        .arg(filter_inf)
        .arg("/install")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .with_context(|| format!("running pnputil for {}", filter_inf.display()))?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if code != 0 && code != 3010 && code != 259 {
        bail!(
            "pnputil failed (exit {code}): {} {}",
            stdout.trim(),
            stderr.trim()
        );
    }
    if code == 3010 {
        warn!("Windows recommends a restart after installing usbip2_filter");
    }
    Ok(parse_published_oem_inf(&stdout).or_else(|| parse_published_oem_inf(&stderr)))
}

#[cfg(windows)]
fn inf_class(inf: &Path) -> Result<(GUID, Vec<u16>)> {
    let mut guid = GUID::default();
    let mut name = vec![0u16; MAX_CLASS_NAME_LEN as usize];
    unsafe {
        SetupDiGetINFClassW(&HSTRING::from(inf), &mut guid, &mut name, None)
            .with_context(|| format!("reading INF class from {}", inf.display()))?;
    }
    Ok((guid, name))
}

#[cfg(windows)]
fn create_ude_device(class_guid: &GUID, class_name: &[u16]) -> Result<String> {
    unsafe {
        let set = Owned::new(SetupDiCreateDeviceInfoList(Some(class_guid), None)?);
        let mut data = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        SetupDiCreateDeviceInfoW(
            *set,
            PCWSTR(class_name.as_ptr()),
            class_guid,
            PCWSTR::null(),
            None,
            DICD_GENERATE_ID,
            Some(&mut data),
        )
        .context("creating the usbip-win2 root device")?;
        let ids: Vec<u8> = wide(HARDWARE_ID)
            .into_iter()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        SetupDiSetDeviceRegistryPropertyW(*set, &mut data, SPDRP_HARDWAREID, Some(&ids))
            .context("setting HardwareIds on the usbip-win2 root device")?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, *set, Some(&data))
            .context("registering the usbip-win2 root device")?;
        let inst = instance_id(*set, &data);
        ensure!(!inst.is_empty(), "created usbip-win2 device has no instance ID");
        Ok(inst)
    }
}

#[cfg(windows)]
fn record_install_result(outcome: &str, error: Option<&str>) {
    let Ok((k, _)) = RegKey::predef(HKEY_LOCAL_MACHINE).create_subkey(RECORD) else {
        return;
    };
    let _ = k.set_value("InstallOutcome", &outcome);
    match error {
        Some(err) if !err.trim().is_empty() => {
            let _ = k.set_value("InstallError", &err);
        }
        _ => {
            let _ = k.delete_value("InstallError");
        }
    }
}

#[cfg(windows)]
pub fn install(dir: &Path) -> Result<Installed> {
    match install_inner(dir) {
        Ok(Installed::Done) => {
            record_install_result("done", None);
            Ok(Installed::Done)
        }
        Ok(Installed::Declined) => {
            record_install_result("declined", None);
            Ok(Installed::Declined)
        }
        Ok(Installed::Foreign) => Ok(Installed::Foreign),
        Err(e) => {
            record_install_result("failed", Some(&format!("{e:#}")));
            Err(e)
        }
    }
}

#[cfg(windows)]
fn install_inner(dir: &Path) -> Result<Installed> {
    ensure!(elevated(), "administrator rights are needed");
    let filter_inf = dir.join(FILTER_INF_NAME);
    let ude_inf = dir.join(UDE_INF_NAME);
    ensure!(filter_inf.is_file(), "{} is missing", filter_inf.display());
    ensure!(ude_inf.is_file(), "{} is missing", ude_inf.display());

    let recorded = recorded_value("Instance");
    if recorded.is_none() && official_installed() {
        info!("official usbip-win2 is already installed, leaving it alone");
        return Ok(Installed::Foreign);
    }

    let existing = find_ude_instances()?;
    if let Some(rec) = &recorded {
        if existing.iter().any(|i| !i.eq_ignore_ascii_case(rec)) {
            info!("another usbip-win2 device exists alongside ours, leaving foreign install alone");
            return Ok(Installed::Foreign);
        }
    } else if !existing.is_empty() {
        info!("an existing usbip-win2 device is already present, leaving it alone");
        return Ok(Installed::Foreign);
    }

    let filter_oem = install_filter_driver(&filter_inf)?;
    let (class_guid, class_name) = inf_class(&ude_inf)?;

    let (instance, created) = match recorded {
        Some(rec) if devnode_present(&rec) => (rec, false),
        _ => (create_ude_device(&class_guid, &class_name)?, true),
    };

    let mut reboot = BOOL::default();
    let r = unsafe {
        UpdateDriverForPlugAndPlayDevicesW(
            None,
            &HSTRING::from(HARDWARE_ID),
            &HSTRING::from(ude_inf.as_path()),
            INSTALLFLAG_FORCE,
            Some(&mut reboot),
        )
    };
    match r {
        Ok(()) => {}
        Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => {}
        Err(e) => {
            if created {
                let _ = remove_device(&class_guid, &instance);
            }
            if declined(&e) {
                info!("the user declined the usbip-win2 driver");
                return Ok(Installed::Declined);
            }
            return Err(e).context("installing the usbip-win2 UDE driver");
        }
    }

    if !created
        && let Err(e) = enable_device(&class_guid, &instance)
    {
        warn!("enabling usbip-win2 device after repair failed: {e:#}");
    }

    let ude_oem = driver_inf(&class_guid, &instance);
    let (record, _) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey(RECORD)
        .context("recording the usbip-win2 driver installation")?;
    record.set_value("Instance", &instance)?;
    record.set_value("Version", &VERSION)?;
    if let Some(inf) = &filter_oem {
        let _ = record.set_value("FilterInf", inf);
    }
    if let Some(inf) = &ude_oem {
        let _ = record.set_value("UdeInf", inf);
    }
    if reboot.as_bool() {
        warn!("Windows recommends a restart to finish installing the usbip-win2 driver");
    }
    info!(
        instance,
        ude_inf = ?ude_oem,
        filter_inf = ?filter_oem,
        "usbip-win2 kernel driver {VERSION} is installed"
    );
    Ok(Installed::Done)
}

#[cfg(windows)]
pub fn install_elevated() -> Result<Installed> {
    let exe = std::env::current_exe().context("locating Airhand Plus executable")?;
    let dir = exe
        .parent()
        .map(|p| p.join("usbip"))
        .context("locating usbip driver directory")?;
    let filter_inf = dir.join(FILTER_INF_NAME);
    let ude_inf = dir.join(UDE_INF_NAME);
    ensure!(filter_inf.is_file(), "{} is missing", filter_inf.display());
    ensure!(ude_inf.is_file(), "{} is missing", ude_inf.display());
    if elevated() {
        return install(&dir);
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
    let exe_wide = HSTRING::from(exe.as_os_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe_wide.as_ptr()),
        lpParameters: w!("--install-usbip"),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            return Ok(Installed::Declined);
        }
        return Err(e).context("launching elevated usbip-win2 installer");
    }
    if info.hProcess.is_invalid() {
        bail!("can't monitor elevated usbip-win2 installer");
    }
    let mut code = 0u32;
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
    }
    match code {
        0 => Ok(Installed::Done),
        2 => Ok(Installed::Declined),
        3 => Ok(Installed::Foreign),
        other => match recorded_value("InstallError") {
            Some(err) => bail!("usbip-win2 driver install failed (exit {other}): {err}"),
            None => bail!("usbip-win2 driver install failed (exit {other})"),
        },
    }
}

#[cfg(windows)]
fn windows_build_supported() -> bool {
    if !cfg!(target_arch = "x86_64") {
        return false;
    }
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", KEY_READ)
        .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .is_none_or(|b| b >= 18362)
}

#[cfg(windows)]
pub(crate) fn probe_facts() -> crate::host::drivers::WinUsbipFacts {
    use airhand_dock::{BackendKind, Dock, ErrorKind};

    let os_supported = windows_build_supported();
    let recorded_instance = recorded_value("Instance");
    let recorded = recorded_instance.is_some();
    let official_installed = official_installed();
    let ude_instances = find_ude_instances().unwrap_or_default();
    let primary = recorded_instance
        .as_deref()
        .filter(|rec| ude_instances.iter().any(|i| i.eq_ignore_ascii_case(rec)))
        .or_else(|| ude_instances.first().map(String::as_str));

    let mut devnode_status = None;
    let mut devnode_status_error = None;
    let (mut driver_version, mut driver_inf) = (None, None);
    if let Some(inst) = primary {
        let id = HSTRING::from(inst);
        let mut node = 0u32;
        let loc = unsafe { CM_Locate_DevNodeW(&mut node, &id, CM_LOCATE_DEVNODE_NORMAL) };
        if loc == CR_SUCCESS {
            let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS(0), CM_PROB(0));
            let r = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) };
            if r == CR_SUCCESS {
                devnode_status = Some((status.0, problem.0));
            } else {
                devnode_status_error = Some(format!("CM_Get_DevNode_Status failed ({})", r.0));
            }
        }
        (driver_version, driver_inf) = driver_meta(&GUID_DEVCLASS_USB, inst);
    }

    let driver_version = driver_version.or_else(|| recorded_value("Version"));
    let driver_inf = driver_inf.or_else(|| recorded_value("UdeInf"));
    let filter_service_present = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(
            r"SYSTEM\CurrentControlSet\Services\usbip2_filter",
            KEY_READ,
        )
        .is_ok();

    let dock_status = Dock::status(BackendKind::UsbipWin2);
    let dock_reason = dock_status.reason.map(|r| match r {
        ErrorKind::DriverIncompatible => "driverIncompatible".to_string(),
        ErrorKind::PermissionDenied => "permissionDenied".to_string(),
        ErrorKind::BackendUnavailable => "backendUnavailable".to_string(),
        other => format!("{other:?}"),
    });

    crate::host::drivers::WinUsbipFacts {
        os_supported,
        recorded,
        official_installed,
        ude_instances,
        devnode_status,
        devnode_status_error,
        driver_version,
        driver_inf,
        filter_service_present,
        dock_available: dock_status.available,
        dock_driver: dock_status.driver,
        dock_problem: dock_status.problem,
        dock_reason,
        active_devices: crate::host::dock::active_devices(),
        install_outcome: recorded_value("InstallOutcome"),
        install_error: recorded_value("InstallError"),
        runtime_error: crate::host::dock::last_error(),
    }
}

#[cfg(windows)]
pub fn uninstall() -> Result<()> {
    ensure!(elevated(), "administrator rights are needed");
    let Some(instance) = recorded_value("Instance") else {
        info!("Airhand Plus didn't install the usbip-win2 driver, nothing to remove");
        return Ok(());
    };
    let recorded_filter = recorded_value("FilterInf");
    let recorded_ude = recorded_value("UdeInf");
    let live_ude = driver_inf(&GUID_DEVCLASS_USB, &instance);

    if devnode_present(&instance) {
        remove_device(&GUID_DEVCLASS_USB, &instance)?;
    }
    for inf in [live_ude.or(recorded_ude), recorded_filter].into_iter().flatten() {
        let ok = unsafe {
            SetupUninstallOEMInfW(&HSTRING::from(inf.as_str()), SUOI_FORCEDELETE, None)
        };
        if !ok.as_bool() {
            warn!(inf, "can't remove usbip-win2 driver package from the driver store");
        }
    }
    match RegKey::predef(HKEY_LOCAL_MACHINE).delete_subkey_all(RECORD) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => bail!("can't delete {RECORD}: {e}"),
        _ => {}
    }
    info!("the usbip-win2 kernel driver installed by Airhand Plus is removed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_published_oem_inf;

    #[test]
    fn parses_published_oem_inf_from_en_and_zh_pnputil_output() {
        let en = "Adding driver package:  usbip2_filter.inf\r\nDriver package added successfully.\r\nPublished Name:         oem42.inf\r\n";
        assert_eq!(parse_published_oem_inf(en).as_deref(), Some("oem42.inf"));

        let zh = "正在添加驱动程序包:  usbip2_filter.inf\r\n已成功添加驱动程序包。\r\n发布名称:         OEM7.INF\r\n";
        assert_eq!(parse_published_oem_inf(zh).as_deref(), Some("oem7.inf"));

        assert_eq!(parse_published_oem_inf("usbip2_filter.inf only"), None);
        assert_eq!(parse_published_oem_inf("oem.inf"), None);
    }
}
