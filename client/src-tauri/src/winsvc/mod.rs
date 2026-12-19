mod agent;
pub mod clip;
pub mod ipc;
mod service;

static AGENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn is_agent() -> bool {
    AGENT.load(std::sync::atomic::Ordering::Relaxed)
}

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tracing::{info, warn};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_SERVICE_ALREADY_RUNNING,
    ERROR_SERVICE_CANNOT_ACCEPT_CTRL,
    ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_MARKED_FOR_DELETE, ERROR_SERVICE_NOT_ACTIVE,
    HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, ENUM_SERVICE_TYPE, OpenSCManagerW, OpenServiceW,
    QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatus, SC_ACTION, SC_ACTION_RESTART,
    SC_HANDLE, SC_MANAGER_ALL_ACCESS, SC_MANAGER_CONNECT, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS,
    SERVICE_CONTROL_STOP, SERVICE_DEMAND_START, SERVICE_DESCRIPTIONW, SERVICE_ERROR,
    SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_START_PENDING,
    SERVICE_START_TYPE, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED,
    SERVICE_WIN32_OWN_PROCESS, SetServiceObjectSecurity, StartServiceW,
};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcessId, INFINITE, OpenEventW, OpenProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, ResetEvent,
    SetEvent, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

pub const SERVICE_NAME: &str = "AirhandPlus";
const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_APPROVED_KEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const QUIT_EVENT: &str = r"Local\AirhandPlus.Quit";
const SERVICE_SDDL: &str = "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWRPWPLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)";
const DELETE: u32 = 0x0001_0000;

const INSTALLER_ENV: [&str; 2] = ["AIRHAND_PLUS_UPGRADE", "AIRHAND_PLUS_INSTALLER_VERSION"];

pub fn forget_installer_env() {
    for name in INSTALLER_ENV {
        // SAFETY: 在 run() 的最开头调用，此时只有主线程
        unsafe { std::env::remove_var(name) };
    }
}

pub fn cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first()?.as_str();
    let result = match first {
        "--service" => return Some(service::run()),
        "--agent" => {
            AGENT.store(true, std::sync::atomic::Ordering::Relaxed);
            return Some(agent::run(&args[1..]));
        }
        "--install" => {
            init_console_logging();
            install()
        }
        "--stop" => {
            init_console_logging();
            stop_for_upgrade()
        }
        "--uninstall" => {
            init_console_logging();
            uninstall()
        }
        "--install-vdd" => {
            init_console_logging();
            let reuse_only = args.get(1).is_some_and(|a| a == "--reuse-only");
            return Some(install_vdd(reuse_only));
        }
        "--uninstall-vdd" => {
            init_console_logging();
            crate::host::virtual_display::device::uninstall()
        }
        "--install-usbip" => {
            init_console_logging();
            return Some(install_usbip());
        }
        "--uninstall-usbip" => {
            init_console_logging();
            crate::host::usbip::uninstall()
        }
        "--terminal" => {
            init_debug_logging();
            return Some(crate::host::terminal::helper::helper_main(&args[1..]));
        }
        "--capture-window" => {
            init_debug_logging();
            crate::enable_dpi_awareness();
            return Some(crate::host::capture::window::helper_main(&args[1..]));
        }
        _ => return None,
    };
    Some(match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{first} failed: {e:#}");
            1
        }
    })
}

fn init_console_logging() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("info")
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

fn init_debug_logging() {
    struct DebugOut(Vec<u8>);
    impl std::io::Write for DebugOut {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Drop for DebugOut {
        fn drop(&mut self) {
            if self.0.is_empty() {
                return;
            }
            let text = format!("Airhand Plus: {}", String::from_utf8_lossy(&self.0));
            unsafe {
                windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(&HSTRING::from(text))
            };
        }
    }
    let filter = tracing_subscriber::EnvFilter::try_from_env("AIRHAND_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,quinn=warn,quinn_proto=warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(|| DebugOut(Vec::new()))
        .with_ansi(false)
        .without_time()
        .try_init();
}

struct Sc(SC_HANDLE);

impl Drop for Sc {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn open_scm(access: u32) -> Result<Sc> {
    Ok(Sc(unsafe {
        OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access)
    }
    .context("OpenSCManager")?))
}

fn open_service(access: u32) -> Result<Option<Sc>> {
    let scm = open_scm(SC_MANAGER_CONNECT)?;
    match unsafe { OpenServiceW(scm.0, &HSTRING::from(SERVICE_NAME), access) } {
        Ok(h) => Ok(Some(Sc(h))),
        Err(e)
            if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult()
                || e.code() == ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult() =>
        {
            Ok(None)
        }
        Err(e) => Err(e).context("OpenService"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Missing,
    Stopped,
    Starting,
    Running,
    Stopping,
}

pub fn state() -> State {
    let Ok(Some(svc)) = open_service(SERVICE_QUERY_STATUS) else {
        return State::Missing;
    };
    let mut st = SERVICE_STATUS::default();
    if unsafe { QueryServiceStatus(svc.0, &mut st) }.is_err() {
        return State::Missing;
    }
    match st.dwCurrentState {
        SERVICE_RUNNING => State::Running,
        SERVICE_START_PENDING => State::Starting,
        SERVICE_STOP_PENDING => State::Stopping,
        SERVICE_STOPPED => State::Stopped,
        _ => State::Running,
    }
}

fn service_exe(svc: &Sc) -> Result<PathBuf> {
    unsafe {
        let mut needed = 0u32;
        match QueryServiceConfigW(svc.0, None, 0, &mut needed) {
            Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {}
            Err(e) => return Err(e).context("QueryServiceConfig"),
            Ok(()) => {}
        }
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        let cfg = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
        QueryServiceConfigW(svc.0, Some(cfg), (buf.len() * 8) as u32, &mut needed)
            .context("QueryServiceConfig")?;
        let cmd = (*cfg).lpBinaryPathName.to_string()?;
        Ok(PathBuf::from(command_exe(&cmd)))
    }
}

fn command_exe(cmd: &str) -> &str {
    let cmd = cmd.trim();
    match cmd.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest),
        None => cmd.split(" --").next().unwrap_or(cmd).trim(),
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
        _ => false,
    }
}

pub fn installed_here() -> bool {
    let check = || -> Result<bool> {
        let Some(svc) = open_service(SERVICE_QUERY_CONFIG)? else {
            return Ok(false);
        };
        Ok(same_file(&service_exe(&svc)?, &std::env::current_exe()?))
    };
    check().unwrap_or_else(|e| {
        warn!("can't check the Airhand Plus service: {e:#}");
        false
    })
}

fn service_is_mine() -> Result<bool> {
    let Some(svc) = open_service(SERVICE_QUERY_CONFIG)? else {
        return Ok(false);
    };
    let exe = service_exe(&svc)?;
    Ok(!exe.exists() || same_file(&exe, &std::env::current_exe()?))
}

pub fn start() -> Result<()> {
    if QUITTING.load(std::sync::atomic::Ordering::Acquire) {
        return Ok(());
    }
    let svc = open_service(SERVICE_START)?.context("the Airhand Plus service isn't installed")?;
    match unsafe { StartServiceW(svc.0, None) } {
        Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Ok(()),
        r => r.context("StartService"),
    }
}

pub fn stop() -> Result<()> {
    let Some(svc) = open_service(SERVICE_STOP)? else {
        return Ok(());
    };
    let mut st = SERVICE_STATUS::default();
    match unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) } {
        Err(e) if e.code() == ERROR_SERVICE_NOT_ACTIVE.to_hresult() => Ok(()),
        r => r.context("ControlService(STOP)"),
    }
}

/// Stop the service before closing the tray. Keep the app alive when the stop cannot be confirmed.
pub fn quit(on_stopped: impl FnOnce() + Send + 'static) {
    if QUITTING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let Some(svc) = open_service(SERVICE_STOP | SERVICE_QUERY_STATUS)? else {
                return Ok(());
            };
            stop_and_wait(&svc, Duration::from_secs(15))
        })();
        if let Err(e) = result {
            warn!("can't confirm that the Airhand Plus service stopped: {e:#}");
            use windows::Win32::UI::WindowsAndMessaging::{
                MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
            };
            let text = HSTRING::from(format!(
                "Couldn't confirm that the Airhand Plus service stopped. This computer may still be controlled remotely. Try quitting again or stop Airhand Plus in Windows Services.\n\n{e:#}"
            ));
            unsafe {
                MessageBoxW(None, &text, w!("Airhand Plus"), MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
            }
            QUITTING.store(false, std::sync::atomic::Ordering::Release);
        } else {
            on_stopped();
        }
    });
}

fn stop_and_wait(svc: &Sc, timeout: Duration) -> Result<()> {
    let mut st = SERVICE_STATUS::default();
    let mut requested = false;
    let deadline = Instant::now() + timeout;
    loop {
        unsafe { QueryServiceStatus(svc.0, &mut st) }.context("QueryServiceStatus")?;
        match st.dwCurrentState {
            SERVICE_STOPPED => return Ok(()),
            SERVICE_START_PENDING | SERVICE_STOP_PENDING => {}
            _ if !requested => {
                match unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) } {
                    Ok(()) => requested = true,
                    Err(e)
                        if e.code() == ERROR_SERVICE_NOT_ACTIVE.to_hresult()
                            || e.code() == ERROR_SERVICE_CANNOT_ACCEPT_CTRL.to_hresult() => {}
                    Err(e) => return Err(e).context("ControlService(STOP)"),
                }
            }
            _ => {}
        }
        anyhow::ensure!(Instant::now() < deadline, "the service didn't stop in time");
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn apply_autostart(on: bool) -> Result<()> {
    let svc = open_service(SERVICE_CHANGE_CONFIG)?
        .context("the Airhand Plus service isn't installed")?;
    let start_type = if on {
        SERVICE_AUTO_START
    } else {
        SERVICE_DEMAND_START
    };
    unsafe {
        ChangeServiceConfigW(
            svc.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            start_type,
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }
    .context("ChangeServiceConfig")?;
    set_run_key(on)
}

pub fn choose_autostart(on: bool) -> Result<()> {
    apply_autostart(on)?;
    if on && let Err(e) = forget_startup_disabled(HKEY_LOCAL_MACHINE) {
        warn!("{e:#}");
    }
    Ok(())
}

fn forget_startup_disabled(root: HKEY) -> Result<()> {
    let r = unsafe {
        RegDeleteKeyValueW(
            root,
            &HSTRING::from(STARTUP_APPROVED_KEY),
            &HSTRING::from(SERVICE_NAME),
        )
    };
    if r.is_err() && r != windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
        r.ok()
            .context("can't delete the Task Manager startup record")?;
    }
    Ok(())
}

/// 登录时启动托盘（所有用户）：只在托盘里，不打开主窗口（[`crate::BACKGROUND_ARG`]）
fn set_run_key(on: bool) -> Result<()> {
    let key = HSTRING::from(RUN_KEY);
    let name = HSTRING::from(SERVICE_NAME);
    unsafe {
        if on {
            let exe = std::env::current_exe()?;
            let value: Vec<u16> = format!("\"{}\" {}", exe.display(), crate::BACKGROUND_ARG)
                .encode_utf16()
                .chain([0])
                .collect();
            RegSetKeyValueW(
                HKEY_LOCAL_MACHINE,
                &key,
                &name,
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                (value.len() * 2) as u32,
            )
            .ok()
            .context("can't write the Run key")?;
        } else {
            let r = RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, &key, &name);
            if r.is_err() && r != windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
                r.ok().context("can't delete the Run key")?;
            }
        }
    }
    Ok(())
}

fn install() -> Result<()> {
    let exe = std::env::current_exe()?;
    let bin = HSTRING::from(format!("\"{}\" --service", exe.display()));
    let display = HSTRING::from("Airhand Plus");
    crate::config::ensure_file().context("can't create config.toml")?;
    let autostart = crate::config::settings().autostart;
    let start_type: SERVICE_START_TYPE = if autostart {
        SERVICE_AUTO_START
    } else {
        SERVICE_DEMAND_START
    };

    let scm = open_scm(SC_MANAGER_ALL_ACCESS)?;
    let name = HSTRING::from(SERVICE_NAME);
    let svc = unsafe {
        match OpenServiceW(scm.0, &name, SERVICE_ALL_ACCESS) {
            Ok(h) => {
                let svc = Sc(h);
                ChangeServiceConfigW(
                    svc.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    start_type,
                    SERVICE_ERROR_NORMAL,
                    &bin,
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    w!("LocalSystem"),
                    PCWSTR::null(),
                    &display,
                )
                .context("ChangeServiceConfig")?;
                svc
            }
            Err(_) => Sc(CreateServiceW(
                scm.0,
                &name,
                &display,
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                start_type,
                SERVICE_ERROR_NORMAL,
                &bin,
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            )
            .context("CreateService")?),
        }
    };

    unsafe {
        let mut desc: Vec<u16> = "Airhand Plus remote desktop host: lets this computer be controlled remotely, including the sign-in screen and UAC prompts."
            .encode_utf16()
            .chain([0])
            .collect();
        let d = SERVICE_DESCRIPTIONW {
            lpDescription: PWSTR(desc.as_mut_ptr()),
        };
        ChangeServiceConfig2W(svc.0, SERVICE_CONFIG_DESCRIPTION, Some(&d as *const _ as _))
            .context("ChangeServiceConfig2(DESCRIPTION)")?;

        let mut actions = [SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 5000,
        }; 3];
        let fa = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 24 * 3600,
            lpRebootMsg: PWSTR::null(),
            lpCommand: PWSTR::null(),
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
        };
        ChangeServiceConfig2W(
            svc.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            Some(&fa as *const _ as _),
        )
        .context("ChangeServiceConfig2(FAILURE_ACTIONS)")?;

        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(SERVICE_SDDL),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .context("ConvertStringSecurityDescriptorToSecurityDescriptor")?;
        let r = SetServiceObjectSecurity(svc.0, DACL_SECURITY_INFORMATION, sd);
        LocalFree(Some(HLOCAL(sd.0)));
        r.context("SetServiceObjectSecurity")?;
    }

    set_run_key(autostart)?;
    if autostart {
        match unsafe { StartServiceW(svc.0, None) } {
            Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => {}
            r => r.context("StartService")?,
        }
    }
    info!(
        "the Airhand Plus service is installed ({}, autostart {})",
        exe.display(),
        if autostart { "on" } else { "off" }
    );
    Ok(())
}

fn install_vdd(reuse_only: bool) -> i32 {
    use crate::host::virtual_display::device::{Installed, install, install_reuse_only};
    let res = if reuse_only {
        install_reuse_only()
    } else {
        let inf = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join("vdd").join("MttVDD.inf")));
        let Some(inf) = inf else {
            eprintln!("--install-vdd failed: can't find the installation directory");
            return 1;
        };
        install(&inf)
    };
    match res {
        Ok(Installed::Done) => 0,
        Ok(Installed::Declined) => 2,
        Ok(Installed::Skipped) => 4,
        Err(e) => {
            eprintln!("--install-vdd failed: {e:#}");
            1
        }
    }
}

fn install_usbip() -> i32 {
    use crate::host::usbip::{Installed, install};
    let dir = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("usbip")));
    let Some(dir) = dir else {
        eprintln!("--install-usbip failed: can't find the installation directory");
        return 1;
    };
    match install(&dir) {
        Ok(Installed::Done) => 0,
        Ok(Installed::Declined) => 2,
        Ok(Installed::Foreign) => 3,
        Err(e) => {
            eprintln!("--install-usbip failed: {e:#}");
            1
        }
    }
}

fn uninstall() -> Result<()> {
    let service = service_is_mine()?;
    if service {
        if let Some(svc) = open_service(SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE)? {
            if let Err(e) = stop_and_wait(&svc, Duration::from_secs(20)) {
                warn!("{e:#}");
            }
            match unsafe { DeleteService(svc.0) } {
                Err(e) if e.code() == ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult() => {}
                r => r.context("DeleteService")?,
            }
            info!("the Airhand Plus service is removed");
        }
        set_run_key(false)?;
        crate::host::virtual_display::recover();
    }
    ask_tray_to_quit();
    wait_for_other_instances(Duration::from_secs(8), service);
    Ok(())
}

fn stop_for_upgrade() -> Result<()> {
    let service = service_is_mine()?;
    if service && let Some(svc) = open_service(SERVICE_STOP | SERVICE_QUERY_STATUS)? {
        stop_and_wait(&svc, Duration::from_secs(20))?;
        crate::host::virtual_display::recover();
    }
    ask_tray_to_quit();
    wait_for_other_instances(Duration::from_secs(8), service);
    Ok(())
}

pub fn watch_quit(on_quit: impl FnOnce() + Send + 'static) {
    let event = match unsafe { CreateEventW(None, false, false, &HSTRING::from(QUIT_EVENT)) } {
        Ok(h) => h,
        Err(e) => {
            warn!("can't create the quit event: {e}");
            return;
        }
    };
    let _ = unsafe { ResetEvent(event) };
    let raw = event.0 as usize;
    std::thread::spawn(move || {
        if unsafe { WaitForSingleObject(HANDLE(raw as _), INFINITE) } == WAIT_OBJECT_0 {
            info!("the installer asked Airhand Plus to quit");
            on_quit();
        }
    });
}

fn ask_tray_to_quit() {
    let Some(session) = session_of(unsafe { GetCurrentProcessId() }) else {
        return;
    };
    if other_instances(|pid, mine| mine == Some(true) && session_of(pid) == Some(session)) == 0 {
        return;
    }
    unsafe {
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(QUIT_EVENT)) {
            let _ = SetEvent(event);
            let _ = CloseHandle(event);
        }
    }
}

fn session_of(pid: u32) -> Option<u32> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(pid, &mut session) }.ok()?;
    Some(session)
}

fn wait_for_other_instances(timeout: Duration, unknown_too: bool) {
    let deadline = Instant::now() + timeout;
    loop {
        let n = other_instances(|_, mine| mine.unwrap_or(unknown_too));
        if n == 0 {
            return;
        }
        if Instant::now() >= deadline {
            warn!("{n} other Airhand Plus process(es) are still running");
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn other_instances(count: impl Fn(u32, Option<bool>) -> bool) -> usize {
    let Ok(me) = std::env::current_exe() else {
        return 0;
    };
    let file_name = me
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let my_pid = unsafe { GetCurrentProcessId() };
    let mut n = 0;
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return 0;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
            if e.th32ProcessID != my_pid && name == file_name {
                let mine = process_path(e.th32ProcessID).map(|p| same_file(&p, &me));
                if count(e.th32ProcessID, mine) {
                    n += 1;
                }
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    n
}

fn process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(
            &buf[..len as usize],
        )))
    }
}

#[cfg_attr(debug_assertions, allow(dead_code))]
pub fn show_not_installed() {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    let text = HSTRING::from(tr!(
        "Airhand Plus 需要安装后才能使用：请运行 Airhand Plus 安装程序。\n\n为所有用户安装时，Airhand Plus 作为系统服务运行，锁屏、登录界面和 UAC 确认框也能被远程控制（需要管理员权限）。没有管理员权限也可以仅为自己安装，只是这些不能控制。",
        "Airhand Plus needs to be installed: please run the Airhand Plus installer.\n\nInstalled for all users, Airhand Plus runs as a system service, so the lock screen, the sign-in screen and UAC prompts can be controlled remotely too (needs administrator rights). Without administrator rights you can install it just for yourself, only those can't be controlled."
    ));
    unsafe {
        MessageBoxW(
            None,
            &text,
            w!("Airhand Plus"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn command_exe() {
        assert_eq!(
            super::command_exe(r#""C:\Program Files\Airhand Plus\airhand-plus.exe" --service"#),
            r"C:\Program Files\Airhand Plus\airhand-plus.exe"
        );
        assert_eq!(
            super::command_exe(r"C:\AirhandPlus\airhand-plus.exe --service"),
            r"C:\AirhandPlus\airhand-plus.exe"
        );
        assert_eq!(
            super::command_exe(r"C:\AirhandPlus\airhand-plus.exe"),
            r"C:\AirhandPlus\airhand-plus.exe"
        );
    }
}
