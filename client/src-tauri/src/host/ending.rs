use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tracing::info;

use super::virtual_display;

pub const RECONNECT: Duration = Duration::from_secs(30);
const PRESENT: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
struct State {
    live: HashMap<u64, bool>,
    waiting: bool,
    waiting_desktop: bool,
    epoch: u64,
    stopping: bool,
    local: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Nothing,
    Wait(u64),
    Release,
    End,
}

impl State {
    fn join(&mut self, session_id: u64, desktop: bool) -> bool {
        let first = desktop && !self.waiting_desktop && !self.live.values().any(|&d| d);
        self.live.insert(session_id, desktop);
        first && !self.stopping
    }

    fn leave(&mut self, session_id: u64, clean: bool) -> Action {
        self.leave_at(session_id, clean, Instant::now())
    }

    fn leave_at(&mut self, session_id: u64, clean: bool, now: Instant) -> Action {
        let Some(desktop) = self.live.remove(&session_id) else {
            return Action::Nothing;
        };
        if self.stopping {
            return Action::Nothing;
        }
        if !clean {
            if self.someone_here(now) {
                info!(
                    session_id,
                    "someone at the computer wants to use it, not waiting for the controller"
                );
                return self.stop_waiting();
            }
            self.epoch += 1;
            self.waiting = true;
            self.waiting_desktop |= desktop;
            return Action::Wait(self.epoch);
        }
        if !self.live.is_empty() {
            return if self.waiting {
                Action::Nothing
            } else {
                Action::Release
            };
        }
        self.stop_waiting()
    }

    fn expire(&mut self, epoch: u64) -> Action {
        if epoch != self.epoch || !self.waiting || self.stopping {
            return Action::Nothing;
        }
        self.stop_waiting()
    }

    #[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
    fn local_input(&mut self, now: Instant) -> Action {
        if self.stopping {
            return Action::Nothing;
        }
        if self.waiting {
            return self.stop_waiting();
        }
        self.local = Some(now);
        Action::Nothing
    }

    fn someone_here(&self, now: Instant) -> bool {
        self.local
            .is_some_and(|t| now.saturating_duration_since(t) < PRESENT)
    }

    fn stop_waiting(&mut self) -> Action {
        self.epoch += 1;
        self.waiting = false;
        self.waiting_desktop = false;
        self.local = None;
        if self.live.is_empty() {
            Action::End
        } else {
            Action::Release
        }
    }

    fn stop(&mut self) -> bool {
        if self.stopping {
            return false;
        }
        self.stopping = true;
        self.epoch += 1;
        !self.live.is_empty() || self.waiting
    }
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap()
}

struct Presence {
    session_id: u64,
    ended: bool,
}

impl Presence {
    fn end(mut self, clean: bool) {
        self.ended = true;
        leave(self.session_id, clean);
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        if !self.ended {
            leave(self.session_id, false);
        }
    }
}

#[derive(Clone, Default)]
pub struct Slot(Arc<Mutex<Option<Presence>>>);

impl Slot {
    pub fn confirmed(&self, session_id: u64, desktop: bool) -> bool {
        let mut p = self.0.lock().unwrap();
        if p.is_some() {
            return false;
        }
        let first = state().join(session_id, desktop);
        *p = Some(Presence {
            session_id,
            ended: false,
        });
        first
    }

    pub fn end(&self, clean: bool) {
        let p = self.0.lock().unwrap().take();
        if let Some(p) = p {
            p.end(clean);
        }
    }
}

fn leave(session_id: u64, clean: bool) {
    let action = state().leave(session_id, clean);
    run(action);
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn local_input() {
    let action = state().local_input(Instant::now());
    if action != Action::Nothing {
        info!(
            "someone at the computer wants to use it, not waiting for the controller to reconnect"
        );
        spawn(move || run(action));
    }
}

static ENDED_TX: LazyLock<tokio::sync::broadcast::Sender<()>> =
    LazyLock::new(|| tokio::sync::broadcast::channel(8).0);

pub fn subscribe_ended() -> tokio::sync::broadcast::Receiver<()> {
    ENDED_TX.subscribe()
}

fn run(action: Action) {
    match action {
        Action::Nothing => {}
        Action::Release => virtual_display::release_privacy(),
        Action::Wait(epoch) => spawn(move || {
            std::thread::sleep(RECONNECT);
            let action = state().expire(epoch);
            run(action);
        }),
        Action::End => spawn(|| {
            info!("the remote control ended");
            let _ = ENDED_TX.send(());
            let mut locked = lock();
            if !locked && lock_on_end() {
                tracing::warn!("screen lock did not confirm; retrying before releasing privacy");
                std::thread::sleep(std::time::Duration::from_millis(500));
                locked = lock();
                if !locked {
                    tracing::warn!("screen lock retry failed; releasing privacy display");
                }
            }
            virtual_display::release_privacy();
        }),
    }
}

fn spawn(f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new()
        .name("airhand-session-end".into())
        .spawn(f)
    {
        tracing::warn!("can't handle the end of the remote control: {e}");
    }
}

static LOCK_ON_END: LazyLock<AtomicBool> =
    LazyLock::new(|| AtomicBool::new(crate::config::settings().lock_on_end));

pub fn lock_on_end() -> bool {
    LOCK_ON_END.load(Ordering::Relaxed)
}

pub fn set_lock_on_end(on: bool) {
    LOCK_ON_END.store(on, Ordering::Relaxed);
}

fn lock() -> bool {
    if !lock_on_end() {
        return true;
    }
    if cfg!(test) {
        return true;
    }
    lock_now()
}

/// 明确请求锁屏时不依赖“结束远程后锁屏”的偏好。测试不能锁运行测试的电脑。
pub(super) fn lock_now() -> bool {
    if cfg!(test) {
        return false;
    }
    info!("locking the screen");
    imp::lock()
}

pub fn shutdown() {
    if state().stop() {
        info!("stopping with a remote control going on");
        let _ = lock();
    }
    super::audio::mute::shutdown();
}

#[cfg(windows)]
mod imp {
    use std::time::{Duration, Instant};

    use tracing::{info, warn};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{ImpersonateLoggedOnUser, RevertToSelf};
    use windows::Win32::System::RemoteDesktop::{
        WTSGetActiveConsoleSessionId, WTSQueryUserToken,
    };
    use windows::Win32::System::Shutdown::LockWorkStation;

    const SHOWN: Duration = Duration::from_secs(4);

    struct TokenGuard(HANDLE);

    impl Drop for TokenGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    struct ImpersonationGuard;

    impl Drop for ImpersonationGuard {
        fn drop(&mut self) {
            unsafe {
                if let Err(e) = RevertToSelf() {
                    warn!("RevertToSelf failed after LockWorkStation: {e}");
                }
            }
        }
    }

    pub fn lock() -> bool {
        if crate::host::desktop::input_is_secure() {
            return true;
        }
        if let Err(e) = lock_console_session() {
            info!("can't lock the screen: {e}");
            return false;
        }
        let deadline = Instant::now() + SHOWN;
        while !crate::host::desktop::input_is_secure() {
            if Instant::now() >= deadline {
                info!("the lock screen didn't show up in time");
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    fn lock_console_session() -> windows::core::Result<()> {
        unsafe {
            let session_id = WTSGetActiveConsoleSessionId();
            if session_id != u32::MAX {
                let mut token = HANDLE::default();
                if WTSQueryUserToken(session_id, &mut token).is_ok() {
                    let _token = TokenGuard(token);
                    if ImpersonateLoggedOnUser(token).is_ok() {
                        let _impersonation = ImpersonationGuard;
                        return LockWorkStation();
                    }
                }
            }
            LockWorkStation()
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use tracing::{info, warn};

    use crate::host::macos;

    const SHOWN: Duration = Duration::from_secs(4);
    const DRAWN: Duration = Duration::from_millis(500);

    type LockScreenFn = extern "C" fn() -> i32;
    static SAC_LOCK_SCREEN: OnceLock<Option<LockScreenFn>> = OnceLock::new();

    pub fn lock() -> bool {
        if macos::screen_locked() == Some(true) {
            return true;
        }
        if !request() {
            return false;
        }
        let deadline = Instant::now() + SHOWN;
        while macos::screen_locked() != Some(true) {
            if Instant::now() >= deadline {
                info!("the lock screen didn't show up in time");
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(DRAWN);
        true
    }

    fn load_lock_fn() -> Option<LockScreenFn> {
        unsafe {
            let lib = libc::dlopen(
                c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login"
                    .as_ptr(),
                libc::RTLD_LAZY,
            );
            if lib.is_null() {
                warn!("can't lock the screen: login.framework isn't there");
                return None;
            }
            let f = libc::dlsym(lib, c"SACLockScreenImmediate".as_ptr());
            if f.is_null() {
                warn!("can't lock the screen: SACLockScreenImmediate isn't there");
                return None;
            }
            Some(std::mem::transmute::<*mut libc::c_void, LockScreenFn>(f))
        }
    }

    fn request() -> bool {
        let Some(f) = *SAC_LOCK_SCREEN.get_or_init(load_lock_fn) else {
            return false;
        };
        let r = f();
        if r != 0 {
            warn!("can't lock the screen: SACLockScreenImmediate returned {r}");
        }
        r == 0
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use std::process::{Command, Stdio};

    use tracing::warn;

    pub fn lock() -> bool {
        let ok = |program: &str, args: &[&str]| {
            Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let locked = ok("loginctl", &["lock-session"]) || ok("xdg-screensaver", &["lock"]);
        if !locked {
            warn!(
                "can't lock the screen: neither loginctl lock-session nor xdg-screensaver lock worked"
            );
        }
        locked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_end_ends_now() {
        let mut s = State::default();
        assert_eq!(s.leave(1, true), Action::Nothing);
        assert!(s.join(1, true));
        assert_eq!(s.leave(1, true), Action::End);
        assert_eq!(s.leave(1, true), Action::Nothing);
        assert!(s.join(2, true));
    }

    #[test]
    fn a_dropped_session_gets_time_to_come_back() {
        let mut s = State::default();
        assert!(s.join(1, true));
        let Action::Wait(first) = s.leave(1, false) else {
            panic!()
        };
        assert!(!s.join(2, true));
        let Action::Wait(second) = s.leave(2, false) else {
            panic!()
        };
        assert_eq!(s.expire(first), Action::Nothing);
        assert_eq!(s.expire(second), Action::End);
        assert_eq!(s.expire(second), Action::Nothing);
        assert!(s.join(3, true));
    }

    #[test]
    fn a_reconnected_session_keeps_it_going() {
        let mut s = State::default();
        assert!(s.join(1, true));
        let Action::Wait(e) = s.leave(1, false) else {
            panic!()
        };
        assert!(!s.join(2, true));
        assert_eq!(s.expire(e), Action::Release);
        assert_eq!(s.leave(2, true), Action::End);
    }

    #[test]
    fn the_last_one_ends_it() {
        let mut s = State::default();
        assert!(s.join(1, true));
        assert!(!s.join(2, true));
        assert_eq!(s.leave(1, true), Action::Release);
        assert_eq!(s.leave(2, true), Action::End);
    }

    #[test]
    fn non_desktop_sessions_do_not_start_or_extend_a_desktop_round() {
        let mut s = State::default();
        assert!(!s.join(1, false));
        assert!(s.join(2, true));
        assert_eq!(s.leave(2, true), Action::Release);
        assert!(s.join(3, true));
        let Action::Wait(epoch) = s.leave(3, false) else {
            panic!()
        };
        assert_eq!(s.expire(epoch), Action::Release);
        assert!(s.join(4, true));
        assert_eq!(s.leave(4, true), Action::Release);
        assert!(matches!(s.leave(1, false), Action::Wait(_)));
        assert!(s.join(5, true));
    }

    #[test]
    fn a_clean_end_while_one_is_waiting() {
        let mut s = State::default();
        s.join(1, true);
        s.join(2, true);
        s.join(3, true);
        let Action::Wait(e) = s.leave(1, false) else {
            panic!()
        };
        assert_eq!(s.leave(2, true), Action::Nothing);
        assert_eq!(s.leave(3, true), Action::End);
        assert_eq!(s.expire(e), Action::Nothing);
    }

    #[test]
    fn stopping_locks_if_someone_was_in_control() {
        let mut s = State::default();
        assert!(!s.stop());

        let mut s = State::default();
        s.join(1, true);
        assert!(s.stop());
        assert!(!s.stop());
        assert_eq!(s.leave(1, false), Action::Nothing);

        let mut s = State::default();
        s.join(1, true);
        let Action::Wait(e) = s.leave(1, false) else {
            panic!()
        };
        assert!(s.stop());
        assert_eq!(s.expire(e), Action::Nothing);
    }

    #[test]
    fn someone_at_the_computer_stops_the_wait() {
        let t0 = Instant::now();
        let mut s = State::default();
        s.join(1, true);
        let Action::Wait(e) = s.leave_at(1, false, t0) else {
            panic!()
        };
        assert_eq!(s.local_input(t0), Action::End);
        assert_eq!(s.expire(e), Action::Nothing);
        assert!(s.join(2, true));
        assert!(matches!(s.leave_at(2, false, t0), Action::Wait(_)));
    }

    #[test]
    fn a_recent_press_skips_the_wait() {
        let t0 = Instant::now();
        let mut s = State::default();
        s.join(1, true);
        assert_eq!(s.local_input(t0), Action::Nothing);
        assert_eq!(
            s.leave_at(1, false, t0 + Duration::from_secs(10)),
            Action::End
        );

        let mut s = State::default();
        s.join(1, true);
        s.local_input(t0);
        assert!(matches!(
            s.leave_at(1, false, t0 + PRESENT),
            Action::Wait(_)
        ));
    }

    #[test]
    fn others_still_connected() {
        let t0 = Instant::now();
        let mut s = State::default();
        s.join(1, true);
        s.join(2, true);
        let Action::Wait(e) = s.leave_at(1, false, t0) else {
            panic!()
        };
        assert_eq!(s.local_input(t0), Action::Release);
        assert_eq!(s.expire(e), Action::Nothing);
        assert_eq!(s.local_input(t0), Action::Nothing);
        assert_eq!(s.leave_at(2, true, t0), Action::End);
    }
}
