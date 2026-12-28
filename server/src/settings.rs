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
pub const DEFAULT_EMAIL_LOG_RETENTION_DAYS: u64 = 90;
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
pub const KEY_EMAIL_VERIFY_REGISTER: &str = "email_verify_register";
pub const KEY_EMAIL_VERIFY_LOGIN: &str = "email_verify_login";
pub const KEY_SMTP_CONFIG: &str = "smtp_config";
pub const KEY_EMAIL_LOG_RETENTION_DAYS: &str = "email_log_retention_days";
pub const KEY_ALIPAY_CONFIG: &str = "alipay_config";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SmtpSecurity {
    #[default]
    Tls,
    Starttls,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmtpConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub security: SmtpSecurity,
    pub username: String,
    pub password: String,
    pub from_email: String,
    pub from_name: String,
}

impl Default for SmtpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: 465,
            security: SmtpSecurity::Tls,
            username: String::new(),
            password: String::new(),
            from_email: String::new(),
            from_name: "Airhand Plus".to_string(),
        }
    }
}

fn secret_hint(secret: &str) -> String {
    if secret.is_empty() {
        String::new()
    } else {
        "********".to_string()
    }
}

impl SmtpConfig {
    pub fn is_configured(&self) -> bool {
        self.enabled
            && !self.host.trim().is_empty()
            && self.port > 0
            && !self.from_email.trim().is_empty()
            && crate::auth::validate_email(&self.from_email).is_ok()
    }

    pub fn masked(&self) -> MaskedSmtpConfig {
        MaskedSmtpConfig {
            enabled: self.enabled,
            host: self.host.clone(),
            port: self.port,
            security: self.security,
            username: self.username.clone(),
            has_password: !self.password.is_empty(),
            password_hint: secret_hint(&self.password),
            from_email: self.from_email.clone(),
            from_name: self.from_name.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MaskedSmtpConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub security: SmtpSecurity,
    pub username: String,
    pub has_password: bool,
    pub password_hint: String,
    pub from_email: String,
    pub from_name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmtpConfigUpdate {
    pub enabled: bool,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub security: SmtpSecurity,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub from_email: String,
    #[serde(default)]
    pub from_name: String,
}

pub fn merge_smtp(cur: &SmtpConfig, upd: SmtpConfigUpdate) -> Result<SmtpConfig, &'static str> {
    let has_crlf = |s: &str| s.contains('\r') || s.contains('\n') || s.contains('\0');
    if has_crlf(&upd.host)
        || has_crlf(&upd.username)
        || has_crlf(&upd.from_email)
        || has_crlf(&upd.from_name)
    {
        return Err("SMTP settings must not contain control or newline characters");
    }
    let host = upd.host.trim().to_string();
    let username = upd.username.trim().to_string();
    let from_email = upd.from_email.trim().to_string();
    let from_name = upd.from_name.trim().chars().take(64).collect::<String>();
    let next_port = if upd.port == 0 {
        cur.port.max(1)
    } else {
        upd.port
    };
    let endpoint_changed =
        !host.eq_ignore_ascii_case(&cur.host) || next_port != cur.port || upd.security != cur.security;
    let password = match upd.password.as_deref() {
        None | Some("********") => {
            if endpoint_changed {
                String::new()
            } else {
                cur.password.clone()
            }
        }
        Some(s) => {
            if has_crlf(s) {
                return Err("SMTP password must not contain control or newline characters");
            }
            s.to_string()
        }
    };

    if !host.is_empty() && host.chars().any(char::is_whitespace) {
        return Err("SMTP host must not contain whitespace");
    }
    if !from_email.is_empty() && crate::auth::validate_email(&from_email).is_err() {
        return Err("invalid SMTP sender email address");
    }
    if upd.enabled {
        if host.is_empty() {
            return Err("enabled SMTP requires non-empty host");
        }
        if upd.port == 0 {
            return Err("enabled SMTP requires port between 1 and 65535");
        }
        if from_email.is_empty() {
            return Err("enabled SMTP requires valid fromEmail");
        }
    }

    Ok(SmtpConfig {
        enabled: upd.enabled,
        host,
        port: next_port,
        security: upd.security,
        username,
        password,
        from_email,
        from_name: if from_name.is_empty() {
            "Airhand Plus".to_string()
        } else {
            from_name
        },
    })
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
        MaskedOAuthProviderConfig {
            enabled: self.enabled,
            client_id: self.client_id.clone(),
            has_client_secret: !self.client_secret.is_empty(),
            client_secret_hint: secret_hint(&self.client_secret),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlipaySettings {
    pub enabled: bool,
    pub app_id: String,
    pub app_private_key: String,
    pub alipay_public_key: String,
    pub seller_id: String,
    pub seller_email: String,
    pub notify_url: String,
}

impl AlipaySettings {
    pub fn masked(&self) -> MaskedAlipaySettings {
        MaskedAlipaySettings {
            enabled: self.enabled,
            app_id: self.app_id.clone(),
            has_app_private_key: !self.app_private_key.is_empty(),
            app_private_key_hint: secret_hint(&self.app_private_key),
            has_alipay_public_key: !self.alipay_public_key.is_empty(),
            alipay_public_key_hint: secret_hint(&self.alipay_public_key),
            seller_id: self.seller_id.clone(),
            seller_email: self.seller_email.clone(),
            notify_url: self.notify_url.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskedAlipaySettings {
    pub enabled: bool,
    pub app_id: String,
    pub has_app_private_key: bool,
    pub app_private_key_hint: String,
    pub has_alipay_public_key: bool,
    pub alipay_public_key_hint: String,
    pub seller_id: String,
    pub seller_email: String,
    pub notify_url: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlipaySettingsUpdate {
    pub enabled: bool,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub app_private_key: Option<String>,
    #[serde(default)]
    pub alipay_public_key: Option<String>,
    #[serde(default)]
    pub seller_id: String,
    #[serde(default)]
    pub seller_email: String,
    #[serde(default)]
    pub notify_url: String,
}

fn merge_alipay(cur: &AlipaySettings, upd: AlipaySettingsUpdate) -> Result<AlipaySettings, &'static str> {
    let app_id = upd.app_id.trim().to_string();
    let seller_id = upd.seller_id.trim().to_string();
    let seller_email = upd.seller_email.trim().to_string();
    let notify_url = upd.notify_url.trim().trim_end_matches('/').to_string();
    let secret = |new: Option<String>, old: &str| match new.as_deref() {
        None | Some("********") => old.to_string(),
        Some(value) => value.trim().to_string(),
    };
    let app_private_key = secret(upd.app_private_key, &cur.app_private_key);
    let alipay_public_key = secret(upd.alipay_public_key, &cur.alipay_public_key);
    let contains_control = |value: &str| value.chars().any(char::is_control);
    if [&app_id, &seller_id, &seller_email, &notify_url, &app_private_key, &alipay_public_key].iter().any(|v| contains_control(v)) {
        return Err("Alipay settings must not contain control characters");
    }
    if !seller_email.is_empty() && crate::auth::validate_email(&seller_email).is_err() {
        return Err("invalid Alipay seller email address");
    }
    if !notify_url.is_empty() {
        let url = url::Url::parse(&notify_url).map_err(|_| "invalid Alipay notify URL")?;
        if url.scheme() != "https" || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
            return Err("Alipay notify URL must be a public HTTPS URL");
        }
    }
    if upd.enabled && (app_id.is_empty() || app_private_key.is_empty() || alipay_public_key.is_empty() || (seller_id.is_empty() && seller_email.is_empty()) || notify_url.is_empty()) {
        return Err("enabled Alipay payments require app ID, both RSA2 keys, a seller ID or email, and an HTTPS notify URL");
    }
    Ok(AlipaySettings { enabled: upd.enabled, app_id, app_private_key, alipay_public_key, seller_id, seller_email, notify_url })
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
    #[serde(default)]
    pub client_secret: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SettingsDefaults {
    pub registration_mode: RegistrationMode,
    pub guest_relay_kbps: u64,
    pub file_limit_bytes: Option<u64>,
    pub guest_file_limit_bytes: Option<u64>,
    pub public_api_url: Option<String>,
    pub audit_log_retention_days: u64,
    pub connection_log_retention_days: u64,
    pub email_log_retention_days: u64,
    pub email_verify_register: bool,
    pub email_verify_login: bool,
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
            email_log_retention_days: DEFAULT_EMAIL_LOG_RETENTION_DAYS,
            email_verify_register: false,
            email_verify_login: false,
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
    pub email_log_retention_days: u64,
    pub email_verify_register: bool,
    pub email_verify_login: bool,
    pub smtp: SmtpConfig,
    pub alipay: AlipaySettings,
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
            email_log_retention_days: d.email_log_retention_days.min(MAX_LOG_RETENTION_DAYS),
            email_verify_register: d.email_verify_register,
            email_verify_login: d.email_verify_login,
            smtp: SmtpConfig::default(),
            alipay: AlipaySettings::default(),
        }
    }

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
        if let Some(v) = rows.get(KEY_EMAIL_LOG_RETENTION_DAYS)
            && let Ok(n) = v.trim().parse::<u64>()
        {
            self.email_log_retention_days = n.min(MAX_LOG_RETENTION_DAYS);
        }
        if let Some(v) = rows.get(KEY_EMAIL_VERIFY_REGISTER) {
            self.email_verify_register = parse_bool(v);
        }
        if let Some(v) = rows.get(KEY_EMAIL_VERIFY_LOGIN) {
            self.email_verify_login = parse_bool(v);
        }
        if let Some(v) = rows.get(KEY_SMTP_CONFIG)
            && let Ok(cfg) = serde_json::from_str::<SmtpConfig>(v)
        {
            self.smtp = cfg;
        }
        if let Some(v) = rows.get(KEY_ALIPAY_CONFIG)
            && let Ok(cfg) = serde_json::from_str::<AlipaySettings>(v)
        {
            self.alipay = cfg;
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
            (
                KEY_EMAIL_LOG_RETENTION_DAYS,
                self.email_log_retention_days.to_string(),
            ),
            (
                KEY_EMAIL_VERIFY_REGISTER,
                if self.email_verify_register {
                    "true"
                } else {
                    "false"
                }
                .to_string(),
            ),
            (
                KEY_EMAIL_VERIFY_LOGIN,
                if self.email_verify_login {
                    "true"
                } else {
                    "false"
                }
                .to_string(),
            ),
            (KEY_SMTP_CONFIG, serde_json::to_string(&self.smtp)?),
            (KEY_ALIPAY_CONFIG, serde_json::to_string(&self.alipay)?),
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
            email_log_retention_days: self.email_log_retention_days,
            email_verify_register: self.email_verify_register,
            email_verify_login: self.email_verify_login,
            smtp: self.smtp.masked(),
            alipay: self.alipay.masked(),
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
            if trimmed.is_empty() {
                self.public_api_url = None;
            } else {
                validate_public_api_url(trimmed)?;
                self.public_api_url = Some(trimmed.trim_end_matches('/').to_string());
            }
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
        if let Some(days) = upd.email_log_retention_days {
            if days > MAX_LOG_RETENTION_DAYS {
                return Err("emailLogRetentionDays must be between 0 and 3650");
            }
            self.email_log_retention_days = days;
        }
        if let Some(smtp_upd) = upd.smtp {
            self.smtp = merge_smtp(&self.smtp, smtp_upd)?;
        }
        if let Some(alipay_upd) = upd.alipay {
            self.alipay = merge_alipay(&self.alipay, alipay_upd)?;
        }
        if let Some(v) = upd.email_verify_register {
            self.email_verify_register = v;
        }
        if let Some(v) = upd.email_verify_login {
            self.email_verify_login = v;
        }
        if (self.email_verify_register || self.email_verify_login) && !self.smtp.is_configured() {
            return Err("SMTP must be enabled and configured before enabling email verification");
        }
        Ok(())
    }
}

fn is_loopback_host(host: &str) -> bool {
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    bare.eq_ignore_ascii_case("localhost")
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

fn validate_public_api_url(raw: &str) -> Result<(), &'static str> {
    if raw
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '?' | '#'))
    {
        return Err("publicApiUrl must not contain whitespace, control characters, query, or fragment");
    }
    let parsed = url::Url::parse(raw).map_err(|_| "invalid publicApiUrl")?;
    if parsed.cannot_be_a_base()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("invalid publicApiUrl format");
    }
    let Some(host) = parsed.host_str() else {
        return Err("publicApiUrl must include a host");
    };
    if host.is_empty() {
        return Err("publicApiUrl must include a host");
    }
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if is_loopback_host(host) => Ok(()),
        "http" => Err("publicApiUrl must use https (http is only allowed for loopback hosts)"),
        _ => Err("publicApiUrl must start with https:// or http://"),
    }
}

fn parse_bool(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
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
    pub email_log_retention_days: u64,
    pub email_verify_register: bool,
    pub email_verify_login: bool,
    pub smtp: MaskedSmtpConfig,
    pub alipay: MaskedAlipaySettings,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdate {
    pub registration_mode: Option<RegistrationMode>,
    pub guest_relay_kbps: Option<u64>,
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
    pub email_log_retention_days: Option<u64>,
    pub email_verify_register: Option<bool>,
    pub email_verify_login: Option<bool>,
    pub smtp: Option<SmtpConfigUpdate>,
    pub alipay: Option<AlipaySettingsUpdate>,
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

    pub fn email_log_retention_days(&self) -> u64 {
        self.inner.read().unwrap().email_log_retention_days
    }

    pub fn email_verify_register(&self) -> bool {
        self.inner.read().unwrap().email_verify_register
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
    pub fn set_guest_file_limit_for_test(&self, v: Option<u64>) {
        self.guest_file_limit_encoded
            .store(pack_limit(v), Ordering::Relaxed);
        self.inner.write().unwrap().guest_file_limit_bytes = v;
    }
}
