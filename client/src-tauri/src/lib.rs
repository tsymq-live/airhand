#[macro_use]
mod i18n;
mod account;
#[cfg(windows)]
mod app_shortcut;
#[cfg(target_os = "macos")]
mod awdl;
mod client_settings;
mod clipboard;
mod clipfiles;
mod config;
mod console;
mod decoder;
mod devices;
#[cfg(test)]
mod e2e;
mod ephemeral;
mod fullscreen;
#[cfg(target_os = "macos")]
mod metal;
pub mod host;
mod keyboard_hook;
#[cfg(target_os = "macos")]
mod login_item;
mod logs;
mod pointer;
mod popout;
mod single_instance;
pub mod status;
mod sysinfo;
#[cfg(windows)]
mod taskbar;
mod tray;
#[cfg(target_os = "macos")]
mod uninstall;
mod update;
mod window_size;
#[cfg(windows)]
mod winsvc;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_link::Problem;
use airhand_link::secure::Identity;
use serde::Serialize;
use tauri::webview::{PermissionKind, PermissionResponse};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tracing::{info, warn};

use host::{HostCmd, HostCode, HostService};
use i18n::Lang;
use status::StatusHub;

const CONSOLE: &str = "main";
pub(crate) const REMOTE: &str = "remote";
/// 自动启动时带上，表示只在托盘里运行，不打开主窗口（见 [`run`]、[`single_instance::acquire`]）
pub(crate) const BACKGROUND_ARG: &str = "--background";

static EXITING: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct RemoteQueue {
    ready: bool,
    pending: Vec<serde_json::Value>,
}

impl RemoteQueue {
    fn enqueue(&mut self, request: serde_json::Value) {
        self.ready = false;
        self.pending.push(request);
    }

    fn mark_ready(&mut self) -> Vec<serde_json::Value> {
        self.ready = true;
        std::mem::take(&mut self.pending)
    }

    fn reset(&mut self) {
        self.ready = false;
        self.pending.clear();
    }
}

pub struct AppState {
    hub: StatusHub,
    services: Mutex<Services>,
    console_opening: AtomicBool,
    console_ready: AtomicBool,
    console_want_visible: AtomicBool,
    console_visible: AtomicBool,
    remote_opening: AtomicBool,
    remote_queue: Mutex<RemoteQueue>,
    pending_main_tab: Mutex<Option<String>>,
    webview_dir: Mutex<Option<PathBuf>>,
    #[cfg_attr(not(windows), allow(dead_code))]
    service_mode: bool,
    console: tokio::sync::OnceCell<String>,
    updater: std::sync::OnceLock<update::Updater>,
    account: Arc<account::AccountManager>,
    bind_lock: tokio::sync::Mutex<()>,
    app_locked: AtomicBool,
}

impl AppState {
    pub(crate) fn is_app_locked(&self) -> bool {
        self.app_locked.load(Ordering::Acquire)
    }

    fn set_app_locked(&self, locked: bool) {
        self.app_locked.store(locked, Ordering::Release);
        if locked {
            keyboard_hook::disarm();
        }
    }

    fn ensure_unlocked(&self) -> Result<(), Problem> {
        if self.is_app_locked() {
            Err(Problem::failed("application is locked"))
        } else {
            Ok(())
        }
    }

    fn ensure_unlocked_account(&self) -> Result<(), account::AccountError> {
        if self.is_app_locked() {
            Err(account::AccountError::new(
                "app_locked",
                "application is locked",
            ))
        } else {
            Ok(())
        }
    }
}

fn initial_app_locked(sec: &client_settings::StoredSecurityConfig) -> bool {
    sec.app_lock_enabled && sec.app_lock_on_open && sec.app_lock_password_hash.is_some()
}

fn redact_host_view(host: &mut client_settings::HostRuntimeView) {
    host.code = None;
    host.host_key = None;
    host.pairing = None;
    host.active_controllers = 0;
    host.controllers.clear();
}

fn redact_account_state(mut st: account::AccountState) -> account::AccountState {
    st.signed_in = false;
    st.user = None;
    st.host_bound = None;
    st.pending_ticket = false;
    st
}

#[derive(Default)]
struct Services {
    host: Option<Hosting>,
    controller: Option<Identity>,
}

enum Hosting {
    InProcess(HostService),
    #[cfg(windows)]
    Service(winsvc::ipc::AgentLink),
}

#[derive(Debug, Clone, Copy)]
enum PairingCmd {
    NewCode,
    Forget,
}

impl Hosting {
    fn send(&self, cmd: HostCmd) {
        match self {
            Hosting::InProcess(h) => h.send(cmd),
            #[cfg(windows)]
            Hosting::Service(link) => link.send(match cmd {
                HostCmd::KickAll => winsvc::ipc::ToAgent::KickAll,
                HostCmd::NewCode => winsvc::ipc::ToAgent::NewCode,
                HostCmd::RefreshAuth => winsvc::ipc::ToAgent::RefreshAuth,
            }),
        }
    }

    fn set_lock_on_end(&self, hub: &StatusHub, on: bool) {
        match self {
            Hosting::InProcess(_) => {
                let hub = hub.clone();
                std::thread::spawn(move || host::set_lock_on_end(&hub, on));
            }
            #[cfg(windows)]
            Hosting::Service(link) => link.send(winsvc::ipc::ToAgent::SetLockOnEnd { on }),
        }
    }

    fn set_remote_terminal(&self, hub: &StatusHub, on: bool) {
        match self {
            Hosting::InProcess(_) => {
                let hub = hub.clone();
                std::thread::spawn(move || host::terminal::save_allowed(&hub, on));
            }
            #[cfg(windows)]
            Hosting::Service(link) => link.send(winsvc::ipc::ToAgent::SetRemoteTerminal { on }),
        }
    }

    fn set_prevent_sleep(&self, hub: &StatusHub, on: bool) {
        match self {
            Hosting::InProcess(_) => {
                let hub = hub.clone();
                std::thread::spawn(move || host::set_prevent_sleep(&hub, on));
            }
            #[cfg(windows)]
            Hosting::Service(_) => {}
        }
    }

    fn pairing(&self, cmd: PairingCmd) {
        match self {
            Hosting::InProcess(h) => {
                let gate = h.gate().clone();
                std::thread::spawn(move || match cmd {
                    PairingCmd::NewCode => gate.new_pairing_code(),
                    PairingCmd::Forget => gate.forget_paired(),
                });
            }
            #[cfg(windows)]
            Hosting::Service(link) => link.send(match cmd {
                PairingCmd::NewCode => winsvc::ipc::ToAgent::NewPairingCode,
                PairingCmd::Forget => winsvc::ipc::ToAgent::ForgetPaired,
            }),
        }
    }
}

fn set_console_service(app: &AppHandle, on: bool) {
    // A hidden tray window still consumes presence and device updates.
    if !on && app.get_webview_window(CONSOLE).is_some() {
        return;
    }
    let state = app.state::<AppState>();
    if state.hub.borrow().console == on {
        return;
    }
    info!(console = on, "console service");
    let mut sv = state.services.lock().unwrap();
    sv.controller = None;
    if on {
        let (identity, new_key) = config::controller_identity();
        if let Some(key) = new_key {
            save_controller_key(&sv, key);
        }
        sv.controller = Some(identity);
    }
    state.hub.send_modify(|s| s.console = on);
}

#[cfg_attr(not(windows), allow(unused_variables))]
fn save_controller_key(sv: &Services, key: String) {
    #[cfg(windows)]
    if let Some(Hosting::Service(link)) = &sv.host {
        link.send(winsvc::ipc::ToAgent::SaveControllerKey { key });
        return;
    }
    std::thread::spawn(move || {
        if let Err(e) = config::save_controller_key(&key) {
            warn!("can't save the console's identity: {e:#}");
        }
    });
}

pub(crate) fn open_console(app: &AppHandle) {
    set_console_service(app, true);
    show_console_window(app);
}

#[cfg(target_os = "macos")]
fn show_in_dock(app: &AppHandle, visible: bool) {
    let policy = if visible {
        tauri::ActivationPolicy::Regular
    } else {
        tauri::ActivationPolicy::Accessory
    };
    let _ = app.set_activation_policy(policy);
}

const TOOL_PREFIX: &str = "session-tool-";
static TOOL_REQUESTS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, serde_json::Value>>> =
    std::sync::LazyLock::new(Default::default);

fn tool_windows(app: &AppHandle) -> impl Iterator<Item = tauri::WebviewWindow> {
    app.webview_windows().into_values().filter(|w| w.label().starts_with(TOOL_PREFIX))
}

fn has_visible_ui_window(app: &AppHandle) -> bool {
    if tool_windows(app).next().is_some() {
        return true;
    }
    if app.get_webview_window(REMOTE).is_some() {
        return true;
    }
    if app.get_webview_window(CONSOLE).is_none() {
        return false;
    }
    let state = app.state::<AppState>();
    state.console_visible.load(Ordering::Acquire)
        || state.console_want_visible.load(Ordering::Acquire)
}

pub(crate) fn emit_ui<S: Serialize + Clone>(app: &AppHandle, event: &str, payload: S) {
    for w in tool_windows(app) {
        let _ = app.emit_to(w.label(), event, payload.clone());
    }
    if app.get_webview_window(CONSOLE).is_some() {
        let _ = app.emit_to(CONSOLE, event, payload.clone());
    }
    if app.get_webview_window(REMOTE).is_some() {
        let _ = app.emit_to(REMOTE, event, payload);
    }
}

#[cfg(not(target_os = "macos"))]
fn shared_webview_dir(state: &AppState) -> PathBuf {
    let mut guard = state.webview_dir.lock().unwrap();
    guard.get_or_insert_with(ephemeral::new_dir).clone()
}

fn reveal_console_window(app: &AppHandle, w: &tauri::WebviewWindow, notify_resume: bool) {
    if EXITING.load(Ordering::Acquire) {
        return;
    }
    app.state::<AppState>()
        .console_visible
        .store(true, Ordering::Release);
    #[cfg(target_os = "macos")]
    show_in_dock(app, true);
    if w.is_minimized().unwrap_or(false) {
        let _ = w.unminimize();
    }
    let _ = w.show();
    let _ = w.set_focus();
    if notify_resume {
        let _ = app.emit_to(CONSOLE, "main-visibility", true);
    }
}

fn finish_console_ready(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.console_ready.swap(true, Ordering::AcqRel) {
        return;
    }
    if EXITING.load(Ordering::Acquire) || !state.console_want_visible.load(Ordering::Acquire) {
        return;
    }
    if let Some(w) = app.get_webview_window(CONSOLE) {
        reveal_console_window(app, &w, false);
    }
}

fn hide_console_window(app: &AppHandle) {
    window_size::save(app);
    let state = app.state::<AppState>();
    state.console_want_visible.store(false, Ordering::Release);
    state.console_visible.store(false, Ordering::Release);
    if let Some(w) = app.get_webview_window(CONSOLE) {
        let _ = app.emit_to(CONSOLE, "main-visibility", false);
        let _ = w.hide();
    }
    if !has_visible_ui_window(app) {
        set_console_service(app, false);
        #[cfg(target_os = "macos")]
        show_in_dock(app, false);
    }
}

#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn reveal_remote_window(app: &AppHandle, w: &tauri::WebviewWindow) {
    if EXITING.load(Ordering::Acquire) {
        return;
    }
    #[cfg(target_os = "macos")]
    show_in_dock(app, true);
    if w.is_minimized().unwrap_or(false) {
        let _ = w.unminimize();
    }
    let _ = w.show();
    let _ = w.set_focus();
}

fn show_console_window(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.console_want_visible.store(true, Ordering::Release);
    if let Some(w) = app.get_webview_window(CONSOLE) {
        if state.console_ready.load(Ordering::Acquire) {
            let was_visible = state.console_visible.load(Ordering::Acquire);
            reveal_console_window(app, &w, !was_visible);
        }
        return;
    }
    if state.console_opening.swap(true, Ordering::AcqRel) {
        return;
    }
    state.console_ready.store(false, Ordering::Release);
    state.console_visible.store(false, Ordering::Release);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let handle = app.clone();
        let builder =
            WebviewWindowBuilder::new(&app, CONSOLE, WebviewUrl::App("index.html".into()))
                .on_permission_request(|view, kind| {
                    if matches!(kind, PermissionKind::Microphone | PermissionKind::Camera)
                        && console::is_console_page(&view)
                    {
                        PermissionResponse::Allow
                    } else {
                        PermissionResponse::Default
                    }
                })
                .on_new_window(move |url, features| popout::on_new_window(&handle, url, features));
        // macOS 的 WKWebView 没有这个概念，隐私模式下不保存网页数据（WebKit 自己在系统临时目录里建的目录见 ephemeral）
        #[cfg(not(target_os = "macos"))]
        let builder = builder.data_directory(shared_webview_dir(&app.state::<AppState>()));
        let locked = app.state::<AppState>().is_app_locked();
        let size = window_size::initial(&app);
        let builder = builder
            .title(console_title())
            .initialization_script(format!(
                "window.__AIRHAND_LANG__ = {:?}; window.__AIRHAND_WINDOW__ = {:?}; window.__AIRHAND_LOCKED__ = {};",
                i18n::current().code(),
                CONSOLE,
                locked,
            ))
            .inner_size(size.width, size.height)
            .min_inner_size(760.0, 520.0)
            .maximizable(false)
            .center()
            .visible(false)
            .incognito(true)
            .disable_drag_drop_handler()
            .background_color(tauri::window::Color(255, 255, 255, 255))
            .theme(Some(tauri::Theme::Light));
        #[cfg(target_os = "macos")]
        let builder = builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .traffic_light_position(tauri::LogicalPosition::new(16.0, 20.0));
        #[cfg(not(target_os = "macos"))]
        let builder = builder.decorations(false);
        let built = builder.build();
        match built {
            Ok(w) => {
                if EXITING.load(Ordering::Acquire) {
                    let _ = w.destroy();
                } else {
                    let fallback_app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        let st = fallback_app.state::<AppState>();
                        if !st.console_ready.load(Ordering::Acquire)
                            && st.console_want_visible.load(Ordering::Acquire)
                            && fallback_app.get_webview_window(CONSOLE).is_some()
                        {
                            finish_console_ready(&fallback_app);
                        }
                    });
                }
            }
            Err(e) => {
                warn!("can't open the console: {e}");
                let st = app.state::<AppState>();
                st.console_want_visible.store(false, Ordering::Release);
                if !has_visible_ui_window(&app) {
                    set_console_service(&app, false);
                }
            }
        }
        app.state::<AppState>()
            .console_opening
            .store(false, Ordering::Release);
    });
}

fn show_remote_window(app: &AppHandle) {
    set_console_service(app, true);
    if let Some(w) = app.get_webview_window(REMOTE) {
        if app.state::<AppState>().remote_queue.lock().unwrap().ready {
            reveal_remote_window(app, &w);
        }
        return;
    }
    if app
        .state::<AppState>()
        .remote_opening
        .swap(true, Ordering::AcqRel)
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let handle = app.clone();
        let builder =
            WebviewWindowBuilder::new(&app, REMOTE, WebviewUrl::App("index.html".into()))
                .on_permission_request(|view, kind| {
                    if matches!(kind, PermissionKind::Microphone | PermissionKind::Camera)
                        && console::is_console_page(&view)
                    {
                        PermissionResponse::Allow
                    } else {
                        PermissionResponse::Default
                    }
                })
                .on_new_window(move |url, features| popout::on_new_window(&handle, url, features));
        #[cfg(not(target_os = "macos"))]
        let builder = builder.data_directory(shared_webview_dir(&app.state::<AppState>()));
        let builder = builder
            .title(remote_title())
            .initialization_script(format!(
                "window.__AIRHAND_LANG__ = {:?}; window.__AIRHAND_WINDOW__ = {:?};",
                i18n::current().code(),
                REMOTE
            ))
            .inner_size(1280.0, 812.0)
            .min_inner_size(820.0, 560.0)
            .maximizable(true)
            .resizable(true)
            .center()
            .visible(false)
            .incognito(true)
            .disable_drag_drop_handler()
            .background_color(tauri::window::Color(17, 20, 23, 255))
            .theme(Some(tauri::Theme::Light));
        #[cfg(target_os = "macos")]
        let builder = builder
            .initialization_script(metal::decoder_script())
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .traffic_light_position(tauri::LogicalPosition::new(16.0, 20.0));
        #[cfg(not(target_os = "macos"))]
        let builder = builder.decorations(false);
        let built = builder.build();
        match built {
            Ok(w) => {
                if EXITING.load(Ordering::Acquire) {
                    let _ = w.destroy();
                } else {
                    #[cfg(windows)]
                    taskbar::configure_remote(&w);
                    #[cfg(target_os = "macos")]
                    metal::clear_webview_background(&w);
                    let fallback_app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        if EXITING.load(Ordering::Acquire) {
                            return;
                        }
                        let ready = fallback_app
                            .state::<AppState>()
                            .remote_queue
                            .lock()
                            .unwrap()
                            .ready;
                        if !ready && let Some(w) = fallback_app.get_webview_window(REMOTE) {
                            reveal_remote_window(&fallback_app, &w);
                        }
                    });
                }
            }
            Err(e) => {
                warn!("can't open the remote window: {e}");
                app.state::<AppState>().remote_queue.lock().unwrap().reset();
                if !has_visible_ui_window(&app) {
                    set_console_service(&app, false);
                    #[cfg(target_os = "macos")]
                    show_in_dock(&app, false);
                }
            }
        }
        app.state::<AppState>()
            .remote_opening
            .store(false, Ordering::Release);
    });
}

fn console_title() -> String {
    tr!("Airhand Plus 控制台", "Airhand Plus Console")
}

fn remote_title() -> String {
    tr!("Airhand Plus 远程控制", "Airhand Plus Remote")
}

fn set_lang(app: &AppHandle, lang: Lang) {
    let state = app.state::<AppState>();
    if i18n::set(lang) {
        info!(?lang, "switching UI language");
    }
    save_language(&state, lang);
    state.hub.send_modify(|_| {});
}

fn save_language(state: &AppState, lang: Lang) {
    #[cfg(windows)]
    if state.service_mode {
        if let Some(Hosting::Service(link)) = &state.services.lock().unwrap().host {
            link.send(winsvc::ipc::ToAgent::SetLanguage { lang });
        }
        return;
    }
    #[cfg(not(windows))]
    let _ = state;
    std::thread::spawn(move || {
        if let Err(e) = config::save_language(lang) {
            warn!("can't save the UI language: {e:#}");
        }
    });
}

fn set_update_prefs(app: &AppHandle, channel: Option<update::Channel>, auto_check: Option<bool>) {
    let state = app.state::<AppState>();
    if let Some(u) = state.updater.get() {
        if let Some(c) = channel {
            u.set_channel(c);
        }
        if let Some(on) = auto_check {
            u.set_auto_check(on);
        }
        let (channel, check) = {
            let st = state.hub.borrow();
            (st.update.channel, st.update.auto_check)
        };
        save_update_prefs(&state, channel, check);
    }
    state.hub.send_modify(|_| {});
}

fn save_update_prefs(state: &AppState, channel: update::Channel, check: bool) {
    let proxy = state.hub.borrow().update.proxy.clone();
    #[cfg(windows)]
    if state.service_mode {
        if let Some(Hosting::Service(link)) = &state.services.lock().unwrap().host {
            link.send(winsvc::ipc::ToAgent::SetUpdate { channel, check, proxy });
        }
        return;
    }
    #[cfg(not(windows))]
    let _ = state;
    std::thread::spawn(move || {
        if let Err(e) = config::save_update(channel, check, proxy) {
            warn!("can't save the update settings: {e:#}");
        }
    });
}

fn apply_gpu_preference(app: &AppHandle, pref: host::gpu::GpuPreference) {
    let state = app.state::<AppState>();
    #[cfg(windows)]
    if state.service_mode {
        if let Some(Hosting::Service(link)) = &state.services.lock().unwrap().host {
            link.send(winsvc::ipc::ToAgent::SetGpu { preference: pref });
        }
        state.hub.send_modify(|_| {});
        return;
    }
    let hub = state.hub.clone();
    std::thread::spawn(move || {
        if let Err(e) = host::gpu::save_and_apply(&hub, pref) {
            warn!("can't update encoding GPU preference: {e:#}");
            hub.send_modify(|_| {});
        }
    });
}

fn trigger_gpu_refresh(app: &AppHandle) {
    let state = app.state::<AppState>();
    #[cfg(windows)]
    if state.service_mode {
        if let Some(Hosting::Service(link)) = &state.services.lock().unwrap().host {
            link.send(winsvc::ipc::ToAgent::RefreshGpus);
        }
        return;
    }
    let hub = state.hub.clone();
    std::thread::spawn(move || {
        let _ = host::gpu::refresh(&hub);
    });
}

fn on_console_destroyed(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.console_ready.store(false, Ordering::Release);
    state.console_visible.store(false, Ordering::Release);
    state.console_want_visible.store(false, Ordering::Release);
    if !has_visible_ui_window(app) {
        set_console_service(app, false);
        #[cfg(target_os = "macos")]
        show_in_dock(app, false);
    }
}

fn on_remote_destroyed(app: &AppHandle) {
    app.state::<AppState>().remote_queue.lock().unwrap().reset();
    popout::close_all(app);
    #[cfg(target_os = "macos")]
    fullscreen::reset(app);
    if !has_visible_ui_window(app) {
        set_console_service(app, false);
        #[cfg(target_os = "macos")]
        show_in_dock(app, false);
    }
}

pub(crate) fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "console" => open_console(app),
        "lang_zh" => set_lang(app, Lang::Zh),
        "lang_en" => set_lang(app, Lang::En),
        "update_install" | "update_check" | "update_page" => {
            if let Some(u) = app.state::<AppState>().updater.get() {
                match id {
                    "update_install" => u.install(),
                    "update_check" => u.check(),
                    _ => u.open_page(),
                }
            }
        }
        "update_stable" => set_update_prefs(app, Some(update::Channel::Stable), None),
        "update_prerelease" => set_update_prefs(app, Some(update::Channel::Prerelease), None),
        "update_auto" => {
            let on = !app.state::<AppState>().hub.borrow().update.auto_check;
            set_update_prefs(app, None, Some(on));
        }
        "kick_all" | "new_code" => {
            let cmd = if id == "kick_all" {
                HostCmd::KickAll
            } else {
                HostCmd::NewCode
            };
            if let Some(h) = &app.state::<AppState>().services.lock().unwrap().host {
                h.send(cmd);
            }
        }
        "lock_on_end" => {
            let state = app.state::<AppState>();
            let current = state.hub.borrow().host.lock_on_end;
            if let (Some(current), Some(h)) = (current, &state.services.lock().unwrap().host) {
                h.set_lock_on_end(&state.hub, !current);
            }
            state.hub.send_modify(|_| {});
        }
        "remote_terminal" => {
            let state = app.state::<AppState>();
            let current = state.hub.borrow().host.remote_terminal;
            if let (Some(current), Some(h)) = (current, &state.services.lock().unwrap().host) {
                h.set_remote_terminal(&state.hub, !current);
            }
            state.hub.send_modify(|_| {});
        }
        "prevent_sleep" => {
            let state = app.state::<AppState>();
            let current = state.hub.borrow().host.prevent_sleep;
            if let (Some(current), Some(h)) = (current, &state.services.lock().unwrap().host) {
                h.set_prevent_sleep(&state.hub, !current);
            }
            state.hub.send_modify(|_| {});
        }
        "new_pairing" | "forget_paired" => {
            let cmd = if id == "new_pairing" {
                PairingCmd::NewCode
            } else {
                PairingCmd::Forget
            };
            if let Some(h) = &app.state::<AppState>().services.lock().unwrap().host {
                h.pairing(cmd);
            }
        }
        #[cfg(windows)]
        "autostart" => {
            let state = app.state::<AppState>();
            let service = state.hub.borrow().service.map(|s| s.autostart);
            if let (Some(current), Some(Hosting::Service(link))) =
                (service, &state.services.lock().unwrap().host)
            {
                link.send(winsvc::ipc::ToAgent::SetAutostart { on: !current });
            }
            state.hub.send_modify(|_| {});
        }
        #[cfg(windows)]
        "start_service" => {
            std::thread::spawn(|| {
                if let Err(e) = winsvc::start() {
                    warn!("can't start the Airhand Plus service: {e:#}");
                }
            });
        }
        #[cfg(target_os = "macos")]
        "autostart" => {
            let hub = app.state::<AppState>().hub.clone();
            let on = hub.borrow().login_item != Some(login_item::State::On);
            login_item::run_async(move || match login_item::set(on, true) {
                Ok(s) => {
                    info!(state = ?s, "open at login changed");
                    record_login_item(s);
                    hub.send_modify(|st| st.login_item = Some(s));
                }
                Err(e) => {
                    warn!("{e}");
                    hub.send_modify(|_| {});
                }
            });
            app.state::<AppState>().hub.send_modify(|_| {});
        }
        #[cfg(target_os = "macos")]
        "pause_awdl" => {
            awdl::toggle(app);
            app.state::<AppState>().hub.send_modify(|_| {});
        }
        #[cfg(target_os = "macos")]
        "repair_awdl" => awdl::repair(app),
        #[cfg(target_os = "macos")]
        "receive_files" => {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || clipfiles::macos::choose(&handle));
        }
        #[cfg(target_os = "macos")]
        "cancel_receive" => clipfiles::macos::cancel(),
        #[cfg(target_os = "macos")]
        "uninstall" => {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || uninstall_app(&handle));
        }
        #[cfg(target_os = "macos")]
        "perm_screen" => {
            host::macos::open_privacy_settings(host::macos::PrivacyPane::ScreenRecording)
        }
        #[cfg(target_os = "macos")]
        "perm_input" => host::macos::open_privacy_settings(host::macos::PrivacyPane::Accessibility),
        "copy_code" => {
            let state = app.state::<AppState>();
            if !state.is_app_locked()
                && let Some(code) = state.hub.borrow().host.code
            {
                match clipboard::set_text(&format!("{code:06}")) {
                    Ok(()) => info!("control code copied"),
                    Err(e) => warn!("copying failed: {e}"),
                }
            }
        }
        "copy_pairing" => {
            let state = app.state::<AppState>();
            if !state.is_app_locked()
                && let Some(p) = state.hub.borrow().host.pairing.clone()
            {
                match clipboard::set_text(&p) {
                    Ok(()) => info!("pairing code copied"),
                    Err(e) => warn!("copying failed: {e}"),
                }
            }
        }
        "quit" => {
            let state = app.state::<AppState>();
            #[cfg(windows)]
            if state.service_mode {
                let handle = app.clone();
                winsvc::quit(move || handle.exit(0));
                return;
            }
            let mut sv = state.services.lock().unwrap();
            sv.host = None;
            sv.controller = None;
            drop(sv);
            app.exit(0);
        }
        "gpu_auto" => apply_gpu_preference(app, host::gpu::GpuPreference::Auto),
        "gpu_software" => apply_gpu_preference(app, host::gpu::GpuPreference::Software),
        "gpu_refresh" => trigger_gpu_refresh(app),
        other if other.starts_with("gpu_dev:") => {
            if let Some(id) = other.strip_prefix("gpu_dev:") {
                apply_gpu_preference(
                    app,
                    host::gpu::GpuPreference::Device { id: id.to_string() },
                );
            }
        }
        _ => {}
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    version: &'static str,
    server: String,
    pinned: bool,
    hostname: String,
    lang: Lang,
    config_path: Option<String>,
    native_decoders: Vec<airhand_proto::session::Codec>,
}

fn app_info() -> AppInfo {
    AppInfo {
        version: config::VERSION,
        server: config::link().server.clone(),
        pinned: config::pinned(),
        hostname: sysinfo::host_identity().0,
        lang: i18n::current(),
        config_path: config::path().map(|p| p.display().to_string()),
        native_decoders: decoder::available_native_decoders(),
    }
}

#[tauri::command]
async fn devices_load(state: tauri::State<'_, AppState>) -> Result<Vec<devices::Device>, Problem> {
    if state.is_app_locked() {
        return Ok(Vec::new());
    }
    Ok(tauri::async_runtime::spawn_blocking(devices::load)
        .await
        .unwrap_or_default())
}

#[tauri::command]
async fn devices_save(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    devices: Vec<devices::Device>,
) -> Result<(), Problem> {
    state.ensure_unlocked()?;
    let sync = devices.clone();
    let list = tauri::async_runtime::spawn_blocking(move || devices::for_file(devices))
        .await
        .map_err(Problem::failed)?
        .map_err(|e| Problem::failed(format!("{e:#}")))?;
    let other = if window.label() == CONSOLE {
        REMOTE
    } else {
        CONSOLE
    };
    #[cfg(windows)]
    if state.service_mode {
        let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
        let sv = state.services.lock().unwrap();
        let res = match &sv.host {
            Some(Hosting::Service(link)) if connected => {
                link.send(winsvc::ipc::ToAgent::SaveDevices { devices: list });
                Ok(())
            }
            _ => Err(Problem::failed(
                "the Airhand Plus service isn't reachable from this session",
            )),
        };
        drop(sv);
        if res.is_ok() && app.get_webview_window(other).is_some() {
            let _ = app.emit_to(other, "devices-changed", &sync);
        }
        return res;
    }
    tauri::async_runtime::spawn_blocking(move || config::save_devices(&list))
        .await
        .map_err(Problem::failed)?
        .map_err(|e| Problem::failed(format!("{e:#}")))?;
    if app.get_webview_window(other).is_some() {
        let _ = app.emit_to(other, "devices-changed", &sync);
    }
    Ok(())
}

#[tauri::command]
async fn server_config() -> Result<config::ServerConfig, Problem> {
    tauri::async_runtime::spawn_blocking(config::server_config)
        .await
        .map_err(Problem::failed)
}

#[tauri::command]
async fn set_server_config(
    state: tauri::State<'_, AppState>,
    server: String,
    fingerprint: String,
) -> Result<config::ServerConfig, Problem> {
    state.ensure_unlocked()?;
    let choice = config::ServerChoice::new(&server, &fingerprint)
        .map_err(|e| Problem::failed(format!("{e:#}")))?;
    #[cfg(windows)]
    if state.service_mode {
        let mut links = config::watch_link();
        {
            let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
            let sv = state.services.lock().unwrap();
            match &sv.host {
                Some(Hosting::Service(link)) if connected => {
                    link.send(winsvc::ipc::ToAgent::SetServer {
                        server: choice.server.clone(),
                        fingerprint: choice.fingerprint.clone(),
                    })
                }
                _ => {
                    return Err(Problem::failed(
                        "the Airhand Plus service isn't reachable from this session",
                    ));
                }
            }
        }
        let applied = links.wait_for(|l| config::ServerChoice::of(l) == choice);
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), applied).await,
            Ok(Ok(_))
        ) {
            return Err(Problem::failed(
                "the Airhand Plus service didn't apply the new server settings (see its log)",
            ));
        }
        return server_config().await;
    }
    tauri::async_runtime::spawn_blocking(move || config::set_server(&choice))
        .await
        .map_err(Problem::failed)?
        .map_err(|e| Problem::failed(format!("{e:#}")))?;
    server_config().await
}

#[tauri::command]
fn set_language(app: AppHandle, lang: Lang) {
    set_lang(&app, lang);
}

#[tauri::command]
async fn console_url(app: AppHandle, state: tauri::State<'_, AppState>) -> Result<String, Problem> {
    state.ensure_unlocked()?;
    state
        .console
        .get_or_try_init(|| console::listen(app.clone()))
        .await
        .cloned()
        .map_err(Problem::failed)
}

#[tauri::command]
async fn create_app_shortcut(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    code: String,
    host_key: String,
    title: String,
) -> Result<(), Problem> {
    state.ensure_unlocked()?;
    #[cfg(windows)]
    {
        let desktop = app.path().desktop_dir().map_err(Problem::failed)?;
        std::thread::spawn(move || app_shortcut::create(desktop, code, host_key, title))
            .join()
            .map_err(|_| Problem::failed("shortcut worker stopped"))?
            .map_err(Problem::failed)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, code, host_key, title);
        Err(Problem::failed("Windows only"))
    }
}

fn activate_console(app: &AppHandle) {
    #[cfg(windows)]
    {
        let mut opened = false;
        for request in app_shortcut::pending() {
            opened |= open_remote_session(app.clone(), app.state::<AppState>(), request).is_ok();
        }
        if opened {
            return;
        }
    }
    open_console(app);
}

// Keep pairing and resume credentials out of URLs and initialization scripts.
#[tauri::command]
async fn open_session_tool(app: AppHandle, request: serde_json::Value) -> Result<(), Problem> {
    app.state::<AppState>().ensure_unlocked()?;
    let move_id = request["moveId"].as_str().filter(|id| {
        id.len() == 36 && id.bytes().all(|ch| ch.is_ascii_hexdigit() || ch == b'-')
    });
    let tool = match request["opts"]["tool"].as_str() {
        None if move_id.is_some() && request["kind"] == "desktop" => "desktop",
        Some("files") => "files",
        Some("ports") => "ports",
        _ => return Err(Problem::failed("invalid session tool")),
    };
    let code = request["code"].as_str().unwrap_or_default();
    if code.is_empty() || code.len() > 16 || !code.bytes().all(|c| c.is_ascii_digit()) {
        return Err(Problem::failed("invalid device code"));
    }
    let title = if tool == "desktop" {
        tr!("远程控制", "Remote control")
    } else if tool == "files" {
        tr!("文件传输", "File transfer")
    } else {
        tr!("端口映射", "Port mapping")
    };
    let label = format!("{TOOL_PREFIX}{tool}-{}", move_id.unwrap_or(code));
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.unminimize();
        return w.set_focus().map_err(Problem::failed);
    }
    {
        let mut requests = TOOL_REQUESTS.lock().unwrap();
        if requests.contains_key(&label) {
            return Ok(());
        }
        requests.insert(label.clone(), request);
    }
    set_console_service(&app, true);
    let builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()));
    #[cfg(not(target_os = "macos"))]
    let builder = builder.data_directory(shared_webview_dir(&app.state::<AppState>()));
    let builder = if tool == "desktop" {
        let handle = app.clone();
        let builder = builder
            .on_permission_request(|view, kind| {
                if matches!(kind, PermissionKind::Microphone | PermissionKind::Camera)
                    && console::is_console_page(&view)
                { PermissionResponse::Allow } else { PermissionResponse::Default }
            })
            .on_new_window(move |url, features| popout::on_new_window(&handle, url, features))
            .initialization_script(format!(
                "window.__AIRHAND_LANG__ = {:?}; window.__AIRHAND_WINDOW__ = 'remote';",
                i18n::current().code()
            ))
            .inner_size(1280., 812.)
            .min_inner_size(820., 560.);
        #[cfg(target_os = "macos")]
        let builder = builder.initialization_script(metal::decoder_script())
            .title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true)
            .traffic_light_position(tauri::LogicalPosition::new(16.0, 20.0));
        #[cfg(not(target_os = "macos"))]
        let builder = builder.decorations(false);
        builder
    } else {
        builder.initialization_script(format!(
            "window.__AIRHAND_LANG__ = {:?}; window.__AIRHAND_WINDOW__ = 'remote'; window.__AIRHAND_TOOL__ = '{tool}';",
            i18n::current().code()
        ))
        .inner_size(980., 650.)
        .min_inner_size(760., 540.)
    };
    let result = builder.title(format!("{title} · Airhand Plus"))
        .center()
        .incognito(true)
        .disable_drag_drop_handler()
        .build();
    if let Err(error) = result {
        TOOL_REQUESTS.lock().unwrap().remove(&label);
        return Err(Problem::failed(error));
    }
    Ok(())
}

#[tauri::command]
fn open_remote_session(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    request: serde_json::Value,
) -> Result<(), Problem> {
    state.ensure_unlocked()?;
    set_console_service(&app, true);
    let emit_now = {
        let mut q = state.remote_queue.lock().unwrap();
        if q.ready && app.get_webview_window(REMOTE).is_some() {
            true
        } else {
            q.enqueue(request.clone());
            false
        }
    };
    if emit_now {
        if let Some(w) = app.get_webview_window(REMOTE) {
            reveal_remote_window(&app, &w);
        }
        app.emit_to(REMOTE, "remote-open-session", &request)
            .map_err(Problem::failed)?;
    } else {
        show_remote_window(&app);
    }
    Ok(())
}

#[tauri::command]
fn main_window_ready(app: AppHandle) {
    finish_console_ready(&app);
}

#[tauri::command]
fn remote_window_ready(window: tauri::WebviewWindow, app: AppHandle, state: tauri::State<'_, AppState>) -> Vec<serde_json::Value> {
    if window.label().starts_with(TOOL_PREFIX) {
        return TOOL_REQUESTS.lock().unwrap().remove(window.label()).into_iter().collect();
    }
    let drained = state.remote_queue.lock().unwrap().mark_ready();
    if let Some(w) = app.get_webview_window(REMOTE) {
        reveal_remote_window(&app, &w);
    }
    drained
}

#[tauri::command]
fn focus_main_window(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    tab: Option<String>,
) {
    if app.get_webview_window(CONSOLE).is_some() && state.console_ready.load(Ordering::Acquire) {
        open_console(&app);
        if let Some(t) = tab {
            let _ = app.emit_to(CONSOLE, "main-navigate", &t);
        }
        return;
    }
    if tab.is_some() {
        *state.pending_main_tab.lock().unwrap() = tab;
    }
    open_console(&app);
}

#[tauri::command]
fn main_window_take_tab(state: tauri::State<'_, AppState>) -> Option<String> {
    state.pending_main_tab.lock().unwrap().take()
}

#[tauri::command]
fn clipboard_text(state: tauri::State<'_, AppState>) -> Result<String, Problem> {
    state.ensure_unlocked()?;
    clipboard::get_text().map_err(|_| Problem::NoClipboardText)
}

#[tauri::command]
fn set_fullscreen(window: tauri::WebviewWindow, on: bool) -> Result<(), Problem> {
    fullscreen::set(&window, on).map_err(Problem::failed)
}

#[tauri::command]
fn window_fullscreen(window: tauri::WebviewWindow) -> Result<bool, Problem> {
    fullscreen::is_on(&window).map_err(Problem::failed)
}

#[tauri::command]
fn warp_pointer(window: tauri::WebviewWindow, x: f64, y: f64) -> Result<(), Problem> {
    pointer::warp(&window, x, y).map_err(|e| Problem::failed(format!("{e:#}")))
}

#[cfg(target_os = "macos")]
#[tauri::command]
fn mac_shortcuts(app: AppHandle, window: tauri::WebviewWindow, state: tauri::State<'_, AppState>,
                 active: bool, label: Option<String>) -> bool {
    unsafe extern "C" {
        fn ah_window_hotkeys(raw: *mut std::ffi::c_void, enable: bool) -> bool;
    }
    let target = match label {
        Some(label) => popout::window(&app, &label),
        None => Some(window),
    };
    target.and_then(|w| w.ns_window().ok()).is_some_and(|ptr| unsafe {
        ah_window_hotkeys(ptr, active && !state.is_app_locked())
    })
}

#[tauri::command]
fn set_keyboard_capture(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    active: bool,
    window_label: Option<String>,
) {
    let allow = active && !state.is_app_locked();
    keyboard_hook::set_capture(&app, &window, allow, window_label.as_deref());
}

#[tauri::command]
fn popout_set_fullscreen(app: AppHandle, label: String, on: bool) -> Result<(), Problem> {
    match popout::window(&app, &label) {
        Some(w) => w.set_fullscreen(on).map_err(Problem::failed),
        None => Ok(()),
    }
}

#[tauri::command]
fn popout_fullscreen(app: AppHandle, label: String) -> Result<bool, Problem> {
    match popout::window(&app, &label) {
        Some(w) => w.is_fullscreen().map_err(Problem::failed),
        None => Ok(false),
    }
}

#[tauri::command]
async fn local_terminals(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    number: Option<u32>,
    offset: u64,
) -> Result<host::terminal::LocalView, Problem> {
    if window.label() != CONSOLE {
        return Err(Problem::failed("local console only"));
    }
    state.ensure_unlocked()?;
    #[cfg(windows)]
    if state.service_mode {
        let reply = match &state.services.lock().unwrap().host {
            Some(Hosting::Service(link)) => link.terminals(number, offset),
            _ => return Err(Problem::failed("host unavailable")),
        };
        let view = tokio::time::timeout(Duration::from_secs(3), reply)
            .await.map_err(Problem::failed)?.map_err(Problem::failed)?;
        state.ensure_unlocked()?;
        return Ok(view);
    }
    Ok(host::terminal::local_view(number, offset))
}

#[tauri::command]
fn popout_app(app: AppHandle, label: String, action: popout::AppAction) -> Result<(), Problem> {
    popout::app_action(&app, &label, action).map_err(Problem::failed)
}

#[tauri::command]
fn popout_app_minimized(app: AppHandle, label: String, minimized: bool) -> Result<bool, Problem> {
    if !label.starts_with("popout-app-") {
        return Ok(false);
    }
    let Some(w) = popout::window(&app, &label) else { return Ok(false) };
    if w.is_minimized().map_err(Problem::failed)? == minimized {
        return Ok(false);
    }
    if minimized {
        w.minimize().map_err(Problem::failed)?;
    } else {
        w.unminimize().map_err(Problem::failed)?;
    }
    Ok(true)
}

#[tauri::command]
fn popout_focus(app: AppHandle, label: String) -> Result<(), Problem> {
    if let Some(w) = popout::window(&app, &label) {
        let _ = w.unminimize();
        w.set_focus().map_err(Problem::failed)?;
    }
    Ok(())
}

#[tauri::command]
fn popout_close(app: AppHandle, label: String) -> Result<(), Problem> {
    match popout::window(&app, &label) {
        Some(w) => w.destroy().map_err(Problem::failed),
        None => Ok(()),
    }
}

#[tauri::command]
fn update_status(state: tauri::State<'_, AppState>) -> update::UpdateStatus {
    state.hub.borrow().update.clone()
}

#[tauri::command]
fn update_check(state: tauri::State<'_, AppState>) {
    if let Some(u) = state.updater.get() {
        u.check();
    }
}

#[tauri::command]
fn update_install(state: tauri::State<'_, AppState>) -> Result<(), Problem> {
    state.ensure_unlocked()?;
    if let Some(u) = state.updater.get() {
        u.install();
    }
    Ok(())
}

#[tauri::command]
fn update_open_page(state: tauri::State<'_, AppState>) {
    if let Some(u) = state.updater.get() {
        u.open_page();
    }
}

#[tauri::command]
fn update_set_proxy(state: tauri::State<'_, AppState>, proxy: String) -> Result<bool, Problem> {
    state.ensure_unlocked()?;
    let Some(updater) = state.updater.get() else { return Ok(false) };
    if !updater.set_proxy(&proxy) { return Ok(false); }
    let current = state.hub.borrow().update.clone();
    save_update_prefs(&state, current.channel, current.auto_check);
    Ok(true)
}

#[tauri::command]
fn update_set_channel(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    channel: update::Channel,
) -> Result<(), Problem> {
    state.ensure_unlocked()?;
    set_update_prefs(&app, Some(channel), None);
    Ok(())
}

#[tauri::command]
fn update_set_auto_check(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    on: bool,
) -> Result<(), Problem> {
    state.ensure_unlocked()?;
    set_update_prefs(&app, None, Some(on));
    Ok(())
}

#[tauri::command]
async fn gpu_status(state: tauri::State<'_, AppState>) -> Result<host::gpu::GpuStatus, Problem> {
    if let Some(st) = state.hub.borrow().host.gpu.clone() {
        return Ok(st);
    }
    #[cfg(windows)]
    if state.service_mode {
        return Ok(host::gpu::GpuStatus::default());
    }
    let hub = state.hub.clone();
    tauri::async_runtime::spawn_blocking(move || host::gpu::refresh(&hub))
        .await
        .map_err(Problem::failed)
}

#[tauri::command]
async fn set_gpu_preference(
    state: tauri::State<'_, AppState>,
    preference: host::gpu::GpuPreference,
) -> Result<host::gpu::GpuStatus, Problem> {
    state.ensure_unlocked()?;
    let pref = preference
        .normalized()
        .map_err(|e| Problem::failed(format!("{e:#}")))?;
    #[cfg(windows)]
    if state.service_mode {
        if state
            .hub
            .borrow()
            .host
            .gpu
            .as_ref()
            .is_some_and(|g| g.env_override)
        {
            return Err(Problem::failed(
                "GPU selection is overridden by AIRHAND_GPU",
            ));
        }
        {
            let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
            let sv = state.services.lock().unwrap();
            match &sv.host {
                Some(Hosting::Service(link)) if connected => {
                    link.send(winsvc::ipc::ToAgent::SetGpu {
                        preference: pref.clone(),
                    });
                }
                _ => {
                    return Err(Problem::failed(
                        "the Airhand Plus service isn't reachable from this session",
                    ));
                }
            }
        }
        let mut rx = state.hub.subscribe();
        let applied = rx.wait_for(|s| s.host.gpu.as_ref().is_some_and(|g| g.preference == pref));
        return match tokio::time::timeout(Duration::from_secs(5), applied).await {
            Ok(Ok(s)) => Ok(s.host.gpu.clone().unwrap_or_default()),
            _ => Err(Problem::failed(
                "the Airhand Plus service didn't apply the new GPU preference (see its log)",
            )),
        };
    }
    let hub = state.hub.clone();
    tauri::async_runtime::spawn_blocking(move || host::gpu::save_and_apply(&hub, pref))
        .await
        .map_err(Problem::failed)?
        .map_err(|e| Problem::failed(format!("{e:#}")))
}

#[tauri::command]
async fn refresh_gpus(state: tauri::State<'_, AppState>) -> Result<host::gpu::GpuStatus, Problem> {
    state.ensure_unlocked()?;
    #[cfg(windows)]
    if state.service_mode {
        {
            let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
            let sv = state.services.lock().unwrap();
            match &sv.host {
                Some(Hosting::Service(link)) if connected => {
                    link.send(winsvc::ipc::ToAgent::RefreshGpus);
                }
                _ => {
                    return Err(Problem::failed(
                        "the Airhand Plus service isn't reachable from this session",
                    ));
                }
            }
        }
        let mut rx = state.hub.subscribe();
        let _ = tokio::time::timeout(Duration::from_millis(500), rx.changed()).await;
        return Ok(state.hub.borrow().host.gpu.clone().unwrap_or_default());
    }
    let hub = state.hub.clone();
    tauri::async_runtime::spawn_blocking(move || host::gpu::refresh(&hub))
        .await
        .map_err(Problem::failed)
}

#[cfg_attr(not(windows), allow(unused_variables))]
async fn persist_account_sessions(
    state: &AppState,
    entries: Vec<String>,
) -> Result<(), account::AccountError> {
    #[cfg(windows)]
    if state.service_mode {
        let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
        let sv = state.services.lock().unwrap();
        return match &sv.host {
            Some(Hosting::Service(link)) if connected => {
                link.send(winsvc::ipc::ToAgent::SaveAccountSessions { entries });
                Ok(())
            }
            _ => Err(account::AccountError::new(
                "service_unreachable",
                "the Airhand Plus service isn't reachable from this session",
            )),
        };
    }
    tauri::async_runtime::spawn_blocking(move || config::save_account_sessions(&entries))
        .await
        .map_err(|e| account::AccountError::new("internal_error", e.to_string()))?
        .map_err(|e| account::AccountError::new("config_error", format!("{e:#}")))
}

#[cfg_attr(not(windows), allow(unused_variables))]
async fn persist_host_binding(
    state: &AppState,
    binding: config::HostBinding,
) -> Result<(), account::AccountError> {
    let bound = status::BoundAccount {
        device_id: binding.device_id.clone(),
        user_id: binding.user_id.clone(),
        username: binding.username.clone(),
    };
    #[cfg(windows)]
    if state.service_mode {
        let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
        let sv = state.services.lock().unwrap();
        match &sv.host {
            Some(Hosting::Service(link)) if connected => {
                link.send(winsvc::ipc::ToAgent::SetHostBinding { binding });
            }
            _ => {
                return Err(account::AccountError::new(
                    "service_unreachable",
                    "the Airhand Plus service isn't reachable from this session",
                ));
            }
        }
        state.account.set_host_bound(Some(bound));
        return Ok(());
    }
    tauri::async_runtime::spawn_blocking(move || config::save_host_binding(&binding))
        .await
        .map_err(|e| account::AccountError::new("internal_error", e.to_string()))?
        .map_err(|e| account::AccountError::new("config_error", format!("{e:#}")))?;
    if let Some(Hosting::InProcess(h)) = &state.services.lock().unwrap().host {
        h.refresh_binding();
    }
    state.account.set_host_bound(Some(bound));
    Ok(())
}

#[cfg_attr(not(windows), allow(unused_variables))]
async fn clear_persisted_host_binding(
    state: &AppState,
    server: Option<String>,
) -> Result<(), account::AccountError> {
    #[cfg(windows)]
    if state.service_mode {
        let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
        let sv = state.services.lock().unwrap();
        match &sv.host {
            Some(Hosting::Service(link)) if connected => {
                link.send(winsvc::ipc::ToAgent::ClearHostBinding { server });
            }
            _ => {
                return Err(account::AccountError::new(
                    "service_unreachable",
                    "the Airhand Plus service isn't reachable from this session",
                ));
            }
        }
        state.account.set_host_bound(None);
        return Ok(());
    }
    tauri::async_runtime::spawn_blocking(move || config::clear_host_binding(server.as_deref()))
        .await
        .map_err(|e| account::AccountError::new("internal_error", e.to_string()))?
        .map_err(|e| account::AccountError::new("config_error", format!("{e:#}")))?;
    if let Some(Hosting::InProcess(h)) = &state.services.lock().unwrap().host {
        h.refresh_binding();
    }
    state.account.set_host_bound(None);
    Ok(())
}

fn should_auto_bind_host(cur: &account::AccountState, force: bool) -> bool {
    let Some(user) = cur.user.as_ref() else {
        return false;
    };
    if !cur.signed_in {
        return false;
    }
    if force {
        return true;
    }
    !cur.host_bound
        .as_ref()
        .is_some_and(|b| b.user_id == user.id && !b.device_id.is_empty())
}

async fn auto_bind_current_host(state: &AppState, force: bool) {
    let _guard = state.bind_lock.lock().await;
    let cur = state.account.state();
    if !should_auto_bind_host(&cur, force) {
        return;
    }
    let (has_host, inproc_host_key) = {
        let sv = state.services.lock().unwrap();
        let hk = match &sv.host {
            Some(Hosting::InProcess(h)) => Some(h.gate().public_key_hex()),
            _ => None,
        };
        (sv.host.is_some(), hk)
    };
    if !has_host {
        return;
    }
    #[cfg(windows)]
    if state.service_mode && !state.hub.borrow().service.is_some_and(|s| s.connected) {
        return;
    }
    let host = state.hub.borrow().host.clone();
    let host_key = host.host_key.or(inproc_host_key);
    match run_account(state, move |acct| acct.bind_host(None, host_key)).await {
        Ok((_device, binding)) => {
            let latest = state.account.state();
            if !latest.signed_in
                || latest.server != binding.server
                || latest.user.as_ref().map(|u| u.id.as_str()) != Some(binding.user_id.as_str())
            {
                return;
            }
            if let Err(e) = persist_host_binding(state, binding).await {
                warn!(
                    code = %e.code,
                    message = %e.message,
                    "auto-bind: failed to persist host binding"
                );
            }
        }
        Err(e) => {
            warn!(
                code = %e.code,
                message = %e.message,
                "auto-bind: failed to bind host to account"
            );
        }
    }
}

async fn finish_account_sign_in(
    state: &AppState,
    entries: Vec<String>,
) -> Result<account::AccountState, account::AccountError> {
    persist_account_sessions(state, entries).await?;
    auto_bind_current_host(state, true).await;
    Ok(state.account.state())
}

async fn unbind_current_host_best_effort(state: &AppState) {
    let cur = state.account.state();
    let device_id = state
        .account
        .current_host_device_id()
        .or_else(|| {
            state
                .hub
                .borrow()
                .host
                .bound_account
                .as_ref()
                .map(|b| b.device_id.clone())
        })
        .filter(|s| !s.is_empty());
    if cur.signed_in
        && let Some(id) = device_id
    {
        match run_account(state, move |acct| acct.unbind_owned(&id)).await {
            Ok(_) => {}
            Err(e) if e.code == "device_not_found" => {}
            Err(e) => warn!(
                code = %e.code,
                message = %e.message,
                "auto-unbind: failed to unbind owned device on logout"
            ),
        }
    }
    let has_host = state.services.lock().unwrap().host.is_some();
    if has_host {
        let maybe_bound = state.account.current_host_device_id().is_some()
            || state.hub.borrow().host.bound_account.is_some()
            || state.service_mode
            || config::host_binding(&cur.server).is_some();
        if maybe_bound
            && let Err(e) = clear_persisted_host_binding(state, Some(cur.server)).await
        {
            warn!(
                code = %e.code,
                message = %e.message,
                "auto-unbind: failed to clear persisted host binding on logout"
            );
        }
    }
}

#[tauri::command]
async fn account_state(
    state: tauri::State<'_, AppState>,
    refresh: Option<bool>,
) -> Result<account::AccountState, account::AccountError> {
    if state.is_app_locked() {
        return Ok(redact_account_state(state.account.state()));
    }
    if refresh.unwrap_or(false) && state.account.state().signed_in {
        let acct = Arc::clone(&state.account);
        if let Ok(Ok((st, updated))) =
            tauri::async_runtime::spawn_blocking(move || acct.refresh_profile()).await
        {
            if let Some((_server, _next, entries)) = updated {
                let _ = persist_account_sessions(&state, entries).await;
            }
            if st.signed_in {
                auto_bind_current_host(&state, false).await;
            }
            return Ok(state.account.state());
        }
    }
    Ok(state.account.state())
}

async fn run_account<T: Send + 'static>(
    state: &AppState,
    op: impl FnOnce(Arc<account::AccountManager>) -> Result<T, account::AccountError> + Send + 'static,
) -> Result<T, account::AccountError> {
    let acct = Arc::clone(&state.account);
    tauri::async_runtime::spawn_blocking(move || op(acct))
        .await
        .map_err(|e| account::AccountError::new("internal_error", e.to_string()))?
}

async fn run_account_persist(
    state: &AppState,
    op: impl FnOnce(
            Arc<account::AccountManager>,
        ) -> Result<(account::AccountState, String, Vec<String>), account::AccountError>
        + Send
        + 'static,
) -> Result<account::AccountState, account::AccountError> {
    let (st, _server, entries) = run_account(state, op).await?;
    persist_account_sessions(state, entries).await?;
    Ok(st)
}

#[tauri::command]
async fn account_server_info(
    state: tauri::State<'_, AppState>,
) -> Result<account::ServerAuthInfo, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, |acct| acct.server_info()).await
}

#[tauri::command]
async fn account_login_password(
    state: tauri::State<'_, AppState>,
    username: String,
    password: String,
    lang: Option<String>,
) -> Result<account::LoginOutcome, account::AccountError> {
    state.ensure_unlocked_account()?;
    let (outcome, session_update) =
        run_account(&state, move |acct| acct.login_password(username, password, lang)).await?;
    if let Some((_server, entries)) = session_update {
        let st = finish_account_sign_in(&state, entries).await?;
        return Ok(account::LoginOutcome::SignedIn(st));
    }
    Ok(outcome)
}

#[tauri::command]
async fn account_send_email_code(
    state: tauri::State<'_, AppState>,
    purpose: String,
    email: Option<String>,
    challenge_token: Option<String>,
    lang: Option<String>,
) -> Result<account::SendEmailCodeResult, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| {
        acct.send_email_code(purpose, email, challenge_token, lang)
    })
    .await
}

#[tauri::command]
async fn account_verify_login_email(
    state: tauri::State<'_, AppState>,
    challenge_token: String,
    code: String,
    email: Option<String>,
) -> Result<account::AccountState, account::AccountError> {
    state.ensure_unlocked_account()?;
    let (_st, _server, entries) = run_account(&state, move |acct| {
        acct.verify_login_email(challenge_token, code, email)
    })
    .await?;
    finish_account_sign_in(&state, entries).await
}

#[tauri::command]
async fn account_confirm_password_reset(
    state: tauri::State<'_, AppState>,
    email: String,
    code: String,
    new_password: String,
) -> Result<(), account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| {
        acct.confirm_password_reset(email, code, new_password)
    })
    .await
}

#[tauri::command]
async fn account_register_password(
    state: tauri::State<'_, AppState>,
    username: String,
    password: String,
    display_name: Option<String>,
    invite_code: Option<String>,
    email: Option<String>,
    email_code: Option<String>,
) -> Result<account::AccountState, account::AccountError> {
    state.ensure_unlocked_account()?;
    let (_st, _server, entries) = run_account(&state, move |acct| {
        acct.register_password(username, password, display_name, invite_code, email, email_code)
    })
    .await?;
    finish_account_sign_in(&state, entries).await
}

#[tauri::command]
async fn account_complete_setup(
    state: tauri::State<'_, AppState>,
    username: String,
    password: String,
    display_name: Option<String>,
) -> Result<account::AccountState, account::AccountError> {
    state.ensure_unlocked_account()?;
    let (_st, _server, entries) = run_account(&state, move |acct| {
        acct.complete_setup(username, password, display_name)
    })
    .await?;
    finish_account_sign_in(&state, entries).await
}

#[tauri::command]
async fn account_start_browser_login(
    state: tauri::State<'_, AppState>,
) -> Result<account::BrowserLoginStart, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, |acct| acct.start_browser_login()).await
}

#[tauri::command]
async fn account_poll_browser_login(
    state: tauri::State<'_, AppState>,
) -> Result<account::BrowserLoginPoll, account::AccountError> {
    state.ensure_unlocked_account()?;
    let (mut poll, persisted) = run_account(&state, |acct| acct.poll_browser_login()).await?;
    if let Some((_server, entries)) = persisted {
        let st = finish_account_sign_in(&state, entries).await?;
        poll.state = Some(st);
    }
    Ok(poll)
}

#[tauri::command]
fn account_cancel_browser_login(state: tauri::State<'_, AppState>) {
    if state.is_app_locked() {
        return;
    }
    state.account.cancel_browser_login();
}

#[tauri::command]
async fn account_logout(
    state: tauri::State<'_, AppState>,
) -> Result<account::AccountState, account::AccountError> {
    state.ensure_unlocked_account()?;
    let _guard = state.bind_lock.lock().await;
    unbind_current_host_best_effort(&state).await;
    run_account_persist(&state, |acct| acct.logout()).await
}

#[tauri::command]
fn account_open_portal(
    state: tauri::State<'_, AppState>,
    upgrade: Option<bool>,
) -> Result<(), account::AccountError> {
    state.ensure_unlocked_account()?;
    state.account.open_portal(upgrade.unwrap_or(false))
}

#[tauri::command]
async fn account_payment(
    state: tauri::State<'_, AppState>,
    action: airhand_link::account::PaymentAction,
) -> Result<serde_json::Value, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.payment(action)).await
}

#[tauri::command]
async fn cloud_list_devices(
    state: tauri::State<'_, AppState>,
) -> Result<account::CloudDevicesSnapshot, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, |acct| acct.list_devices()).await
}

#[tauri::command]
async fn cloud_wake_owned(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<serde_json::Value, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.wake_owned(&id)).await
}

#[tauri::command]
async fn cloud_update_owned(
    state: tauri::State<'_, AppState>,
    id: String,
    patch: account::UpdateDevicePatch,
) -> Result<account::OwnedDevice, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.update_owned(&id, patch)).await
}

#[tauri::command]
async fn cloud_unbind_owned(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<(), account::AccountError> {
    state.ensure_unlocked_account()?;
    let id_req = id.clone();
    let server = run_account(&state, move |acct| acct.unbind_owned(&id_req)).await?;
    let matches_local = state.account.current_host_device_id().as_deref() == Some(id.as_str())
        || state
            .hub
            .borrow()
            .host
            .bound_account
            .as_ref()
            .is_some_and(|b| b.device_id == id);
    if matches_local {
        clear_persisted_host_binding(&state, Some(server)).await?;
    }
    Ok(())
}

#[tauri::command]
async fn cloud_upsert_saved(
    state: tauri::State<'_, AppState>,
    input: account::UpsertSavedDeviceInput,
) -> Result<account::SavedDevice, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.upsert_saved(input)).await
}

#[tauri::command]
async fn cloud_update_saved(
    state: tauri::State<'_, AppState>,
    id: String,
    patch: account::UpdateDevicePatch,
) -> Result<account::SavedDevice, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.update_saved(&id, patch)).await
}

#[tauri::command]
async fn cloud_delete_saved(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<(), account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.delete_saved(&id)).await
}

#[tauri::command]
async fn cloud_create_group(
    state: tauri::State<'_, AppState>,
    name: String,
    sort_order: Option<i64>,
) -> Result<account::DeviceGroup, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.create_group(name, sort_order)).await
}

#[tauri::command]
async fn cloud_update_group(
    state: tauri::State<'_, AppState>,
    id: String,
    name: Option<String>,
    sort_order: Option<i64>,
) -> Result<account::DeviceGroup, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.update_group(&id, name, sort_order)).await
}

#[tauri::command]
async fn cloud_delete_group(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<(), account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.delete_group(&id)).await
}

#[tauri::command]
async fn ticket_list(
    state: tauri::State<'_, AppState>,
    status: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<account::TicketListResponse, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.list_tickets(status, q, limit, offset)).await
}

#[tauri::command]
async fn ticket_summary(
    state: tauri::State<'_, AppState>,
) -> Result<account::TicketUnreadSummary, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.ticket_summary()).await
}

#[tauri::command]
async fn ticket_create(
    state: tauri::State<'_, AppState>,
    input: account::CreateTicketInput,
) -> Result<account::TicketDetail, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.create_ticket(input)).await
}

#[tauri::command]
async fn ticket_get(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<account::TicketDetail, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.get_ticket(&id)).await
}

#[tauri::command]
async fn ticket_reply(
    state: tauri::State<'_, AppState>,
    id: String,
    input: account::ReplyTicketInput,
) -> Result<account::TicketReplyResponse, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.reply_ticket(&id, input)).await
}

#[tauri::command]
async fn ticket_update_status(
    state: tauri::State<'_, AppState>,
    id: String,
    status: String,
) -> Result<account::TicketSummary, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.update_ticket_status(&id, status)).await
}

#[tauri::command]
async fn ticket_mark_read(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<account::TicketReadResponse, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| acct.mark_ticket_read(&id)).await
}

#[tauri::command]
async fn ticket_get_attachment(
    state: tauri::State<'_, AppState>,
    ticket_id: String,
    attachment_id: String,
) -> Result<account::TicketAttachmentData, account::AccountError> {
    state.ensure_unlocked_account()?;
    run_account(&state, move |acct| {
        acct.get_ticket_attachment(&ticket_id, &attachment_id)
    })
    .await
}

fn snapshot_settings(state: &AppState) -> client_settings::AllSettingsSnapshot {
    let display = config::display_settings();
    let keyboard = config::keyboard_settings();
    let gamepad = config::gamepad_settings();
    let stored = config::security_config();
    let proxy = config::proxy_config().view();
    let st = state.hub.borrow().clone();

    let lock_on_end = st
        .host
        .lock_on_end
        .unwrap_or_else(host::ending::lock_on_end);
    let remote_terminal = st
        .host
        .remote_terminal
        .unwrap_or_else(host::terminal::allowed);
    let policy = config::PrivacyPolicy::from_flags(
        st.host
            .privacy_mode
            .unwrap_or_else(host::virtual_display::allowed),
        st.host
            .privacy_on_start
            .unwrap_or_else(host::virtual_display::on_start),
    );
    let privacy_mode = policy.is_allowed();
    let privacy_on_start = policy.is_automatic();
    let allow_remote_control = st
        .host
        .allow_remote_control
        .unwrap_or(stored.allow_remote_control);
    let allow_clipboard_sync = st
        .host
        .allow_clipboard_sync
        .unwrap_or(stored.allow_clipboard_sync);
    let dnd_active = if state.service_mode && st.service.is_some_and(|s| s.connected) {
        st.host.dnd_active
    } else {
        stored.dnd_enabled && client_settings::is_dnd_active_now()
    };
    let pairing_updated_at = st.host.pairing_updated_at.max(config::pairing_updated_at());

    let autostart = {
        #[cfg(windows)]
        {
            st.service.map(|s| s.autostart)
        }
        #[cfg(target_os = "macos")]
        {
            st.login_item.and_then(|s| match s {
                login_item::State::On => Some(true),
                login_item::State::Off | login_item::State::NeedsApproval => Some(false),
                login_item::State::NotInstalled => None,
            })
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            None
        }
    };

    let pause_awdl = {
        #[cfg(target_os = "macos")]
        {
            Some(awdl::enabled())
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    };

    let controllers = st
        .host
        .controllers
        .iter()
        .map(|c| client_settings::HostControllerView {
            id: c.session_id,
            name: c.peer.name.clone(),
            ip: c.peer.ip.to_string(),
            safety: c.safety.clone(),
            terminal: c.terminal,
            application: c.application,
            view_only: c.view_only,
        })
        .collect();
    let hosting = state.services.lock().unwrap().host.is_some();
    #[cfg(target_os = "macos")]
    let permissions = if hosting && let Some(p) = st.mac_permissions {
        (!p.screen || !p.input).then_some(client_settings::HostPermissionsView {
            screen: !p.screen,
            input: !p.input,
        })
    } else {
        None
    };
    #[cfg(not(target_os = "macos"))]
    let permissions = {
        let _ = hosting;
        None
    };
    #[cfg(windows)]
    let windows_to_go = host::gpu::windows_to_go_blocks_hw_encode(
        host::encoder::windows_to_go(),
        st.host.gpu.as_ref(),
    );
    #[cfg(not(windows))]
    let windows_to_go = false;
    #[cfg(target_os = "macos")]
    let can_uninstall = login_item::bundle().is_some();
    #[cfg(not(target_os = "macos"))]
    let can_uninstall = false;

    client_settings::AllSettingsSnapshot {
        display,
        keyboard,
        gamepad,
        security: client_settings::SecuritySettingsView {
            allow_remote_control,
            pairing_refresh: stored.pairing_refresh,
            disable_usb_input: stored.disable_usb_input,
            host_route: stored.host_route,
            force_view_only: stored.force_view_only,
            remember_wayland: stored.remember_wayland,
            native_wlr: stored.native_wlr,
            allow_clipboard_sync,
            dnd_enabled: stored.dnd_enabled,
            dnd_start: stored.dnd_start,
            dnd_end: stored.dnd_end,
            dnd_active,
            app_lock_enabled: stored.app_lock_enabled,
            auto_lock_minutes: stored.auto_lock_minutes,
            app_lock_on_open: stored.app_lock_on_open,
            has_lock_password: stored.app_lock_password_hash.is_some(),
            lock_on_end,
            remote_terminal,
            privacy_mode,
            privacy_on_start,
            pairing_updated_at,
        },
        proxy,
        host: {
            let mut host = client_settings::HostRuntimeView {
                code: st.host.code,
                host_key: st.host.host_key,
                pairing: st.host.pairing,
                pairing_locked: st.host.pairing_locked,
                paired: st.host.paired,
                active_controllers: st.host.controllers.len(),
                controllers,
                service_mode: state.service_mode,
                service_connected: st.service.map(|s| s.connected),
                service_running: st.service.map(|s| s.running),
                service_elsewhere: st.service.map(|s| s.elsewhere),
                server: Some(st.host.server),
                autostart,
                prevent_sleep: st.host.prevent_sleep,
                pause_awdl,
                supports_privacy_mode: host::virtual_display::supports_privacy(),
                privacy_settings: st.host.privacy_settings,
                permissions,
                windows_to_go,
                can_uninstall,
                drivers: st.host.drivers.clone().or_else(host::drivers::cached),
            };
            if state.is_app_locked() {
                redact_host_view(&mut host);
            }
            host
        },
    }
}

fn emit_settings_changed(app: &AppHandle, state: &AppState) {
    let snap = snapshot_settings(state);
    emit_ui(app, "settings-changed", &snap);
}

#[cfg(windows)]
fn send_to_service(state: &AppState, msg: winsvc::ipc::ToAgent) -> Result<(), Problem> {
    let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
    let sv = state.services.lock().unwrap();
    match &sv.host {
        Some(Hosting::Service(link)) if connected => {
            link.send(msg);
            Ok(())
        }
        _ => Err(Problem::failed(
            "the Airhand Plus service isn't reachable from this session",
        )),
    }
}

#[tauri::command]
fn settings_get(state: tauri::State<'_, AppState>) -> client_settings::AllSettingsSnapshot {
    snapshot_settings(&state)
}

async fn run_blocking_problem<T: Send + 'static>(
    op: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, Problem> {
    tauri::async_runtime::spawn_blocking(op)
        .await
        .map_err(Problem::failed)?
        .map_err(|e| Problem::failed(format!("{e:#}")))
}

#[tauri::command]
async fn settings_set_display(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    display: client_settings::DisplaySettings,
) -> Result<client_settings::DisplaySettings, Problem> {
    state.ensure_unlocked()?;
    let clean = display.sanitized();
    #[cfg(windows)]
    if state.service_mode {
        send_to_service(
            &state,
            winsvc::ipc::ToAgent::SaveDisplay {
                display: clean.clone(),
            },
        )?;
        config::apply_display(&clean);
        emit_settings_changed(&app, &state);
        return Ok(clean);
    }
    let to_save = clean.clone();
    run_blocking_problem(move || config::save_display(&to_save)).await?;
    emit_settings_changed(&app, &state);
    Ok(clean)
}

#[tauri::command]
async fn settings_set_keyboard(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    keyboard: client_settings::KeyboardSettings,
) -> Result<client_settings::KeyboardSettings, Problem> {
    state.ensure_unlocked()?;
    let clean = keyboard.sanitized();
    #[cfg(windows)]
    if state.service_mode {
        send_to_service(
            &state,
            winsvc::ipc::ToAgent::SaveKeyboard {
                keyboard: clean.clone(),
            },
        )?;
        config::apply_keyboard(&clean);
        keyboard_hook::update_settings(&clean);
        emit_settings_changed(&app, &state);
        return Ok(clean);
    }
    let to_save = clean.clone();
    run_blocking_problem(move || config::save_keyboard(&to_save)).await?;
    keyboard_hook::update_settings(&clean);
    emit_settings_changed(&app, &state);
    Ok(clean)
}

#[tauri::command]
async fn settings_set_gamepad(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    gamepad: client_settings::GamepadSettings,
) -> Result<client_settings::GamepadSettings, Problem> {
    state.ensure_unlocked()?;
    let clean = gamepad.sanitized();
    #[cfg(windows)]
    if state.service_mode {
        send_to_service(
            &state,
            winsvc::ipc::ToAgent::SaveGamepad {
                gamepad: clean.clone(),
            },
        )?;
        config::apply_gamepad(&clean);
        emit_settings_changed(&app, &state);
        return Ok(clean);
    }
    let to_save = clean.clone();
    run_blocking_problem(move || config::save_gamepad(&to_save)).await?;
    emit_settings_changed(&app, &state);
    Ok(clean)
}

#[tauri::command]
async fn settings_set_security(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    patch: client_settings::SecuritySettingsPatch,
) -> Result<client_settings::SecuritySettingsView, Problem> {
    state.ensure_unlocked()?;
    let mut next = config::security_config();
    next.allow_remote_control = patch.allow_remote_control;
    next.pairing_refresh = patch.pairing_refresh;
    next.disable_usb_input = patch.disable_usb_input;
    next.host_route = patch.host_route;
    next.force_view_only = patch.force_view_only;
    next.remember_wayland = patch.remember_wayland;
    next.native_wlr = patch.native_wlr;
    next.allow_clipboard_sync = patch.allow_clipboard_sync;
    next.dnd_enabled = patch.dnd_enabled;
    next.dnd_start = patch.dnd_start;
    next.dnd_end = patch.dnd_end;
    next.app_lock_enabled = patch.app_lock_enabled;
    next.auto_lock_minutes = patch.auto_lock_minutes;
    next.app_lock_on_open = patch.app_lock_on_open;
    let clean = next.sanitized();

    let lock_on_end = patch.lock_on_end;
    let remote_terminal = patch.remote_terminal;
    let privacy_policy =
        config::PrivacyPolicy::from_flags(patch.privacy_mode, patch.privacy_on_start);
    let privacy_mode = privacy_policy.is_allowed();
    let privacy_on_start = privacy_policy.is_automatic();

    #[cfg(windows)]
    if state.service_mode {
        send_to_service(
            &state,
            winsvc::ipc::ToAgent::SaveSecurity {
                security: clean.clone(),
                lock_on_end,
                remote_terminal,
                privacy_mode,
                privacy_on_start,
            },
        )?;
        config::apply_security(&clean);
        client_settings::apply_runtime_security(&clean);
        let dnd_active = clean.dnd_enabled && client_settings::is_dnd_active_now();
        state.hub.send_modify(|s| {
            s.host.allow_remote_control = Some(clean.allow_remote_control);
            s.host.allow_clipboard_sync = Some(clean.allow_clipboard_sync);
            s.host.lock_on_end = Some(lock_on_end);
            s.host.remote_terminal = Some(remote_terminal);
            s.host.privacy_mode = Some(privacy_mode);
            s.host.privacy_on_start = Some(privacy_on_start);
            s.host.dnd_active = dnd_active;
        });
        emit_settings_changed(&app, &state);
        return Ok(snapshot_settings(&state).security);
    }

    let sec_save = clean.clone();
    run_blocking_problem(move || {
        config::save_security(&sec_save)?;
        config::save_lock_on_end(lock_on_end)?;
        config::save_remote_terminal(remote_terminal)?;
        config::save_privacy_policy(privacy_policy)
    })
    .await?;

    let host_cmds = {
        let sv = state.services.lock().unwrap();
        match &sv.host {
            Some(Hosting::InProcess(h)) => Some(h.commands()),
            #[cfg(windows)]
            Some(Hosting::Service(_)) => None,
            None => None,
        }
    };
    if let Some(cmds) = host_cmds {
        host::apply_security_settings(
            &state.hub,
            &cmds,
            &clean,
            lock_on_end,
            remote_terminal,
            privacy_policy,
        );
    } else {
        client_settings::apply_runtime_security(&clean);
        host::ending::set_lock_on_end(lock_on_end);
        host::terminal::set_allowed(remote_terminal);
        host::virtual_display::set_policy(privacy_policy);
        let dnd_active = clean.dnd_enabled && client_settings::is_dnd_active_now();
        state.hub.send_modify(|s| {
            s.host.allow_remote_control = Some(clean.allow_remote_control);
            s.host.allow_clipboard_sync = Some(clean.allow_clipboard_sync);
            s.host.lock_on_end = Some(lock_on_end);
            s.host.remote_terminal = Some(remote_terminal);
            s.host.privacy_mode = Some(privacy_mode);
            s.host.privacy_on_start = Some(privacy_on_start);
            s.host.dnd_active = dnd_active;
        });
    }

    emit_settings_changed(&app, &state);
    Ok(snapshot_settings(&state).security)
}

#[tauri::command]
async fn settings_set_privacy_method(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    change: status::PrivacySettingsChange,
) -> Result<(), Problem> {
    state.ensure_unlocked()?;
    #[cfg(windows)]
    {
        if state.service_mode {
            send_to_service(&state, winsvc::ipc::ToAgent::SetPrivacySettings { change })?;
            return Ok(());
        }
        let hub = state.hub.clone();
        run_blocking_problem(move || {
            host::virtual_display::saver::set(&hub, change);
            Ok(())
        })
        .await?;
        emit_settings_changed(&app, &state);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (app, change);
        Err(Problem::failed(
            "privacy screen settings are only available on Windows",
        ))
    }
}

#[tauri::command]
async fn settings_set_lock_password(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    current_password: Option<String>,
    new_password: Option<String>,
) -> Result<client_settings::SecuritySettingsView, Problem> {
    state.ensure_unlocked()?;
    let existing_hash = config::security_config().app_lock_password_hash;
    if let Some(ref existing) = existing_hash {
        let cur = current_password.unwrap_or_default();
        let existing_clone = existing.clone();
        let check = tauri::async_runtime::spawn_blocking(move || {
            client_settings::verify_lock_attempt(&cur, Some(&existing_clone))
        })
        .await
        .map_err(Problem::failed)?;
        if !check.ok {
            if check.retry_after_secs > 0 {
                return Err(Problem::failed(format!(
                    "too many failed attempts, retry in {}s",
                    check.retry_after_secs
                )));
            }
            return Err(Problem::failed("current app lock password is incorrect"));
        }
    }

    let next_hash = match new_password {
        Some(pw) => {
            Some(run_blocking_problem(move || client_settings::hash_lock_password(&pw)).await?)
        }
        None => None,
    };

    #[cfg(windows)]
    if state.service_mode {
        let mut next = config::security_config();
        let had_password = next.app_lock_password_hash.is_some();
        next.app_lock_password_hash = next_hash.clone();
        if next.app_lock_password_hash.is_none() {
            next.app_lock_enabled = false;
            next.app_lock_on_open = false;
        } else if !had_password {
            next.app_lock_enabled = true;
        }
        let clean = next.sanitized();
        send_to_service(
            &state,
            winsvc::ipc::ToAgent::SaveLockPasswordHash { hash: next_hash },
        )?;
        config::apply_security(&clean);
        client_settings::apply_runtime_security(&clean);
        emit_settings_changed(&app, &state);
        return Ok(snapshot_settings(&state).security);
    }

    let updated =
        run_blocking_problem(move || config::save_lock_password_hash(next_hash.as_deref())).await?;
    client_settings::apply_runtime_security(&updated);
    emit_settings_changed(&app, &state);
    Ok(snapshot_settings(&state).security)
}

#[tauri::command]
async fn settings_verify_lock_password(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    password: String,
) -> Result<client_settings::LockVerifyResult, Problem> {
    let hash = config::security_config().app_lock_password_hash;
    let res = tauri::async_runtime::spawn_blocking(move || {
        client_settings::verify_lock_attempt(&password, hash.as_deref())
    })
    .await
    .unwrap_or(client_settings::LockVerifyResult {
        ok: false,
        retry_after_secs: 0,
    });
    if res.ok {
        state.set_app_locked(false);
        emit_settings_changed(&app, &state);
    }
    Ok(res)
}

#[tauri::command]
async fn settings_set_proxy(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    input: client_settings::ProxySettingsInput,
) -> Result<client_settings::ProxySettingsView, Problem> {
    state.ensure_unlocked()?;
    let current = config::proxy_config();
    let next = client_settings::ProxyConfig::from_input(&input, &current.password)
        .map_err(|e| Problem::failed(format!("{e:#}")))?;

    #[cfg(windows)]
    if state.service_mode {
        send_to_service(
            &state,
            winsvc::ipc::ToAgent::SaveProxy {
                proxy: next.clone(),
            },
        )?;
        config::apply_proxy(&next);
        emit_settings_changed(&app, &state);
        return Ok(next.view());
    }

    let to_save = next.clone();
    run_blocking_problem(move || config::set_proxy(&to_save)).await?;
    emit_settings_changed(&app, &state);
    Ok(next.view())
}

#[tauri::command]
async fn settings_test_proxy(
    state: tauri::State<'_, AppState>,
    input: client_settings::ProxySettingsInput,
) -> Result<client_settings::ProxyTestResult, Problem> {
    state.ensure_unlocked()?;
    let current = config::proxy_config();
    Ok(
        match client_settings::ProxyConfig::from_input(&input, &current.password) {
            Ok(cfg) => client_settings::test_proxy_async(&cfg).await,
            Err(e) => client_settings::ProxyTestResult {
                ok: false,
                rtt_ms: None,
                udp_supported: None,
                message: format!("{e:#}"),
            },
        },
    )
}

async fn refresh_drivers_status(state: &AppState) -> Result<(), Problem> {
    #[cfg(windows)]
    if state.service_mode {
        let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
        if connected {
            let mut rx = state.hub.subscribe();
            if send_to_service(state, winsvc::ipc::ToAgent::RefreshDrivers).is_ok() {
                let _ = tokio::time::timeout(Duration::from_millis(800), rx.changed()).await;
                return Ok(());
            }
        }
        return run_blocking_problem(|| {
            host::drivers::refresh_local_cache(true);
            host::gamepad::probe();
            Ok(())
        })
        .await;
    }
    let hub = state.hub.clone();
    run_blocking_problem(move || {
        host::drivers::refresh(&hub);
        host::gamepad::probe();
        Ok(())
    })
    .await
}

#[tauri::command]
async fn settings_host_action(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    action: String,
    value: Option<bool>,
) -> Result<client_settings::AllSettingsSnapshot, Problem> {
    state.ensure_unlocked()?;
    match action.as_str() {
        "kickAll" => {
            if let Some(h) = &state.services.lock().unwrap().host {
                h.send(HostCmd::KickAll);
            }
        }
        "newCode" => {
            if let Some(h) = &state.services.lock().unwrap().host {
                h.send(HostCmd::NewCode);
            }
        }
        "newPairingCode" => {
            if let Some(h) = &state.services.lock().unwrap().host {
                h.pairing(PairingCmd::NewCode);
            }
        }
        "forgetPaired" => {
            if let Some(h) = &state.services.lock().unwrap().host {
                h.pairing(PairingCmd::Forget);
            }
        }
        "setPreventSleep" => {
            let on = value.unwrap_or(false);
            if let Some(h) = &state.services.lock().unwrap().host {
                h.set_prevent_sleep(&state.hub, on);
            }
        }
        "setPauseAwdl" => {
            #[cfg(target_os = "macos")]
            {
                let want = value.unwrap_or(!awdl::enabled());
                if awdl::enabled() != want {
                    awdl::toggle(&app);
                }
            }
        }
        "repairAwdl" => {
            #[cfg(target_os = "macos")]
            awdl::repair(&app);
        }
        "setAutostart" => {
            #[cfg(any(windows, target_os = "macos"))]
            let on = value.unwrap_or(true);
            #[cfg(windows)]
            if state.service_mode {
                send_to_service(&state, winsvc::ipc::ToAgent::SetAutostart { on })?;
            }
            #[cfg(target_os = "macos")]
            {
                let (tx, rx) = tokio::sync::oneshot::channel();
                login_item::run_async(move || {
                    let _ = tx.send(login_item::set(on, true));
                });
                let res = rx
                    .await
                    .map_err(|_| Problem::failed("login item worker stopped"))?;
                match res {
                    Ok(s) => {
                        record_login_item(s);
                        state.hub.send_modify(|st| st.login_item = Some(s));
                    }
                    Err(e) => return Err(Problem::failed(format!("{e:#}"))),
                }
            }
        }
        "refreshAutostart" => {
            #[cfg(target_os = "macos")]
            refresh_login_item(state.hub.clone()).await;
        }
        "startService" => {
            #[cfg(windows)]
            if state.service_mode {
                run_blocking_problem(winsvc::start).await?;
            }
        }
        "refreshDrivers" => {
            refresh_drivers_status(&state).await?;
        }
        "installUsbip" => {
            #[cfg(windows)]
            {
                let res = run_blocking_problem(host::usbip::install_elevated).await;
                let _ = refresh_drivers_status(&state).await;
                match res {
                    Ok(host::usbip::Installed::Done | host::usbip::Installed::Foreign) => {}
                    Ok(host::usbip::Installed::Declined) => {
                        emit_settings_changed(&app, &state);
                        return Err(Problem::failed("declined"));
                    }
                    Err(e) => {
                        emit_settings_changed(&app, &state);
                        return Err(e);
                    }
                }
            }
            #[cfg(not(windows))]
            {
                return Err(Problem::failed(
                    "usbip driver installation is only supported on Windows",
                ));
            }
        }
        "openPermissionScreen" => {
            #[cfg(target_os = "macos")]
            host::macos::open_privacy_settings(host::macos::PrivacyPane::ScreenRecording);
        }
        "openPermissionInput" => {
            #[cfg(target_os = "macos")]
            host::macos::open_privacy_settings(host::macos::PrivacyPane::Accessibility);
        }
        "uninstall" => {
            #[cfg(target_os = "macos")]
            if login_item::bundle().is_some() {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || uninstall_app(&handle));
            }
        }
        other => return Err(Problem::failed(format!("unknown host action: {other}"))),
    }
    emit_settings_changed(&app, &state);
    Ok(snapshot_settings(&state))
}

#[tauri::command]
fn settings_lock_app(app: AppHandle, state: tauri::State<'_, AppState>) -> bool {
    let sec = config::security_config();
    if !(sec.app_lock_enabled && sec.app_lock_password_hash.is_some()) {
        return false;
    }
    state.set_app_locked(true);
    emit_settings_changed(&app, &state);
    true
}

#[tauri::command]
async fn logs_read(
    state: tauri::State<'_, AppState>,
    source: Option<String>,
    max_bytes: Option<u64>,
) -> Result<logs::LogsSnapshot, Problem> {
    state.ensure_unlocked()?;
    let service_mode = state.service_mode;
    run_blocking_problem(move || logs::read_snapshot(service_mode, source.as_deref(), max_bytes))
        .await
}

#[tauri::command]
async fn logs_export(
    state: tauri::State<'_, AppState>,
    source: Option<String>,
) -> Result<logs::LogsExportResult, Problem> {
    state.ensure_unlocked()?;
    let service_mode = state.service_mode;
    run_blocking_problem(move || logs::export_logs(service_mode, source.as_deref())).await
}

#[tauri::command]
async fn logs_clear(state: tauri::State<'_, AppState>) -> Result<logs::LogsSnapshot, Problem> {
    state.ensure_unlocked()?;
    let service_mode = state.service_mode;
    #[cfg(windows)]
    let cleared_service = if service_mode {
        send_to_service(&state, winsvc::ipc::ToAgent::ClearLogs).is_ok()
    } else {
        false
    };
    run_blocking_problem(move || logs::clear_local_logs(service_mode)).await?;
    #[cfg(windows)]
    if cleared_service {
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    run_blocking_problem(move || logs::read_snapshot(service_mode, None, None)).await
}

#[tauri::command]
async fn logs_reveal(state: tauri::State<'_, AppState>, target: String) -> Result<(), Problem> {
    state.ensure_unlocked()?;
    let service_mode = state.service_mode;
    run_blocking_problem(move || logs::reveal(service_mode, &target)).await
}

pub fn run() {
    #[cfg(windows)]
    winsvc::forget_installer_env();
    if let Some(code) = host::encoder::cli() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if let Some(code) = winsvc::cli() {
        std::process::exit(code);
    }
    #[cfg(target_os = "macos")]
    if let Some(code) = host::virtual_display::cli() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    let service_mode = winsvc::installed_here();
    #[cfg(not(windows))]
    let service_mode = false;
    init_logging(service_mode);
    #[cfg(all(windows, not(debug_assertions)))]
    if !service_mode {
        winsvc::show_not_installed();
        return;
    }
    #[cfg(windows)]
    if !service_mode {
        host::capture::ignore_gpu_preference();
    }
    let update_target = update::Target::detect(service_mode);
    let background = std::env::args().skip(1).any(|a| a == BACKGROUND_ARG);
    #[cfg(windows)]
    if service_mode && background && !config::settings().autostart {
        return;
    }
    #[cfg(windows)]
    let from_shortcut = app_shortcut::enqueue();
    #[cfg(not(windows))]
    let from_shortcut = false;
    let Some(instance) = single_instance::acquire(!background) else {
        return;
    };
    if !service_mode {
        if let Err(e) = config::ensure_file() {
            warn!("can't create the configuration file: {e:#}");
        }
        config::keep_file();
    }
    enable_dpi_awareness();
    ephemeral::sweep_stale();
    #[cfg(target_os = "macos")]
    if let Err(e) = host::mic::cleanup_stale() {
        warn!("removing a stale virtual microphone: {e}");
    }
    #[cfg(target_os = "linux")]
    ephemeral::isolate_caches();
    #[cfg(target_os = "linux")]
    clipfiles::linux::sweep_stale();

    let initial_security = config::security_config();
    client_settings::init_runtime_security(&initial_security);
    let initial_locked = initial_app_locked(&initial_security);
    let hub = status::new_hub();
    let initial_link = config::link();
    let initial_session = config::account_session(&initial_link.server);
    let initial_host_bound =
        config::host_binding(&initial_link.server).map(|b| status::BoundAccount {
            device_id: b.device_id,
            user_id: b.user_id,
            username: b.username,
        });
    let account = Arc::new(account::AccountManager::new(
        initial_link.server.clone(),
        initial_session,
        initial_host_bound,
    ));
    hub.send_modify(|s| s.update = update::initial(&update_target));
    #[cfg(target_os = "macos")]
    clipfiles::macos::init(&hub);
    #[cfg(target_os = "macos")]
    awdl::init(&hub);
    let account_setup = Arc::clone(&account);
    let app = tauri::Builder::default()
        .manage(AppState {
            hub: hub.clone(),
            services: Mutex::default(),
            console_opening: AtomicBool::new(false),
            console_ready: AtomicBool::new(false),
            console_want_visible: AtomicBool::new(false),
            console_visible: AtomicBool::new(false),
            remote_opening: AtomicBool::new(false),
            remote_queue: Mutex::default(),
            pending_main_tab: Mutex::default(),
            webview_dir: Mutex::default(),
            service_mode,
            console: Default::default(),
            updater: Default::default(),
            account,
            bind_lock: tokio::sync::Mutex::new(()),
            app_locked: AtomicBool::new(initial_locked),
        })
        .invoke_handler(tauri::generate_handler![
            console_url,
            open_remote_session,
            open_session_tool,
            create_app_shortcut,
            main_window_ready,
            remote_window_ready,
            focus_main_window,
            main_window_take_tab,
            set_language,
            clipboard_text,
            set_fullscreen,
            window_fullscreen,
            warp_pointer,
            #[cfg(target_os = "macos")]
            mac_shortcuts,
            set_keyboard_capture,
            popout_set_fullscreen,
            popout_fullscreen,
            popout_app_minimized,
            popout_focus,
            popout_close,
            local_terminals,
            popout_app,
            devices_load,
            devices_save,
            server_config,
            set_server_config,
            update_status,
            update_check,
            update_install,
            update_open_page,
            update_set_channel,
            update_set_proxy,
            update_set_auto_check,
            gpu_status,
            set_gpu_preference,
            refresh_gpus,
            account_state,
            account_server_info,
            account_login_password,
            account_send_email_code,
            account_verify_login_email,
            account_confirm_password_reset,
            account_register_password,
            account_complete_setup,
            account_start_browser_login,
            account_poll_browser_login,
            account_cancel_browser_login,
            account_logout,
            account_open_portal,
            account_payment,
            cloud_list_devices,
            cloud_wake_owned,
            cloud_update_owned,
            cloud_unbind_owned,
            cloud_upsert_saved,
            cloud_update_saved,
            cloud_delete_saved,
            cloud_create_group,
            cloud_update_group,
            cloud_delete_group,
            ticket_list,
            ticket_summary,
            ticket_create,
            ticket_get,
            ticket_reply,
            ticket_update_status,
            ticket_mark_read,
            ticket_get_attachment,
            settings_get,
            settings_set_display,
            settings_set_keyboard,
            settings_set_gamepad,
            settings_set_security,
            settings_set_privacy_method,
            settings_set_lock_password,
            settings_verify_lock_password,
            settings_set_proxy,
            settings_test_proxy,
            settings_host_action,
            settings_lock_app,
            logs_read,
            logs_export,
            logs_clear,
            logs_reveal,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            #[cfg(target_os = "macos")]
            let first_run = config::autostart_default_pending();
            account_setup.attach_app(handle.clone());
            if tray::available() {
                tray::create(&handle)?;
            }
            #[cfg(target_os = "macos")]
            if let Err(e) = tray::refresh_app_menu(&handle) {
                warn!("can't set macOS app menu: {e}");
            }
            #[cfg(target_os = "linux")]
            exit_on_signals(handle.clone());
            #[cfg(windows)]
            {
                let h = handle.clone();
                winsvc::watch_quit(move || h.exit(0));
            }
            let dev_controller =
                cfg!(debug_assertions) && std::env::var_os("AIRHAND_DEV_CONTROLLER").is_some();
            let hosting = if service_mode {
                Some(start_service_link(&handle, &hub))
            } else if dev_controller {
                None
            } else {
                Some(Hosting::InProcess(HostService::start(
                    hub.clone(),
                    HostCode::default(),
                )))
            };
            let has_inproc_host = matches!(hosting, Some(Hosting::InProcess(_)));
            app.state::<AppState>().services.lock().unwrap().host = hosting;
            if has_inproc_host && account_setup.state().signed_in {
                let app_h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    auto_bind_current_host(&app_h.state::<AppState>(), false).await;
                });
            }
            #[cfg(windows)]
            if service_mode {
                let app_handle = handle.clone();
                let hub_clone = hub.clone();
                let _ = std::thread::Builder::new()
                    .name("airhand-driver-local-probe".into())
                    .spawn(move || {
                        host::drivers::refresh_local_cache(true);
                        if hub_clone.borrow().host.drivers.is_none() {
                            emit_settings_changed(&app_handle, &app_handle.state::<AppState>());
                        }
                    });
            }
            let h = handle.clone();
            if let Some(u) = update::start(hub.clone(), update_target, move || h.exit(0)) {
                let _ = app.state::<AppState>().updater.set(u);
            }
            #[cfg(not(target_os = "macos"))]
            let show = !background;
            #[cfg(target_os = "macos")]
            let show = !background && first_run;
            if from_shortcut {
                activate_console(&handle);
            } else if dev_controller || show {
                open_console(&handle);
            }
            #[cfg(target_os = "macos")]
            {
                if !dev_controller {
                    let h = hub.clone();
                    host::macos::request_screen_then(move || watch_permissions(h));
                }
                login_item_startup(hub.clone());
            }

            let mut link_rx = config::watch_link();
            let acct_link = Arc::clone(&account_setup);
            let app_link = handle.clone();
            let mut prev_server = link_rx.borrow_and_update().server.clone();
            tauri::async_runtime::spawn(async move {
                while link_rx.changed().await.is_ok() {
                    let next_server = link_rx.borrow_and_update().server.clone();
                    if next_server != prev_server {
                        prev_server = next_server.clone();
                        acct_link.on_server_switched(next_server);
                        if acct_link.state().signed_in {
                            let app_h = app_link.clone();
                            tauri::async_runtime::spawn(async move {
                                auto_bind_current_host(&app_h.state::<AppState>(), false).await;
                            });
                        }
                    }
                }
            });

            let mut rx = hub.subscribe();
            let acct_status = account_setup;
            tauri::async_runtime::spawn(async move {
                let mut lang = None;
                let mut update = None;
                let mut gpu: Option<host::gpu::GpuStatus> = None;
                let mut api_url: Option<String> = None;
                let mut bound_account: Option<status::BoundAccount> = None;
                let mut settings_snap: Option<client_settings::AllSettingsSnapshot> = None;
                let mut service_connected = false;
                loop {
                    let st = rx.borrow_and_update().clone();
                    tray::refresh(&handle, &st);
                    let cur = i18n::current();
                    let prev_lang = lang.replace(cur);
                    if prev_lang != Some(cur) {
                        #[cfg(target_os = "macos")]
                        if prev_lang.is_some() {
                            let h = handle.clone();
                            let _ = handle.run_on_main_thread(move || {
                                if let Err(e) = tray::refresh_app_menu(&h) {
                                    warn!("can't refresh macOS app menu: {e}");
                                }
                            });
                        }
                        if let Some(w) = handle.get_webview_window(CONSOLE) {
                            let _ = w.set_title(&console_title());
                        }
                        if let Some(w) = handle.get_webview_window(REMOTE) {
                            let _ = w.set_title(&remote_title());
                        }
                        emit_ui(&handle, "lang-changed", cur);
                    }
                    if update.as_ref() != Some(&st.update) {
                        emit_ui(&handle, "update-changed", &st.update);
                        update = Some(st.update);
                    }
                    if gpu != st.host.gpu {
                        gpu = st.host.gpu.clone();
                        if let Some(ref g) = gpu {
                            emit_ui(&handle, "gpu-changed", g);
                        }
                    }
                    if let Some(url) = st.host.api_url.clone()
                        && api_url.as_ref() != Some(&url)
                    {
                        api_url = Some(url.clone());
                        acct_status.set_advertised_api_url(Some(url));
                    }
                    if bound_account != st.host.bound_account {
                        bound_account = st.host.bound_account.clone();
                        acct_status.set_host_bound(bound_account.clone());
                    }
                    let now_connected = st.service.is_some_and(|s| s.connected);
                    if !service_connected && now_connected && acct_status.state().signed_in {
                        let app_h = handle.clone();
                        tauri::async_runtime::spawn(async move {
                            auto_bind_current_host(&app_h.state::<AppState>(), false).await;
                        });
                    }
                    service_connected = now_connected;
                    let cur_settings = snapshot_settings(&handle.state::<AppState>());
                    if settings_snap.as_ref() != Some(&cur_settings) {
                        if settings_snap.is_some() {
                            emit_ui(&handle, "settings-changed", &cur_settings);
                        }
                        settings_snap = Some(cur_settings);
                    }
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. }
                if window.label() == CONSOLE && !EXITING.load(Ordering::Acquire) =>
            {
                api.prevent_close();
                hide_console_window(window.app_handle());
            }
            WindowEvent::Resized(size) if window.label() == CONSOLE => {
                window_size::resized(window, *size);
            }
            WindowEvent::Destroyed => {
                keyboard_hook::on_window_destroyed(window.label());
                match window.label() {
                    CONSOLE => on_console_destroyed(window.app_handle()),
                    REMOTE => on_remote_destroyed(window.app_handle()),
                    label if label.starts_with(TOOL_PREFIX) => {
                        TOOL_REQUESTS.lock().unwrap().remove(label);
                        if !has_visible_ui_window(window.app_handle()) {
                            set_console_service(window.app_handle(), false);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("can't initialize Tauri");
    {
        let h = app.handle().clone();
        instance.on_activate(move || {
            let handle = h.clone();
            let _ = h.run_on_main_thread(move || activate_console(&handle));
        });
    }
    let _instance = instance;
    #[cfg(target_os = "macos")]
    let app = {
        let mut app = app;
        app.set_activation_policy(tauri::ActivationPolicy::Accessory);
        app
    };

    app.run(|app, event| match event {
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => open_console(app),
        RunEvent::Exit => {
            window_size::save(app);
            EXITING.store(true, Ordering::Release);
            keyboard_hook::shutdown();
            let state = app.state::<AppState>();
            {
                let mut sv = state.services.lock().unwrap();
                sv.host = None;
                sv.controller = None;
            }
            host::ending::shutdown();
            host::virtual_display::shutdown();
            popout::close_all(app);
            for tool in tool_windows(app) { let _ = tool.destroy(); }
            if let Some(w) = app.get_webview_window(REMOTE) {
                let _ = w.destroy();
            }
            if let Some(w) = app.get_webview_window(CONSOLE) {
                let _ = w.destroy();
            }
            if let Some(d) = state.webview_dir.lock().unwrap().take() {
                ephemeral::remove_with_retry(&d, Duration::from_secs(3));
            }
            #[cfg(target_os = "macos")]
            if let Err(e) = clipfiles::macos::shutdown() {
                warn!("cleaning up received files: {e}");
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if let Err(e) = host::mic::shutdown() {
                warn!("stopping the virtual microphone: {e}");
            }
            #[cfg(target_os = "linux")]
            clipfiles::linux::shutdown();
            #[cfg(target_os = "linux")]
            ephemeral::remove_with_retry(&ephemeral::process_dir(), Duration::from_secs(1));
        }
        _ => {}
    });
}

#[cfg(windows)]
fn start_service_link(app: &AppHandle, hub: &StatusHub) -> Hosting {
    hub.send_modify(|s| {
        s.service = Some(status::ServiceStatus {
            connected: false,
            running: false,
            elsewhere: false,
            autostart: config::settings().autostart,
        })
    });
    std::thread::spawn(|| {
        if let Err(e) = winsvc::start() {
            warn!("can't start the Airhand Plus service: {e:#}");
        }
    });
    drop(winsvc::clip::start_tray());
    let app = app.clone();
    Hosting::Service(winsvc::ipc::AgentLink::start(hub.clone(), move || {
        app.exit(0)
    }))
}

#[cfg(not(windows))]
fn start_service_link(_app: &AppHandle, _hub: &StatusHub) -> Hosting {
    unreachable!("the host only runs as a service on Windows")
}

/// macOS：屏幕录制、辅助功能权限变化时刷新托盘和主页的未授权提示。
#[cfg(target_os = "macos")]
fn watch_permissions(hub: StatusHub) {
    tauri::async_runtime::spawn(async move {
        let mut last = None;
        let mut screen_seen = false;
        while !EXITING.load(Ordering::Acquire) {
            let now = host::macos::permissions();
            if last != Some(now) {
                last = Some(now);
                hub.send_modify(|st| st.mac_permissions = Some(now));
                if now.screen && !screen_seen {
                    screen_seen = true;
                    if !now.input {
                        dispatch2::DispatchQueue::main().exec_async(host::macos::request_input_if_needed);
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

/// 查询 SMAppService.status 可能让 backgroundtaskmanagementd 重读整个可执行文件（#194）。
/// 不跟着权限轮询，只在用户查看“设置 → 本机”时同步系统里的改动，不重新登记。
#[cfg(target_os = "macos")]
async fn refresh_login_item(hub: StatusHub) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    login_item::run_async(move || {
        let before = hub.borrow().login_item;
        if before.is_some() {
            let item = login_item::state();
            if item != before {
                info!(state = ?item, "open at login changed in System Settings");
                if let Some(s) = item {
                    record_login_item(s);
                }
                hub.send_modify(|st| st.login_item = item);
            }
        }
        let _ = tx.send(());
    });
    let _ = rx.await;
}

#[cfg(target_os = "macos")]
fn login_item_startup(hub: StatusHub) {
    use login_item::State;
    login_item::run_async(move || {
        let mut state = login_item::state();
        if config::autostart_default_pending() {
            match state {
                Some(State::Off) => match login_item::set(true, false) {
                    Ok(s) => {
                        info!(state = ?s, "open at login: on by default (first run from the Applications folder)");
                        record_login_item(s);
                        state = Some(s);
                    }
                    Err(e) => warn!("{e}"),
                },
                Some(s @ (State::On | State::NeedsApproval)) => record_login_item(s),
                Some(State::NotInstalled) | None => {}
            }
        }
        hub.send_modify(|st| st.login_item = state);
    });
}

#[cfg(target_os = "macos")]
fn uninstall_app(app: &AppHandle) {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    if !uninstall::confirm(mtm) {
        return;
    }
    info!("uninstalling");
    EXITING.store(true, Ordering::Release);
    let state = app.state::<AppState>();
    {
        let mut sv = state.services.lock().unwrap();
        sv.host = None;
        sv.controller = None;
    }
    popout::close_all(app);
    for tool in tool_windows(app) { let _ = tool.destroy(); }
    if let Some(w) = app.get_webview_window(REMOTE) {
        let _ = w.destroy();
    }
    if let Some(w) = app.get_webview_window(CONSOLE) {
        let _ = w.destroy();
    }
    config::freeze();
    tray::remove(app);
    let plan = uninstall::Plan {
        bundle: login_item::bundle(),
        bundle_id: config::BUNDLE_ID.into(),
        exe_name: std::env::current_exe()
            .ok()
            .and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "airhand-plus".into()),
        config_dir: config::path().and_then(|p| Some(p.parent()?.to_path_buf())),
    };
    let problems = uninstall::run(&plan);
    uninstall::done(mtm, &problems);
    app.exit(0);
}

#[cfg(target_os = "macos")]
fn record_login_item(s: login_item::State) {
    let on = match s {
        login_item::State::On => true,
        login_item::State::Off | login_item::State::NeedsApproval => false,
        login_item::State::NotInstalled => return,
    };
    if let Err(e) = config::save_autostart(on) {
        warn!("can't save the open at login setting: {e:#}");
    }
}

fn init_logging(service_mode: bool) {
    logs::init(logs::LogRole::App, service_mode, false);
}

#[cfg(target_os = "linux")]
fn exit_on_signals(app: AppHandle) {
    use std::sync::atomic::{AtomicI32, Ordering};
    static PIPE: AtomicI32 = AtomicI32::new(-1);

    extern "C" fn on_signal(_: libc::c_int) {
        let fd = PIPE.load(Ordering::Relaxed);
        if fd >= 0 {
            unsafe { libc::write(fd, [1u8].as_ptr().cast(), 1) };
        }
    }

    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return;
    }
    PIPE.store(fds[1], Ordering::Relaxed);
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
    std::thread::spawn(move || {
        let mut b = [0u8; 1];
        loop {
            match unsafe { libc::read(fds[0], b.as_mut_ptr().cast(), 1) } {
                1 => break,
                -1 if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {
                    continue;
                }
                _ => return,
            }
        }
        info!("received an exit signal");
        app.exit(0);
    });
}

pub(crate) fn enable_dpi_awareness() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state(
        signed_in: bool,
        user_id: Option<&str>,
        host_bound: Option<status::BoundAccount>,
    ) -> account::AccountState {
        account::AccountState {
            server: "relay.example.com:4433".into(),
            api_url: None,
            resolved_api_url: None,
            signed_in,
            user: user_id.map(|id| account::AccountUser {
                id: id.into(),
                username: "alice".into(),
                display_name: "Alice".into(),
                email: String::new(),
                email_verified: false,
                role: "user".into(),
            }),
            host_bound,
            pending_ticket: false,
            subscription: None,
        }
    }

    #[test]
    fn should_auto_bind_host_covers_signed_out_bound_and_mismatch_cases() {
        let signed_out = test_state(false, None, None);
        assert!(!should_auto_bind_host(&signed_out, false));
        assert!(!should_auto_bind_host(&signed_out, true));

        let signed_in_unbound = test_state(true, Some("u1"), None);
        assert!(should_auto_bind_host(&signed_in_unbound, false));
        assert!(should_auto_bind_host(&signed_in_unbound, true));

        let bound_same = test_state(
            true,
            Some("u1"),
            Some(status::BoundAccount {
                device_id: "d1".into(),
                user_id: "u1".into(),
                username: "alice".into(),
            }),
        );
        assert!(!should_auto_bind_host(&bound_same, false));
        assert!(should_auto_bind_host(&bound_same, true));

        let bound_other = test_state(
            true,
            Some("u1"),
            Some(status::BoundAccount {
                device_id: "d1".into(),
                user_id: "u2".into(),
                username: "bob".into(),
            }),
        );
        assert!(should_auto_bind_host(&bound_other, false));

        let bound_empty_id = test_state(
            true,
            Some("u1"),
            Some(status::BoundAccount {
                device_id: String::new(),
                user_id: "u1".into(),
                username: "alice".into(),
            }),
        );
        assert!(should_auto_bind_host(&bound_empty_id, false));
    }

    fn test_app_state(app_locked: bool) -> AppState {
        AppState {
            hub: status::new_hub(),
            services: Mutex::default(),
            console_opening: AtomicBool::new(false),
            console_ready: AtomicBool::new(false),
            console_want_visible: AtomicBool::new(false),
            console_visible: AtomicBool::new(false),
            remote_opening: AtomicBool::new(false),
            remote_queue: Mutex::default(),
            pending_main_tab: Mutex::default(),
            webview_dir: Mutex::default(),
            service_mode: false,
            console: Default::default(),
            updater: Default::default(),
            account: Arc::new(account::AccountManager::new(
                "relay.example.com:4433".into(),
                None,
                None,
            )),
            bind_lock: tokio::sync::Mutex::new(()),
            app_locked: AtomicBool::new(app_locked),
        }
    }

    #[test]
    fn app_lock_enforcement_and_redaction() {
        let state = test_app_state(true);
        assert!(state.is_app_locked());
        assert!(state.ensure_unlocked().is_err());
        assert_eq!(
            state.ensure_unlocked_account().unwrap_err().code,
            "app_locked"
        );

        state.set_app_locked(false);
        assert!(!state.is_app_locked());
        assert!(state.ensure_unlocked().is_ok());
        assert!(state.ensure_unlocked_account().is_ok());

        let redacted_acct = redact_account_state(test_state(
            true,
            Some("u1"),
            Some(status::BoundAccount {
                device_id: "d1".into(),
                user_id: "u1".into(),
                username: "alice".into(),
            }),
        ));
        assert!(!redacted_acct.signed_in);
        assert!(redacted_acct.user.is_none());
        assert!(redacted_acct.host_bound.is_none());
        assert!(!redacted_acct.pending_ticket);

        let mut host = client_settings::HostRuntimeView {
            code: Some(123_456),
            host_key: Some("secret-host-key".into()),
            pairing: Some("pair-secret".into()),
            pairing_locked: false,
            paired: 1,
            active_controllers: 2,
            controllers: vec![client_settings::HostControllerView {
                id: 1,
                name: "Peer".into(),
                ip: "192.168.1.50".into(),
                safety: Some("abc".into()),
                terminal: false,
                application: false,
                view_only: false,
            }],
            service_mode: false,
            service_connected: None,
            service_running: None,
            service_elsewhere: None,
            server: Some(airhand_link::ServerState::Connected),
            autostart: None,
            prevent_sleep: Some(false),
            pause_awdl: None,
            supports_privacy_mode: false,
            privacy_settings: None,
            permissions: None,
            windows_to_go: false,
            can_uninstall: false,
            drivers: None,
        };
        redact_host_view(&mut host);
        assert!(host.code.is_none());
        assert!(host.host_key.is_none());
        assert!(host.pairing.is_none());
        assert_eq!(host.active_controllers, 0);
        assert!(host.controllers.is_empty());

        let mut sec = client_settings::StoredSecurityConfig::default();
        assert!(!initial_app_locked(&sec));
        sec.app_lock_enabled = true;
        sec.app_lock_on_open = true;
        assert!(!initial_app_locked(&sec));
        sec.app_lock_password_hash = Some("hash".into());
        assert!(initial_app_locked(&sec));
        sec.app_lock_on_open = false;
        assert!(!initial_app_locked(&sec));
    }

    #[test]
    fn remote_queue_buffers_until_ready_and_resets() {
        let mut q = RemoteQueue::default();
        assert!(!q.ready);
        q.enqueue(serde_json::json!({ "kind": "desktop", "code": "123456" }));
        q.enqueue(serde_json::json!({ "kind": "terminal", "code": "654321" }));
        assert!(!q.ready);
        assert_eq!(q.pending.len(), 2);

        let drained = q.mark_ready();
        assert!(q.ready);
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0]["code"], "123456");
        assert_eq!(drained[1]["kind"], "terminal");
        assert!(q.pending.is_empty());

        q.enqueue(serde_json::json!({ "kind": "desktop", "code": "111222" }));
        assert!(!q.ready);
        q.reset();
        assert!(!q.ready);
        assert!(q.pending.is_empty());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn shared_webview_dir_reuses_single_ephemeral_directory() {
        let state = test_app_state(false);
        assert!(state.webview_dir.lock().unwrap().is_none());
        let first = shared_webview_dir(&state);
        let second = shared_webview_dir(&state);
        assert_eq!(first, second);
        let taken = state.webview_dir.lock().unwrap().take();
        assert_eq!(taken, Some(first));
        assert!(state.webview_dir.lock().unwrap().is_none());
    }

    #[test]
    fn app_state_console_readiness_and_visibility_invariants() {
        let state = test_app_state(false);
        assert!(!state.console_opening.load(Ordering::Acquire));
        assert!(!state.console_ready.load(Ordering::Acquire));
        assert!(!state.console_want_visible.load(Ordering::Acquire));
        assert!(!state.console_visible.load(Ordering::Acquire));

        state.console_want_visible.store(true, Ordering::Release);
        assert!(!state.console_ready.swap(true, Ordering::AcqRel));
        assert!(state.console_ready.swap(true, Ordering::AcqRel));
        state.console_visible.store(true, Ordering::Release);

        state.console_want_visible.store(false, Ordering::Release);
        state.console_visible.store(false, Ordering::Release);
        assert!(state.console_ready.load(Ordering::Acquire));
    }
}

