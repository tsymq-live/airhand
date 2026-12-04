//! 热加载系统配置与运行期原子镜像。
//!
//! 环境变量提供初始默认值；管理员在 Web 管理后台修改并保存至 SQLite 后，
//! [`RuntimeSettings`] 立即更新，QUIC Broker 与正在运行的中转限速器无需重启即可生效。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

pub const DEFAULT_GUEST_RELAY_KBPS: u64 = 1000;
pub const DEFAULT_FILE_LIMIT: u64 = 50 << 20;
pub const DEFAULT_GUEST_FILE_LIMIT: u64 = 10 << 20;
pub const UNLIMITED_FILE_LIMIT: u64 = u64::MAX;
pub const DEFAULT_AUDIT_LOG_RETENTION_DAYS: u64 = 90;
pub const DEFAULT_CONNECTION_LOG_RETENTION_DAYS: u64 = 90;
pub const MAX_LOG_RETENTION_DAYS: u64 = 3650;

pub const KEY_REGISTRATION_MODE: &str = "registration_mode";
pub const KEY_GUEST_RELAY_KBPS: &str = "guest_relay_kbps";
pub const KEY_FILE_LIMIT_BYTES: &str = "file_limit_bytes";
pub const KEY_GUEST_FILE_LIMIT_BYTES: &str = "guest_file_limit_bytes";
pub const KEY_PUBLIC_API_URL: &str = "public_api_url";
pub const KEY_OAUTH_GOOGLE: &str = "oauth_google";
pub const KEY_OAUTH_GITHUB: &str = "oauth_github";
pub const KEY_OAUTH_WECHAT: &str = "oauth_wechat";
pub const KEY_AUDIT_LOG_RETENTION_DAYS: &str = "audit_log_retention_days";
pub const KEY_CONNECTION_LOG_RETENTION_DAYS: &str = "connection_log_retention_days";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RegistrationMode {
    Open,
    Invite,
    #[default]
    AdminOnly,
}

impl RegistrationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RegistrationMode::Open => "open",
            RegistrationMode::Invite => "invite",
            RegistrationMode::AdminOnly => "admin_only",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "open" => Some(RegistrationMode::Open),
            "invite" => Some(RegistrationMode::Invite),
            "admin_only" => Some(RegistrationMode::AdminOnly),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthProviderConfig {
    pub enabled: bool,
    pub client_id: String,
    pub client_secret: String,
}

impl OAuthProviderConfig {
    pub fn is_configured(&self) -> bool {
        self.enabled && !self.client_id.trim().is_empty() && !self.client_secret.trim().is_empty()
    }

    pub fn masked(&self) -> MaskedOAuthProviderConfig {
        let hint = if self.client_secret.is_empty() {
            String::new()
        } else {
            let tail: String = self
                .client_secret
                .chars()
                .rev()
                .take(4)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            format!("****{tail}")
        };
        MaskedOAuthProviderConfig {
            enabled: self.enabled,
            client_id: self.client_id.clone(),
            has_client_secret: !self.client_secret.is_empty(),
            client_secret_hint: hint,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MaskedOAuthProviderConfig {
    pub enabled: bool,
    pub client_id: String,
    pub has_client_secret: bool,
    pub client_secret_hint: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthProviderUpdate {
    pub enabled: bool,
    #[serde(default)]
    pub client_id: String,
    /// `None` 或 `"********"` 保留已保存的密钥；`Some("")` 清除密钥；其余更新。
    #[serde(default)]
    pub client_secret: Option<String>,
}

/// 启动环境变量传入的默认配置。
#[derive(Debug, Clone)]
pub struct SettingsDefaults {
    pub registration_mode: RegistrationMode,
    pub guest_relay_kbps: u64,
    pub file_limit_bytes: Option<u64>,
    pub guest_file_limit_bytes: Option<u64>,
    pub public_api_url: Option<String>,
    pub audit_log_retention_days: u64,
    pub connection_log_retention_days: u64,
}

impl Default for SettingsDefaults {
    fn default() -> Self {
        Self {
            registration_mode: RegistrationMode::AdminOnly,
            guest_relay_kbps: DEFAULT_GUEST_RELAY_KBPS,
            file_limit_bytes: Some(DEFAULT_FILE_LIMIT),
            guest_file_limit_bytes: Some(DEFAULT_GUEST_FILE_LIMIT),
            public_api_url: None,
            audit_log_retention_days: DEFAULT_AUDIT_LOG_RETENTION_DAYS,
            connection_log_retention_days: DEFAULT_CONNECTION_LOG_RETENTION_DAYS,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub registration_mode: RegistrationMode,
    pub guest_relay_kbps: u64,
    pub file_limit_bytes: Option<u64>,
    pub guest_file_limit_bytes: Option<u64>,
    pub public_api_url: Option<String>,
    pub oauth_google: OAuthProviderConfig,
    pub oauth_github: OAuthProviderConfig,
    pub oauth_wechat: OAuthProviderConfig,
    pub audit_log_retention_days: u64,
    pub connection_log_retention_days: u64,
}

impl Settings {
    pub fn from_defaults(d: &SettingsDefaults) -> Self {
        Self {
            registration_mode: d.registration_mode,
            guest_relay_kbps: d.guest_relay_kbps,
            file_limit_bytes: d.file_limit_bytes,
            guest_file_limit_bytes: d.guest_file_limit_bytes,
            public_api_url: d.public_api_url.clone(),
            oauth_google: OAuthProviderConfig::default(),
            oauth_github: OAuthProviderConfig::default(),
            oauth_wechat: OAuthProviderConfig::default(),
            audit_log_retention_days: d.audit_log_retention_days.min(MAX_LOG_RETENTION_DAYS),
            connection_log_retention_days: d
                .connection_log_retention_days
                .min(MAX_LOG_RETENTION_DAYS),
        }
    }

    /// 从数据库 `settings` 键值表覆盖默认配置。
    pub fn apply_db_rows(&mut self, rows: &HashMap<String, String>) {
        if let Some(v) = rows.get(KEY_REGISTRATION_MODE)
            && let Some(m) = RegistrationMode::parse(v)
        {
            self.registration_mode = m;
        }
        if let Some(v) = rows.get(KEY_GUEST_RELAY_KBPS)
            && let Ok(n) = v.trim().parse::<u64>()
        {
            self.guest_relay_kbps = n;
        }
        if let Some(v) = rows.get(KEY_FILE_LIMIT_BYTES) {
            self.file_limit_bytes = decode_opt_limit(v);
        }
        if let Some(v) = rows.get(KEY_GUEST_FILE_LIMIT_BYTES) {
            self.guest_file_limit_bytes = decode_opt_limit(v);
        }
        if let Some(v) = rows.get(KEY_PUBLIC_API_URL) {
            let trimmed = v.trim();
            self.public_api_url =
                (!trimmed.is_empty()).then(|| trimmed.trim_end_matches('/').to_string());
        }
        if let Some(v) = rows.get(KEY_OAUTH_GOOGLE)
            && let Ok(cfg) = serde_json::from_str::<OAuthProviderConfig>(v)
        {
            self.oauth_google = cfg;
        }
        if let Some(v) = rows.get(KEY_OAUTH_GITHUB)
            && let Ok(cfg) = serde_json::from_str::<OAuthProviderConfig>(v)
        {
            self.oauth_github = cfg;
        }
        if let Some(v) = rows.get(KEY_OAUTH_WECHAT)
            && let Ok(cfg) = serde_json::from_str::<OAuthProviderConfig>(v)
        {
            self.oauth_wechat = cfg;
        }
        if let Some(v) = rows.get(KEY_AUDIT_LOG_RETENTION_DAYS)
            && let Ok(n) = v.trim().parse::<u64>()
        {
            self.audit_log_retention_days = n.min(MAX_LOG_RETENTION_DAYS);
        }
        if let Some(v) = rows.get(KEY_CONNECTION_LOG_RETENTION_DAYS)
            && let Ok(n) = v.trim().parse::<u64>()
        {
            self.connection_log_retention_days = n.min(MAX_LOG_RETENTION_DAYS);
        }
    }

    pub fn to_db_pairs(&self) -> anyhow::Result<Vec<(&'static str, String)>> {
        Ok(vec![
            (
                KEY_REGISTRATION_MODE,
                self.registration_mode.as_str().to_string(),
            ),
            (KEY_GUEST_RELAY_KBPS, self.guest_relay_kbps.to_string()),
            (
                KEY_FILE_LIMIT_BYTES,
                encode_opt_limit(self.file_limit_bytes),
            ),
            (
                KEY_GUEST_FILE_LIMIT_BYTES,
                encode_opt_limit(self.guest_file_limit_bytes),
            ),
            (
                KEY_PUBLIC_API_URL,
                self.public_api_url.clone().unwrap_or_default(),
            ),
            (KEY_OAUTH_GOOGLE, serde_json::to_string(&self.oauth_google)?),
            (KEY_OAUTH_GITHUB, serde_json::to_string(&self.oauth_github)?),
            (KEY_OAUTH_WECHAT, serde_json::to_string(&self.oauth_wechat)?),
            (
                KEY_AUDIT_LOG_RETENTION_DAYS,
                self.audit_log_retention_days.to_string(),
            ),
            (
                KEY_CONNECTION_LOG_RETENTION_DAYS,
                self.connection_log_retention_days.to_string(),
            ),
        ])
    }

    pub fn masked(&self) -> MaskedSettings {
        MaskedSettings {
            registration_mode: self.registration_mode,
            guest_relay_kbps: self.guest_relay_kbps,
            file_limit_bytes: self.file_limit_bytes,
            guest_file_limit_bytes: self.guest_file_limit_bytes,
            public_api_url: self.public_api_url.clone(),
            oauth_google: self.oauth_google.masked(),
            oauth_github: self.oauth_github.masked(),
            oauth_wechat: self.oauth_wechat.masked(),
            audit_log_retention_days: self.audit_log_retention_days,
            connection_log_retention_days: self.connection_log_retention_days,
        }
    }

    pub fn apply_update(&mut self, upd: SettingsUpdate) -> Result<(), &'static str> {
        if let Some(mode) = upd.registration_mode {
            self.registration_mode = mode;
        }
        if let Some(kbps) = upd.guest_relay_kbps {
            self.guest_relay_kbps = kbps;
        }
        if let Some(file_limit) = upd.file_limit_bytes {
            self.file_limit_bytes = file_limit;
        }
        if let Some(guest_file_limit) = upd.guest_file_limit_bytes {
            self.guest_file_limit_bytes = guest_file_limit;
        }
        if let Some(api_url) = upd.public_api_url {
            let trimmed = api_url.as_deref().map(str::trim).unwrap_or("");
            self.public_api_url =
                (!trimmed.is_empty()).then(|| trimmed.trim_end_matches('/').to_string());
        }
        if let Some(g) = upd.oauth_google {
            self.oauth_google = merge_oauth(&self.oauth_google, g)?;
        }
        if let Some(g) = upd.oauth_github {
            self.oauth_github = merge_oauth(&self.oauth_github, g)?;
        }
        if let Some(w) = upd.oauth_wechat {
            self.oauth_wechat = merge_oauth(&self.oauth_wechat, w)?;
        }
        if let Some(days) = upd.audit_log_retention_days {
            if days > MAX_LOG_RETENTION_DAYS {
                return Err("auditLogRetentionDays must be between 0 and 3650");
            }
            self.audit_log_retention_days = days;
        }
        if let Some(days) = upd.connection_log_retention_days {
            if days > MAX_LOG_RETENTION_DAYS {
                return Err("connectionLogRetentionDays must be between 0 and 3650");
            }
            self.connection_log_retention_days = days;
        }
        Ok(())
    }
}

fn merge_oauth(
    cur: &OAuthProviderConfig,
    upd: OAuthProviderUpdate,
) -> Result<OAuthProviderConfig, &'static str> {
    let client_id = upd.client_id.trim().to_string();
    let client_secret = match upd.client_secret.as_deref() {
        None | Some("********") => cur.client_secret.clone(),
        Some(s) => s.trim().to_string(),
    };
    if upd.enabled && (client_id.is_empty() || client_secret.is_empty()) {
        return Err("enabled OAuth provider requires non-empty clientId and clientSecret");
    }
    Ok(OAuthProviderConfig {
        enabled: upd.enabled,
        client_id,
        client_secret,
    })
}

fn encode_opt_limit(v: Option<u64>) -> String {
    match v {
        None => "unlimited".to_string(),
        Some(n) => n.to_string(),
    }
}

fn decode_opt_limit(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("unlimited") || s.eq_ignore_ascii_case("none") || s.is_empty() {
        None
    } else {
        s.parse::<u64>().ok()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskedSettings {
    pub registration_mode: RegistrationMode,
    pub guest_relay_kbps: u64,
    pub file_limit_bytes: Option<u64>,
    pub guest_file_limit_bytes: Option<u64>,
    pub public_api_url: Option<String>,
    pub oauth_google: MaskedOAuthProviderConfig,
    pub oauth_github: MaskedOAuthProviderConfig,
    pub oauth_wechat: MaskedOAuthProviderConfig,
    pub audit_log_retention_days: u64,
    pub connection_log_retention_days: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdate {
    pub registration_mode: Option<RegistrationMode>,
    pub guest_relay_kbps: Option<u64>,
    /// 双层 `Option` 允许区分“未传此字段”和“显式传 `null`（不限）”。
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub file_limit_bytes: Option<Option<u64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub guest_file_limit_bytes: Option<Option<u64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub public_api_url: Option<Option<String>>,
    pub oauth_google: Option<OAuthProviderUpdate>,
    pub oauth_github: Option<OAuthProviderUpdate>,
    pub oauth_wechat: Option<OAuthProviderUpdate>,
    pub audit_log_retention_days: Option<u64>,
    pub connection_log_retention_days: Option<u64>,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

fn pack_limit(v: Option<u64>) -> u64 {
    match v {
        None => UNLIMITED_FILE_LIMIT,
        Some(n) => n.min(UNLIMITED_FILE_LIMIT - 1),
    }
}

fn unpack_limit(v: u64) -> Option<u64> {
    (v != UNLIMITED_FILE_LIMIT).then_some(v)
}

/// 线程安全、热更新的运行期配置镜像。
pub struct RuntimeSettings {
    inner: RwLock<Settings>,
    guest_relay_kbps: Arc<AtomicU64>,
    file_limit_encoded: Arc<AtomicU64>,
    guest_file_limit_encoded: Arc<AtomicU64>,
}

impl RuntimeSettings {
    pub fn new(initial: Settings) -> Arc<Self> {
        let guest_relay_kbps = Arc::new(AtomicU64::new(initial.guest_relay_kbps));
        let file_limit_encoded = Arc::new(AtomicU64::new(pack_limit(initial.file_limit_bytes)));
        let guest_file_limit_encoded =
            Arc::new(AtomicU64::new(pack_limit(initial.guest_file_limit_bytes)));
        Arc::new(Self {
            inner: RwLock::new(initial),
            guest_relay_kbps,
            file_limit_encoded,
            guest_file_limit_encoded,
        })
    }

    pub fn snapshot(&self) -> Settings {
        self.inner.read().unwrap().clone()
    }

    pub fn replace(&self, next: Settings) {
        self.guest_relay_kbps
            .store(next.guest_relay_kbps, Ordering::Relaxed);
        self.file_limit_encoded
            .store(pack_limit(next.file_limit_bytes), Ordering::Relaxed);
        self.guest_file_limit_encoded
            .store(pack_limit(next.guest_file_limit_bytes), Ordering::Relaxed);
        *self.inner.write().unwrap() = next;
    }

    pub fn registration_mode(&self) -> RegistrationMode {
        self.inner.read().unwrap().registration_mode
    }

    pub fn public_api_url(&self) -> Option<String> {
        self.inner.read().unwrap().public_api_url.clone()
    }

    pub fn audit_log_retention_days(&self) -> u64 {
        self.inner.read().unwrap().audit_log_retention_days
    }

    pub fn connection_log_retention_days(&self) -> u64 {
        self.inner.read().unwrap().connection_log_retention_days
    }

    pub fn guest_relay_kbps(&self) -> u64 {
        self.guest_relay_kbps.load(Ordering::Relaxed)
    }

    pub fn guest_relay_kbps_atomic(&self) -> Arc<AtomicU64> {
        self.guest_relay_kbps.clone()
    }

    pub fn file_limit(&self) -> Option<u64> {
        unpack_limit(self.file_limit_encoded.load(Ordering::Relaxed))
    }

    pub fn guest_file_limit(&self) -> Option<u64> {
        unpack_limit(self.guest_file_limit_encoded.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    pub fn set_file_limit_for_test(&self, v: Option<u64>) {
        self.file_limit_encoded
            .store(pack_limit(v), Ordering::Relaxed);
        self.inner.write().unwrap().file_limit_bytes = v;
    }

    #[cfg(test)]
    pub fn set_guest_file_limit_for_test(&self, v: Option<u64>) {
        self.guest_file_limit_encoded
            .store(pack_limit(v), Ordering::Relaxed);
        self.inner.write().unwrap().guest_file_limit_bytes = v;
    }

    #[cfg(test)]
    pub fn set_guest_relay_kbps_for_test(&self, kbps: u64) {
        self.guest_relay_kbps.store(kbps, Ordering::Relaxed);
        self.inner.write().unwrap().guest_relay_kbps = kbps;
    }
}
