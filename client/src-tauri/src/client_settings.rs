use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use airhand_link::Socks5Proxy;
use airhand_link::host::IncomingPolicy;
use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn parse_hhmm(raw: &str) -> Option<u16> {
    let s = raw.trim();
    let (h_str, m_str) = s.split_once(':')?;
    if h_str.len() > 2 || m_str.len() != 2 {
        return None;
    }
    let h: u16 = h_str.parse().ok()?;
    let m: u16 = m_str.parse().ok()?;
    if h >= 24 || m >= 60 {
        return None;
    }
    Some(h * 60 + m)
}

pub fn normalize_hhmm(raw: &str, fallback: &str) -> String {
    match parse_hhmm(raw) {
        Some(mins) => format!("{:02}:{:02}", mins / 60, mins % 60),
        None => fallback.to_string(),
    }
}

pub fn current_local_minutes() -> u16 {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        let st = unsafe { GetLocalTime() };
        (st.wHour as u16) * 60 + (st.wMinute as u16)
    }
    #[cfg(unix)]
    unsafe {
        let mut now: libc::time_t = 0;
        libc::time(&mut now);
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            let secs = (now.rem_euclid(86_400)) as u16;
            return secs / 60;
        }
        let h = tm.tm_hour.clamp(0, 23) as u16;
        let m = tm.tm_min.clamp(0, 59) as u16;
        h * 60 + m
    }
    #[cfg(not(any(windows, unix)))]
    {
        let secs = (now_unix_secs() % 86_400) as u16;
        secs / 60
    }
}

pub fn is_in_dnd_window(now_min: u16, start_min: u16, end_min: u16) -> bool {
    if start_min == end_min {
        return true;
    }
    if start_min < end_min {
        now_min >= start_min && now_min < end_min
    } else {
        now_min >= start_min || now_min < end_min
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplaySettings {
    #[serde(default = "default_enhance")]
    pub enhance: String,
    #[serde(default = "default_true")]
    pub local_cursor: bool,
    #[serde(default)]
    pub system_cursor: bool,
    #[serde(default)]
    pub software_cursor: bool,
    #[serde(default = "default_true")]
    pub play_remote_sound: bool,
    #[serde(default = "default_scroll_style")]
    pub scroll_style: String,
}

fn default_enhance() -> String {
    "off".into()
}
fn default_scroll_style() -> String {
    "auto".into()
}
fn default_true() -> bool {
    true
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            enhance: default_enhance(),
            local_cursor: true,
            system_cursor: false,
            software_cursor: false,
            play_remote_sound: true,
            scroll_style: default_scroll_style(),
        }
    }
}

impl DisplaySettings {
    pub fn sanitized(&self) -> Self {
        let enhance = match self.enhance.as_str() {
            "off" | "low" | "medium" | "high" => self.enhance.clone(),
            _ => default_enhance(),
        };
        let scroll_style = match self.scroll_style.as_str() {
            "auto" | "bar" | "edge" => self.scroll_style.clone(),
            _ => default_scroll_style(),
        };
        Self {
            enhance,
            local_cursor: self.local_cursor,
            system_cursor: self.system_cursor,
            software_cursor: self.software_cursor,
            play_remote_sound: self.play_remote_sound,
            scroll_style,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomHotkeyRule {
    pub id: String,
    pub code: String,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub meta: bool,
    #[serde(default = "default_hotkey_action")]
    pub action: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_hotkey_action() -> String {
    "passthrough".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyPassthroughSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub alt_tab: bool,
    #[serde(default = "default_true")]
    pub meta_key: bool,
    #[serde(default = "default_true")]
    pub alt_f4: bool,
    #[serde(default = "default_true")]
    pub print_screen: bool,
    #[serde(default = "default_true")]
    pub ctrl_shift_esc: bool,
    #[serde(default = "default_true")]
    pub f11: bool,
    #[serde(default = "default_true")]
    pub spotlight: bool,
    #[serde(default = "default_true")]
    pub escape: bool,
    #[serde(default)]
    pub console_tab_switch: bool,
    #[serde(default)]
    pub console_tab_manage: bool,
}

impl Default for HotkeyPassthroughSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            alt_tab: true,
            meta_key: true,
            alt_f4: true,
            print_screen: true,
            ctrl_shift_esc: true,
            f11: true,
            spotlight: true,
            escape: true,
            console_tab_switch: false,
            console_tab_manage: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacKeymapSettings {
    #[serde(default = "default_mac_preset")]
    pub remote_preset: String,
    #[serde(default = "default_ctrl")]
    pub remote_ctrl: String,
    #[serde(default = "default_alt")]
    pub remote_alt: String,
    #[serde(default = "default_meta")]
    pub remote_meta: String,
    #[serde(default = "default_caps")]
    pub remote_caps_lock: String,
    #[serde(default = "default_mac_preset")]
    pub local_mac_cmd_mode: String,
    #[serde(default = "default_alt")]
    pub local_mac_opt_mode: String,
}

fn default_mac_preset() -> String {
    "default".into()
}
fn default_ctrl() -> String {
    "ctrl".into()
}
fn default_alt() -> String {
    "alt".into()
}
fn default_meta() -> String {
    "meta".into()
}
fn default_caps() -> String {
    "capsLock".into()
}

impl Default for MacKeymapSettings {
    fn default() -> Self {
        Self {
            remote_preset: default_mac_preset(),
            remote_ctrl: default_ctrl(),
            remote_alt: default_alt(),
            remote_meta: default_meta(),
            remote_caps_lock: default_caps(),
            local_mac_cmd_mode: default_mac_preset(),
            local_mac_opt_mode: default_alt(),
        }
    }
}

fn norm_mod_target(v: &str, fallback: &str) -> String {
    match v {
        "ctrl" | "alt" | "meta" | "capsLock" => v.to_string(),
        _ => fallback.to_string(),
    }
}

impl MacKeymapSettings {
    pub fn sanitized(&self) -> Self {
        let preset = match self.remote_preset.as_str() {
            "default" | "swapCtrlCmd" | "swapAltCmd" | "custom" => self.remote_preset.clone(),
            _ => default_mac_preset(),
        };
        let (ctrl, alt, meta, caps) = match preset.as_str() {
            "default" => ("ctrl", "alt", "meta", "capsLock"),
            "swapCtrlCmd" => ("meta", "alt", "ctrl", "capsLock"),
            "swapAltCmd" => ("ctrl", "meta", "alt", "capsLock"),
            _ => (
                self.remote_ctrl.as_str(),
                self.remote_alt.as_str(),
                self.remote_meta.as_str(),
                self.remote_caps_lock.as_str(),
            ),
        };
        Self {
            remote_preset: preset,
            remote_ctrl: norm_mod_target(ctrl, "ctrl"),
            remote_alt: norm_mod_target(alt, "alt"),
            remote_meta: norm_mod_target(meta, "meta"),
            remote_caps_lock: norm_mod_target(caps, "capsLock"),
            local_mac_cmd_mode: match self.local_mac_cmd_mode.as_str() {
                "default" | "swapCtrlCmd" | "cmdToCtrl" => self.local_mac_cmd_mode.clone(),
                _ => default_mac_preset(),
            },
            local_mac_opt_mode: match self.local_mac_opt_mode.as_str() {
                "alt" | "meta" => self.local_mac_opt_mode.clone(),
                _ => default_alt(),
            },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyboardSettings {
    #[serde(default)]
    pub passthrough: HotkeyPassthroughSettings,
    #[serde(default)]
    pub mac: MacKeymapSettings,
    #[serde(default)]
    pub custom_hotkeys: Vec<CustomHotkeyRule>,
}

impl KeyboardSettings {
    pub fn sanitized(&self) -> Self {
        let mut custom_hotkeys = Vec::new();
        for rule in self.custom_hotkeys.iter().take(64) {
            let code = rule.code.trim();
            if code.is_empty() || code.len() > 32 {
                continue;
            }
            let id = if rule.id.trim().is_empty() {
                format!("rule-{}", custom_hotkeys.len() + 1)
            } else {
                rule.id.trim().chars().take(48).collect()
            };
            let action = match rule.action.as_str() {
                "local" => "local".to_string(),
                _ => "passthrough".to_string(),
            };
            custom_hotkeys.push(CustomHotkeyRule {
                id,
                code: code.to_string(),
                ctrl: rule.ctrl,
                alt: rule.alt,
                shift: rule.shift,
                meta: rule.meta,
                action,
                enabled: rule.enabled,
            });
        }
        Self {
            passthrough: self.passthrough.clone(),
            mac: self.mac.sanitized(),
            custom_hotkeys,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GamepadSettings {
    #[serde(default = "default_true")]
    pub rumble_enabled: bool,
    #[serde(default = "default_rumble_intensity")]
    pub rumble_intensity: u8,
    #[serde(default)]
    pub deadzone: u8,
}

fn default_rumble_intensity() -> u8 {
    100
}

impl Default for GamepadSettings {
    fn default() -> Self {
        Self {
            rumble_enabled: true,
            rumble_intensity: default_rumble_intensity(),
            deadzone: 0,
        }
    }
}

impl GamepadSettings {
    pub fn sanitized(&self) -> Self {
        Self {
            rumble_enabled: self.rumble_enabled,
            rumble_intensity: self.rumble_intensity.min(100),
            deadzone: self.deadzone.min(25),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PairingRefresh {
    #[default]
    Never,
    AfterSession,
    Hourly,
    Daily,
    Weekly,
}

impl PairingRefresh {
    pub fn as_str(self) -> &'static str {
        match self {
            PairingRefresh::Never => "never",
            PairingRefresh::AfterSession => "afterSession",
            PairingRefresh::Hourly => "hourly",
            PairingRefresh::Daily => "daily",
            PairingRefresh::Weekly => "weekly",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        match s.trim() {
            "never" => Some(PairingRefresh::Never),
            "afterSession" | "after_session" => Some(PairingRefresh::AfterSession),
            "hourly" => Some(PairingRefresh::Hourly),
            "daily" => Some(PairingRefresh::Daily),
            "weekly" => Some(PairingRefresh::Weekly),
            _ => None,
        }
    }

    pub fn interval_secs(self) -> Option<u64> {
        match self {
            PairingRefresh::Hourly => Some(3600),
            PairingRefresh::Daily => Some(86_400),
            PairingRefresh::Weekly => Some(604_800),
            PairingRefresh::Never | PairingRefresh::AfterSession => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSecurityConfig {
    pub allow_remote_control: bool,
    pub pairing_refresh: PairingRefresh,
    #[serde(default)]
    pub disable_usb_input: bool,
    #[serde(default)]
    pub host_route: airhand_link::direct::HostRoute,
    #[serde(default)]
    pub force_view_only: bool,
    #[serde(default)]
    pub remember_wayland: bool,
    #[serde(default)]
    pub native_wlr: bool,
    #[serde(default)]
    pub allow_file_management: bool,
    pub allow_clipboard_sync: bool,
    pub dnd_enabled: bool,
    pub dnd_start: String,
    pub dnd_end: String,
    pub app_lock_enabled: bool,
    pub auto_lock_minutes: u32,
    pub app_lock_on_open: bool,
    pub app_lock_password_hash: Option<String>,
}

impl Default for StoredSecurityConfig {
    fn default() -> Self {
        Self {
            allow_remote_control: true,
            pairing_refresh: PairingRefresh::Never,
            disable_usb_input: false,
            host_route: Default::default(),
            force_view_only: false,
            remember_wayland: false,
            native_wlr: false,
            allow_file_management: false,
            allow_clipboard_sync: true,
            dnd_enabled: false,
            dnd_start: "22:00".into(),
            dnd_end: "08:00".into(),
            app_lock_enabled: false,
            auto_lock_minutes: 0,
            app_lock_on_open: false,
            app_lock_password_hash: None,
        }
    }
}

impl StoredSecurityConfig {
    pub fn sanitized(&self) -> Self {
        let has_hash = self
            .app_lock_password_hash
            .as_deref()
            .is_some_and(|h| !h.trim().is_empty());
        Self {
            allow_remote_control: self.allow_remote_control,
            pairing_refresh: self.pairing_refresh,
            disable_usb_input: self.disable_usb_input,
            host_route: self.host_route,
            force_view_only: self.force_view_only,
            remember_wayland: self.remember_wayland,
            native_wlr: self.native_wlr,
            allow_file_management: self.allow_file_management,
            allow_clipboard_sync: self.allow_clipboard_sync,
            dnd_enabled: self.dnd_enabled,
            dnd_start: normalize_hhmm(&self.dnd_start, "22:00"),
            dnd_end: normalize_hhmm(&self.dnd_end, "08:00"),
            app_lock_enabled: self.app_lock_enabled && has_hash,
            auto_lock_minutes: self.auto_lock_minutes.min(1440),
            app_lock_on_open: self.app_lock_on_open && has_hash,
            app_lock_password_hash: self
                .app_lock_password_hash
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecuritySettingsView {
    pub allow_remote_control: bool,
    pub pairing_refresh: PairingRefresh,
    #[serde(default)]
    pub disable_usb_input: bool,
    #[serde(default)]
    pub host_route: airhand_link::direct::HostRoute,
    #[serde(default)]
    pub force_view_only: bool,
    #[serde(default)]
    pub remember_wayland: bool,
    #[serde(default)]
    pub native_wlr: bool,
    #[serde(default)]
    pub allow_file_management: bool,
    pub allow_clipboard_sync: bool,
    pub dnd_enabled: bool,
    pub dnd_start: String,
    pub dnd_end: String,
    pub dnd_active: bool,
    pub app_lock_enabled: bool,
    pub auto_lock_minutes: u32,
    pub app_lock_on_open: bool,
    pub has_lock_password: bool,
    pub lock_on_end: bool,
    pub remote_terminal: bool,
    pub privacy_mode: bool,
    #[serde(default)]
    pub privacy_on_start: bool,
    pub pairing_updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecuritySettingsPatch {
    pub allow_remote_control: bool,
    pub pairing_refresh: PairingRefresh,
    #[serde(default)]
    pub disable_usb_input: bool,
    #[serde(default)]
    pub host_route: airhand_link::direct::HostRoute,
    #[serde(default)]
    pub force_view_only: bool,
    #[serde(default)]
    pub remember_wayland: bool,
    #[serde(default)]
    pub native_wlr: bool,
    #[serde(default)]
    pub allow_file_management: bool,
    pub allow_clipboard_sync: bool,
    pub dnd_enabled: bool,
    pub dnd_start: String,
    pub dnd_end: String,
    pub app_lock_enabled: bool,
    pub auto_lock_minutes: u32,
    pub app_lock_on_open: bool,
    pub lock_on_end: bool,
    pub remote_terminal: bool,
    pub privacy_mode: bool,
    #[serde(default)]
    pub privacy_on_start: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockVerifyResult {
    pub ok: bool,
    pub retry_after_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProxyMode {
    #[default]
    None,
    System,
    Http,
    Https,
    Socks5,
}

impl ProxyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ProxyMode::None => "none",
            ProxyMode::System => "system",
            ProxyMode::Http => "http",
            ProxyMode::Https => "https",
            ProxyMode::Socks5 => "socks5",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" | "direct" => Some(ProxyMode::None),
            "system" => Some(ProxyMode::System),
            "http" => Some(ProxyMode::Http),
            "https" => Some(ProxyMode::Https),
            "socks5" | "socks" => Some(ProxyMode::Socks5),
            _ => None,
        }
    }

    pub fn is_manual(self) -> bool {
        matches!(self, ProxyMode::Http | ProxyMode::Https | ProxyMode::Socks5)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyConfig {
    pub mode: ProxyMode,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub no_proxy: String,
    #[serde(default = "default_true")]
    pub smart_tun_routing: bool,
    #[serde(default)]
    pub physical_only: bool,
}

impl std::fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("mode", &self.mode)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("has_password", &(!self.password.is_empty()))
            .field("no_proxy", &self.no_proxy)
            .field("smart_tun_routing", &self.smart_tun_routing)
            .field("physical_only", &self.physical_only)
            .finish()
    }
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            mode: ProxyMode::None,
            host: String::new(),
            port: 0,
            username: String::new(),
            password: String::new(),
            no_proxy: "localhost,127.0.0.1,::1".into(),
            smart_tun_routing: true,
            physical_only: false,
        }
    }
}

impl ProxyConfig {
    pub fn view(&self) -> ProxySettingsView {
        ProxySettingsView {
            mode: self.mode,
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
            has_password: !self.password.is_empty(),
            no_proxy: self.no_proxy.clone(),
            smart_tun_routing: self.smart_tun_routing,
            physical_only: self.physical_only,
        }
    }

    pub fn from_input(input: &ProxySettingsInput, current_password: &str) -> Result<Self> {
        let host = input.host.trim().to_string();
        if input.mode.is_manual() {
            if host.is_empty() {
                bail!("proxy host is required");
            }
            if input.port == 0 {
                bail!("proxy port must be between 1 and 65535");
            }
        }
        let password = match &input.password {
            Some(p) => p.clone(),
            None => current_password.to_string(),
        };
        Ok(Self {
            mode: input.mode,
            host,
            port: input.port,
            username: input.username.trim().to_string(),
            password,
            no_proxy: input.no_proxy.trim().to_string(),
            smart_tun_routing: input.smart_tun_routing,
            physical_only: input.physical_only,
        })
    }

    pub fn to_socks5_for_link(&self, server_addr: &str) -> Option<Socks5Proxy> {
        if self.mode != ProxyMode::Socks5 {
            return None;
        }
        let host = self.host.trim();
        if host.is_empty() || self.port == 0 {
            return None;
        }
        if let Some(target_host) = extract_host(server_addr)
            && should_bypass_proxy(target_host, &self.no_proxy)
        {
            return None;
        }
        let username = (!self.username.trim().is_empty()).then(|| self.username.trim().to_string());
        let password = username.is_some().then(|| self.password.clone());
        Some(Socks5Proxy {
            host: host.to_string(),
            port: self.port,
            username,
            password,
        })
    }

    pub fn to_ureq_proxy(&self, target_url_or_host: &str) -> Result<Option<ureq::Proxy>> {
        let target_host = extract_host(target_url_or_host);
        if let Some(h) = target_host
            && self.mode.is_manual()
            && should_bypass_proxy(h, &self.no_proxy)
        {
            return Ok(None);
        }
        match self.mode {
            ProxyMode::None => Ok(None),
            ProxyMode::System => Ok(ureq::Proxy::try_from_env()),
            ProxyMode::Http | ProxyMode::Https | ProxyMode::Socks5 => {
                let host = self.host.trim();
                if host.is_empty() || self.port == 0 {
                    bail!("invalid proxy host or port");
                }
                let formatted_host = if host.contains(':') && !host.starts_with('[') {
                    format!("[{host}]")
                } else {
                    host.to_string()
                };
                let proto = match self.mode {
                    ProxyMode::Http => ureq::ProxyProtocol::Http,
                    ProxyMode::Https => ureq::ProxyProtocol::Https,
                    ProxyMode::Socks5 => ureq::ProxyProtocol::Socks5h,
                    _ => unreachable!(),
                };
                let mut builder = ureq::Proxy::builder(proto)
                    .host(&formatted_host)
                    .port(self.port);
                if !self.username.trim().is_empty() {
                    builder = builder.username(self.username.trim());
                    if !self.password.is_empty() {
                        builder = builder.password(&self.password);
                    }
                }
                for entry in self
                    .no_proxy
                    .split([',', ';', ' ', '\t', '\r', '\n'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    builder = builder.no_proxy(entry);
                }
                Ok(Some(builder.build().context("invalid proxy URL")?))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxySettingsView {
    pub mode: ProxyMode,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub has_password: bool,
    pub no_proxy: String,
    #[serde(default = "default_true")]
    pub smart_tun_routing: bool,
    #[serde(default)]
    pub physical_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxySettingsInput {
    pub mode: ProxyMode,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    pub no_proxy: String,
    #[serde(default = "default_true")]
    pub smart_tun_routing: bool,
    #[serde(default)]
    pub physical_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyTestResult {
    pub ok: bool,
    pub rtt_ms: Option<u64>,
    pub udp_supported: Option<bool>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostControllerView {
    pub id: u64,
    pub name: String,
    pub ip: String,
    pub safety: Option<String>,
    pub terminal: bool,
    #[serde(default)]
    pub application: bool,
    pub view_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPermissionsView {
    pub screen: bool,
    pub input: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostRuntimeView {
    pub code: Option<u32>,
    #[serde(default)]
    pub host_key: Option<String>,
    pub pairing: Option<String>,
    pub pairing_locked: bool,
    pub paired: usize,
    pub active_controllers: usize,
    #[serde(default)]
    pub controllers: Vec<HostControllerView>,
    pub service_mode: bool,
    #[serde(default)]
    pub service_connected: Option<bool>,
    #[serde(default)]
    pub service_running: Option<bool>,
    #[serde(default)]
    pub service_elsewhere: Option<bool>,
    #[serde(default)]
    pub server: Option<airhand_link::ServerState>,
    pub autostart: Option<bool>,
    pub prevent_sleep: Option<bool>,
    pub pause_awdl: Option<bool>,
    pub supports_privacy_mode: bool,
    #[serde(default)]
    pub privacy_settings: Option<crate::status::PrivacySettings>,
    #[serde(default)]
    pub permissions: Option<HostPermissionsView>,
    #[serde(default)]
    pub windows_to_go: bool,
    #[serde(default)]
    pub can_uninstall: bool,
    #[serde(default)]
    pub drivers: Option<crate::host::drivers::DriversStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllSettingsSnapshot {
    pub display: DisplaySettings,
    pub keyboard: KeyboardSettings,
    #[serde(default)]
    pub gamepad: GamepadSettings,
    pub security: SecuritySettingsView,
    pub proxy: ProxySettingsView,
    pub host: HostRuntimeView,
}

const PBKDF2_ITERS: u32 = 100_000;
const LOCK_MAX_FAILS: u32 = 5;
const LOCK_COOLDOWN_SECS: u64 = 30;

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_pad = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        k_pad[..32].copy_from_slice(&hashed);
    } else {
        k_pad[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_pad[i];
        opad[i] ^= k_pad[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut msg = Vec::with_capacity(salt.len() + 4);
    msg.extend_from_slice(salt);
    msg.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &msg);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for (a, b) in out.iter_mut().zip(u.iter()) {
            *a ^= *b;
        }
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn hash_lock_password(password: &str) -> Result<String> {
    if password.chars().count() < 4 {
        bail!("lock password must be at least 4 characters");
    }
    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let dk = pbkdf2_hmac_sha256(password.as_bytes(), &salt, PBKDF2_ITERS);
    Ok(format!(
        "pbkdf2-sha256${PBKDF2_ITERS}${}${}",
        STANDARD.encode(salt),
        STANDARD.encode(dk)
    ))
}

pub fn verify_lock_password_hash(password: &str, encoded: &str) -> bool {
    let parts: Vec<&str> = encoded.trim().split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2-sha256" {
        return false;
    }
    let Ok(iters) = parts[1].parse::<u32>() else {
        return false;
    };
    if iters == 0 || iters > 1_000_000 {
        return false;
    }
    let Ok(salt) = STANDARD.decode(parts[2]) else {
        return false;
    };
    let Ok(expected) = STANDARD.decode(parts[3]) else {
        return false;
    };
    if expected.len() != 32 {
        return false;
    }
    let actual = pbkdf2_hmac_sha256(password.as_bytes(), &salt, iters);
    ct_eq(&actual, &expected)
}

#[derive(Default)]
pub struct LockVerifyState {
    failures: u32,
    cooldown_until: Option<Instant>,
}

impl LockVerifyState {
    pub fn verify(&mut self, password: &str, hash: Option<&str>) -> LockVerifyResult {
        let now = Instant::now();
        if let Some(until) = self.cooldown_until {
            if until > now {
                let rem = until.saturating_duration_since(now).as_secs().max(1);
                return LockVerifyResult {
                    ok: false,
                    retry_after_secs: rem,
                };
            }
            self.cooldown_until = None;
            self.failures = 0;
        }
        let Some(hash) = hash else {
            return LockVerifyResult {
                ok: true,
                retry_after_secs: 0,
            };
        };
        if verify_lock_password_hash(password, hash) {
            self.failures = 0;
            self.cooldown_until = None;
            LockVerifyResult {
                ok: true,
                retry_after_secs: 0,
            }
        } else {
            self.failures += 1;
            let retry_after_secs = if self.failures >= LOCK_MAX_FAILS {
                self.cooldown_until = Some(now + Duration::from_secs(LOCK_COOLDOWN_SECS));
                LOCK_COOLDOWN_SECS
            } else {
                0
            };
            LockVerifyResult {
                ok: false,
                retry_after_secs,
            }
        }
    }
}

static LOCK_VERIFY: LazyLock<Mutex<LockVerifyState>> =
    LazyLock::new(|| Mutex::new(LockVerifyState::default()));

pub fn verify_lock_attempt(password: &str, hash: Option<&str>) -> LockVerifyResult {
    LOCK_VERIFY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .verify(password, hash)
}

#[derive(Debug, Clone, Copy)]
struct DndSchedule {
    enabled: bool,
    start_min: u16,
    end_min: u16,
}

impl Default for DndSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            start_min: 22 * 60,
            end_min: 8 * 60,
        }
    }
}

pub(crate) static FORCE_VIEW_ONLY: LazyLock<tokio::sync::watch::Sender<bool>> =
    LazyLock::new(|| tokio::sync::watch::channel(false).0);

static ALLOW_REMOTE_CONTROL: AtomicBool = AtomicBool::new(true);
static ALLOW_CLIPBOARD_SYNC: AtomicBool = AtomicBool::new(true);
static DND_SCHEDULE: LazyLock<RwLock<DndSchedule>> =
    LazyLock::new(|| RwLock::new(DndSchedule::default()));
static PAIRING_REFRESH_STATE: LazyLock<RwLock<PairingRefresh>> =
    LazyLock::new(|| RwLock::new(PairingRefresh::Never));

pub fn init_runtime_security(cfg: &StoredSecurityConfig) {
    apply_runtime_security(cfg);
}

pub fn apply_runtime_security(cfg: &StoredSecurityConfig) {
    FORCE_VIEW_ONLY.send_replace(cfg.force_view_only);
    airhand_link::direct::set_host_route(cfg.host_route);
    ALLOW_REMOTE_CONTROL.store(cfg.allow_remote_control, Ordering::Release);
    ALLOW_FILE_MANAGEMENT.store(cfg.allow_file_management, Ordering::Release);
    ALLOW_CLIPBOARD_SYNC.store(cfg.allow_clipboard_sync, Ordering::Release);
    let start_min = parse_hhmm(&cfg.dnd_start).unwrap_or(22 * 60);
    let end_min = parse_hhmm(&cfg.dnd_end).unwrap_or(8 * 60);
    *DND_SCHEDULE.write().unwrap_or_else(|e| e.into_inner()) = DndSchedule {
        enabled: cfg.dnd_enabled,
        start_min,
        end_min,
    };
    *PAIRING_REFRESH_STATE
        .write()
        .unwrap_or_else(|e| e.into_inner()) = cfg.pairing_refresh;
}

pub fn allow_remote_control() -> bool {
    ALLOW_REMOTE_CONTROL.load(Ordering::Acquire)
}

static ALLOW_FILE_MANAGEMENT: AtomicBool = AtomicBool::new(false);

pub fn allow_file_management() -> bool {
    ALLOW_FILE_MANAGEMENT.load(Ordering::Acquire) && allow_remote_control() && !*FORCE_VIEW_ONLY.borrow()
}

pub fn allow_clipboard_sync() -> bool {
    ALLOW_CLIPBOARD_SYNC.load(Ordering::Acquire)
}

pub fn pairing_refresh() -> PairingRefresh {
    *PAIRING_REFRESH_STATE
        .read()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn is_dnd_active_now() -> bool {
    let sched = *DND_SCHEDULE.read().unwrap_or_else(|e| e.into_inner());
    sched.enabled && is_in_dnd_window(current_local_minutes(), sched.start_min, sched.end_min)
}

pub fn current_incoming_policy() -> IncomingPolicy {
    if !allow_remote_control() {
        IncomingPolicy::Disabled
    } else if is_dnd_active_now() {
        IncomingPolicy::DoNotDisturb
    } else {
        IncomingPolicy::Allow
    }
}

pub fn extract_host(raw: &str) -> Option<&str> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let after_scheme = s.split_once("://").map(|(_, rest)| rest).unwrap_or(s);
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    if let Some(rest) = host_port.strip_prefix('[') {
        return rest.split(']').next().filter(|h| !h.is_empty());
    }
    if let Some((h, p)) = host_port.rsplit_once(':')
        && !h.contains(':')
        && p.chars().all(|c| c.is_ascii_digit())
    {
        return (!h.is_empty()).then_some(h);
    }
    (!host_port.is_empty()).then_some(host_port)
}

pub fn should_bypass_proxy(host: &str, no_proxy: &str) -> bool {
    let host = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    if host.is_empty() || no_proxy.trim().is_empty() {
        return false;
    }
    for raw in no_proxy
        .split([',', ';', ' ', '\t', '\r', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pat = raw.to_ascii_lowercase();
        if pat == "*" {
            return true;
        }
        let pat = pat
            .rsplit_once(':')
            .filter(|(h, p)| !h.contains(':') && p.chars().all(|c| c.is_ascii_digit()))
            .map(|(h, _)| h)
            .unwrap_or(pat.as_str())
            .trim_matches(['[', ']']);
        if pat.is_empty() {
            continue;
        }
        if let Some(suffix) = pat.strip_prefix("*.") {
            if host == suffix || host.ends_with(&format!(".{suffix}")) {
                return true;
            }
        } else if let Some(suffix) = pat.strip_prefix('.') {
            if host == suffix || host.ends_with(&format!(".{suffix}")) {
                return true;
            }
        } else if host == pat {
            return true;
        }
    }
    false
}

pub async fn test_proxy_async(cfg: &ProxyConfig) -> ProxyTestResult {
    match cfg.mode {
        ProxyMode::None => ProxyTestResult {
            ok: true,
            rtt_ms: Some(0),
            udp_supported: None,
            message: "direct connection configured (no proxy)".into(),
        },
        ProxyMode::System => match ureq::Proxy::try_from_env() {
            None => ProxyTestResult {
                ok: true,
                rtt_ms: Some(0),
                udp_supported: None,
                message: "no active system or environment proxy configured".into(),
            },
            Some(sys) => {
                let host = sys.host().to_string();
                let port = sys.port();
                tcp_probe_result(&host, port, "system proxy reachable").await
            }
        },
        ProxyMode::Http | ProxyMode::Https => {
            let host = cfg.host.trim();
            if host.is_empty() || cfg.port == 0 {
                return ProxyTestResult {
                    ok: false,
                    rtt_ms: None,
                    udp_supported: None,
                    message: "proxy host and port are required".into(),
                };
            }
            tcp_probe_result(
                host,
                cfg.port,
                if cfg.mode == ProxyMode::Https {
                    "HTTPS proxy TCP connection succeeded"
                } else {
                    "HTTP proxy TCP connection succeeded"
                },
            )
            .await
        }
        ProxyMode::Socks5 => {
            let host = cfg.host.trim();
            if host.is_empty() || cfg.port == 0 {
                return ProxyTestResult {
                    ok: false,
                    rtt_ms: None,
                    udp_supported: Some(false),
                    message: "proxy host and port are required".into(),
                };
            }
            let socks = Socks5Proxy {
                host: host.to_string(),
                port: cfg.port,
                username: (!cfg.username.trim().is_empty()).then(|| cfg.username.trim().to_string()),
                password: (!cfg.username.trim().is_empty()).then(|| cfg.password.clone()),
            };
            let t0 = Instant::now();
            match airhand_link::proxy::socks5_udp_associate(&socks).await {
                Ok((_tcp, relay)) => {
                    let rtt = t0.elapsed().as_millis() as u64;
                    ProxyTestResult {
                        ok: true,
                        rtt_ms: Some(rtt),
                        udp_supported: Some(true),
                        message: format!("SOCKS5 handshake & UDP ASSOCIATE OK ({relay})"),
                    }
                }
                Err(e) => ProxyTestResult {
                    ok: false,
                    rtt_ms: None,
                    udp_supported: Some(false),
                    message: format!("{e:#}"),
                },
            }
        }
    }
}

async fn tcp_probe_result(host: &str, port: u16, ok_msg: &str) -> ProxyTestResult {
    let t0 = Instant::now();
    let connect = tokio::net::TcpStream::connect((host, port));
    match tokio::time::timeout(Duration::from_secs(5), connect).await {
        Ok(Ok(stream)) => {
            let peer: Option<SocketAddr> = stream.peer_addr().ok();
            let rtt = t0.elapsed().as_millis() as u64;
            let detail = peer
                .map(|p| format!("{ok_msg} ({p})"))
                .unwrap_or_else(|| ok_msg.to_string());
            ProxyTestResult {
                ok: true,
                rtt_ms: Some(rtt),
                udp_supported: None,
                message: detail,
            }
        }
        Ok(Err(e)) => ProxyTestResult {
            ok: false,
            rtt_ms: None,
            udp_supported: None,
            message: format!("failed to connect to {host}:{port}: {e}"),
        },
        Err(_) => ProxyTestResult {
            ok: false,
            rtt_ms: None,
            udp_supported: None,
            message: format!("timed out connecting to {host}:{port}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_password_hash_and_rate_limit() {
        assert!(hash_lock_password("123").is_err());
        let hash = hash_lock_password("secret-pass").unwrap();
        assert!(hash.starts_with("pbkdf2-sha256$100000$"));
        assert!(verify_lock_password_hash("secret-pass", &hash));
        assert!(!verify_lock_password_hash("wrong-pass", &hash));

        let mut limiter = LockVerifyState::default();
        for i in 0..4 {
            let r = limiter.verify("bad", Some(&hash));
            assert!(!r.ok, "attempt {i}");
            assert_eq!(r.retry_after_secs, 0);
        }
        let r5 = limiter.verify("bad", Some(&hash));
        assert!(!r5.ok);
        assert_eq!(r5.retry_after_secs, LOCK_COOLDOWN_SECS);
        let r6 = limiter.verify("secret-pass", Some(&hash));
        assert!(!r6.ok);
        assert!(r6.retry_after_secs > 0);
    }

    #[test]
    fn dnd_windows_cover_same_day_midnight_and_all_day() {
        assert_eq!(parse_hhmm("22:00"), Some(22 * 60));
        assert_eq!(parse_hhmm("08:05"), Some(8 * 60 + 5));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("12:60"), None);

        assert!(!is_in_dnd_window(8 * 60 + 59, 9 * 60, 18 * 60));
        assert!(is_in_dnd_window(9 * 60, 9 * 60, 18 * 60));
        assert!(is_in_dnd_window(12 * 60, 9 * 60, 18 * 60));
        assert!(!is_in_dnd_window(18 * 60, 9 * 60, 18 * 60));

        assert!(!is_in_dnd_window(21 * 60 + 59, 22 * 60, 8 * 60));
        assert!(is_in_dnd_window(22 * 60, 22 * 60, 8 * 60));
        assert!(is_in_dnd_window(2 * 60, 22 * 60, 8 * 60));
        assert!(!is_in_dnd_window(8 * 60, 22 * 60, 8 * 60));

        assert!(is_in_dnd_window(15 * 60, 10 * 60, 10 * 60));
    }

    #[test]
    fn proxy_bypass_and_ureq_conversion() {
        let bypass = "localhost, 127.0.0.1, .corp.local, *.internal.net:8080";
        assert!(should_bypass_proxy("localhost", bypass));
        assert!(should_bypass_proxy("127.0.0.1", bypass));
        assert!(should_bypass_proxy("api.corp.local", bypass));
        assert!(should_bypass_proxy("corp.local", bypass));
        assert!(should_bypass_proxy("sub.internal.net", bypass));
        assert!(!should_bypass_proxy("api.github.com", bypass));
        assert!(should_bypass_proxy("anything.example.com", "*"));

        assert_eq!(extract_host("https://api.example.com:8091/v1"), Some("api.example.com"));
        assert_eq!(extract_host("relay.example.com:4433"), Some("relay.example.com"));
        assert_eq!(extract_host("[::1]:8080"), Some("::1"));

        let cfg = ProxyConfig {
            mode: ProxyMode::Socks5,
            host: "127.0.0.1".into(),
            port: 1080,
            username: "u:1".into(),
            password: "p@s".into(),
            no_proxy: "localhost,127.0.0.1".into(),
            smart_tun_routing: true,
            physical_only: false,
        };
        assert!(cfg.to_socks5_for_link("127.0.0.1:4433").is_none());
        let relay = cfg.to_socks5_for_link("relay.example.com:4433").unwrap();
        assert_eq!(relay.host, "127.0.0.1");
        assert_eq!(relay.port, 1080);
        assert_eq!(relay.username.as_deref(), Some("u:1"));
        assert!(cfg.to_ureq_proxy("https://localhost:8091").unwrap().is_none());
        assert!(cfg.to_ureq_proxy("https://api.github.com").unwrap().is_some());
    }

    #[test]
    fn keyboard_and_mac_settings_sanitize() {
        let kb = KeyboardSettings {
            mac: MacKeymapSettings {
                remote_preset: "swapCtrlCmd".into(),
                remote_ctrl: "alt".into(),
                ..Default::default()
            },
            ..Default::default()
        }
        .sanitized();
        assert_eq!(kb.mac.remote_ctrl, "meta");
        assert_eq!(kb.mac.remote_meta, "ctrl");
    }

    #[test]
    fn proxy_defaults_to_direct() {
        assert_eq!(ProxyMode::default(), ProxyMode::None);
        let def = ProxyConfig::default();
        assert_eq!(def.mode, ProxyMode::None);
        assert!(def.smart_tun_routing);
        assert!(!def.physical_only);
        assert!(def.to_ureq_proxy("https://api.github.com").unwrap().is_none());
        assert!(def.to_socks5_for_link("relay.example.com:4433").is_none());
    }

    #[test]
    fn gamepad_settings_defaults_and_sanitizes() {
        let def = GamepadSettings::default();
        assert!(def.rumble_enabled);
        assert_eq!(def.rumble_intensity, 100);
        assert_eq!(def.deadzone, 0);

        let parsed: GamepadSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, def);

        let clamped = GamepadSettings {
            rumble_enabled: false,
            rumble_intensity: 200,
            deadzone: 99,
        }
        .sanitized();
        assert!(!clamped.rumble_enabled);
        assert_eq!(clamped.rumble_intensity, 100);
        assert_eq!(clamped.deadzone, 25);
    }
}
