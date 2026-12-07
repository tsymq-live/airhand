#[cfg(windows)]
use std::sync::Mutex;
#[cfg(windows)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use airhand_proto::session::{UnlockState, valid_unlock_pin};
#[cfg(windows)]
use tracing::{info, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlockOutcome {
    pub state: UnlockState,
    pub detail: Option<String>,
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLockFlag {
    Locked,
    Unlocked,
    Unknown,
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockProbe {
    Locked { logon_ui_pid: Option<u32> },
    Unlocked,
    Unknown,
}

#[cfg(any(windows, test))]
pub fn classify_lock_state(
    flag: SessionLockFlag,
    input_is_secure: bool,
    logon_ui_pid: Option<u32>,
    no_user_token: bool,
) -> LockProbe {
    match flag {
        SessionLockFlag::Unlocked => LockProbe::Unlocked,
        SessionLockFlag::Locked => {
            if input_is_secure {
                LockProbe::Locked { logon_ui_pid }
            } else {
                LockProbe::Unknown
            }
        }
        SessionLockFlag::Unknown => {
            if input_is_secure && (logon_ui_pid.is_some() || no_user_token) {
                LockProbe::Locked { logon_ui_pid }
            } else if !input_is_secure {
                LockProbe::Unlocked
            } else {
                LockProbe::Unknown
            }
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Breaker {
    failed_while_locked: bool,
    failed_logon_ui_pid: Option<u32>,
}

#[cfg(any(windows, test))]
impl Breaker {
    pub const fn new() -> Self {
        Self {
            failed_while_locked: false,
            failed_logon_ui_pid: None,
        }
    }

    pub fn observe(&mut self, probe: LockProbe) {
        match probe {
            LockProbe::Unlocked => self.reset(),
            LockProbe::Locked {
                logon_ui_pid: Some(pid),
            } if self.failed_while_locked
                && self.failed_logon_ui_pid.is_some_and(|prev| prev != pid) =>
            {
                self.reset();
            }
            _ => {}
        }
    }

    pub fn is_blocked(&self) -> bool {
        self.failed_while_locked
    }

    pub fn trip(&mut self, logon_ui_pid: Option<u32>) {
        self.failed_while_locked = true;
        self.failed_logon_ui_pid = logon_ui_pid;
    }

    pub fn reset(&mut self) {
        self.failed_while_locked = false;
        self.failed_logon_ui_pid = None;
    }
}

#[cfg(test)]
pub fn digit_scancode(b: u8) -> Option<u16> {
    match b {
        b'1'..=b'9' => Some(u16::from(b - b'1') + 0x02),
        b'0' => Some(0x0B),
        _ => None,
    }
}

#[cfg(any(windows, test))]
pub fn is_exe_name(path_or_name: &str, target: &str) -> bool {
    let base = path_or_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path_or_name);
    base.eq_ignore_ascii_case(target)
}

#[cfg(any(windows, test))]
pub fn is_system32_exe(path: &str, system32_dir: &str, exe_name: &str) -> bool {
    let expected_dir = system32_dir.trim_end_matches(['\\', '/']);
    if expected_dir.is_empty() || exe_name.is_empty() {
        return false;
    }
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let expected_dir = expected_dir.strip_prefix(r"\\?\").unwrap_or(expected_dir);
    let Some((parent, file)) = path.rsplit_once(['\\', '/']) else {
        return false;
    };
    parent.eq_ignore_ascii_case(expected_dir) && file.eq_ignore_ascii_case(exe_name)
}

fn zeroize_string(s: &mut String) {
    unsafe {
        for b in s.as_bytes_mut() {
            std::ptr::write_volatile(b, 0);
        }
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
    }
    s.clear();
}

pub(crate) struct PinBuf(String);

impl PinBuf {
    pub(crate) fn new(pin: String) -> Self {
        Self(pin)
    }

    fn as_str(&self) -> &str {
        &self.0
    }

    #[cfg(windows)]
    fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl Drop for PinBuf {
    fn drop(&mut self) {
        zeroize_string(&mut self.0);
    }
}

impl std::fmt::Debug for PinBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PinBuf([REDACTED])")
    }
}

#[cfg(windows)]
static BREAKER: Mutex<Breaker> = Mutex::new(Breaker::new());
#[cfg(windows)]
static UNLOCK_BUSY: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
struct BusyGuard;

#[cfg(windows)]
impl Drop for BusyGuard {
    fn drop(&mut self) {
        UNLOCK_BUSY.store(false, Ordering::Release);
    }
}

pub fn observe_session_state() {
    #[cfg(windows)]
    if crate::winsvc::is_agent() {
        let probe = imp::probe_lock_state();
        BREAKER.lock().unwrap_or_else(|e| e.into_inner()).observe(probe);
    }
}

pub(crate) async fn trigger(pin: PinBuf, dark: bool) -> UnlockOutcome {
    if !valid_unlock_pin(pin.as_str()) {
        return UnlockOutcome {
            state: UnlockState::Failed,
            detail: Some("invalid PIN format".into()),
        };
    }

    #[cfg(not(windows))]
    {
        let _ = (pin, dark);
        UnlockOutcome {
            state: UnlockState::Unsupported,
            detail: Some("auto-unlock is only supported on Windows".into()),
        }
    }

    #[cfg(windows)]
    {
        if !crate::winsvc::is_agent() {
            return UnlockOutcome {
                state: UnlockState::Unsupported,
                detail: Some("Windows service installation (all users) is required".into()),
            };
        }
        if UNLOCK_BUSY
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return UnlockOutcome {
                state: UnlockState::Blocked,
                detail: Some("unlock already in progress".into()),
            };
        }
        let guard = BusyGuard;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("airhand-unlock".into())
            .spawn(move || {
                let _guard = guard;
                let outcome = imp::run_windows_unlock(pin, dark);
                let _ = tx.send(outcome);
            });
        if let Err(e) = spawned {
            warn!("failed to spawn unlock worker thread: {e}");
            return UnlockOutcome {
                state: UnlockState::Failed,
                detail: Some("failed to spawn unlock worker".into()),
            };
        }
        match rx.await {
            Ok(outcome) => outcome,
            Err(_) => UnlockOutcome {
                state: UnlockState::Failed,
                detail: Some("unlock worker exited unexpectedly".into()),
            },
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::time::Duration;
    use std::time::Instant;

    use windows::Win32::Foundation::{CloseHandle, ERROR_NO_TOKEN, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, IsWellKnownSid, TOKEN_QUERY, TOKEN_USER, TokenUser, WinLocalSystemSid,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::RemoteDesktop::{
        ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE, WTS_SESSIONSTATE_LOCK,
        WTS_SESSIONSTATE_UNLOCK, WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSINFOEXW,
        WTSQuerySessionInformationW, WTSQueryUserToken, WTSSessionInfoEx,
    };
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows::Win32::System::Threading::{
        OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
        KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    use windows::core::PWSTR;

    const CURTAIN_DISMISS_SCAN: u16 = 0x39;
    const CURTAIN_WAIT: Duration = Duration::from_millis(2500);
    const CURTAIN_RETRY_SPACE_AT: Duration = Duration::from_millis(1200);
    const CURTAIN_POLL: Duration = Duration::from_millis(100);
    const FOCUS_SETTLE_WAIT: Duration = Duration::from_millis(350);
    const KEY_HOLD: Duration = Duration::from_millis(15);
    const DIGIT_GAP: Duration = Duration::from_millis(30);
    const UNLOCK_WAIT: Duration = Duration::from_millis(4000);
    const UNLOCK_POLL: Duration = Duration::from_millis(100);

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub(super) fn probe_lock_state() -> LockProbe {
        let session_id = unsafe { WTSGetActiveConsoleSessionId() };
        if session_id == u32::MAX {
            return LockProbe::Unknown;
        }
        let flag = query_session_lock_flag(session_id);
        let input_is_secure = crate::host::desktop::input_is_secure();
        let logon_ui_pid = find_process_in_session(session_id, "LogonUI.exe");
        let no_user_token = if flag == SessionLockFlag::Unknown
            && input_is_secure
            && logon_ui_pid.is_none()
        {
            session_has_no_user_token(session_id)
        } else {
            false
        };
        classify_lock_state(flag, input_is_secure, logon_ui_pid, no_user_token)
    }

    fn query_session_lock_flag(session_id: u32) -> SessionLockFlag {
        let mut buf = PWSTR::null();
        let mut bytes = 0u32;
        let ok = unsafe {
            WTSQuerySessionInformationW(
                Some(WTS_CURRENT_SERVER_HANDLE),
                session_id,
                WTSSessionInfoEx,
                &mut buf,
                &mut bytes,
            )
        };
        let mut flag = SessionLockFlag::Unknown;
        if ok.is_ok() && !buf.0.is_null() {
            if bytes as usize >= std::mem::size_of::<WTSINFOEXW>() {
                let info = unsafe { &*(buf.0 as *const WTSINFOEXW) };
                if info.Level == 1 {
                    let raw = unsafe { info.Data.WTSInfoExLevel1.SessionFlags } as u32;
                    flag = match raw {
                        WTS_SESSIONSTATE_LOCK => SessionLockFlag::Locked,
                        WTS_SESSIONSTATE_UNLOCK => SessionLockFlag::Unlocked,
                        _ => SessionLockFlag::Unknown,
                    };
                }
            }
        }
        if !buf.0.is_null() {
            unsafe { WTSFreeMemory(buf.0.cast()) };
        }
        flag
    }

    fn session_has_no_user_token(session_id: u32) -> bool {
        let mut token = HANDLE::default();
        match unsafe { WTSQueryUserToken(session_id, &mut token) } {
            Ok(()) => {
                let _token = HandleGuard(token);
                false
            }
            Err(e) => e.code() == ERROR_NO_TOKEN.to_hresult(),
        }
    }

    fn system32_dir() -> Option<String> {
        let mut buf = [0u16; 512];
        let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
        if len == 0 {
            return None;
        }
        if len < buf.len() {
            return Some(String::from_utf16_lossy(&buf[..len]));
        }
        let mut dyn_buf = vec![0u16; len];
        let n = unsafe { GetSystemDirectoryW(Some(&mut dyn_buf)) } as usize;
        if n == 0 || n >= dyn_buf.len() {
            return None;
        }
        Some(String::from_utf16_lossy(&dyn_buf[..n]))
    }

    fn process_image_path(proc_handle: HANDLE) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                proc_handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        }
        .ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }

    fn process_is_local_system(proc_handle: HANDLE) -> bool {
        let mut token = HANDLE::default();
        if unsafe { OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token) }.is_err() {
            return false;
        }
        let _token = HandleGuard(token);
        let mut needed = 0u32;
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
        if (needed as usize) < std::mem::size_of::<TOKEN_USER>() {
            return false;
        }
        let words = (needed as usize).div_ceil(std::mem::size_of::<usize>());
        let mut buf = vec![0usize; words];
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
        };
        if ok.is_err() {
            return false;
        }
        let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
        unsafe { IsWellKnownSid(user.User.Sid, WinLocalSystemSid).as_bool() }
    }

    fn verify_system32_system_process(pid: u32, exe_name: &str) -> bool {
        let Some(sys32) = system32_dir() else {
            return false;
        };
        let Some(proc_handle) =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()
        else {
            return false;
        };
        let _proc = HandleGuard(proc_handle);
        let Some(path) = process_image_path(proc_handle) else {
            return false;
        };
        is_system32_exe(&path, &sys32, exe_name) && process_is_local_system(proc_handle)
    }

    fn find_process_in_session(session_id: u32, target_exe: &str) -> Option<u32> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
        let _snap = HandleGuard(snap);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        let mut ok = unsafe { Process32FirstW(snap, &mut entry) }.is_ok();
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if is_exe_name(&name, target_exe) {
                let mut proc_sid = 0u32;
                if unsafe { ProcessIdToSessionId(entry.th32ProcessID, &mut proc_sid) }.is_ok()
                    && proc_sid == session_id
                    && verify_system32_system_process(entry.th32ProcessID, target_exe)
                {
                    found = Some(entry.th32ProcessID);
                    break;
                }
            }
            ok = unsafe { Process32NextW(snap, &mut entry) }.is_ok();
        }
        found
    }

    fn foreground_pid() -> Option<u32> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        (pid != 0).then_some(pid)
    }

    fn foreground_exe_name() -> Option<String> {
        let pid = foreground_pid()?;
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let _proc = HandleGuard(h);
        process_image_path(h)
    }

    fn send_scancode(scan: u16, up: bool) {
        let mut flags = KEYEVENTF_SCANCODE;
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        let inp = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: crate::host::input::INJECTED,
                },
            },
        };
        let sent = unsafe { SendInput(&[inp], std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            warn!("SendInput injected 0 events during Windows auto-unlock");
        }
    }

    fn tap_scancode(scan: u16) {
        send_scancode(scan, false);
        std::thread::sleep(KEY_HOLD);
        send_scancode(scan, true);
    }

    fn send_unicode_char(ch: u16, up: bool) {
        let mut flags = KEYEVENTF_UNICODE;
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        let inp = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: ch,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: crate::host::input::INJECTED,
                },
            },
        };
        let sent = unsafe { SendInput(&[inp], std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            warn!("SendInput injected 0 events during Windows auto-unlock");
        }
    }

    fn tap_unicode_digit(b: u8) {
        if !b.is_ascii_digit() {
            return;
        }
        let ch = u16::from(b);
        send_unicode_char(ch, false);
        std::thread::sleep(KEY_HOLD);
        send_unicode_char(ch, true);
    }

    fn is_uac_foreground() -> bool {
        foreground_pid().is_some_and(|pid| verify_system32_system_process(pid, "consent.exe"))
            || foreground_exe_name()
                .as_deref()
                .is_some_and(|p| is_exe_name(p, "consent.exe"))
    }

    fn is_logon_ui_foreground() -> bool {
        foreground_pid().is_some_and(|pid| verify_system32_system_process(pid, "LogonUI.exe"))
    }

    pub(super) fn run_windows_unlock(pin: PinBuf, dark: bool) -> UnlockOutcome {
        let session_id = unsafe { WTSGetActiveConsoleSessionId() };
        if session_id == u32::MAX {
            return UnlockOutcome {
                state: UnlockState::Failed,
                detail: Some("no active console session".into()),
            };
        }

        let probe = probe_lock_state();
        let initial_logon_ui_pid = {
            let mut b = BREAKER.lock().unwrap_or_else(|e| e.into_inner());
            b.observe(probe);
            match probe {
                LockProbe::Unlocked => {
                    return UnlockOutcome {
                        state: UnlockState::NotLocked,
                        detail: None,
                    };
                }
                LockProbe::Unknown => {
                    return UnlockOutcome {
                        state: UnlockState::Blocked,
                        detail: Some("unable to verify Windows lock state".into()),
                    };
                }
                LockProbe::Locked { logon_ui_pid } => {
                    if b.is_blocked() {
                        return UnlockOutcome {
                            state: UnlockState::Blocked,
                            detail: Some("auto-unlock paused after a previous failed attempt".into()),
                        };
                    }
                    logon_ui_pid
                }
            }
        };

        if !dark {
            crate::host::power::wake_display();
        }

        if !crate::host::desktop::follow() {
            return UnlockOutcome {
                state: UnlockState::Failed,
                detail: Some("failed to attach to secure desktop".into()),
            };
        }

        if !crate::host::desktop::input_is_secure() {
            BREAKER.lock().unwrap_or_else(|e| e.into_inner()).reset();
            return UnlockOutcome {
                state: UnlockState::NotLocked,
                detail: None,
            };
        }

        if is_uac_foreground() {
            return UnlockOutcome {
                state: UnlockState::Blocked,
                detail: Some("UAC prompt is active".into()),
            };
        }

        if !is_logon_ui_foreground() {
            tap_scancode(CURTAIN_DISMISS_SCAN);
            let start = Instant::now();
            let mut retried = false;
            loop {
                std::thread::sleep(CURTAIN_POLL);
                if matches!(probe_lock_state(), LockProbe::Unlocked)
                    && !crate::host::desktop::input_is_secure()
                {
                    BREAKER.lock().unwrap_or_else(|e| e.into_inner()).reset();
                    return UnlockOutcome {
                        state: UnlockState::NotLocked,
                        detail: None,
                    };
                }
                if is_uac_foreground() {
                    return UnlockOutcome {
                        state: UnlockState::Blocked,
                        detail: Some("UAC prompt is active".into()),
                    };
                }
                if is_logon_ui_foreground() || start.elapsed() >= CURTAIN_WAIT {
                    break;
                }
                if !retried && start.elapsed() >= CURTAIN_RETRY_SPACE_AT {
                    retried = true;
                    tap_scancode(CURTAIN_DISMISS_SCAN);
                }
            }
        }

        std::thread::sleep(FOCUS_SETTLE_WAIT);

        match probe_lock_state() {
            LockProbe::Unlocked => {
                BREAKER.lock().unwrap_or_else(|e| e.into_inner()).reset();
                return UnlockOutcome {
                    state: UnlockState::NotLocked,
                    detail: None,
                };
            }
            LockProbe::Unknown => {
                return UnlockOutcome {
                    state: UnlockState::Blocked,
                    detail: Some("unable to verify Windows lock state".into()),
                };
            }
            LockProbe::Locked { .. } => {}
        }
        if is_uac_foreground() {
            return UnlockOutcome {
                state: UnlockState::Blocked,
                detail: Some("UAC prompt is active".into()),
            };
        }
        if !is_logon_ui_foreground() {
            return UnlockOutcome {
                state: UnlockState::Blocked,
                detail: Some("LogonUI is not active in the foreground".into()),
            };
        }

        for &b in pin.as_bytes() {
            if !crate::host::desktop::input_is_secure() || !is_logon_ui_foreground() {
                break;
            }
            tap_unicode_digit(b);
            std::thread::sleep(DIGIT_GAP);
        }
        drop(pin);

        let wait_start = Instant::now();
        while wait_start.elapsed() < UNLOCK_WAIT {
            std::thread::sleep(UNLOCK_POLL);
            let p = probe_lock_state();
            if matches!(p, LockProbe::Unlocked) && !crate::host::desktop::input_is_secure() {
                BREAKER.lock().unwrap_or_else(|e| e.into_inner()).reset();
                info!("windows auto-unlock succeeded");
                return UnlockOutcome {
                    state: UnlockState::Unlocked,
                    detail: None,
                };
            }
        }

        let current_pid =
            find_process_in_session(session_id, "LogonUI.exe").or(initial_logon_ui_pid);
        BREAKER
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .trip(current_pid);
        warn!("windows auto-unlock timed out; pausing retries for current lock cycle");
        UnlockOutcome {
            state: UnlockState::Failed,
            detail: Some("PIN was not accepted or screen remained locked".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_prevents_uac_mis_trigger() {
        assert_eq!(
            classify_lock_state(SessionLockFlag::Unlocked, true, Some(999), true),
            LockProbe::Unlocked
        );
        assert_eq!(
            classify_lock_state(SessionLockFlag::Unlocked, false, None, false),
            LockProbe::Unlocked
        );

        assert_eq!(
            classify_lock_state(SessionLockFlag::Locked, true, Some(42), false),
            LockProbe::Locked {
                logon_ui_pid: Some(42)
            }
        );
        assert_eq!(
            classify_lock_state(SessionLockFlag::Locked, false, Some(42), false),
            LockProbe::Unknown
        );

        assert_eq!(
            classify_lock_state(SessionLockFlag::Unknown, true, Some(100), false),
            LockProbe::Locked {
                logon_ui_pid: Some(100)
            }
        );
        assert_eq!(
            classify_lock_state(SessionLockFlag::Unknown, true, None, true),
            LockProbe::Locked { logon_ui_pid: None }
        );
        assert_eq!(
            classify_lock_state(SessionLockFlag::Unknown, true, None, false),
            LockProbe::Unknown
        );
        assert_eq!(
            classify_lock_state(SessionLockFlag::Unknown, false, Some(100), true),
            LockProbe::Unlocked
        );
    }

    #[test]
    fn breaker_trips_and_resets_across_lock_cycles() {
        let mut b = Breaker::new();
        assert!(!b.is_blocked());

        b.trip(Some(100));
        assert!(b.is_blocked());
        b.observe(LockProbe::Unknown);
        assert!(b.is_blocked());
        b.observe(LockProbe::Locked {
            logon_ui_pid: Some(100),
        });
        assert!(b.is_blocked());
        b.observe(LockProbe::Locked { logon_ui_pid: None });
        assert!(b.is_blocked());

        b.observe(LockProbe::Unlocked);
        assert!(!b.is_blocked());

        b.trip(Some(100));
        assert!(b.is_blocked());
        b.observe(LockProbe::Locked {
            logon_ui_pid: Some(200),
        });
        assert!(!b.is_blocked());
    }

    #[test]
    fn digit_scancodes_cover_digits_without_enter() {
        let expected = [
            (b'1', 0x02),
            (b'2', 0x03),
            (b'3', 0x04),
            (b'4', 0x05),
            (b'5', 0x06),
            (b'6', 0x07),
            (b'7', 0x08),
            (b'8', 0x09),
            (b'9', 0x0A),
            (b'0', 0x0B),
        ];
        for (digit, sc) in expected {
            assert_eq!(digit_scancode(digit), Some(sc));
            assert_ne!(sc, 0x1C, "must never map to Enter");
        }
        for &bad in b"\r\na -" {
            assert_eq!(digit_scancode(bad), None);
        }
    }

    #[test]
    fn exe_name_matching_is_case_insensitive_basename() {
        assert!(is_exe_name(r"C:\Windows\System32\LogonUI.exe", "logonui.exe"));
        assert!(is_exe_name(r"C:\Windows\System32\consent.exe", "CONSENT.EXE"));
        assert!(is_exe_name("LogonUI.exe", "logonui.exe"));
        assert!(!is_exe_name(r"C:\Windows\System32\LockApp.exe", "LogonUI.exe"));
        assert!(!is_exe_name(r"C:\fakeLogonUI.exe", "LogonUI.exe"));
    }

    #[test]
    fn pin_buf_redacts_debug_and_zeroizes_on_drop() {
        let p = PinBuf("135790".to_string());
        let dbg = format!("{p:?}");
        assert!(!dbg.contains("135790"));
        assert!(dbg.contains("REDACTED"));
        let mut s = "246810".to_string();
        zeroize_string(&mut s);
        assert!(s.is_empty());
    }

    #[test]
    fn system32_exe_matching_rejects_spoofed_paths() {
        let sys32 = r"C:\Windows\System32";
        assert!(is_system32_exe(
            r"C:\Windows\System32\LogonUI.exe",
            sys32,
            "LogonUI.exe"
        ));
        assert!(is_system32_exe(
            r"c:\windows\system32\logonui.exe",
            r"C:\Windows\System32\",
            "LogonUI.exe"
        ));
        assert!(is_system32_exe(
            r"\\?\C:\Windows\System32\consent.exe",
            sys32,
            "consent.exe"
        ));
        assert!(!is_system32_exe(
            r"C:\Temp\LogonUI.exe",
            sys32,
            "LogonUI.exe"
        ));
        assert!(!is_system32_exe(
            r"C:\Windows\System32_evil\LogonUI.exe",
            sys32,
            "LogonUI.exe"
        ));
        assert!(!is_system32_exe(
            r"C:\Windows\System32\sub\LogonUI.exe",
            sys32,
            "LogonUI.exe"
        ));
        assert!(!is_system32_exe(
            r"C:\Windows\System32\fakeLogonUI.exe",
            sys32,
            "LogonUI.exe"
        ));
        assert!(!is_system32_exe(r"LogonUI.exe", sys32, "LogonUI.exe"));
        assert!(!is_system32_exe(
            r"C:\Windows\System32\LogonUI.exe",
            "",
            "LogonUI.exe"
        ));
        assert!(!is_system32_exe(
            r"C:\Windows\System32\LogonUI.exe",
            sys32,
            ""
        ));
    }
}
