use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::status::StatusHub;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DriverInstallState {
    Installed,
    External,
    BuiltIn,
    NotInstalled,
    Unsupported,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DriverRunState {
    Running,
    Standby,
    Stopped,
    Error,
    #[default]
    Unavailable,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverStatus {
    pub name: String,
    pub install_state: DriverInstallState,
    pub run_state: DriverRunState,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub needs_reboot: bool,
    #[serde(default)]
    pub active_count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriversStatus {
    pub virtual_display: DriverStatus,
    pub usbip: DriverStatus,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const DN_STARTED_FLAG: u32 = 0x0000_0008;
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const DN_NEED_RESTART_FLAG: u32 = 0x0000_0100;
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const DN_HAS_PROBLEM_FLAG: u32 = 0x0000_0400;
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const CM_PROB_DISABLED_CODE: u32 = 22;
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const VDD_INSTANCE_ID: &str = r"ROOT\AIRHANDPLUSVIRTUALDISPLAY\0000";

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn describe_cm_problem(code: u32) -> (String, bool) {
    match code {
        1 => ("CM_PROB_NOT_CONFIGURED (Code 1)".into(), false),
        10 => ("CM_PROB_FAILED_START (Code 10)".into(), false),
        14 => ("CM_PROB_NEED_RESTART (Code 14)".into(), true),
        18 => ("CM_PROB_REINSTALL (Code 18)".into(), false),
        21 => ("CM_PROB_WILL_BE_REMOVED (Code 21)".into(), true),
        22 => ("CM_PROB_DISABLED (Code 22)".into(), false),
        28 => ("CM_PROB_FAILED_INSTALL (Code 28)".into(), false),
        29 => ("CM_PROB_HARDWARE_DISABLED (Code 29)".into(), false),
        31 => ("CM_PROB_FAILED_ADD (Code 31)".into(), false),
        32 => ("CM_PROB_DISABLED_SERVICE (Code 32)".into(), false),
        37 => ("CM_PROB_FAILED_DRIVER_ENTRY (Code 37)".into(), false),
        38 => ("CM_PROB_DRIVER_FAILED_PRIOR_UNLOAD (Code 38)".into(), true),
        39 => ("CM_PROB_DRIVER_FAILED_LOAD (Code 39)".into(), false),
        43 => ("CM_PROB_FAILED_POST_START (Code 43)".into(), false),
        45 => ("CM_PROB_PHANTOM (Code 45)".into(), false),
        48 => ("CM_PROB_DRIVER_BLOCKED (Code 48)".into(), false),
        52 => ("CM_PROB_UNSIGNED_DRIVER (Code 52)".into(), false),
        other => (format!("CM_PROB_{other} (Code {other})"), false),
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn format_version(driver_version: &Option<String>, driver_inf: &Option<String>) -> Option<String> {
    let parts: Vec<&str> = [driver_version.as_deref(), driver_inf.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Default)]
pub(crate) struct WinVddFacts {
    pub arch_supported: bool,
    pub recorded: bool,
    pub foreign_present: bool,
    pub devnode_present: bool,
    pub devnode_status: Option<(u32, u32)>,
    pub devnode_status_error: Option<String>,
    pub driver_version: Option<String>,
    pub driver_inf: Option<String>,
    pub vdd_path_set: bool,
    pub can_control: bool,
    pub service_mode_fallback: bool,
    pub active_displays: u32,
    pub privacy_active: bool,
    pub install_outcome: Option<String>,
    pub install_error: Option<String>,
    pub runtime_error: Option<String>,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn classify_windows_vdd(f: &WinVddFacts) -> DriverStatus {
    let version = format_version(&f.driver_version, &f.driver_inf);
    let mut status = DriverStatus {
        name: "MttVDD".into(),
        install_state: DriverInstallState::NotInstalled,
        run_state: DriverRunState::Unavailable,
        version,
        ..DriverStatus::default()
    };

    if !f.arch_supported && !f.recorded && !f.devnode_present {
        status.install_state = DriverInstallState::Unsupported;
        status.run_state = DriverRunState::Unavailable;
        status.error_code = Some("unsupportedArch".into());
        status.error = Some("MttVDD is only supported on Windows x64".into());
        return status;
    }

    if f.recorded {
        if !f.devnode_present {
            status.install_state = DriverInstallState::NotInstalled;
            status.run_state = DriverRunState::Error;
            status.error_code = Some("deviceMissing".into());
            status.error = Some(format!(
                "registry record exists, but PnP device {VDD_INSTANCE_ID} was not found"
            ));
            return status;
        }
        status.install_state = DriverInstallState::Installed;

        if let Some(err) = &f.devnode_status_error {
            status.run_state = DriverRunState::Error;
            status.error_code = Some("queryStatusFailed".into());
            status.error = Some(err.clone());
            return status;
        }

        let mut disabled = false;
        let mut started = false;
        if let Some((flags, prob)) = f.devnode_status {
            let has_problem = flags & DN_HAS_PROBLEM_FLAG != 0;
            disabled = has_problem && prob == CM_PROB_DISABLED_CODE;
            started = flags & DN_STARTED_FLAG != 0;
            let need_restart = flags & DN_NEED_RESTART_FLAG != 0;

            if has_problem && !disabled {
                let (label, prob_reboot) = describe_cm_problem(prob);
                status.run_state = DriverRunState::Error;
                status.needs_reboot = need_restart || prob_reboot;
                status.error_code = Some(label.clone());
                status.error = Some(format!("Windows Device Manager problem: {label}"));
                return status;
            }
            if need_restart {
                status.run_state = DriverRunState::Error;
                status.needs_reboot = true;
                status.error_code = Some("needRestart".into());
                status.error =
                    Some("Windows requires a restart to finish installing or updating MttVDD".into());
                return status;
            }
        }

        if f.driver_inf.is_none() && f.driver_version.is_none() {
            status.run_state = DriverRunState::Error;
            status.error_code = Some("noDriver".into());
            status.error = Some("virtual display device exists without a bound driver".into());
            return status;
        }
        if !f.vdd_path_set && !f.foreign_present {
            status.run_state = DriverRunState::Error;
            status.error_code = Some("vddPathMissing".into());
            status.error = Some(
                r"VDDPATH registry value is missing under HKLM\SOFTWARE\MikeTheTech\VirtualDisplayDriver"
                    .into(),
            );
            return status;
        }
        if !f.can_control && !f.service_mode_fallback {
            status.run_state = DriverRunState::Error;
            status.error_code = Some("needAdmin".into());
            status.error = Some(
                "administrator rights or the Airhand Plus Windows service are required to toggle the virtual display"
                    .into(),
            );
            return status;
        }
        if let Some(rt_err) = &f.runtime_error {
            status.run_state = DriverRunState::Error;
            status.error_code = Some("runtimeError".into());
            status.error = Some(rt_err.clone());
            return status;
        }
        if !disabled && (started || f.active_displays > 0 || f.privacy_active) {
            status.run_state = DriverRunState::Running;
            status.active_count = f.active_displays.max(u32::from(f.privacy_active));
        } else {
            status.run_state = DriverRunState::Standby;
        }
        return status;
    }

    if f.foreign_present {
        status.install_state = DriverInstallState::External;
        status.run_state = DriverRunState::Stopped;
        status.error_code = Some("foreignVdd".into());
        status.error = Some(
            r"another Root\MttVDD device is installed; Airhand Plus skipped installing its own instance"
                .into(),
        );
        return status;
    }

    status.install_state = DriverInstallState::NotInstalled;
    if f.install_outcome.as_deref() == Some("declined") {
        status.run_state = DriverRunState::Error;
        status.error_code = Some("declined".into());
        status.error = f
            .install_error
            .clone()
            .or_else(|| Some("driver installation was declined or blocked by Windows".into()));
    } else if let Some(err) = &f.install_error {
        status.run_state = DriverRunState::Error;
        status.error_code = Some("installFailed".into());
        status.error = Some(err.clone());
    } else {
        status.run_state = DriverRunState::Unavailable;
    }
    status
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Default)]
pub(crate) struct WinUsbipFacts {
    pub os_supported: bool,
    pub recorded: bool,
    pub official_installed: bool,
    pub ude_instances: Vec<String>,
    pub devnode_status: Option<(u32, u32)>,
    pub devnode_status_error: Option<String>,
    pub driver_version: Option<String>,
    pub driver_inf: Option<String>,
    pub filter_service_present: bool,
    pub dock_available: bool,
    pub dock_driver: Option<String>,
    pub dock_problem: Option<String>,
    pub dock_reason: Option<String>,
    pub active_devices: u32,
    pub install_outcome: Option<String>,
    pub install_error: Option<String>,
    pub runtime_error: Option<String>,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn classify_windows_usbip(f: &WinUsbipFacts) -> DriverStatus {
    let version = format_version(&f.driver_version, &f.driver_inf);
    let mut install_state = if f.recorded {
        DriverInstallState::Installed
    } else if f.official_installed || !f.ude_instances.is_empty() || f.dock_available {
        DriverInstallState::External
    } else if !f.os_supported {
        DriverInstallState::Unsupported
    } else {
        DriverInstallState::NotInstalled
    };

    let mut status = DriverStatus {
        name: "usbip-win2".into(),
        install_state,
        run_state: DriverRunState::Unavailable,
        version,
        ..DriverStatus::default()
    };

    if install_state == DriverInstallState::Unsupported {
        status.run_state = DriverRunState::Unavailable;
        status.error_code = Some("unsupportedOs".into());
        status.error = Some("usbip-win2 requires Windows 10 1903+ x64".into());
        return status;
    }

    if install_state == DriverInstallState::NotInstalled {
        if f.install_outcome.as_deref() == Some("declined") {
            status.run_state = DriverRunState::Error;
            status.error_code = Some("declined".into());
            status.error = f
                .install_error
                .clone()
                .or_else(|| Some("driver installation was declined or blocked by Windows".into()));
        } else if let Some(err) = &f.install_error {
            status.run_state = DriverRunState::Error;
            status.error_code = Some("installFailed".into());
            status.error = Some(err.clone());
        } else {
            status.run_state = DriverRunState::Unavailable;
        }
        return status;
    }

    if f.recorded && f.ude_instances.is_empty() && !f.dock_available {
        install_state = DriverInstallState::NotInstalled;
        status.install_state = install_state;
        status.run_state = DriverRunState::Error;
        status.error_code = Some("deviceMissing".into());
        status.error =
            Some(r"registry record exists, but ROOT\USBIP_WIN2\UDE device was not found".into());
        return status;
    }

    if let Some((flags, prob)) = f.devnode_status {
        let has_problem = flags & DN_HAS_PROBLEM_FLAG != 0;
        let disabled = has_problem && prob == CM_PROB_DISABLED_CODE;
        let need_restart = flags & DN_NEED_RESTART_FLAG != 0;

        if has_problem && disabled {
            status.run_state = DriverRunState::Stopped;
            status.error_code = Some("CM_PROB_DISABLED (Code 22)".into());
            status.error =
                Some("usbip-win2 virtual host controller is disabled in Device Manager".into());
            return status;
        }
        if has_problem {
            let (label, prob_reboot) = describe_cm_problem(prob);
            status.run_state = DriverRunState::Error;
            status.needs_reboot = need_restart || prob_reboot;
            status.error_code = Some(label.clone());
            status.error = Some(match &f.dock_problem {
                Some(p) if !p.is_empty() => {
                    format!("Windows Device Manager problem: {label} ({p})")
                }
                _ => format!("Windows Device Manager problem: {label}"),
            });
            return status;
        }
        if need_restart {
            status.run_state = DriverRunState::Error;
            status.needs_reboot = true;
            status.error_code = Some("needRestart".into());
            status.error =
                Some("Windows requires a restart to finish installing or updating usbip-win2".into());
            return status;
        }
    }

    if !f.dock_available {
        status.run_state = DriverRunState::Error;
        status.error_code = Some(
            match f.dock_reason.as_deref() {
                Some("driverIncompatible") => "driverIncompatible",
                Some("permissionDenied") => "permissionDenied",
                _ => "interfaceUnavailable",
            }
            .into(),
        );
        status.error = f
            .dock_problem
            .clone()
            .or_else(|| f.devnode_status_error.clone())
            .or_else(|| Some("usbip-win2 host controller interface is unavailable".into()));
        return status;
    }

    if f.recorded && !f.filter_service_present {
        status.run_state = DriverRunState::Error;
        status.error_code = Some("filterMissing".into());
        status.detail = f.dock_driver.clone();
        status.error = Some(
            "usbip2_ude is running, but usbip2_filter upper filter driver is not installed".into(),
        );
        return status;
    }

    if let Some(rt_err) = &f.runtime_error {
        status.run_state = DriverRunState::Error;
        status.error_code = Some("runtimeError".into());
        status.detail = f.dock_driver.clone();
        status.active_count = f.active_devices;
        status.error = Some(rt_err.clone());
        return status;
    }

    status.run_state = DriverRunState::Running;
    status.detail = f.dock_driver.clone();
    status.active_count = f.active_devices;
    status
}

#[cfg(windows)]
pub fn snapshot(service_mode_fallback: bool) -> DriversStatus {
    DriversStatus {
        virtual_display: classify_windows_vdd(&super::virtual_display::device::probe_facts(
            service_mode_fallback,
        )),
        usbip: classify_windows_usbip(&super::usbip::probe_facts()),
    }
}

#[cfg(target_os = "macos")]
pub fn snapshot(_service_mode_fallback: bool) -> DriversStatus {
    let virtual_display = if !super::virtual_display::mac_usable() {
        DriverStatus {
            name: "CGVirtualDisplay".into(),
            install_state: DriverInstallState::Unsupported,
            run_state: DriverRunState::Unavailable,
            error_code: Some("unsupportedOs".into()),
            error: Some("CGVirtualDisplay is unavailable on this macOS version".into()),
            ..DriverStatus::default()
        }
    } else {
        let rt = super::virtual_display::runtime_state();
        let (run_state, error_code, error, active_count) = if let Some(err) = rt.last_error {
            (DriverRunState::Error, Some("runtimeError".into()), Some(err), 0)
        } else if rt.active_count > 0 || rt.privacy_on {
            (
                DriverRunState::Running,
                None,
                None,
                rt.active_count.max(u32::from(rt.privacy_on)),
            )
        } else {
            (DriverRunState::Standby, None, None, 0)
        };
        DriverStatus {
            name: "CGVirtualDisplay".into(),
            install_state: DriverInstallState::BuiltIn,
            run_state,
            version: Some("macOS".into()),
            detail: None,
            error_code,
            error,
            needs_reboot: false,
            active_count,
        }
    };

    let usbip = DriverStatus {
        name: "USB/IP".into(),
        install_state: DriverInstallState::Unsupported,
        run_state: DriverRunState::Unavailable,
        ..DriverStatus::default()
    };

    DriversStatus {
        virtual_display,
        usbip,
    }
}

#[cfg(target_os = "linux")]
pub fn snapshot(_service_mode_fallback: bool) -> DriversStatus {
    use airhand_dock::{BackendKind, Dock, ErrorKind};

    let virtual_display = DriverStatus {
        name: "Virtual Display".into(),
        install_state: DriverInstallState::Unsupported,
        run_state: DriverRunState::Unavailable,
        ..DriverStatus::default()
    };

    let s = Dock::status(BackendKind::VhciHcd);
    let active = super::dock::active_devices();
    let rt_err = super::dock::last_error();
    let usbip = if s.available {
        if let Some(err) = rt_err {
            DriverStatus {
                name: "vhci-hcd".into(),
                install_state: DriverInstallState::Installed,
                run_state: DriverRunState::Error,
                detail: s.driver,
                error_code: Some("runtimeError".into()),
                error: Some(err),
                active_count: active,
                ..DriverStatus::default()
            }
        } else {
            DriverStatus {
                name: "vhci-hcd".into(),
                install_state: DriverInstallState::Installed,
                run_state: DriverRunState::Running,
                detail: s.driver,
                active_count: active,
                ..DriverStatus::default()
            }
        }
    } else if s.reason == Some(ErrorKind::PermissionDenied) {
        DriverStatus {
            name: "vhci-hcd".into(),
            install_state: DriverInstallState::Installed,
            run_state: DriverRunState::Error,
            detail: s.driver,
            error_code: Some("permissionDenied".into()),
            error: s.problem,
            ..DriverStatus::default()
        }
    } else {
        DriverStatus {
            name: "vhci-hcd".into(),
            install_state: DriverInstallState::NotInstalled,
            run_state: DriverRunState::Stopped,
            error_code: Some("moduleNotLoaded".into()),
            error: s.problem,
            ..DriverStatus::default()
        }
    };

    DriversStatus {
        virtual_display,
        usbip,
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn snapshot(_service_mode_fallback: bool) -> DriversStatus {
    DriversStatus {
        virtual_display: DriverStatus {
            name: "Virtual Display".into(),
            install_state: DriverInstallState::Unsupported,
            run_state: DriverRunState::Unavailable,
            ..DriverStatus::default()
        },
        usbip: DriverStatus {
            name: "USB/IP".into(),
            install_state: DriverInstallState::Unsupported,
            run_state: DriverRunState::Unavailable,
            ..DriverStatus::default()
        },
    }
}

static HUB: Mutex<Option<StatusHub>> = Mutex::new(None);
static LOCAL_CACHE: Mutex<Option<DriversStatus>> = Mutex::new(None);
static REFRESH_PENDING: AtomicBool = AtomicBool::new(false);

pub fn init(hub: &StatusHub) {
    *HUB.lock().unwrap_or_else(|e| e.into_inner()) = Some(hub.clone());
    let hub = hub.clone();
    let _ = std::thread::Builder::new()
        .name("airhand-driver-probe".into())
        .spawn(move || {
            refresh(&hub);
        });
}

pub fn refresh(hub: &StatusHub) -> DriversStatus {
    let st = snapshot(false);
    *LOCAL_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some(st.clone());
    hub.send_if_modified(|s| {
        let next = Some(st.clone());
        let changed = s.host.drivers != next;
        s.host.drivers = next;
        changed
    });
    st
}

#[cfg_attr(not(any(windows, target_os = "macos", target_os = "linux")), allow(dead_code))]
pub fn schedule_refresh() {
    let hub = HUB.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(hub) = hub else {
        return;
    };
    if REFRESH_PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("airhand-driver-refresh".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            REFRESH_PENDING.store(false, Ordering::Release);
            refresh(&hub);
        });
    if spawned.is_err() {
        REFRESH_PENDING.store(false, Ordering::Release);
    }
}

pub fn cached() -> Option<DriversStatus> {
    LOCAL_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn refresh_local_cache(service_mode_fallback: bool) -> DriversStatus {
    let st = snapshot(service_mode_fallback);
    *LOCAL_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some(st.clone());
    st
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy_vdd_facts() -> WinVddFacts {
        WinVddFacts {
            arch_supported: true,
            recorded: true,
            devnode_present: true,
            devnode_status: Some((DN_HAS_PROBLEM_FLAG, CM_PROB_DISABLED_CODE)),
            driver_version: Some("25.7.23".into()),
            driver_inf: Some("oem12.inf".into()),
            vdd_path_set: true,
            can_control: true,
            ..WinVddFacts::default()
        }
    }

    fn healthy_usbip_facts() -> WinUsbipFacts {
        WinUsbipFacts {
            os_supported: true,
            recorded: true,
            ude_instances: vec![r"ROOT\USBIP_WIN2\UDE\0000".into()],
            devnode_status: Some((DN_STARTED_FLAG, 0)),
            driver_version: Some("12.1.30.403".into()),
            driver_inf: Some("oem22.inf".into()),
            filter_service_present: true,
            dock_available: true,
            dock_driver: Some("usbip-win2 (0.9.8.1 request layout)".into()),
            ..WinUsbipFacts::default()
        }
    }

    #[test]
    fn describes_cm_problem_codes_and_reboot_flags() {
        assert_eq!(
            describe_cm_problem(14),
            ("CM_PROB_NEED_RESTART (Code 14)".into(), true)
        );
        assert_eq!(
            describe_cm_problem(21),
            ("CM_PROB_WILL_BE_REMOVED (Code 21)".into(), true)
        );
        assert_eq!(
            describe_cm_problem(38),
            ("CM_PROB_DRIVER_FAILED_PRIOR_UNLOAD (Code 38)".into(), true)
        );
        assert_eq!(
            describe_cm_problem(22),
            ("CM_PROB_DISABLED (Code 22)".into(), false)
        );
        assert_eq!(
            describe_cm_problem(52),
            ("CM_PROB_UNSIGNED_DRIVER (Code 52)".into(), false)
        );
        assert_eq!(
            describe_cm_problem(999),
            ("CM_PROB_999 (Code 999)".into(), false)
        );
    }

    #[test]
    fn vdd_standby_when_idle_disabled_is_healthy() {
        let st = classify_windows_vdd(&healthy_vdd_facts());
        assert_eq!(st.install_state, DriverInstallState::Installed);
        assert_eq!(st.run_state, DriverRunState::Standby);
        assert_eq!(st.version.as_deref(), Some("25.7.23 · oem12.inf"));
        assert_eq!(st.error, None);
        assert_eq!(st.error_code, None);
        assert!(!st.needs_reboot);
    }

    #[test]
    fn vdd_running_when_started_or_active_displays() {
        let mut f = healthy_vdd_facts();
        f.devnode_status = Some((DN_STARTED_FLAG, 0));
        f.active_displays = 2;
        let st = classify_windows_vdd(&f);
        assert_eq!(st.install_state, DriverInstallState::Installed);
        assert_eq!(st.run_state, DriverRunState::Running);
        assert_eq!(st.active_count, 2);

        let mut f2 = healthy_vdd_facts();
        f2.devnode_status = Some((0, 0));
        f2.privacy_active = true;
        let st2 = classify_windows_vdd(&f2);
        assert_eq!(st2.run_state, DriverRunState::Running);
        assert_eq!(st2.active_count, 1);
    }

    #[test]
    fn vdd_error_and_install_branches() {
        let mut f = WinVddFacts {
            arch_supported: false,
            ..WinVddFacts::default()
        };
        let st = classify_windows_vdd(&f);
        assert_eq!(st.install_state, DriverInstallState::Unsupported);
        assert_eq!(st.run_state, DriverRunState::Unavailable);
        assert_eq!(st.error_code.as_deref(), Some("unsupportedArch"));

        f = WinVddFacts {
            arch_supported: true,
            recorded: true,
            devnode_present: false,
            ..WinVddFacts::default()
        };
        let st = classify_windows_vdd(&f);
        assert_eq!(st.install_state, DriverInstallState::NotInstalled);
        assert_eq!(st.run_state, DriverRunState::Error);
        assert_eq!(st.error_code.as_deref(), Some("deviceMissing"));

        let mut pnp = healthy_vdd_facts();
        pnp.devnode_status = Some((DN_HAS_PROBLEM_FLAG | DN_NEED_RESTART_FLAG, 43));
        let st = classify_windows_vdd(&pnp);
        assert_eq!(st.run_state, DriverRunState::Error);
        assert_eq!(st.error_code.as_deref(), Some("CM_PROB_FAILED_POST_START (Code 43)"));
        assert!(st.needs_reboot);

        let mut restart = healthy_vdd_facts();
        restart.devnode_status = Some((DN_NEED_RESTART_FLAG, 0));
        let st = classify_windows_vdd(&restart);
        assert_eq!(st.run_state, DriverRunState::Error);
        assert_eq!(st.error_code.as_deref(), Some("needRestart"));
        assert!(st.needs_reboot);

        let mut no_drv = healthy_vdd_facts();
        no_drv.driver_version = None;
        no_drv.driver_inf = None;
        assert_eq!(classify_windows_vdd(&no_drv).error_code.as_deref(), Some("noDriver"));

        let mut no_path = healthy_vdd_facts();
        no_path.vdd_path_set = false;
        assert_eq!(classify_windows_vdd(&no_path).error_code.as_deref(), Some("vddPathMissing"));

        let mut no_admin = healthy_vdd_facts();
        no_admin.can_control = false;
        assert_eq!(classify_windows_vdd(&no_admin).error_code.as_deref(), Some("needAdmin"));

        no_admin.service_mode_fallback = true;
        assert_eq!(classify_windows_vdd(&no_admin).run_state, DriverRunState::Standby);

        let mut rt = healthy_vdd_facts();
        rt.runtime_error = Some("the virtual display didn't show up".into());
        let st = classify_windows_vdd(&rt);
        assert_eq!(st.run_state, DriverRunState::Error);
        assert_eq!(st.error_code.as_deref(), Some("runtimeError"));

        let foreign = WinVddFacts {
            arch_supported: true,
            foreign_present: true,
            ..WinVddFacts::default()
        };
        let st = classify_windows_vdd(&foreign);
        assert_eq!(st.install_state, DriverInstallState::External);
        assert_eq!(st.run_state, DriverRunState::Stopped);
        assert_eq!(st.error_code.as_deref(), Some("foreignVdd"));

        let declined = WinVddFacts {
            arch_supported: true,
            install_outcome: Some("declined".into()),
            ..WinVddFacts::default()
        };
        assert_eq!(classify_windows_vdd(&declined).error_code.as_deref(), Some("declined"));

        let failed = WinVddFacts {
            arch_supported: true,
            install_outcome: Some("failed".into()),
            install_error: Some("access denied".into()),
            ..WinVddFacts::default()
        };
        let st = classify_windows_vdd(&failed);
        assert_eq!(st.error_code.as_deref(), Some("installFailed"));
        assert_eq!(st.error.as_deref(), Some("access denied"));

        let clean_none = WinVddFacts {
            arch_supported: true,
            ..WinVddFacts::default()
        };
        let st = classify_windows_vdd(&clean_none);
        assert_eq!(st.install_state, DriverInstallState::NotInstalled);
        assert_eq!(st.run_state, DriverRunState::Unavailable);

        let mut coexist_standby = healthy_vdd_facts();
        coexist_standby.foreign_present = true;
        coexist_standby.vdd_path_set = false;
        let st = classify_windows_vdd(&coexist_standby);
        assert_eq!(st.install_state, DriverInstallState::Installed);
        assert_eq!(st.run_state, DriverRunState::Standby);
        assert_eq!(st.error_code, None);

        let mut coexist_running = healthy_vdd_facts();
        coexist_running.foreign_present = true;
        coexist_running.vdd_path_set = false;
        coexist_running.devnode_status = Some((DN_STARTED_FLAG, 0));
        coexist_running.active_displays = 1;
        let st = classify_windows_vdd(&coexist_running);
        assert_eq!(st.install_state, DriverInstallState::Installed);
        assert_eq!(st.run_state, DriverRunState::Running);
        assert_eq!(st.active_count, 1);
        assert_eq!(st.error_code, None);
    }

    #[test]
    fn usbip_classification_covers_all_states() {
        let mut f = healthy_usbip_facts();
        f.active_devices = 2;
        let st = classify_windows_usbip(&f);
        assert_eq!(st.install_state, DriverInstallState::Installed);
        assert_eq!(st.run_state, DriverRunState::Running);
        assert_eq!(st.active_count, 2);
        assert_eq!(st.version.as_deref(), Some("12.1.30.403 · oem22.inf"));

        let ext = WinUsbipFacts {
            os_supported: true,
            official_installed: true,
            dock_available: true,
            filter_service_present: false,
            dock_driver: Some("usbip-win2 (0.9.8.1 request layout)".into()),
            ..WinUsbipFacts::default()
        };
        let st = classify_windows_usbip(&ext);
        assert_eq!(st.install_state, DriverInstallState::External);
        assert_eq!(st.run_state, DriverRunState::Running);

        let unsup = WinUsbipFacts::default();
        let st = classify_windows_usbip(&unsup);
        assert_eq!(st.install_state, DriverInstallState::Unsupported);
        assert_eq!(st.error_code.as_deref(), Some("unsupportedOs"));

        let missing = WinUsbipFacts {
            os_supported: true,
            recorded: true,
            ..WinUsbipFacts::default()
        };
        let st = classify_windows_usbip(&missing);
        assert_eq!(st.install_state, DriverInstallState::NotInstalled);
        assert_eq!(st.run_state, DriverRunState::Error);
        assert_eq!(st.error_code.as_deref(), Some("deviceMissing"));

        let mut disabled = healthy_usbip_facts();
        disabled.devnode_status = Some((DN_HAS_PROBLEM_FLAG, CM_PROB_DISABLED_CODE));
        disabled.dock_available = false;
        let st = classify_windows_usbip(&disabled);
        assert_eq!(st.run_state, DriverRunState::Stopped);
        assert_eq!(st.error_code.as_deref(), Some("CM_PROB_DISABLED (Code 22)"));

        let mut prob = healthy_usbip_facts();
        prob.devnode_status = Some((DN_HAS_PROBLEM_FLAG, 52));
        prob.dock_available = false;
        prob.dock_problem = Some("interface missing".into());
        let st = classify_windows_usbip(&prob);
        assert_eq!(st.run_state, DriverRunState::Error);
        assert_eq!(st.error_code.as_deref(), Some("CM_PROB_UNSIGNED_DRIVER (Code 52)"));

        let mut incompat = healthy_usbip_facts();
        incompat.dock_available = false;
        incompat.dock_reason = Some("driverIncompatible".into());
        incompat.dock_problem = Some("unknown layout".into());
        assert_eq!(
            classify_windows_usbip(&incompat).error_code.as_deref(),
            Some("driverIncompatible")
        );

        let mut no_filter = healthy_usbip_facts();
        no_filter.filter_service_present = false;
        assert_eq!(
            classify_windows_usbip(&no_filter).error_code.as_deref(),
            Some("filterMissing")
        );

        let mut rt = healthy_usbip_facts();
        rt.runtime_error = Some("cannot attach gamepad".into());
        assert_eq!(
            classify_windows_usbip(&rt).error_code.as_deref(),
            Some("runtimeError")
        );
    }
}
