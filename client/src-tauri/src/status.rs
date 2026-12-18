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
    pub(crate) mac_permissions: Option<crate::host::macos::Permissions>,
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
    /// Windows：被控端选择的防窥方式与自定义背景状态（图片内容不入状态）。
    #[serde(default)]
    pub privacy_settings: Option<PrivacySettings>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacySettings {
    pub saver: bool,
    /// 旧版服务没有这项，托盘不显示它无法保存的选项。
    #[serde(default)]
    pub saver_usb: Option<bool>,
    pub image: bool,
    /// 更换图片后 `image` 仍为 true，设置页也要知道保存的结果。图片本身不放进状态。
    pub revision: u32,
    pub failed: bool,
    /// Windows 上当前是否满足物理屏幕隔离条件（驱动 + 管理员/服务权限）。
    #[serde(default)]
    pub vdd_usable: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrivacySettingsChange {
    Saver(bool),
    SaverUsb(bool),
    Image(Option<String>),
}

impl std::fmt::Debug for PrivacySettingsChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Saver(on) => write!(f, "Saver({on})"),
            Self::SaverUsb(on) => write!(f, "SaverUsb({on})"),
            Self::Image(data) => write!(f, "Image({})", data.is_some()),
        }
    }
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
            privacy_settings: None,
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
    #[serde(default)]
    pub application: bool,
    #[serde(default)]
    pub view_only: bool,
}

pub type StatusHub = Arc<watch::Sender<AppStatus>>;

pub fn new_hub() -> StatusHub {
    Arc::new(watch::Sender::new(AppStatus::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_settings_saver_usb_compat_and_change_json() {
        let legacy: PrivacySettings =
            serde_json::from_str(r#"{"saver":true,"image":false,"revision":0,"failed":false}"#)
                .unwrap();
        assert!(legacy.saver);
        assert_eq!(legacy.saver_usb, None);
        assert_eq!(
            serde_json::to_value(PrivacySettingsChange::SaverUsb(true)).unwrap(),
            serde_json::json!({"saverUsb": true}),
        );
    }
}
