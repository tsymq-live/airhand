//! Windows 锁屏自动解锁（仅支持 Windows Hello 纯数字 PIN）。
//!
//! * 仅在 Windows 系统服务（`--agent`，以 SYSTEM 身份运行于控制台会话）中执行：
//!   普通用户权限的托盘被控端无法打开 `Winlogon` 安全桌面或向锁屏注入按键，直接返回 [`UnlockState::Unsupported`]。
//! * 严格区分锁屏与 UAC（`consent.exe`）：`WTS_SESSIONSTATE_UNLOCK` 一律视作未锁屏（即使安全桌面处于激活状态），
//!   并且切换到安全桌面后会再次检查前台窗口进程，绝不向 UAC 对话框注入 PIN。
//! * 单次失败熔断：一次尝试输入并等待超时仍未解锁后，在同一锁屏周期内暂停后续自动重试，直到观察到会话解锁或
//!   新的 `LogonUI.exe` 实例出现（即重新锁屏）才重置熔断器。
//! * 线程隔离：必须使用短生命周期的独立 OS 线程（而非 tokio `spawn_blocking`）调用 [`super::desktop::follow`]，
//!   避免 `SetThreadDesktop` 永久污染公共线程池线程。

#[cfg(windows)]
use std::sync::Mutex;
#[cfg(windows)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use airhand_proto::session::{UnlockState, valid_unlock_pin};
#[cfg(windows)]
use tracing::{info, warn};

/// 自动解锁执行结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlockOutcome {
    pub state: UnlockState,
    pub detail: Option<String>,
}

/// Windows 会话锁屏标志（来自 `WTSINFOEX_LEVEL1_W::SessionFlags`）
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLockFlag {
    Locked,
    Unlocked,
    Unknown,
}

/// 综合检测得到的当前锁屏状态
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockProbe {
    Locked { logon_ui_pid: Option<u32> },
    Unlocked,
    Unknown,
}

/// 结合 `WTSSessionInfoEx`、当前是否位于 `Winlogon` 安全桌面、`LogonUI.exe` 进程及用户令牌状态判定锁屏。
///
/// 关键不变量：当会话明确报告为已解锁（`SessionLockFlag::Unlocked`）时，即使 `input_is_secure` 为真
/// （例如弹出了 UAC 提权框 `consent.exe`），也一律判定为 [`LockProbe::Unlocked`]，避免误触自动解锁。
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

/// 同一锁屏周期内的单次失败熔断器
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

    /// 观察到会话已解锁、或出现了新的 `LogonUI.exe` 进程（新一次锁屏周期）时自动重置熔断器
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

/// 把 ASCII 数字 `'0'..='9'` 映射到标准硬件扫描码（主键盘数字行 `0x02..=0x0B`）。
///
/// 不包含也不会映射回车键：Windows Hello 纯数字 PIN 在输入完最后一位后会自动提交。
#[cfg(any(windows, test))]
pub fn digit_scancode(b: u8) -> Option<u16> {
    match b {
        b'1'..=b'9' => Some(u16::from(b - b'1') + 0x02),
        b'0' => Some(0x0B),
        _ => None,
    }
}

/// 判断完整路径或文件名是否匹配指定的可执行文件名（ASCII 不区分大小写）
#[cfg(any(windows, test))]
pub fn is_exe_name(path_or_name: &str, target: &str) -> bool {
    let base = path_or_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path_or_name);
    base.eq_ignore_ascii_case(target)
}

fn zeroize_string(s: &mut String) {
    // 全部写成 0x00 后仍保持合法 UTF-8，再 clear 以清空长度；避免释放后残留明文 PIN
    unsafe {
        for b in s.as_bytes_mut() {
            std::ptr::write_volatile(b, 0);
        }
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
    }
    s.clear();
}

/// 持有明文 PIN 的缓冲，退出作用域或 panic 时自动清零，[`std::fmt::Debug`] 不输出内容
struct PinBuf(String);

impl PinBuf {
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

/// 轻量观察当前会话的锁屏状态以重置熔断器（在桌面会话启动或显示器轮询时调用）
pub fn observe_session_state() {
    #[cfg(windows)]
    if crate::winsvc::is_agent() {
        let probe = imp::probe_lock_state();
        BREAKER.lock().unwrap_or_else(|e| e.into_inner()).observe(probe);
    }
}

/// 触发一次锁屏自动解锁（仅支持 Windows 系统服务模式下的 Windows Hello 纯数字 PIN）
pub async fn trigger(pin: String, dark: bool) -> UnlockOutcome {
    let pin = PinBuf(pin);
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
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::RemoteDesktop::{
        ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE, WTS_SESSIONSTATE_LOCK,
        WTS_SESSIONSTATE_UNLOCK, WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSINFOEXW,
        WTSQuerySessionInformationW, WTSQueryUserToken, WTSSessionInfoEx,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
        SendInput, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    use windows::core::PWSTR;

    const CURTAIN_DISMISS_SCAN: u16 = 0x39; // Space
    const CURTAIN_WAIT: Duration = Duration::from_millis(2500);
    const CURTAIN_RETRY_SPACE_AT: Duration = Duration::from_millis(1200);
    const CURTAIN_POLL: Duration = Duration::from_millis(100);
    const FOCUS_SETTLE_WAIT: Duration = Duration::from_millis(350);
    const KEY_HOLD: Duration = Duration::from_millis(15);
    const DIGIT_GAP: Duration = Duration::from_millis(30);
    const UNLOCK_WAIT: Duration = Duration::from_millis(4000);
    const UNLOCK_POLL: Duration = Duration::from_millis(100);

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
                unsafe {
                    let _ = CloseHandle(token);
                }
                false
            }
            Err(e) => e.code() == ERROR_NO_TOKEN.to_hresult(),
        }
    }

    fn find_process_in_session(session_id: u32, target_exe: &str) -> Option<u32> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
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
                {
                    found = Some(entry.th32ProcessID);
                    break;
                }
            }
            ok = unsafe { Process32NextW(snap, &mut entry) }.is_ok();
        }
        unsafe {
            let _ = CloseHandle(snap);
        }
        found
    }

    fn foreground_exe_name() -> Option<String> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return None;
        }
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let res = unsafe {
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
        };
        unsafe {
            let _ = CloseHandle(h);
        }
        res.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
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

    fn is_uac_foreground() -> bool {
        foreground_exe_name()
            .as_deref()
            .is_some_and(|p| is_exe_name(p, "consent.exe"))
    }

    fn is_logon_ui_foreground() -> bool {
        foreground_exe_name()
            .as_deref()
            .is_some_and(|p| is_exe_name(p, "LogonUI.exe"))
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

        // 若当前是锁屏壁纸遮罩（如 LockApp.exe），先发空格键唤出 PIN 输入界面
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

        // 等待 LogonUI 文本框获取焦点
        std::thread::sleep(FOCUS_SETTLE_WAIT);

        // 注入前最后确认仍处于锁屏且非 UAC 界面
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

        // 逐位注入纯数字扫描码；绝不发送回车（Windows Hello 纯数字 PIN 满位后自动提交）
        for &b in pin.as_bytes() {
            if !crate::host::desktop::input_is_secure() {
                break;
            }
            let Some(sc) = digit_scancode(b) else {
                continue;
            };
            tap_scancode(sc);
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
        // Unlocked + 安全桌面（UAC consent.exe 弹窗）必须始终判为 Unlocked
        assert_eq!(
            classify_lock_state(SessionLockFlag::Unlocked, true, Some(999), true),
            LockProbe::Unlocked
        );
        assert_eq!(
            classify_lock_state(SessionLockFlag::Unlocked, false, None, false),
            LockProbe::Unlocked
        );

        // Locked 需要安全桌面激活才确定处于锁屏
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

        // Unknown + Winlogon + (LogonUI.exe 或 ERROR_NO_TOKEN) 判定为 Locked（Win10/11 冷启动开机界面）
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

        // 失败一次即熔断；同一 LogonUI PID 或 Unknown 下保持熔断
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

        // 观察到解锁：重置熔断
        b.observe(LockProbe::Unlocked);
        assert!(!b.is_blocked());

        // 再次失败熔断后，若检测到新的 LogonUI.exe PID（新一轮锁屏），重置熔断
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
        for bad in [b'\r', b'\n', b'a', b' ', b'-'] {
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
}
