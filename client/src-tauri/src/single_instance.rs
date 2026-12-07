pub struct Guard {
    #[cfg(windows)]
    handle: usize,
    #[cfg(windows)]
    activate: Option<usize>,
    #[cfg(windows)]
    stop: Option<usize>,
    #[cfg(windows)]
    worker: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
    #[cfg(target_os = "linux")]
    socket: Option<std::os::unix::net::UnixListener>,
    #[cfg(target_os = "linux")]
    socket_path: Option<std::path::PathBuf>,
    #[cfg(target_os = "linux")]
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(target_os = "linux")]
    worker: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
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
    use windows::core::{PCWSTR, w};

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
        let stop = CreateEventW(None, true, false, PCWSTR::null()).ok();
        Some(Guard {
            handle: handle.0 as usize,
            activate: event.map(|e| e.0 as usize),
            stop: stop.map(|e| e.0 as usize),
            worker: std::sync::Mutex::new(None),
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
        drop(self);
    }

    /// 别的实例请这一个打开主窗口时调用 `f`（在单独的线程上）
    pub fn on_activate(&self, f: impl Fn() + Send + 'static) {
        use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};

        let (Some(event), Some(stop)) = (self.activate, self.stop) else {
            return;
        };
        let handle = std::thread::spawn(move || {
            let handles = [HANDLE(stop as _), HANDLE(event as _)];
            loop {
                let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                if wait == WAIT_OBJECT_0 {
                    return;
                }
                if wait.0 == WAIT_OBJECT_0.0 + 1 {
                    f();
                } else {
                    return;
                }
            }
        });
        *self.worker.lock().unwrap() = Some(handle);
    }
}

#[cfg(windows)]
impl Drop for Guard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Threading::SetEvent;

        if let Some(stop) = self.stop {
            let _ = unsafe { SetEvent(HANDLE(stop as _)) };
        }
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
        if let Some(stop) = self.stop.take() {
            let _ = unsafe { CloseHandle(HANDLE(stop as _)) };
        }
        if let Some(ev) = self.activate.take() {
            let _ = unsafe { CloseHandle(HANDLE(ev as _)) };
        }
        if self.handle != 0 {
            let _ = unsafe { CloseHandle(HANDLE(self.handle as _)) };
            self.handle = 0;
        }
    }
}

#[cfg(target_os = "linux")]
fn socket_path() -> std::path::PathBuf {
    use std::os::unix::fs::MetadataExt;
    let uid = unsafe { libc::getuid() };
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.uid() == uid))
        .map(|p| p.join("airhand-plus"))
        .unwrap_or_else(|| std::env::temp_dir().join(format!("airhand-plus-{uid}")));
    base.join("single-instance.sock")
}

#[cfg(target_os = "linux")]
fn ensure_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let uid = unsafe { libc::getuid() };
    if let Ok(meta) = std::fs::symlink_metadata(dir) {
        if !meta.file_type().is_dir() || meta.uid() != uid {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "single-instance directory has unsafe ownership or type",
            ));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        return Ok(());
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let meta = std::fs::symlink_metadata(dir)?;
            if !meta.file_type().is_dir() || meta.uid() != uid {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "single-instance directory has unsafe ownership or type",
                ));
            }
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        }
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "linux")]
fn empty_linux_guard() -> Guard {
    Guard {
        socket: None,
        socket_path: None,
        stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        worker: std::sync::Mutex::new(None),
    }
}

#[cfg(target_os = "linux")]
fn acquire_at(path: &std::path::Path, activate: bool) -> Option<Guard> {
    use std::io::Write;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};

    if let Some(parent) = path.parent()
        && let Err(e) = ensure_private_dir(parent)
    {
        tracing::warn!("single-instance check failed: {e}");
        return Some(empty_linux_guard());
    }

    let bind_fresh = || -> std::io::Result<UnixListener> {
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(listener)
    };

    let socket = match bind_fresh() {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => match UnixStream::connect(path) {
            Ok(mut stream) => {
                if activate {
                    let _ = stream.write_all(b"A");
                }
                return None;
            }
            Err(ce)
                if matches!(
                    ce.kind(),
                    std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                ) =>
            {
                if let Ok(meta) = std::fs::symlink_metadata(path) {
                    if meta.file_type().is_socket() && !meta.file_type().is_symlink() {
                        let _ = std::fs::remove_file(path);
                    } else {
                        tracing::warn!(
                            "single-instance path {} is not a socket, ignoring",
                            path.display()
                        );
                        return Some(empty_linux_guard());
                    }
                }
                match bind_fresh() {
                    Ok(s) => Some(s),
                    Err(e2) if e2.kind() == std::io::ErrorKind::AddrInUse => {
                        if let Ok(mut stream) = UnixStream::connect(path) {
                            if activate {
                                let _ = stream.write_all(b"A");
                            }
                            return None;
                        }
                        tracing::warn!("single-instance check failed: {e2}");
                        None
                    }
                    Err(e2) => {
                        tracing::warn!("single-instance check failed: {e2}");
                        None
                    }
                }
            }
            Err(ce) => {
                tracing::warn!("single-instance check failed: {ce}");
                return None;
            }
        },
        Err(e) => {
            tracing::warn!("single-instance check failed: {e}");
            None
        }
    };

    Some(Guard {
        socket_path: socket.as_ref().map(|_| path.to_path_buf()),
        socket,
        stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        worker: std::sync::Mutex::new(None),
    })
}

#[cfg(target_os = "linux")]
pub fn acquire(activate: bool) -> Option<Guard> {
    acquire_at(&socket_path(), activate)
}

#[cfg(target_os = "linux")]
impl Guard {
    /// 别的实例请这一个打开主窗口时调用 `f`（在单独的线程上）。只认同 UID 且发送 `'A'` 激活字节的连接
    pub fn on_activate(&self, f: impl Fn() + Send + 'static) {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        let Some(listener) = self.socket.as_ref().and_then(|s| s.try_clone().ok()) else {
            return;
        };
        let stop = self.stop.clone();
        let handle = std::thread::spawn(move || {
            loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok((mut conn, _)) = listener.accept() else {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    continue;
                };
                if stop.load(Ordering::Acquire) {
                    break;
                }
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
                if !ok || cred.uid != unsafe { libc::getuid() } {
                    continue;
                }
                let _ = conn.set_read_timeout(Some(Duration::from_millis(500)));
                let mut byte = [0u8; 1];
                if conn.read(&mut byte).is_ok_and(|n| n == 1 && byte[0] == b'A') {
                    f();
                }
            }
        });
        *self.worker.lock().unwrap() = Some(handle);
    }
}

#[cfg(target_os = "linux")]
impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(path) = self.socket_path.take() {
            let _ = std::os::unix::net::UnixStream::connect(&path);
            if let Some(handle) = self.worker.lock().unwrap().take() {
                let _ = handle.join();
            }
            let _ = std::fs::remove_file(&path);
        } else if let Some(handle) = self.worker.lock().unwrap().take() {
            let _ = handle.join();
        }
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
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "airhand-single-instance-test-{}-{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_one_instance_and_activate() {
        let dir = TempDir::new();
        let sub = dir.path().join("private");
        let path = sub.join("single-instance.sock");
        let first = super::acquire_at(&path, false).expect("first acquire should succeed");
        assert_eq!(
            std::fs::metadata(&sub).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let (tx, rx) = mpsc::channel();
        first.on_activate(move || {
            let _ = tx.send(());
        });

        assert!(super::acquire_at(&path, false).is_none());
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());

        assert!(super::acquire_at(&path, true).is_none());
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "second acquire with activate=true should trigger on_activate"
        );
        drop(first);
        assert!(!path.exists());
    }

    #[test]
    fn recovers_from_stale_socket_and_cleans_up_on_drop() {
        let dir = TempDir::new();
        let path = dir.path().join("stale.sock");
        let stale = UnixListener::bind(&path).unwrap();
        drop(stale);
        assert!(path.exists());

        let guard = super::acquire_at(&path, true).expect("stale socket should be recovered");
        let (tx, rx) = mpsc::channel();
        guard.on_activate(move || {
            let _ = tx.send(());
        });

        let quiet = UnixStream::connect(&path).unwrap();
        drop(quiet);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());

        drop(guard);
        assert!(!path.exists());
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
