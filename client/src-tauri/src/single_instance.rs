pub struct Guard {
    #[cfg(windows)]
    handle: usize,
    #[cfg(target_os = "linux")]
    _socket: Option<std::os::unix::net::UnixListener>,
    #[cfg(target_os = "macos")]
    _port: Option<objc2_core_foundation::CFRetained<objc2_core_foundation::CFMessagePort>>,
}

#[cfg(windows)]
pub fn acquire() -> Option<Guard> {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::w;

    unsafe {
        let handle = CreateMutexW(None, true, w!("Local\\AirhandPlus.SingleInstance")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
        Some(Guard {
            handle: handle.0 as usize,
        })
    }
}

#[cfg(windows)]
impl Guard {
    pub fn release(self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        let _ = unsafe { CloseHandle(HANDLE(self.handle as _)) };
    }
}

#[cfg(target_os = "linux")]
pub fn acquire() -> Option<Guard> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};

    let name = format!("airhand-plus.single-instance.{}", unsafe { libc::getuid() });
    let socket =
        match SocketAddr::from_abstract_name(name).and_then(|a| UnixListener::bind_addr(&a)) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => return None,
            Err(e) => {
                tracing::warn!("single-instance check failed: {e}");
                None
            }
        };
    Some(Guard { _socket: socket })
}

#[cfg(target_os = "macos")]
pub fn acquire() -> Option<Guard> {
    use objc2_core_foundation::{CFMessagePort, CFString};

    let name = CFString::from_str(&format!(
        "app.airhandplus.single-instance.{}",
        unsafe { libc::getuid() }
    ));
    let running = || CFMessagePort::new_remote(None, Some(&name)).is_some();
    if running() {
        return None;
    }
    unsafe extern "C-unwind" fn ignore(
        _: *mut CFMessagePort,
        _: i32,
        _: *const objc2_core_foundation::CFData,
        _: *mut std::ffi::c_void,
    ) -> *const objc2_core_foundation::CFData {
        std::ptr::null()
    }
    let port = unsafe {
        CFMessagePort::new_local(
            None,
            Some(&name),
            Some(ignore),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if port.is_none() {
        if running() {
            return None;
        }
        tracing::warn!("single-instance check failed: can't register the Mach port name");
    }
    Some(Guard { _port: port })
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn acquire() -> Option<Guard> {
    Some(Guard {})
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn only_one_instance() {
        let first =
            super::acquire().expect("第一个实例应该能运行（是不是已经有 Airhand Plus 在运行？）");
        assert!(super::acquire().is_none(), "第二个实例不应该运行");
        drop(first);
        assert!(super::acquire().is_some(), "第一个实例退出后应该可以再运行");
    }
}
