use std::sync::Arc;

use airhand_link::ServerState;
use airhand_proto::signal::Peer;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppStatus {
    pub console: bool,
    pub host: HostStatus,
    pub service: Option<ServiceStatus>,
    #[cfg(target_os = "macos")]
    pub(crate) login_item: Option<crate::login_item::State>,
    pub update: crate::update::UpdateStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundAccount {
    pub device_id: String,
    pub user_id: String,
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostStatus {
    pub server: ServerState,
    pub code: Option<u32>,
    pub controllers: Vec<Controller>,
    #[serde(default)]
    pub pairing: Option<String>,
    #[serde(default)]
    pub pairing_locked: bool,
    #[serde(default)]
    pub paired: usize,
    #[serde(default)]
    pub lock_on_end: Option<bool>,
    #[serde(default)]
    pub prevent_sleep: Option<bool>,
    #[serde(default)]
    pub remote_terminal: Option<bool>,
    #[serde(default)]
    pub api_url: Option<String>,
    #[serde(default)]
    pub bound_account: Option<BoundAccount>,
    #[serde(default)]
    pub host_key: Option<String>,
    #[serde(default)]
    pub allow_remote_control: Option<bool>,
    #[serde(default)]
    pub allow_clipboard_sync: Option<bool>,
    #[serde(default)]
    pub privacy_mode: Option<bool>,
    #[serde(default)]
    pub privacy_on_start: Option<bool>,
    #[serde(default)]
    pub dnd_active: bool,
    #[serde(default)]
    pub pairing_updated_at: u64,
    #[serde(default)]
    pub gpu: Option<crate::host::gpu::GpuStatus>,
    #[serde(default)]
    pub drivers: Option<crate::host::drivers::DriversStatus>,
}

impl Default for HostStatus {
    fn default() -> Self {
        Self {
            server: ServerState::Connecting,
            code: None,
            controllers: Vec::new(),
            pairing: None,
            pairing_locked: false,
            paired: 0,
            lock_on_end: None,
            prevent_sleep: None,
            remote_terminal: None,
            api_url: None,
            bound_account: None,
            host_key: None,
            allow_remote_control: None,
            allow_clipboard_sync: None,
            privacy_mode: None,
            privacy_on_start: None,
            dnd_active: false,
            pairing_updated_at: 0,
            gpu: None,
            drivers: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceStatus {
    pub connected: bool,
    pub running: bool,
    pub elsewhere: bool,
    pub autostart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Controller {
    pub session_id: u64,
    pub peer: Peer,
    #[serde(default)]
    pub safety: Option<String>,
    #[serde(default)]
    pub terminal: bool,
}

pub type StatusHub = Arc<watch::Sender<AppStatus>>;

pub fn new_hub() -> StatusHub {
    Arc::new(watch::Sender::new(AppStatus::default()))
}
