pub struct Guard {
    #[cfg(windows)]
    handle: usize,
    #[cfg(windows)]
    activate: Option<usize>,
    #[cfg(target_os = "linux")]
    socket: Option<std::os::unix::net::UnixListener>,
    #[cfg(target_os = "macos")]
    _port: Option<objc2_core_foundation::CFRetained<objc2_core_foundation::CFMessagePort>>,
}

#[cfg(windows)]
const ACTIVATE_EVENT: windows::core::PCWSTR = windows::core::w!("Local\\AirhandPlus.Activate");

/// 占用单实例。已经有一个在运行时返回 `None`；`activate` 时还请它打开主窗口（用户又打开了一次 Airhand Plus；
/// 登录时自动启动的不请）
#[cfg(windows)]
pub fn acquire(activate: bool) -> Option<Guard> {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::{CreateEventW, CreateMutexW};
    use windows::core::w;

    unsafe {
        let handle = CreateMutexW(None, true, w!("Local\\AirhandPlus.SingleInstance")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            if activate {
                activate_running();
            }
            return None;
        }
        let event = CreateEventW(None, false, false, ACTIVATE_EVENT).ok();
        Some(Guard {
            handle: handle.0 as usize,
            activate: event.map(|e| e.0 as usize),
        })
    }
}

/// Windows：请运行着的那一个打开主窗口。这个进程是用户刚打开的（在前台），先允许它把窗口拿到前台
#[cfg(windows)]
fn activate_running() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, ACTIVATE_EVENT) {
            let _ = SetEvent(event);
            let _ = CloseHandle(event);
        }
    }
}

#[cfg(windows)]
impl Guard {
    pub fn release(self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        let _ = unsafe { CloseHandle(HANDLE(self.handle as _)) };
        if let Some(ev) = self.activate {
            let _ = unsafe { CloseHandle(HANDLE(ev as _)) };
        }
    }

    /// 别的实例请这一个打开主窗口时调用 `f`（在单独的线程上）
    pub fn on_activate(&self, f: impl Fn() + Send + 'static) {
        use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};

        let Some(event) = self.activate else {
            return;
        };
        std::thread::spawn(move || {
            loop {
                if unsafe { WaitForSingleObject(HANDLE(event as _), INFINITE) } != WAIT_OBJECT_0 {
                    return;
                }
                f();
            }
        });
    }
}

#[cfg(target_os = "linux")]
fn socket_name() -> String {
    format!("airhand-plus.single-instance.{}", unsafe { libc::getuid() })
}

#[cfg(target_os = "linux")]
fn acquire_at(name: &str, activate: bool) -> Option<Guard> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};

    let addr = match SocketAddr::from_abstract_name(name) {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!("single-instance check failed: {e}");
            return Some(Guard { socket: None });
        }
    };
    let socket = match UnixListener::bind_addr(&addr) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if activate {
                let _ = UnixStream::connect_addr(&addr);
            }
            return None;
        }
        Err(e) => {
            tracing::warn!("single-instance check failed: {e}");
            None
        }
    };
    Some(Guard { socket })
}

#[cfg(target_os = "linux")]
pub fn acquire(activate: bool) -> Option<Guard> {
    acquire_at(&socket_name(), activate)
}

#[cfg(target_os = "linux")]
impl Guard {
    /// 别的实例请这一个打开主窗口时调用 `f`（在单独的线程上）。抽象命名空间的套接字别的用户也连得上：只认自己
    pub fn on_activate(&self, f: impl Fn() + Send + 'static) {
        use std::os::fd::AsRawFd;

        let Some(listener) = self.socket.as_ref().and_then(|s| s.try_clone().ok()) else {
            return;
        };
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                let mut cred = libc::ucred {
                    pid: 0,
                    uid: u32::MAX,
                    gid: 0,
                };
                let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
                let ok = unsafe {
                    libc::getsockopt(
                        conn.as_raw_fd(),
                        libc::SOL_SOCKET,
                        libc::SO_PEERCRED,
                        (&raw mut cred).cast(),
                        &mut len,
                    )
                } == 0;
                if ok && cred.uid == unsafe { libc::getuid() } {
                    f();
                }
            }
        });
    }
}

#[cfg(target_os = "macos")]
pub fn acquire(_activate: bool) -> Option<Guard> {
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

#[cfg(target_os = "macos")]
impl Guard {
    /// macOS：系统把"再打开一次"交给运行着的这一个（`RunEvent::Reopen`），这里什么也不用做
    pub fn on_activate(&self, _f: impl Fn() + Send + 'static) {}
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn acquire(_activate: bool) -> Option<Guard> {
    Some(Guard {})
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl Guard {
    pub fn on_activate(&self, _f: impl Fn() + Send + 'static) {}
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn only_one_instance_and_activate() {
        let name = format!(
            "airhand-plus.single-instance.test.{}.{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let first = super::acquire_at(&name, false).expect("first acquire should succeed");
        let (tx, rx) = mpsc::channel();
        first.on_activate(move || {
            let _ = tx.send(());
        });

        assert!(super::acquire_at(&name, false).is_none());
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());

        assert!(super::acquire_at(&name, true).is_none());
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "second acquire with activate=true should trigger on_activate"
        );
        drop(first);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn only_one_instance() {
        let first = super::acquire(false)
            .expect("第一个实例应该能运行（是不是已经有 Airhand Plus 在运行？）");
        assert!(super::acquire(false).is_none(), "第二个实例不应该运行");
        drop(first);
        assert!(
            super::acquire(false).is_some(),
            "第一个实例退出后应该可以再运行"
        );
    }
}
