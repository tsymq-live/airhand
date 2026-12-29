#[cfg(windows)]
mod application;
mod annotation;
pub(crate) mod audio;
pub(crate) mod camera;
pub mod capture;
pub(crate) mod clock;
mod cursor;
#[cfg(windows)]
pub(crate) mod desktop;
mod device_action;
#[cfg(any(windows, target_os = "linux"))]
pub(crate) mod dock;
pub mod drivers;
pub mod encoder;
pub(crate) mod ending;
pub(crate) mod gamepad;
pub mod gate;
pub mod gpu;
pub(crate) mod input;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
pub(crate) mod mic;
mod pace;
mod pipeline;
mod power;
#[cfg(target_os = "macos")]
pub(crate) mod sck;
mod session;
pub(crate) mod terminal;
pub(crate) mod unlock;
#[cfg(any(windows, test))]
pub mod usbip;
#[cfg(windows)]
mod user_process;
pub(crate) mod disk;
pub mod virtual_display;
#[cfg(target_os = "linux")]
pub(crate) mod wayland;
#[cfg(target_os = "linux")]
pub(crate) mod x11;

use std::sync::{Arc, Mutex, MutexGuard};

use airhand_link::ServerState;
use airhand_link::files::LocalFs;
use airhand_link::host::HostEvents;
use airhand_proto::signal::Reclaim;

use gate::DesktopGate;
use tauri::async_runtime::JoinHandle;
use tokio::sync::mpsc;
use tracing::{info, warn};

pub use airhand_link::host::HostCmd;

use crate::config;
use crate::status::StatusHub;

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn dpi_aware<T>(f: impl FnOnce() -> T) -> T {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let r = f();
        if !old.is_invalid() {
            SetThreadDpiAwarenessContext(old);
        }
        r
    }
    #[cfg(not(windows))]
    f()
}

#[cfg(windows)]
pub(crate) fn ensure_com_mta() -> windows::core::Result<()> {
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

    struct ComGuard(std::cell::Cell<bool>);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0.get() {
                unsafe { CoUninitialize() };
            }
        }
    }
    thread_local! {
        static COM_GUARD: ComGuard = const { ComGuard(std::cell::Cell::new(false)) };
    }

    COM_GUARD.with(|guard| {
        if guard.0.get() {
            return Ok(());
        }
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK || hr == S_FALSE {
            guard.0.set(true);
            Ok(())
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(())
        } else {
            hr.ok()
        }
    })
}

pub(crate) fn missing_permissions() -> (bool, bool) {
    #[cfg(target_os = "macos")]
    {
        let p = macos::permissions();
        (!p.screen, !p.input)
    }
    #[cfg(not(target_os = "macos"))]
    {
        (false, false)
    }
}

pub(crate) fn awdl_hint() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::awdl::hint()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

pub(crate) async fn clip_provider(
    paths: Vec<std::path::PathBuf>,
) -> Option<Arc<dyn airhand_link::files::Provider>> {
    #[cfg(windows)]
    if crate::winsvc::is_agent() {
        return crate::winsvc::clip::provider(paths).await;
    }
    let local = tokio::task::spawn_blocking(move || LocalFs::new(&paths))
        .await
        .ok()?;
    (!local.is_empty()).then(|| Arc::new(local) as Arc<dyn airhand_link::files::Provider>)
}

pub(crate) fn set_lock_on_end(hub: &StatusHub, on: bool) {
    match config::save_lock_on_end(on) {
        Ok(()) => {
            ending::set_lock_on_end(on);
            info!(
                on,
                "locking the screen when the remote control ends: changed"
            );
        }
        Err(e) => warn!("can't change locking the screen when the remote control ends: {e:#}"),
    }
    let on = ending::lock_on_end();
    hub.send_modify(|s| s.host.lock_on_end = Some(on));
}

pub(crate) fn set_prevent_sleep(hub: &StatusHub, on: bool) {
    match config::save_prevent_sleep(on) {
        Ok(()) => {
            power::set_prevent_sleep(on);
            info!(on, "preventing automatic sleep: changed");
        }
        Err(e) => warn!("can't change preventing automatic sleep: {e:#}"),
    }
    let on = power::prevent_sleep();
    hub.send_modify(|s| s.host.prevent_sleep = Some(on));
}

pub(crate) fn missing_permission(e: &anyhow::Error) -> bool {
    #[cfg(target_os = "macos")]
    {
        e.chain().any(|c| c.is::<macos::PermissionDenied>())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = e;
        false
    }
}

#[derive(Clone, Default)]
pub struct HostCode(Arc<Mutex<Option<Option<Reclaim>>>>);

impl HostCode {
    fn current(&self) -> Option<Reclaim> {
        *self.lock().get_or_insert_with(|| config::settings().code())
    }

    fn set(&self, code: Option<Reclaim>) {
        *self.lock() = Some(code);
    }

    fn lock(&self) -> MutexGuard<'_, Option<Option<Reclaim>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Clone)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct BindingSync {
    cmd: mpsc::UnboundedSender<HostCmd>,
    gate: Arc<DesktopGate>,
    hub: StatusHub,
    binding: Arc<std::sync::Mutex<Option<config::HostBinding>>>,
}

impl BindingSync {
    #[cfg(all(test, windows))]
    pub(crate) fn for_test(
        cmd: mpsc::UnboundedSender<HostCmd>,
        gate: Arc<DesktopGate>,
        hub: StatusHub,
    ) -> Self {
        Self {
            cmd,
            gate,
            hub,
            binding: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    pub fn refresh(&self) {
        let server = config::link().server.clone();
        let next = config::host_binding(&server);
        self.gate.set_same_account(next.is_some());
        let bound = next.as_ref().map(to_bound_account);
        *self.binding.lock().unwrap() = next;
        self.hub.send_if_modified(|s| {
            let changed = s.host.bound_account != bound;
            s.host.bound_account = bound;
            changed
        });
        let _ = self.cmd.send(HostCmd::RefreshAuth);
    }
}

pub(crate) fn apply_security_settings(
    hub: &StatusHub,
    cmds: &mpsc::UnboundedSender<HostCmd>,
    sec: &crate::client_settings::StoredSecurityConfig,
    lock_on_end: bool,
    remote_terminal: bool,
    privacy_policy: crate::config::PrivacyPolicy,
) {
    let prev_allow = crate::client_settings::allow_remote_control();
    crate::client_settings::apply_runtime_security(sec);
    ending::set_lock_on_end(lock_on_end);
    terminal::set_allowed(remote_terminal);
    virtual_display::set_policy(privacy_policy);
    if prev_allow && !sec.allow_remote_control {
        let _ = cmds.send(HostCmd::KickAll);
    }
    let dnd_active = crate::client_settings::is_dnd_active_now();
    hub.send_modify(|s| {
        s.host.allow_remote_control = Some(sec.allow_remote_control);
        s.host.allow_clipboard_sync = Some(sec.allow_clipboard_sync);
        s.host.lock_on_end = Some(lock_on_end);
        s.host.remote_terminal = Some(remote_terminal);
        s.host.privacy_mode = Some(privacy_policy.is_allowed());
        s.host.privacy_on_start = Some(privacy_policy.is_automatic());
        s.host.dnd_active = dnd_active;
    });
}

pub struct HostService {
    task: JoinHandle<()>,
    maintenance: JoinHandle<()>,
    cmd: mpsc::UnboundedSender<HostCmd>,
    gate: Arc<DesktopGate>,
    sync: BindingSync,
    _hosting: power::Hosting,
}

fn to_bound_account(b: &config::HostBinding) -> crate::status::BoundAccount {
    crate::status::BoundAccount {
        device_id: b.device_id.clone(),
        user_id: b.user_id.clone(),
        username: b.username.clone(),
    }
}

impl HostService {
    pub fn start(hub: StatusHub, code: HostCode) -> Self {
        clock::init();
        encoder::prewarm();
        crate::client_settings::init_runtime_security(&config::security_config());
        let gpu_hub = hub.clone();
        let _ = std::thread::Builder::new()
            .name("airhand-gpu-probe".into())
            .spawn(move || {
                gpu::refresh(&gpu_hub);
            });
        drivers::init(&hub);
        let lock_on_end = Some(ending::lock_on_end());
        let prevent_sleep = cfg!(target_os = "macos").then(power::prevent_sleep);
        let remote_terminal = Some(terminal::allowed());
        let allow_remote_control = Some(crate::client_settings::allow_remote_control());
        let allow_clipboard_sync = Some(crate::client_settings::allow_clipboard_sync());
        let policy = virtual_display::policy();
        let privacy_mode = Some(policy.is_allowed());
        let privacy_on_start = Some(policy.is_automatic());
        let dnd_active = crate::client_settings::is_dnd_active_now();
        let initial_binding = config::host_binding(&config::link().server);
        let bound_account = initial_binding.as_ref().map(to_bound_account);
        #[cfg(windows)]
        let privacy_settings = virtual_display::saver::settings();
        #[cfg(not(windows))]
        let privacy_settings = None;
        hub.send_if_modified(|s| {
            let changed = s.host.lock_on_end != lock_on_end
                || s.host.prevent_sleep != prevent_sleep
                || s.host.remote_terminal != remote_terminal
                || s.host.allow_remote_control != allow_remote_control
                || s.host.allow_clipboard_sync != allow_clipboard_sync
                || s.host.privacy_mode != privacy_mode
                || s.host.privacy_on_start != privacy_on_start
                || s.host.dnd_active != dnd_active
                || s.host.bound_account != bound_account
                || s.host.privacy_settings != privacy_settings;
            s.host.lock_on_end = lock_on_end;
            s.host.prevent_sleep = prevent_sleep;
            s.host.remote_terminal = remote_terminal;
            s.host.allow_remote_control = allow_remote_control;
            s.host.allow_clipboard_sync = allow_clipboard_sync;
            s.host.privacy_mode = privacy_mode;
            s.host.privacy_on_start = privacy_on_start;
            s.host.dnd_active = dnd_active;
            s.host.bound_account = bound_account;
            s.host.privacy_settings = privacy_settings;
            changed
        });
        let gate = DesktopGate::load(hub.clone());
        let binding = Arc::new(std::sync::Mutex::new(initial_binding));
        let (cmd, rx) = mpsc::unbounded_channel();
        let task =
            tauri::async_runtime::spawn(run(hub.clone(), gate.clone(), code, binding.clone(), rx));
        let maintenance = tauri::async_runtime::spawn(run_maintenance(hub.clone(), gate.clone()));
        let sync = BindingSync {
            cmd: cmd.clone(),
            gate: gate.clone(),
            hub,
            binding,
        };
        Self {
            task,
            maintenance,
            cmd,
            gate,
            sync,
            _hosting: power::hosting(),
        }
    }

    pub fn send(&self, c: HostCmd) {
        let _ = self.cmd.send(c);
    }

    pub fn refresh_binding(&self) {
        self.sync.refresh();
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn binding_sync(&self) -> BindingSync {
        self.sync.clone()
    }

    pub fn gate(&self) -> &Arc<DesktopGate> {
        &self.gate
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn commands(&self) -> mpsc::UnboundedSender<HostCmd> {
        self.cmd.clone()
    }
}

impl Drop for HostService {
    fn drop(&mut self) {
        self.task.abort();
        self.maintenance.abort();
    }
}

async fn run_maintenance(hub: StatusHub, gate: Arc<DesktopGate>) {
    let mut ended = ending::subscribe_ended();
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let dnd = crate::client_settings::is_dnd_active_now();
                hub.send_if_modified(|s| {
                    let changed = s.host.dnd_active != dnd;
                    s.host.dnd_active = dnd;
                    changed
                });
                if let Some(interval) = crate::client_settings::pairing_refresh().interval_secs() {
                    let last = config::pairing_updated_at();
                    let now = crate::client_settings::now_unix_secs();
                    let locked = hub.borrow().host.pairing_locked;
                    if !locked && last > 0 && now.saturating_sub(last) >= interval {
                        let g = gate.clone();
                        let _ = tokio::task::spawn_blocking(move || g.new_pairing_code()).await;
                    }
                }
            }
            res = ended.recv() => match res {
                Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if crate::client_settings::pairing_refresh() == crate::client_settings::PairingRefresh::AfterSession {
                        let g = gate.clone();
                        let _ = tokio::task::spawn_blocking(move || g.new_pairing_code()).await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    }
}

async fn run(
    hub: StatusHub,
    gate: Arc<DesktopGate>,
    code: HostCode,
    binding: Arc<std::sync::Mutex<Option<config::HostBinding>>>,
    mut cmds: mpsc::UnboundedReceiver<HostCmd>,
) {
    let _ = tokio::task::spawn_blocking(|| {
        virtual_display::recover();
        virtual_display::adopt_existing_driver();
    })
    .await;
    let initial_server = config::link().server.clone();
    let events = Arc::new(TrayStatus {
        hub,
        gate: gate.clone(),
        code: code.clone(),
        binding,
        server: std::sync::Mutex::new(initial_server),
    });
    let mut links = config::watch_link();
    let mut prev_server: Option<String> = None;
    loop {
        let link = links.borrow_and_update().clone();
        if prev_server.as_deref() != Some(link.server.as_str()) {
            let next_binding = config::host_binding(&link.server);
            *events.server.lock().unwrap() = link.server.clone();
            *events.binding.lock().unwrap() = next_binding.clone();
            gate.set_same_account(next_binding.is_some());
            let bound = next_binding.as_ref().map(to_bound_account);
            if prev_server.is_some() {
                events.hub.send_modify(|s| {
                    s.host.api_url = None;
                    s.host.bound_account = bound;
                });
            }
            prev_server = Some(link.server.clone());
        }
        {
            let reclaim = code.current();
            let (tx, rx) = mpsc::unbounded_channel();
            let gate = gate.clone();
            let host = airhand_link::host::run(
                link,
                config::persistent(),
                reclaim,
                events.clone(),
                move |inc| {
                    let gate = gate.clone();
                    async move {
                        let _ = session::run(inc, gate).await;
                    }
                },
                rx,
            );
            tokio::pin!(host);
            loop {
                tokio::select! {
                    () = &mut host => break,
                    Some(cmd) = cmds.recv() => {
                        let _ = tx.send(cmd);
                    }
                    Ok(()) = links.changed() => {
                        info!("the relay server settings changed, reconnecting the host");
                        break;
                    }
                }
            }
        }
        events.offline();
    }
}

struct TrayStatus {
    hub: StatusHub,
    gate: Arc<DesktopGate>,
    code: HostCode,
    binding: Arc<std::sync::Mutex<Option<config::HostBinding>>>,
    server: std::sync::Mutex<String>,
}

impl TrayStatus {
    fn sync_server_auth(&self, account: Option<&airhand_proto::signal::AccountInfo>) {
        match account {
            Some(info) => {
                self.gate.set_same_account(true);
                let device_id = self
                    .binding
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|b| b.device_id.clone())
                    .unwrap_or_default();
                let next = Some(crate::status::BoundAccount {
                    device_id,
                    user_id: info.user_id.clone(),
                    username: info.username.clone(),
                });
                self.hub.send_if_modified(|s| {
                    let changed = s.host.bound_account != next;
                    s.host.bound_account = next;
                    changed
                });
            }
            None => {
                self.gate.set_same_account(false);
                self.hub.send_if_modified(|s| {
                    let changed = s.host.bound_account.is_some();
                    s.host.bound_account = None;
                    changed
                });
            }
        }
    }
}

async fn save_code(code: Option<Reclaim>) {
    let r = tokio::task::spawn_blocking(move || config::save_code(code)).await;
    if let Ok(Err(e)) = r {
        warn!("can't save the control code: {e:#}");
    }
}

impl HostEvents for TrayStatus {
    fn server(&self, state: ServerState) {
        self.hub.send_if_modified(|st| {
            let changed = st.host.server != state;
            st.host.server = state;
            changed
        });
    }

    fn host_key(&self) -> Option<[u8; 32]> {
        self.binding
            .lock()
            .unwrap()
            .is_some()
            .then(|| *airhand_link::host::Gate::identity(&*self.gate).public())
    }

    fn auth_token(&self) -> Option<String> {
        self.binding
            .lock()
            .unwrap()
            .as_ref()
            .map(|b| b.device_token.clone())
    }

    fn hello(&self, api_url: Option<&str>, account: Option<&airhand_proto::signal::AccountInfo>) {
        let url = api_url.map(str::to_owned);
        self.hub.send_if_modified(|st| {
            let changed = st.host.api_url != url;
            st.host.api_url = url;
            changed
        });
        self.sync_server_auth(account);
    }

    fn auth_changed(&self, account: Option<&airhand_proto::signal::AccountInfo>) {
        self.sync_server_auth(account);
    }

    fn unbound(&self, _device_id: &str) {
        *self.binding.lock().unwrap() = None;
        self.gate.set_same_account(false);
        self.hub.send_if_modified(|st| {
            let changed = st.host.bound_account.is_some();
            st.host.bound_account = None;
            changed
        });
        let srv = self.server.lock().unwrap().clone();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = config::clear_host_binding(Some(&srv)) {
                warn!("can't clear unbound host binding: {e:#}");
            }
        });
    }

    async fn registered(&self, code: Reclaim, changed: bool) {
        self.code.set(Some(code));
        if changed {
            save_code(Some(code)).await;
        }
        self.hub.send_modify(|s| s.host.code = Some(code.code));
    }

    async fn released(&self) {
        self.code.set(None);
        save_code(None).await;
    }

    fn ended(&self, session_id: u64) {
        self.hub
            .send_modify(|s| s.host.controllers.retain(|c| c.session_id != session_id));
    }

    fn offline(&self) {
        self.hub.send_modify(|s| {
            s.host.code = None;
            s.host.controllers.clear();
        });
    }

    fn kicked(&self, cmd: HostCmd) {
        terminal::kill_all();
        if cmd == HostCmd::NewCode {
            self.gate.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn restarted_host_reclaims_the_current_code() {
        let code = HostCode::default();
        assert_eq!(code.current(), None);
        let hub = crate::status::new_hub();
        let events = TrayStatus {
            hub: hub.clone(),
            gate: DesktopGate::load(hub.clone()),
            code: code.clone(),
            binding: Arc::default(),
            server: std::sync::Mutex::new(String::new()),
        };
        let next_start = code.clone();

        let first = Reclaim {
            code: 123_456,
            secret: [1; 16],
        };
        events.registered(first, true).await;
        assert_eq!(next_start.current(), Some(first));
        assert_eq!(hub.borrow().host.code, Some(123_456));

        let rekeyed = Reclaim {
            secret: [2; 16],
            ..first
        };
        events.registered(rekeyed, true).await;
        assert_eq!(next_start.current(), Some(rekeyed));

        events.released().await;
        assert_eq!(next_start.current(), None);
        let second = Reclaim {
            code: 654_321,
            secret: [3; 16],
        };
        events.registered(second, true).await;
        assert_eq!(next_start.current(), Some(second));
    }
}
