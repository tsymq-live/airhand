use std::ffi::c_void;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE};
use windows_sys::Win32::Security::{
    GetFileSecurityW, GetSecurityDescriptorOwner, GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION,
    PSID, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser, WinBuiltinAdministratorsSid,
    WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::layout::Location;
use crate::error::{Error, ErrorKind, Result};

pub(crate) const ENV_OVERRIDE: &str = "AIRHAND_DOCK_USBIP_EXE";
const MAX_OUTPUT_BYTES: usize = 64 * 1024;

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was opened by `OpenProcessToken` and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn is_privileged_process() -> bool {
    let mut raw_token: HANDLE = null_mut();
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle and `raw_token` is writable.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) } == 0 {
        return true;
    }
    let token = OwnedHandle(raw_token);

    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0u32;
    // SAFETY: `token.0` holds `TOKEN_QUERY` and `elevation` spans `size_of::<TOKEN_ELEVATION>()` writable bytes.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&raw mut elevation).cast::<c_void>(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    if ok == 0 || elevation.TokenIsElevated != 0 {
        return true;
    }

    let mut needed = 0u32;
    // SAFETY: probing required `TokenUser` buffer length.
    let ok = unsafe { GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut needed) };
    // SAFETY: reads the calling thread's last Win32 error code.
    if ok != 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || needed == 0 {
        return true;
    }
    let words = (needed as usize).div_ceil(size_of::<u64>()).max(size_of::<TOKEN_USER>().div_ceil(size_of::<u64>()));
    let mut buf = vec![0u64; words];
    // SAFETY: `buf` is u64-aligned and spans at least `needed` bytes for `TOKEN_USER`.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buf.as_mut_ptr().cast::<c_void>(),
            (buf.len() * size_of::<u64>()) as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return true;
    }
    // SAFETY: `GetTokenInformation(TokenUser)` initialized `TOKEN_USER` inside u64-aligned `buf`.
    let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    if user.User.Sid.is_null() {
        return true;
    }
    // SAFETY: `user.User.Sid` points into `buf` and remains valid while `buf` is alive.
    unsafe {
        IsWellKnownSid(user.User.Sid, WinLocalSystemSid) != 0
            || IsWellKnownSid(user.User.Sid, WinBuiltinAdministratorsSid) != 0
    }
}

fn is_admin_or_system_owned_and_not_reparse(path: &Path) -> bool {
    let w = wide(path);
    // SAFETY: `w` is a NUL-terminated UTF-16 path.
    let attrs = unsafe { GetFileAttributesW(w.as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return false;
    }
    let mut needed = 0u32;
    // SAFETY: `w` is NUL-terminated UTF-16; probing required security descriptor buffer size.
    let ok = unsafe { GetFileSecurityW(w.as_ptr(), OWNER_SECURITY_INFORMATION, null_mut(), 0, &mut needed) };
    // SAFETY: reads the calling thread's last Win32 error code.
    if ok != 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || needed == 0 {
        return false;
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
    // SAFETY: `buf` is u64-aligned and sized to hold `needed` bytes of security descriptor data.
    let ok = unsafe {
        GetFileSecurityW(
            w.as_ptr(),
            OWNER_SECURITY_INFORMATION,
            buf.as_mut_ptr().cast::<c_void>(),
            (buf.len() * size_of::<u64>()) as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return false;
    }
    let mut owner: PSID = null_mut();
    let mut defaulted = 0;
    // SAFETY: `buf` contains a security descriptor written by `GetFileSecurityW`, and `owner`/`defaulted` are writable.
    if unsafe { GetSecurityDescriptorOwner(buf.as_mut_ptr().cast::<c_void>(), &mut owner, &mut defaulted) } == 0
        || owner.is_null()
    {
        return false;
    }
    // SAFETY: `owner` points into `buf` and remains valid for the duration of this check.
    unsafe { IsWellKnownSid(owner, WinLocalSystemSid) != 0 || IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0 }
}

fn is_trusted_executable(path: &Path) -> bool {
    path.is_absolute()
        && path.is_file()
        && is_admin_or_system_owned_and_not_reparse(path)
        && path.parent().is_some_and(is_admin_or_system_owned_and_not_reparse)
}

pub(crate) fn find() -> Option<PathBuf> {
    let privileged = is_privileged_process();
    if let Some(p) = std::env::var_os(ENV_OVERRIDE).filter(|v| !v.is_empty()).map(PathBuf::from) {
        if !privileged {
            return Some(p);
        }
        if is_trusted_executable(&p) {
            return Some(p);
        }
        log::warn!("ignoring untrusted {ENV_OVERRIDE} target while running privileged: {}", p.display());
    }
    let installed = std::env::var_os("ProgramFiles")
        .map(|p| PathBuf::from(p).join("USBip").join("usbip.exe"))
        .filter(|p| p.is_file() && (!privileged || is_trusted_executable(p)));
    installed.or_else(|| {
        if privileged {
            return None;
        }
        std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join("usbip.exe")).find(|p| p.is_file())
    })
}

fn spawn_drain(mut reader: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let left = MAX_OUTPUT_BYTES.saturating_sub(out.len());
                    if left > 0 {
                        out.extend_from_slice(&chunk[..n.min(left)]);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        out
    })
}

fn run(exe: &Path, args: &[&str], timeout: Duration) -> Result<(bool, String)> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| Error::io(format!("cannot run {}", exe.display()), e).with_kind(ErrorKind::BackendUnavailable))?;
    let stdout_drain = child.stdout.take().map(spawn_drain);
    let stderr_drain = child.stderr.take().map(spawn_drain);
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stdout_drain {
                let _ = h.join();
            }
            if let Some(h) = stderr_drain {
                let _ = h.join();
            }
            return Err(Error::new(ErrorKind::Timeout, "usbip.exe did not finish in time"));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut bytes = stdout_drain.and_then(|h| h.join().ok()).unwrap_or_default();
    if let Some(err) = stderr_drain.and_then(|h| h.join().ok()) {
        let left = MAX_OUTPUT_BYTES.saturating_sub(bytes.len());
        bytes.extend_from_slice(&err[..err.len().min(left)]);
    }
    let output = String::from_utf8_lossy(&bytes).into_owned();
    Ok((status.success(), output))
}

pub(crate) fn attach(exe: &Path, location: &Location, timeout: Duration) -> Result<i32> {
    let mut args =
        vec!["--tcp-port", &location.service, "attach", "-r", &location.host, "-b", &location.busid, "--once"];
    let (mut ok, mut output) = run(exe, &args, timeout)?;
    if !ok && output.contains("--once") {
        args.pop();
        (ok, output) = run(exe, &args, timeout)?;
    }
    let port = output.rsplit(|c: char| !c.is_ascii_digit()).find(|s| !s.is_empty()).and_then(|s| s.parse::<i32>().ok());
    match port {
        Some(port) if ok && port > 0 => Ok(port),
        _ => Err(Error::new(ErrorKind::AttachFailed, format!("usbip.exe attach failed: {}", output.trim()))),
    }
}

pub(crate) fn detach(exe: &Path, port: i32, timeout: Duration) -> Result<()> {
    let (ok, output) = run(exe, &["detach", "-p", &port.to_string()], timeout)?;
    if ok { Ok(()) } else { Err(Error::new(ErrorKind::Io, format!("usbip.exe detach failed: {}", output.trim()))) }
}
