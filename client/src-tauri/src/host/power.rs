use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "macos")]
use std::time::Duration;

pub struct Awake(());

pub struct Hosting(());

#[cfg(target_os = "macos")]
const POWER_CHECK: Duration = Duration::from_secs(30);

#[cfg(windows)]
mod imp {
    use std::sync::Mutex;

    use tracing::{info, warn};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Power::{
        ES_DISPLAY_REQUIRED, PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired,
        PowerRequestSystemRequired, PowerSetRequest, SetThreadExecutionState,
    };
    use windows::Win32::System::Threading::{
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
    };
    use windows::core::{PWSTR, w};

    static STATE: Mutex<(usize, usize)> = Mutex::new((0, 0));

    const REQUESTS: [windows::Win32::System::Power::POWER_REQUEST_TYPE; 2] =
        [PowerRequestSystemRequired, PowerRequestDisplayRequired];

    pub fn acquire() {
        let mut st = STATE.lock().unwrap();
        st.0 += 1;
        if st.0 > 1 {
            return;
        }
        let reason = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(
                    w!("Airhand Plus: a remote session is active").as_ptr() as *mut u16
                ),
            },
        };
        match unsafe { PowerCreateRequest(&reason) } {
            Ok(h) => {
                for r in REQUESTS {
                    if let Err(e) = unsafe { PowerSetRequest(h, r) } {
                        warn!("can't keep the computer awake ({r:?}): {e}");
                    }
                }
                st.1 = h.0 as usize;
                info!("keeping the display on while controllers are connected");
            }
            Err(e) => warn!("can't create a power request: {e}"),
        }
    }

    pub fn release() {
        let mut st = STATE.lock().unwrap();
        st.0 = st.0.saturating_sub(1);
        if st.0 > 0 || st.1 == 0 {
            return;
        }
        let h = HANDLE(std::mem::take(&mut st.1) as *mut _);
        unsafe {
            for r in REQUESTS {
                let _ = PowerClearRequest(h, r);
            }
            let _ = CloseHandle(h);
        }
        info!("the display may turn off again");
    }

    pub fn wake_display() {
        unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) };
    }

    pub struct SystemRequest(usize);

    pub fn system_request() -> SystemRequest {
        let reason = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(
                    w!("Airhand Plus: a remote terminal is open").as_ptr() as *mut u16
                ),
            },
        };
        match unsafe { PowerCreateRequest(&reason) } {
            Ok(h) => {
                if let Err(e) = unsafe { PowerSetRequest(h, PowerRequestSystemRequired) } {
                    warn!("can't keep the computer awake: {e}");
                }
                SystemRequest(h.0 as usize)
            }
            Err(e) => {
                warn!("can't create a power request: {e}");
                SystemRequest(0)
            }
        }
    }

    impl Drop for SystemRequest {
        fn drop(&mut self) {
            if self.0 == 0 {
                return;
            }
            let h = HANDLE(self.0 as *mut _);
            unsafe {
                let _ = PowerClearRequest(h, PowerRequestSystemRequired);
                let _ = CloseHandle(h);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ptr::NonNull;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use objc2_core_foundation::{CFRetained, CFString, CFType};
    use tracing::{debug, info, warn};

    type AssertionId = u32;
    const LEVEL_ON: u32 = 255;
    const USER_ACTIVE_LOCAL: u32 = 0;
    const SUCCESS: i32 = 0;
    const NO_IDLE_DISPLAY_SLEEP: &str = "PreventUserIdleDisplaySleep";
    const NO_IDLE_SLEEP: &str = "PreventUserIdleSystemSleep";
    const NO_SLEEP: &str = "PreventSystemSleep";
    const AC_POWER: &str = "AC Power";
    const WAKE_EVERY: Duration = Duration::from_secs(2);

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            kind: &CFString,
            level: u32,
            name: &CFString,
            id: *mut AssertionId,
        ) -> i32;
        fn IOPMAssertionRelease(id: AssertionId) -> i32;
        fn IOPMAssertionDeclareUserActivity(
            name: &CFString,
            user: u32,
            id: *mut AssertionId,
        ) -> i32;
        fn IOPSCopyPowerSourcesInfo() -> Option<NonNull<CFType>>;
        fn IOPSGetProvidingPowerSourceType(snapshot: &CFType) -> Option<NonNull<CFString>>;
    }

    fn create(kind: &str, name: &str) -> Option<AssertionId> {
        let (k, n) = (CFString::from_str(kind), CFString::from_str(name));
        let mut id = 0;
        let r = unsafe { IOPMAssertionCreateWithName(&k, LEVEL_ON, &n, &mut id) };
        if r != SUCCESS {
            warn!("can't create the power assertion {kind}: IOReturn {r:#x}");
            return None;
        }
        Some(id)
    }

    fn release(id: AssertionId) {
        unsafe { IOPMAssertionRelease(id) };
    }

    static SESSIONS: Mutex<(usize, Vec<AssertionId>)> = Mutex::new((0, Vec::new()));

    pub fn acquire() {
        let mut st = SESSIONS.lock().unwrap();
        st.0 += 1;
        if st.0 > 1 {
            return;
        }
        st.1 = [NO_IDLE_DISPLAY_SLEEP, NO_IDLE_SLEEP, NO_SLEEP]
            .into_iter()
            .filter_map(|k| create(k, "Airhand Plus: a remote session is active"))
            .collect();
        info!("keeping the display on while controllers are connected");
    }

    pub fn release_session() {
        let mut st = SESSIONS.lock().unwrap();
        st.0 = st.0.saturating_sub(1);
        if st.0 > 0 || st.1.is_empty() {
            return;
        }
        for id in std::mem::take(&mut st.1) {
            release(id);
        }
        info!("the display may turn off again");
    }

    static WOKEN: Mutex<(Option<Instant>, AssertionId)> = Mutex::new((None, 0));

    pub fn wake_display() {
        if lid_hides_everything() {
            debug!("the lid is closed and there's no other display: not waking the built-in one");
            return;
        }
        declare_activity(Wake::Session);
    }

    /// 合盖前已确认有预备屏。这里不能再经 `lid_hides_everything` 同步问 WindowServer（#102）。
    pub fn wake_standby_display() {
        // 管理线程缓存的电源状态可能已过时。拔掉电源或读不到时不代替用户叫醒显示器。
        if ac_power() == Some(true) {
            declare_activity(Wake::LidClose);
        }
    }

    enum Wake {
        Session,
        LidClose,
    }

    fn declare_activity(reason: Wake) {
        let mut st = WOKEN.lock().unwrap();
        let name = CFString::from_static_str(match reason {
            Wake::Session => {
                if st.0.is_some_and(|t| t.elapsed() < WAKE_EVERY) {
                    return;
                }
                st.0 = Some(Instant::now());
                "Airhand Plus: a controller is connected"
            }
            // 每次合盖最多一次，不能被上一个会话的限频挡住，也不耽误随后的会话叫醒屏幕。
            Wake::LidClose => "Airhand Plus: switching to the standby display on lid close",
        });
        let r = unsafe { IOPMAssertionDeclareUserActivity(&name, USER_ACTIVE_LOCAL, &mut st.1) };
        if r != SUCCESS {
            warn!("can't wake the display: IOReturn {r:#x}");
        } else if matches!(reason, Wake::LidClose) {
            info!("requested a display wake on lid close for the sleeping standby mirror");
        } else {
            debug!("declared user activity to wake the display");
        }
    }

    fn lid_hides_everything() -> bool {
        use objc2_core_graphics::CGDisplayIsBuiltin;
        crate::host::macos::lid_closed()
            && crate::host::macos::online_display_ids()
                .into_iter()
                .all(|id| CGDisplayIsBuiltin(id))
    }

    pub struct SystemRequest(Option<AssertionId>);

    pub fn system_request() -> SystemRequest {
        SystemRequest(create(NO_IDLE_SLEEP, "Airhand Plus: a remote terminal is open"))
    }

    impl Drop for SystemRequest {
        fn drop(&mut self) {
            if let Some(id) = self.0.take() {
                release(id);
            }
        }
    }

    pub struct Running(Option<AssertionId>);

    pub fn keep_running() -> Running {
        let id = create(NO_SLEEP, "Airhand Plus: a virtual display is in use");
        if id.is_some() {
            info!("preventing sleep while the virtual display is in use");
        }
        Running(id)
    }

    impl Drop for Running {
        fn drop(&mut self) {
            if let Some(id) = self.0.take() {
                release(id);
                info!("the computer may sleep when the lid is closed again");
            }
        }
    }

    pub fn on_ac() -> bool {
        ac_power().unwrap_or(true)
    }

    fn ac_power() -> Option<bool> {
        let snapshot = unsafe { IOPSCopyPowerSourcesInfo() }?;
        let snapshot = unsafe { CFRetained::from_raw(snapshot) };
        let kind = unsafe { IOPSGetProvidingPowerSourceType(&snapshot) }?;
        Some(unsafe { kind.as_ref() }.to_string() == AC_POWER)
    }

    struct Idle {
        hosts: usize,
        assertions: Vec<AssertionId>,
        watching: bool,
    }

    static IDLE: Mutex<Idle> = Mutex::new(Idle {
        hosts: 0,
        assertions: Vec::new(),
        watching: false,
    });

    fn wanted(st: &Idle) -> bool {
        st.hosts > 0 && super::prevent_sleep()
    }

    pub fn host_started() {
        IDLE.lock().unwrap().hosts += 1;
        refresh();
    }

    pub fn host_stopped() {
        {
            let mut st = IDLE.lock().unwrap();
            st.hosts = st.hosts.saturating_sub(1);
        }
        refresh();
    }

    pub fn refresh() {
        let mut st = IDLE.lock().unwrap();
        apply(&mut st);
        if wanted(&st) && !st.watching {
            st.watching = true;
            let spawned = std::thread::Builder::new()
                .name("airhand-plus-power".into())
                .spawn(watch);
            if let Err(e) = spawned {
                warn!("can't watch the power source: {e}");
                st.watching = false;
            }
        }
    }

    fn watch() {
        loop {
            std::thread::sleep(super::POWER_CHECK);
            let mut st = IDLE.lock().unwrap();
            apply(&mut st);
            if !wanted(&st) {
                st.watching = false;
                return;
            }
        }
    }

    fn apply(st: &mut Idle) {
        let wanted = wanted(st);
        let hold = wanted && on_ac();
        if hold && st.assertions.is_empty() {
            st.assertions = [NO_IDLE_SLEEP, NO_SLEEP]
                .into_iter()
                .filter_map(|k| create(k, "Airhand Plus: Prevent automatic sleeping"))
                .collect();
            if !st.assertions.is_empty() {
                info!(
                    "preventing sleep (also with the lid closed) while the host runs on AC power"
                );
            }
        } else if !hold && !st.assertions.is_empty() {
            for id in std::mem::take(&mut st.assertions) {
                release(id);
            }
            info!(on_battery = wanted, "the computer may sleep again");
        }
        #[cfg(not(test))]
        crate::host::virtual_display::set_ready(wanted);
    }

    #[cfg(test)]
    pub fn holding() -> bool {
        !IDLE.lock().unwrap().assertions.is_empty()
    }

    #[cfg(test)]
    pub fn session_assertions() -> usize {
        SESSIONS.lock().unwrap().1.len()
    }
}

pub fn keep_awake() -> Awake {
    #[cfg(any(windows, target_os = "macos"))]
    imp::acquire();
    Awake(())
}

impl Drop for Awake {
    fn drop(&mut self) {
        #[cfg(windows)]
        imp::release();
        #[cfg(target_os = "macos")]
        imp::release_session();
    }
}

pub struct StayUp {
    #[cfg(any(windows, target_os = "macos"))]
    _request: imp::SystemRequest,
}

pub fn stay_up() -> StayUp {
    StayUp {
        #[cfg(any(windows, target_os = "macos"))]
        _request: imp::system_request(),
    }
}

#[cfg(target_os = "macos")]
pub use imp::Running;

#[cfg(target_os = "macos")]
pub(super) use imp::wake_standby_display;

#[cfg(target_os = "macos")]
pub fn keep_running() -> Running {
    imp::keep_running()
}

#[cfg(target_os = "macos")]
pub fn on_ac() -> bool {
    imp::on_ac()
}

pub fn wake_display() {
    #[cfg(any(windows, target_os = "macos"))]
    imp::wake_display();
}

static PREVENT_SLEEP: LazyLock<AtomicBool> =
    LazyLock::new(|| AtomicBool::new(crate::config::settings().prevent_sleep));

pub fn prevent_sleep() -> bool {
    PREVENT_SLEEP.load(Ordering::Relaxed)
}

pub fn set_prevent_sleep(on: bool) {
    PREVENT_SLEEP.store(on, Ordering::Relaxed);
    #[cfg(target_os = "macos")]
    imp::refresh();
}

pub fn hosting() -> Hosting {
    #[cfg(target_os = "macos")]
    imp::host_started();
    Hosting(())
}

impl Drop for Hosting {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        imp::host_stopped();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn session_assertions_follow_sessions() {
        let a = keep_awake();
        let b = keep_awake();
        assert_eq!(imp::session_assertions(), 3);
        drop(a);
        assert_eq!(imp::session_assertions(), 3, "还有一个会话");
        drop(b);
        assert_eq!(imp::session_assertions(), 0);
    }

    #[test]
    fn prevent_sleep_follows_setting_and_host() {
        let was = prevent_sleep();
        set_prevent_sleep(false);
        let host = hosting();
        assert!(!imp::holding());
        set_prevent_sleep(true);
        let ac = imp::on_ac();
        println!("外接电源：{ac}");
        assert_eq!(imp::holding(), ac);
        drop(host);
        assert!(!imp::holding());
        let host = hosting();
        assert_eq!(imp::holding(), ac);
        set_prevent_sleep(false);
        assert!(!imp::holding());
        drop(host);
        set_prevent_sleep(was);
    }

    #[test]
    #[ignore]
    fn shows_in_pmset() {
        let pmset = || {
            let out = std::process::Command::new("/usr/bin/pmset")
                .args(["-g", "assertions"])
                .output()
                .expect("pmset");
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.lines()
                .filter(|l| l.contains("Airhand Plus"))
                .map(str::trim)
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let was = prevent_sleep();
        let awake = keep_awake();
        let host = hosting();
        set_prevent_sleep(true);
        let held = pmset();
        println!("{held:#?}");
        let has =
            |kind: &str, name: &str| held.iter().any(|l| l.contains(kind) && l.contains(name));
        assert!(has("PreventUserIdleDisplaySleep", "remote session"));
        assert!(has("PreventUserIdleSystemSleep", "remote session"));
        assert!(has("PreventSystemSleep", "remote session"));
        assert!(has(
            "PreventUserIdleSystemSleep",
            "Prevent automatic sleeping"
        ));
        assert!(has("PreventSystemSleep", "Prevent automatic sleeping"));
        drop(awake);
        drop(host);
        set_prevent_sleep(was);
        assert_eq!(pmset(), Vec::<String>::new());
    }
}
