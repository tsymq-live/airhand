pub mod helper;
mod probe;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use tauri::AppHandle;
use tracing::{info, warn};

pub use helper::Installed;

use crate::status::StatusHub;

const GRACE: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(15);

static HUB: OnceLock<StatusHub> = OnceLock::new();

static ENABLED: LazyLock<AtomicBool> =
    LazyLock::new(|| AtomicBool::new(crate::config::settings().pause_awdl));

struct State {
    sessions: usize,
    idle_since: Option<Instant>,
    lease: Option<helper::Lease>,
    keeper: bool,
    installed: Option<Installed>,
    error: Option<String>,
    busy: bool,
    retry_at: Option<Instant>,
    poked: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    sessions: 0,
    idle_since: None,
    lease: None,
    keeper: false,
    installed: None,
    error: None,
    busy: false,
    retry_at: None,
    poked: false,
});
static WAKE: Condvar = Condvar::new();

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn installed(&mut self) -> Installed {
        *self.installed.get_or_insert_with(helper::installed)
    }

    fn view(&mut self) -> View {
        View {
            enabled: enabled(),
            installed: self.installed(),
            paused: self.lease.as_ref().is_some_and(|l| l.error.is_none()),
            error: self.error.clone(),
            busy: self.busy,
        }
    }

    fn poke(&mut self) {
        self.poked = true;
        WAKE.notify_all();
    }

    fn start_keeper(&mut self) {
        if self.keeper {
            return;
        }
        match std::thread::Builder::new().name("awdl".into()).spawn(keep) {
            Ok(_) => self.keeper = true,
            Err(e) => warn!("can't start the AWDL thread: {e}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub enabled: bool,
    pub installed: Installed,
    pub paused: bool,
    pub error: Option<String>,
    pub busy: bool,
}

pub fn init(hub: &StatusHub) {
    let _ = HUB.set(hub.clone());
}

fn refresh() {
    if let Some(hub) = HUB.get() {
        hub.send_modify(|_| {});
    }
}

pub fn view() -> View {
    state().view()
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn hint() -> bool {
    let paused = state().lease.as_ref().is_some_and(|l| l.error.is_none());
    !paused && probe::awdl_up() && probe::wifi_in_use()
}

pub struct Session(());

pub fn session() -> Session {
    let mut st = state();
    st.sessions += 1;
    st.idle_since = None;
    st.start_keeper();
    st.poke();
    Session(())
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut st = state();
        st.sessions = st.sessions.saturating_sub(1);
        if st.sessions == 0 {
            st.idle_since = Some(Instant::now());
        }
        st.poke();
    }
}

fn keep() {
    let mut st = state();
    loop {
        let before = st.view();
        let now = Instant::now();
        let busy = st.sessions > 0 || st.idle_since.is_some_and(|t| now.duration_since(t) < GRACE);
        if !busy && st.lease.is_none() {
            st.keeper = false;
            st.error = None;
            let changed = st.view() != before;
            drop(st);
            if changed {
                refresh();
            }
            return;
        }
        if st.lease.as_ref().is_some_and(|l| !l.alive()) {
            warn!("the AWDL helper went away");
            st.lease = None;
            st.installed = None;
        }
        let maybe = busy && enabled() && st.installed() != Installed::No;
        drop(st);
        let want = maybe && probe::wifi_in_use();
        st = state();
        if want && st.lease.is_none() && st.retry_at.is_none_or(|t| Instant::now() >= t) {
            drop(st);
            let r = helper::hold(Path::new(helper::SOCKET));
            st = state();
            match r {
                Ok(lease) => {
                    match &lease.error {
                        None => info!("AWDL paused for remote control"),
                        Some(e) => warn!("the AWDL helper can't take awdl0 down: {e}"),
                    }
                    st.error = lease.error.as_ref().map(|e| e.to_string());
                    st.retry_at = None;
                    st.lease = Some(lease);
                }
                Err(e) => {
                    if st.error.is_none() {
                        warn!("can't reach the AWDL helper: {e}");
                    }
                    st.error = Some(e.to_string());
                    st.retry_at = Some(Instant::now() + RETRY);
                    st.installed = None;
                }
            }
        } else if !want && st.lease.take().is_some() {
            info!("AWDL resumed");
        }
        if !want {
            st.error = None;
            st.retry_at = None;
        }
        let changed = st.view() != before;
        if changed {
            drop(st);
            refresh();
            st = state();
        }
        if !st.poked {
            st = WAKE
                .wait_timeout(st, TICK)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        st.poked = false;
    }
}

fn set_enabled(on: bool) {
    match crate::config::save_pause_awdl(on) {
        Ok(()) => {
            ENABLED.store(on, Ordering::Relaxed);
            info!(on, "pausing AWDL during remote control: changed");
        }
        Err(e) => warn!("can't change pausing AWDL during remote control: {e:#}"),
    }
    {
        let mut st = state();
        st.retry_at = None;
        if st.sessions > 0 {
            st.start_keeper();
        }
        st.poke();
    }
    refresh();
}

pub fn toggle(app: &AppHandle) {
    if enabled() {
        std::thread::spawn(|| set_enabled(false));
        return;
    }
    let installed = {
        let mut st = state();
        if st.busy {
            return;
        }
        st.installed = None;
        st.installed()
    };
    match installed {
        Installed::Yes => {
            std::thread::spawn(|| set_enabled(true));
            return;
        }
        Installed::Outdated => {
            install(app.clone(), true);
            return;
        }
        Installed::No => {}
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return;
        };
        if ui::explain(mtm) {
            install(handle, true);
        }
    });
}

pub fn repair(app: &AppHandle) {
    install(app.clone(), false);
}

fn install(app: AppHandle, enable: bool) {
    {
        let mut st = state();
        if st.busy {
            return;
        }
        st.busy = true;
    }
    refresh();
    std::thread::spawn(move || {
        let r = helper::install(&tr!(
            "Airhand Plus 要安装一个小组件，在远程控制时暂停隔空投送，让 Wi-Fi 更流畅。",
            "Airhand Plus wants to install a small helper that pauses AirDrop during remote control for smoother Wi-Fi."
        ));
        {
            let mut st = state();
            st.busy = false;
            st.installed = None;
            st.error = None;
            st.retry_at = None;
        }
        match r {
            Ok(()) => {
                info!("installed the AWDL helper");
                if enable {
                    set_enabled(true);
                }
            }
            Err(helper::AdminError::Cancelled) => info!("installing the AWDL helper: cancelled"),
            Err(helper::AdminError::Failed(e)) => {
                warn!("can't install the AWDL helper: {e}");
                let _ = app.run_on_main_thread(move || {
                    if let Some(mtm) = objc2::MainThreadMarker::new() {
                        ui::failed(mtm, &e);
                    }
                });
            }
        }
        state().poke();
        refresh();
    });
}

pub fn present() -> bool {
    Path::new(helper::PLIST).exists() || Path::new(helper::PROGRAM).exists()
}

pub fn remove() -> Result<(), String> {
    ENABLED.store(false, Ordering::Relaxed);
    state().lease = None;
    if !present() {
        return Ok(());
    }
    let r = helper::uninstall(&tr!(
        "Airhand Plus 要移除在远程控制时暂停隔空投送的组件。",
        "Airhand Plus wants to remove the helper that pauses AirDrop during remote control."
    ));
    state().installed = None;
    r.map_err(|e| e.to_string())
}

mod ui {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertStyle};
    use objc2_foundation::NSString;

    pub fn explain(mtm: MainThreadMarker) -> bool {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(&tr!(
            "远程控制时暂停隔空投送？",
            "Pause AirDrop during remote control?"
        )));
        alert.setInformativeText(&NSString::from_str(&tr!(
            "隔空投送、隔空播放、随航、通用控制等功能用的 Wi-Fi 直连（AWDL）和 Wi-Fi 共用这台 Mac 的无线网卡，每隔一会儿就把网卡借走一下，走 Wi-Fi 的远程控制因此会周期性地卡顿。\n\n打开之后，这台 Mac 用 Wi-Fi 联网、正在被远程控制或者控制别的电脑时，Airhand Plus 会暂停 AWDL，远程控制结束后恢复。在此期间隔空投送、隔空播放到这台 Mac、随航、通用控制、连续互通相机、iPhone 镜像等用不了。插着网线时不暂停。\n\n这要安装一个只做这件事的小组件（以系统权限运行，要输入一次管理员密码），卸载 Airhand Plus 时会一起移除。",
            "AirDrop, AirPlay, Sidecar, Universal Control and similar features use a Wi-Fi peer-to-peer link (AWDL) that shares this Mac's wireless card with Wi-Fi and keeps borrowing it for a moment, so remote control over Wi-Fi stutters now and then.\n\nWith this on, while this Mac is on Wi-Fi and is being controlled or controls another computer, Airhand Plus pauses AWDL and resumes it when the remote control ends. Meanwhile AirDrop, AirPlay to this Mac, Sidecar, Universal Control, Continuity Camera, iPhone Mirroring and the like don't work. Nothing is paused while you use an Ethernet cable.\n\nThis needs a small helper that does only this (it runs with system privileges; you enter an administrator password once). It's removed when you uninstall Airhand Plus."
        )));
        alert.addButtonWithTitle(&NSString::from_str(&tr!("继续…", "Continue…")));
        alert.addButtonWithTitle(&NSString::from_str(&tr!("取消", "Cancel")));
        crate::tray::front_panel(mtm, &alert.window());
        alert.runModal() == NSAlertFirstButtonReturn
    }

    pub fn failed(mtm: MainThreadMarker, detail: &str) {
        let alert = NSAlert::new(mtm);
        alert.setAlertStyle(NSAlertStyle::Warning);
        alert.setMessageText(&NSString::from_str(&tr!(
            "没能安装暂停隔空投送的组件",
            "Couldn't install the helper that pauses AirDrop"
        )));
        alert.setInformativeText(&NSString::from_str(detail));
        alert.addButtonWithTitle(&NSString::from_str(&tr!("好", "OK")));
        crate::tray::front_panel(mtm, &alert.window());
        alert.runModal();
    }
}
