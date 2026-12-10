use std::fs::OpenOptions;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use tracing::{info, warn};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_DEVINST_ALREADY_EXISTS, ERROR_NO_MORE_ITEMS, HANDLE,
    HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetSecurityInfo,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation,
    PSECURITY_DESCRIPTOR, PROTECTED_DACL_SECURITY_INFORMATION, SECURITY_ATTRIBUTES,
    TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING, WRITE_DAC,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{BOOL, HSTRING, Owned, PCWSTR};
use winreg::RegKey;
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE};

use super::Mode;
pub(super) use super::vdd_path::resolution_list;
use super::vdd_path::{ReleaseAction, SavedVddPath};

pub const HARDWARE_ID: &str = r"Root\MttVDD";
pub const INSTANCE: &str = r"ROOT\AIRHANDPLUSVIRTUALDISPLAY\0000";
pub const RECORD: &str = r"SOFTWARE\AirhandPlus\VirtualDisplay";
const DRIVER_KEY: &str = r"SOFTWARE\MikeTheTech\VirtualDisplayDriver";
const SAVED_VDD_PATH_STATE: &str = "SavedVddPathState";
const SAVED_VDD_PATH: &str = "SavedVddPath";
const SETTINGS_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FR;;;LS)(A;OICI;FR;;;AU)";

pub fn settings_dir() -> PathBuf {
    let data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    PathBuf::from(data)
        .join("AirhandPlus")
        .join("VirtualDisplay")
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub(super) fn elevated() -> bool {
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

fn can_admin() -> bool {
    crate::winsvc::is_agent() || elevated()
}

fn recorded() -> bool {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(RECORD, KEY_READ)
        .and_then(|k| k.get_value::<String, _>("Instance"))
        .is_ok_and(|i| i.eq_ignore_ascii_case(INSTANCE))
}

pub(super) fn devnode() -> Option<u32> {
    let id = HSTRING::from(INSTANCE);
    let mut node = 0u32;
    let r = unsafe { CM_Locate_DevNodeW(&mut node, &id, CM_LOCATE_DEVNODE_NORMAL) };
    (r == CR_SUCCESS).then_some(node)
}

pub(super) fn usable() -> bool {
    recorded() && devnode().is_some() && can_admin()
}

pub(super) fn enabled() -> Result<bool> {
    let node = devnode().context("the virtual display device is gone")?;
    let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS(0), CM_PROB(0));
    let r = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) };
    ensure!(r == CR_SUCCESS, "CM_Get_DevNode_Status failed ({})", r.0);
    Ok(!(status.contains(DN_HAS_PROBLEM) && problem == CM_PROB_DISABLED))
}

fn open() -> Result<(Owned<HDEVINFO>, SP_DEVINFO_DATA)> {
    unsafe {
        let set = Owned::new(SetupDiCreateDeviceInfoList(
            Some(&GUID_DEVCLASS_DISPLAY),
            None,
        )?);
        let mut data = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        SetupDiOpenDeviceInfoW(*set, &HSTRING::from(INSTANCE), None, 0, Some(&mut data))
            .context("opening the virtual display device")?;
        Ok((set, data))
    }
}

pub(super) fn set_enabled(on: bool) -> Result<()> {
    let (set, data) = open()?;
    let params = SP_PROPCHANGE_PARAMS {
        ClassInstallHeader: SP_CLASSINSTALL_HEADER {
            cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            InstallFunction: DIF_PROPERTYCHANGE,
        },
        StateChange: if on { DICS_ENABLE } else { DICS_DISABLE },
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
        SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, *set, Some(&data)).with_context(|| {
            format!(
                "{} the virtual display",
                if on { "enabling" } else { "disabling" }
            )
        })?;
    }
    Ok(())
}

pub(super) fn was_isolated() -> bool {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(RECORD, KEY_READ)
        .and_then(|k| k.get_value::<u32, _>("Isolated"))
        .is_ok_and(|v| v != 0)
}

pub(super) fn set_isolated(on: bool) {
    let r = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(RECORD, KEY_WRITE)
        .and_then(|k| {
            if on {
                k.set_value("Isolated", &1u32)
            } else {
                match k.delete_value("Isolated") {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    r => r,
                }
            }
        });
    if let Err(e) = r {
        warn!("can't record the privacy mode state: {e}");
    }
}

struct LocalAllocGuard(PSECURITY_DESCRIPTOR);

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                LocalFree(Some(HLOCAL(self.0.0)));
            }
        }
    }
}

fn ensure_not_reparse_point(path: &Path) -> Result<()> {
    let meta =
        std::fs::symlink_metadata(path).with_context(|| format!("inspecting {}", path.display()))?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        bail!("refusing to follow reparse point at {}", path.display());
    }
    Ok(())
}

fn harden_existing_dir_acl(dir: &Path) -> Result<()> {
    ensure_not_reparse_point(dir)?;
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(SETTINGS_SDDL),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
        let _sd_guard = LocalAllocGuard(sd);

        let mut dacl_present = BOOL(0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut dacl_defaulted = BOOL(0);
        GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted)?;
        ensure!(
            dacl_present.as_bool() && !dacl.is_null(),
            "SETTINGS_SDDL produced no DACL"
        );

        let handle = Owned::new(CreateFileW(
            &HSTRING::from(dir.as_os_str()),
            WRITE_DAC.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )?);
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        GetFileInformationByHandle(*handle, &mut info)?;
        ensure!(
            info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
            "refusing to follow reparse point at {}",
            dir.display()
        );
        let err = SetSecurityInfo(
            *handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl as *const ACL),
            None,
        );
        ensure!(
            err.0 == 0,
            "SetSecurityInfo({}, DACL): win32 error {}",
            dir.display(),
            err.0
        );
    }
    Ok(())
}

fn write_bytes_no_reparse(path: &Path, content: &[u8]) -> Result<()> {
    use std::io::Write;
    match std::fs::symlink_metadata(path) {
        Ok(meta) => ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
            "refusing to write through reparse point at {}",
            path.display()
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("inspecting {}", path.display())),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .with_context(|| format!("inspecting {}", path.display()))?;
    ensure!(
        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
        "refusing to write through reparse point at {}",
        path.display()
    );
    file.set_len(0)
        .and_then(|()| file.write_all(content))
        .with_context(|| format!("writing {}", path.display()))
}

fn write_no_reparse(path: &Path, content: &str) -> Result<()> {
    write_bytes_no_reparse(path, content.as_bytes())
}

fn make_settings_dir() -> Result<PathBuf> {
    let dir = settings_dir();
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
        ensure_not_reparse_point(parent)?;
    }
    match std::fs::symlink_metadata(&dir) {
        Ok(_) => {
            ensure_not_reparse_point(&dir)?;
            ensure!(
                dir.is_dir(),
                "{} exists and is not a directory",
                dir.display()
            );
            harden_existing_dir_acl(&dir)?;
            return Ok(dir);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("inspecting {}", dir.display())),
    }
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(SETTINGS_SDDL),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
        let _sd_guard = LocalAllocGuard(sd);
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: BOOL(0),
        };
        let r = CreateDirectoryW(&HSTRING::from(dir.as_path()), Some(&sa));
        if let Err(e) = r {
            if std::fs::symlink_metadata(&dir).is_ok() {
                ensure_not_reparse_point(&dir)?;
                ensure!(
                    dir.is_dir(),
                    "{} exists and is not a directory",
                    dir.display()
                );
                harden_existing_dir_acl(&dir)?;
            } else {
                return Err(e).with_context(|| format!("creating {}", dir.display()));
            }
        }
    }
    Ok(dir)
}

pub(super) fn write_settings(
    count: usize,
    modes: &[Mode],
    gpu_name: Option<&str>,
) -> Result<Vec<(u32, u32)>> {
    let dir = make_settings_dir()?;
    let edid_path = dir.join("user_edid.bin");
    let custom_edid = match write_bytes_no_reparse(&edid_path, &super::vdd_path::custom_edid()) {
        Ok(()) => true,
        Err(e) => {
            warn!(
                "writing {}: {e:#}; falling back to built-in driver EDID",
                edid_path.display()
            );
            false
        }
    };
    let path = dir.join("vdd_settings.xml");
    write_no_reparse(
        &path,
        &super::vdd_path::settings_xml(count, modes, gpu_name, custom_edid),
    )
    .with_context(|| format!("writing {}", path.display()))?;
    let legacy = dir.join("option.txt");
    if let Err(e) = write_no_reparse(&legacy, &super::vdd_path::option_txt(count, modes)) {
        warn!("writing {}: {e}", legacy.display());
    }
    Ok(resolution_list(modes))
}

fn read_vdd_path() -> Option<String> {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(DRIVER_KEY, KEY_READ)
        .and_then(|k| k.get_value::<String, _>("VDDPATH"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_saved_vdd_path() -> Option<SavedVddPath> {
    let k = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(RECORD, KEY_READ)
        .ok()?;
    let state = k.get_value::<String, _>(SAVED_VDD_PATH_STATE).ok();
    let value = k.get_value::<String, _>(SAVED_VDD_PATH).ok();
    SavedVddPath::from_registry(state.as_deref(), value.as_deref())
}

fn write_saved_vdd_path(backup: &SavedVddPath) -> Result<()> {
    let (k, _) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey(RECORD)
        .with_context(|| format!("opening {RECORD}"))?;
    k.set_value(SAVED_VDD_PATH_STATE, &backup.state_str())
        .context("writing SavedVddPathState")?;
    match backup {
        SavedVddPath::Present(prev) => k
            .set_value(SAVED_VDD_PATH, prev)
            .context("writing SavedVddPath")?,
        SavedVddPath::Absent => match k.delete_value(SAVED_VDD_PATH) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            r => r.context("clearing SavedVddPath")?,
        },
    }
    Ok(())
}

fn clear_saved_vdd_path() {
    let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(RECORD, KEY_WRITE) else {
        return;
    };
    let _ = k.delete_value(SAVED_VDD_PATH_STATE);
    let _ = k.delete_value(SAVED_VDD_PATH);
}

fn write_vdd_path_value(path: &str) -> Result<()> {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey(DRIVER_KEY)
        .and_then(|(k, _)| k.set_value("VDDPATH", &path))
        .context("writing the driver's settings path")
}

fn delete_vdd_path_key() -> Result<()> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    match hklm.open_subkey_with_flags(DRIVER_KEY, KEY_READ | KEY_WRITE) {
        Ok(k) => {
            match k.delete_value("VDDPATH") {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                r => r.context("deleting temporary VDDPATH")?,
            }
            let empty = k.enum_values().next().is_none() && k.enum_keys().next().is_none();
            drop(k);
            if empty {
                let _ = hklm.delete_subkey(DRIVER_KEY);
                let _ = hklm.delete_subkey(r"SOFTWARE\MikeTheTech");
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("opening {DRIVER_KEY}")),
    }
}

pub(super) fn acquire_vdd_path() -> Result<()> {
    let dir = settings_dir();
    let ours = dir.to_string_lossy();
    let current = read_vdd_path();
    let existing = read_saved_vdd_path();
    let foreign = foreign_device().unwrap_or(false);
    let plan = super::vdd_path::plan_acquire(&ours, current.as_deref(), existing.as_ref(), foreign);
    if let Some(backup) = &plan.save_backup {
        write_saved_vdd_path(backup).context("backing up existing VDDPATH")?;
    }
    if plan.write_vdd_path {
        write_vdd_path_value(&ours)?;
    }
    Ok(())
}

pub(super) fn release_vdd_path() {
    let Some(backup) = read_saved_vdd_path() else {
        return;
    };
    let dir = settings_dir();
    let ours = dir.to_string_lossy();
    let current = read_vdd_path();
    match super::vdd_path::plan_release(&ours, current.as_deref(), Some(&backup)) {
        ReleaseAction::Noop => return,
        ReleaseAction::Restore(prev) => {
            if let Err(e) = write_vdd_path_value(&prev) {
                warn!("can't restore previous VDDPATH: {e:#}");
                return;
            }
        }
        ReleaseAction::DeleteVddPath => {
            if let Err(e) = delete_vdd_path_key() {
                warn!("can't remove temporary VDDPATH: {e:#}");
                return;
            }
        }
        ReleaseAction::ClearBackupOnly => {
            info!("VDDPATH was modified externally; keeping current value");
        }
    }
    clear_saved_vdd_path();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    Done,
    Declined,
    Skipped,
}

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

fn foreign_device() -> Result<bool> {
    unsafe {
        let set = Owned::new(SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_DISPLAY),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT,
        )?);
        let mut i = 0;
        loop {
            let mut data = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(*set, i, &mut data).is_err() {
                return Ok(false);
            }
            i += 1;
            let ids = string_property(*set, &data, SPDRP_HARDWAREID);
            if ids.iter().any(|id| id.eq_ignore_ascii_case(HARDWARE_ID))
                && !instance_id(*set, &data).eq_ignore_ascii_case(INSTANCE)
            {
                return Ok(true);
            }
        }
    }
}

fn create_device() -> Result<bool> {
    unsafe {
        let set = Owned::new(SetupDiCreateDeviceInfoList(
            Some(&GUID_DEVCLASS_DISPLAY),
            None,
        )?);
        let mut data = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        match SetupDiCreateDeviceInfoW(
            *set,
            &HSTRING::from(INSTANCE),
            &GUID_DEVCLASS_DISPLAY,
            PCWSTR::null(),
            None,
            Default::default(),
            Some(&mut data),
        ) {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_DEVINST_ALREADY_EXISTS.to_hresult() => return Ok(false),
            Err(e) => return Err(e).context("creating the virtual display device"),
        }
        let ids: Vec<u8> = wide(HARDWARE_ID)
            .into_iter()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        SetupDiSetDeviceRegistryPropertyW(*set, &mut data, SPDRP_HARDWAREID, Some(&ids))?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, *set, Some(&data))
            .context("registering the virtual display device")?;
        Ok(true)
    }
}

fn remove_device() -> Result<()> {
    let (set, data) = open()?;
    unsafe { SetupDiCallClassInstaller(DIF_REMOVE, *set, Some(&data)) }
        .context("removing the virtual display device")
}

fn driver_meta() -> (Option<String>, Option<String>) {
    let Ok((set, data)) = open() else {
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

fn driver_inf() -> Option<String> {
    driver_meta().1
}

fn declined(e: &windows::core::Error) -> bool {
    const NOT_TRUSTED: [u32; 2] = [0xE000_0242, 0xE000_0243];
    e.code() == ERROR_CANCELLED.to_hresult() || NOT_TRUSTED.contains(&(e.code().0 as u32))
}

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

fn reuse_opted_out() -> bool {
    let outcome = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(RECORD, KEY_READ)
        .and_then(|k| k.get_value::<String, _>("InstallOutcome"))
        .ok();
    matches!(
        outcome.as_deref().map(str::trim),
        Some("declined" | "skipped")
    )
}

fn has_bound_driver() -> bool {
    let (ver, inf) = driver_meta();
    ver.is_some() || inf.is_some()
}

fn has_compatible_preinstalled_driver(set: HDEVINFO, data: &mut SP_DEVINFO_DATA) -> bool {
    unsafe {
        if SetupDiBuildDriverInfoList(set, Some(data as *mut _), SPDIT_COMPATDRIVER).is_err() {
            return false;
        }
        let mut drv = SP_DRVINFO_DATA_V2_W {
            cbSize: size_of::<SP_DRVINFO_DATA_V2_W>() as u32,
            ..Default::default()
        };
        let found = SetupDiEnumDriverInfoW(
            set,
            Some(data as *const _),
            SPDIT_COMPATDRIVER,
            0,
            &mut drv,
        )
        .is_ok();
        let _ = SetupDiDestroyDriverInfoList(set, Some(data as *const _), SPDIT_COMPATDRIVER);
        found
    }
}

fn bind_single_device_driver(inf: Option<&Path>, reboot: &mut BOOL) -> Result<bool> {
    let (set, mut data) = open()?;
    let preinstalled = has_compatible_preinstalled_driver(*set, &mut data);
    if !preinstalled {
        let Some(inf) = inf else {
            bail!("no preinstalled Root\\MttVDD driver found in Driver Store");
        };
        let r = unsafe {
            SetupCopyOEMInfW(
                &HSTRING::from(inf),
                PCWSTR::null(),
                SPOST_PATH,
                SP_COPY_STYLE(0),
                None,
                None,
                None,
            )
        };
        if let Err(e) = r {
            if declined(&e) {
                return Ok(false);
            }
            return Err(e).context("staging the virtual display driver package");
        }
        ensure!(
            has_compatible_preinstalled_driver(*set, &mut data),
            "staged {}, but Windows still found no compatible driver for {INSTANCE}",
            inf.display()
        );
    }
    let r = unsafe {
        DiInstallDevice(
            None,
            *set,
            &data,
            None,
            DIINSTALLDEVICE_FLAGS(0),
            Some(reboot),
        )
    };
    if let Err(e) = r {
        if declined(&e) {
            return Ok(false);
        }
        return Err(e).context("installing the virtual display driver on Airhand Plus device");
    }
    ensure!(
        has_bound_driver(),
        "virtual display driver installation finished, but no driver was bound to {INSTANCE}"
    );
    Ok(true)
}

pub fn install(inf: &Path) -> Result<Installed> {
    match install_inner(inf) {
        Ok(Installed::Done) => {
            record_install_result("done", None);
            Ok(Installed::Done)
        }
        Ok(Installed::Declined) => {
            record_install_result("declined", None);
            Ok(Installed::Declined)
        }
        Ok(Installed::Skipped) => Ok(Installed::Skipped),
        Err(e) => {
            record_install_result("failed", Some(&format!("{e:#}")));
            Err(e)
        }
    }
}

fn install_inner(inf: &Path) -> Result<Installed> {
    ensure!(can_admin(), "administrator rights are needed");
    ensure!(inf.is_file(), "{} is missing", inf.display());
    let foreign = foreign_device()?;
    let gpu_name = crate::host::gpu::preferred_vdd_gpu_name();
    write_settings(1, &[Mode::default()], gpu_name.as_deref())?;
    if foreign {
        release_vdd_path();
        let created = create_device()?;
        if created
            && let Err(e) = set_enabled(false)
        {
            info!("can't disable the virtual display before installing the driver: {e:#}");
        }
        let mut reboot = BOOL::default();
        if created || !has_bound_driver() {
            match bind_single_device_driver(Some(inf), &mut reboot) {
                Ok(true) => {}
                Ok(false) => {
                    if created {
                        let _ = remove_device();
                    }
                    info!("the user declined the virtual display driver");
                    return Ok(Installed::Declined);
                }
                Err(e) => {
                    if created {
                        let _ = remove_device();
                    }
                    return Err(e);
                }
            }
        }
        if let Err(e) = set_enabled(false) {
            if created {
                let _ = remove_device();
            }
            return Err(e);
        }
        let (record, _) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .create_subkey(RECORD)
            .context("recording the virtual display")?;
        record.set_value("Instance", &INSTANCE)?;
        if reboot.as_bool() {
            warn!("Windows needs a restart to finish installing the virtual display driver");
        }
        info!(
            inf = ?driver_inf(),
            "the virtual display driver is installed alongside an existing Root\\MttVDD device"
        );
        return Ok(Installed::Done);
    }

    clear_saved_vdd_path();
    let dir = settings_dir();
    write_vdd_path_value(&dir.to_string_lossy())?;
    let created = create_device()?;
    if created
        && let Err(e) = set_enabled(false)
    {
        info!("can't disable the virtual display before installing the driver: {e:#}");
    }
    let mut reboot = BOOL::default();
    let r = unsafe {
        UpdateDriverForPlugAndPlayDevicesW(
            None,
            &HSTRING::from(HARDWARE_ID),
            &HSTRING::from(inf),
            UPDATEDRIVERFORPLUGANDPLAYDEVICES_FLAGS(0),
            Some(&mut reboot),
        )
    };
    match r {
        Ok(()) => {}
        Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => {}
        Err(e) => {
            if created {
                let _ = remove_device();
            }
            if declined(&e) {
                info!("the user declined the virtual display driver");
                return Ok(Installed::Declined);
            }
            return Err(e).context("installing the virtual display driver");
        }
    }
    set_enabled(false)?;
    let (record, _) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey(RECORD)
        .context("recording the virtual display")?;
    record.set_value("Instance", &INSTANCE)?;
    if reboot.as_bool() {
        warn!("Windows needs a restart to finish installing the virtual display driver");
    }
    info!(inf = ?driver_inf(), "the virtual display driver is installed");
    Ok(Installed::Done)
}

pub fn install_reuse_only() -> Result<Installed> {
    ensure!(can_admin(), "administrator rights are needed");
    if !recorded() && reuse_opted_out() {
        return Ok(Installed::Skipped);
    }
    if !foreign_device()? {
        return Ok(Installed::Skipped);
    }
    let gpu_name = crate::host::gpu::preferred_vdd_gpu_name();
    write_settings(1, &[Mode::default()], gpu_name.as_deref())?;
    release_vdd_path();
    let created = create_device()?;
    if created
        && let Err(e) = set_enabled(false)
    {
        info!("can't disable the virtual display before adopting the driver: {e:#}");
    }
    let mut reboot = BOOL::default();
    if created || !has_bound_driver() {
        let (set, mut data) = open()?;
        let preinstalled = has_compatible_preinstalled_driver(*set, &mut data);
        drop((set, data));
        if !preinstalled {
            if created {
                let _ = remove_device();
            }
            return Ok(Installed::Skipped);
        }
        match bind_single_device_driver(None, &mut reboot) {
            Ok(true) => {}
            Ok(false) => {
                if created {
                    let _ = remove_device();
                }
                record_install_result("declined", None);
                info!("the user declined the virtual display driver");
                return Ok(Installed::Declined);
            }
            Err(e) => {
                if created {
                    let _ = remove_device();
                }
                return Err(e);
            }
        }
    }
    if let Err(e) = set_enabled(false) {
        if created {
            let _ = remove_device();
        }
        return Err(e);
    }
    let (record, _) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey(RECORD)
        .context("recording the virtual display")?;
    record.set_value("Instance", &INSTANCE)?;
    record_install_result("done", None);
    if reboot.as_bool() {
        warn!("Windows needs a restart to finish adopting the virtual display driver");
    }
    info!(
        inf = ?driver_inf(),
        "adopted an existing Root\\MttVDD driver for Airhand Plus"
    );
    Ok(Installed::Done)
}

pub(super) fn try_adopt_existing_driver() {
    if !cfg!(target_arch = "x86_64") || !can_admin() || recorded() {
        return;
    }
    if reuse_opted_out() {
        return;
    }
    if !foreign_device().unwrap_or(false) {
        return;
    }
    match install_reuse_only() {
        Ok(Installed::Done) => {
            crate::host::drivers::schedule_refresh();
        }
        Ok(_) => {}
        Err(e) => {
            warn!("can't adopt an existing Root\\MttVDD driver: {e:#}");
        }
    }
}

pub(crate) fn probe_facts(service_mode_fallback: bool) -> crate::host::drivers::WinVddFacts {
    let arch_supported = cfg!(target_arch = "x86_64");
    let rec = recorded();
    let foreign_present = foreign_device().unwrap_or(false);
    let node = devnode();
    let (devnode_status, devnode_status_error) = if let Some(n) = node {
        let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS(0), CM_PROB(0));
        let r = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, n, 0) };
        if r == CR_SUCCESS {
            (Some((status.0, problem.0)), None)
        } else {
            (None, Some(format!("CM_Get_DevNode_Status failed ({})", r.0)))
        }
    } else {
        (None, None)
    };
    let (driver_version, driver_inf) = if node.is_some() {
        driver_meta()
    } else {
        (None, None)
    };
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let vdd_path_set = hklm
        .open_subkey_with_flags(DRIVER_KEY, KEY_READ)
        .and_then(|k| k.get_value::<String, _>("VDDPATH"))
        .is_ok_and(|s| !s.trim().is_empty());
    let rec_key = hklm.open_subkey_with_flags(RECORD, KEY_READ).ok();
    let install_outcome = rec_key
        .as_ref()
        .and_then(|k| k.get_value::<String, _>("InstallOutcome").ok())
        .filter(|s| !s.trim().is_empty());
    let install_error = rec_key
        .as_ref()
        .and_then(|k| k.get_value::<String, _>("InstallError").ok())
        .filter(|s| !s.trim().is_empty());
    let rt = super::runtime_state();
    crate::host::drivers::WinVddFacts {
        arch_supported,
        recorded: rec,
        foreign_present,
        devnode_present: node.is_some(),
        devnode_status,
        devnode_status_error,
        driver_version,
        driver_inf,
        vdd_path_set,
        can_control: can_admin(),
        service_mode_fallback,
        active_displays: rt.active_count,
        privacy_active: rt.privacy_on,
        install_outcome,
        install_error,
        runtime_error: rt.last_error,
    }
}

pub fn uninstall() -> Result<()> {
    ensure!(can_admin(), "administrator rights are needed");
    if !recorded() {
        release_vdd_path();
        info!("Airhand Plus didn't install a virtual display driver, nothing to remove");
        return Ok(());
    }
    super::recover();
    release_vdd_path();
    let inf = driver_inf();
    if devnode().is_some() {
        remove_device()?;
    }
    let foreign = foreign_device().unwrap_or(false);
    if !foreign {
        if let Some(inf) = inf {
            let ok = unsafe {
                SetupUninstallOEMInfW(&HSTRING::from(inf.as_str()), SUOI_FORCEDELETE, None)
            };
            if !ok.as_bool() {
                warn!(
                    inf,
                    "can't remove the virtual display driver from the driver store"
                );
            }
        }
    } else if inf.is_some() {
        info!("another Root\\MttVDD device is present; keeping the shared virtual display driver package");
    }
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let dir = settings_dir();
    let ours = dir.to_string_lossy();
    if super::vdd_path::should_delete_vdd_path_on_uninstall(&ours, read_vdd_path().as_deref(), foreign)
        && let Err(e) = delete_vdd_path_key()
    {
        warn!("can't remove VDDPATH: {e:#}");
    }
    if dir.exists()
        && let Err(e) = std::fs::remove_dir_all(&dir)
    {
        warn!("can't remove {}: {e}", dir.display());
    }
    if let Some(parent) = dir.parent() {
        let _ = std::fs::remove_dir(parent);
    }
    match hklm.delete_subkey_all(RECORD) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => bail!("can't delete {RECORD}: {e}"),
        _ => {}
    }
    info!("the virtual display driver is removed");
    Ok(())
}
