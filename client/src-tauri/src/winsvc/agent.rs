use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tracing::{info, warn};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::{
    CreateMutexW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForMultipleObjects,
};
use windows::core::w;

use crate::host::{HostCode, HostService};
use crate::{config, status};

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

pub fn run(args: &[String]) -> i32 {
    crate::logs::init(crate::logs::LogRole::HostAgent, true, true);
    crate::enable_dpi_awareness();
    crate::host::capture::ignore_gpu_preference();

    let _single = unsafe {
        match CreateMutexW(None, true, w!("Global\\AirhandPlus.Host")) {
            Ok(h) if GetLastError() != ERROR_ALREADY_EXISTS => h,
            _ => {
                warn!("another Airhand Plus host is already running");
                return 1;
            }
        }
    };

    let mut handles: Vec<HANDLE> = Vec::new();
    if let Some(h) = arg(args, "--stop-event").and_then(|v| v.parse::<usize>().ok()) {
        handles.push(HANDLE(h as *mut core::ffi::c_void));
    }
    if let Some(pid) = arg(args, "--parent").and_then(|v| v.parse::<u32>().ok()) {
        match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            Ok(h) => handles.push(h),
            Err(e) => {
                warn!("the service process is gone ({e}), exiting");
                return 1;
            }
        }
    }

    info!(version = config::VERSION, "host started");
    if let Err(e) = config::ensure_file() {
        warn!("can't create config.toml: {e:#}");
    }
    config::keep_file();
    let hub = status::new_hub();
    let host = HostService::start(hub.clone(), HostCode::default());
    let agent = super::ipc::Agent {
        cmds: host.commands(),
        autostart: Arc::new(watch::Sender::new(config::settings().autostart)),
        gate: host.gate().clone(),
        sync: host.binding_sync(),
    };
    tauri::async_runtime::spawn(super::ipc::serve(hub, agent));
    tauri::async_runtime::spawn(super::clip::serve());

    if handles.is_empty() {
        loop {
            std::thread::park();
        }
    }
    unsafe {
        WaitForMultipleObjects(&handles, false, INFINITE);
    }
    info!("stopping the host");
    drop(host);
    crate::host::ending::shutdown();
    crate::host::virtual_display::shutdown();
    std::thread::sleep(Duration::from_millis(300));
    for h in handles {
        unsafe {
            let _ = CloseHandle(h);
        }
    }
    0
}
