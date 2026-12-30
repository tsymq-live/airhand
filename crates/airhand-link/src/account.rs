use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ALL_VERSIONS, ClientConfig};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

pub const API_PORT: u16 = 8091;
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountError {
    pub code: String,
    pub message: String,
}

impl AccountError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountUser {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub email_verified: bool,
    #[serde(default)]
    pub role: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EmailAuthStatus {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub verify_on_register: bool,
    #[serde(default)]
    pub verify_on_login: bool,
    #[serde(default)]
    pub password_reset_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoginChallenge {
    pub requires_email_verification: bool,
    pub challenge_token: String,
    #[serde(default)]
    pub masked_email: String,
    #[serde(default)]
    pub needs_email_binding: bool,
    #[serde(default)]
    pub expires_in_secs: u64,
    #[serde(default)]
    pub cooldown_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SendEmailCodeResult {
    pub ok: bool,
    #[serde(default)]
    pub expires_in_secs: u64,
    #[serde(default)]
    pub cooldown_secs: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OAuthProviders {
    #[serde(default)]
    pub google: bool,
    #[serde(default)]
    pub github: bool,
    #[serde(default)]
    pub wechat: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerAuthInfo {
    #[serde(default)]
    pub needs_setup: bool,
    #[serde(default)]
    pub registration_mode: String,
    #[serde(default)]
    pub guest_relay_kbps: u64,
    #[serde(default)]
    pub public_api_url: Option<String>,
    #[serde(default)]
    pub oauth: OAuthProviders,
    #[serde(default)]
    pub email: EmailAuthStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountSubscription {
    pub plan_id: String,
    pub plan_name: String,
    #[serde(default)]
    pub plan_badge: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub admin_exempt: bool,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub max_owned_devices: Option<i64>,
    #[serde(default)]
    pub bound_devices: i64,
    #[serde(default)]
    pub max_relay_kbps: Option<u64>,
    #[serde(default)]
    pub file_limit_bytes: Option<u64>,
    #[serde(default)]
    pub max_concurrent_sessions: Option<i64>,
    #[serde(default)]
    pub active_sessions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountState<H> {
    pub server: String,
    pub api_url: Option<String>,
    pub resolved_api_url: Option<String>,
    pub signed_in: bool,
    pub user: Option<AccountUser>,
    pub host_bound: Option<H>,
    pub pending_ticket: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription: Option<AccountSubscription>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserLoginPoll<H> {
    pub status: String,
    pub state: Option<AccountState<H>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OwnedDevice<P = ()> {
    pub id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub owner_username: String,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub code: u32,
    pub hostname: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub host_key: String,
    #[serde(default)]
    pub prefs: P,
    #[serde(default)]
    pub preferred_node_id: Option<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub last_seen_at: i64,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub wake_status: String,
    #[serde(default)]
    pub active_sessions: usize,
    #[serde(default)]
    pub live_name: Option<String>,
    #[serde(default)]
    pub live_os: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedDevice<P = ()> {
    pub id: String,
    #[serde(default)]
    pub group_id: Option<String>,
    pub code: u32,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub host_name: String,
    #[serde(default)]
    pub host_os: String,
    #[serde(default)]
    pub host_key: String,
    #[serde(default)]
    pub resume_token: Option<Vec<u8>>,
    #[serde(default)]
    pub prefs: P,
    #[serde(default)]
    pub preferred_node_id: Option<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", bound(deserialize = "P: Default + Deserialize<'de>"))]
pub struct CloudDevicesSnapshot<P = ()> {
    #[serde(default)]
    pub owned_devices: Vec<OwnedDevice<P>>,
    #[serde(default)]
    pub saved_devices: Vec<SavedDevice<P>>,
    #[serde(default)]
    pub groups: Vec<DeviceGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDevicePatch<P = ()> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub group_id: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefs: Option<P>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferred_node_id: Option<Option<String>>,
}

impl<P> Default for UpdateDevicePatch<P> {
    fn default() -> Self {
        Self {
            alias: None,
            group_id: None,
            prefs: None,
            preferred_node_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertSavedDeviceInput<P = ()> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    pub code: u32,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub host_name: String,
    #[serde(default)]
    pub host_os: String,
    #[serde(default)]
    pub host_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_token: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefs: Option<P>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preferred_node_id: Option<String>,
}

#[derive(Deserialize)]
pub struct ServerApiErrorBody {
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeResponse {
    pub user: AccountUser,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription: Option<AccountSubscription>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    pub user: AccountUser,
    pub session_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription: Option<AccountSubscription>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketResponse {
    pub ticket_id: String,
    pub poll_secret: String,
    pub expires_in_secs: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PollTicketResponse {
    pub status: String,
    pub token: Option<String>,
    pub user: Option<AccountUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription: Option<AccountSubscription>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", bound(deserialize = "P: Default + Deserialize<'de>"))]
pub struct BindDeviceResponse<P = ()> {
    pub device_token: String,
    pub device: OwnedDevice<P>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", bound(deserialize = "P: Default + Deserialize<'de>"))]
pub struct DeviceWrapper<P = ()> {
    pub device: OwnedDevice<P>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", bound(deserialize = "P: Default + Deserialize<'de>"))]
pub struct SavedWrapper<P = ()> {
    pub device: SavedDevice<P>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupWrapper {
    pub group: DeviceGroup,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketAttachmentInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketAttachmentView {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketAttachmentData {
    pub mime_type: String,
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketMessageView {
    pub id: String,
    pub ticket_id: String,
    #[serde(default)]
    pub sender_id: Option<String>,
    pub sender_role: String,
    #[serde(default)]
    pub sender_name: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub is_internal: bool,
    pub created_at: i64,
    #[serde(default)]
    pub attachments: Vec<TicketAttachmentView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketSummary {
    pub id: String,
    pub ticket_no: i64,
    pub category: String,
    pub status: String,
    pub priority: String,
    pub subject: String,
    #[serde(default)]
    pub client_platform: String,
    #[serde(default)]
    pub client_version: String,
    #[serde(default)]
    pub client_os: String,
    #[serde(default)]
    pub has_diagnostics: bool,
    pub last_message_at: i64,
    #[serde(default)]
    pub last_message_preview: String,
    #[serde(default)]
    pub last_reply_by: String,
    #[serde(default)]
    pub user_unread: i64,
    #[serde(default)]
    pub closed_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketDetail {
    #[serde(flatten)]
    pub summary: TicketSummary,
    #[serde(default)]
    pub diagnostics_json: String,
    #[serde(default)]
    pub diagnostics_log: String,
    #[serde(default)]
    pub messages: Vec<TicketMessageView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketListResponse {
    #[serde(default)]
    pub tickets: Vec<TicketSummary>,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub unread_count: i64,
    #[serde(default)]
    pub open_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketUnreadSummary {
    #[serde(default)]
    pub unread_count: i64,
    #[serde(default)]
    pub open_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreateTicketInput {
    #[serde(default)]
    pub category: String,
    pub subject: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics_json: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics_log: Option<String>,
    #[serde(default)]
    pub attachments: Vec<TicketAttachmentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReplyTicketInput {
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub attachments: Vec<TicketAttachmentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTicketStatusInput {
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketDetailWrapper {
    pub ticket: TicketDetail,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketSummaryWrapper {
    pub ticket: TicketSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketReplyResponse {
    pub ticket: TicketSummary,
    pub message: TicketMessageView,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TicketReadResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub unread_count: i64,
}

pub fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

pub fn deserialize_double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

pub fn error_from_status(status: u16, parsed: Option<&ServerApiErrorBody>) -> AccountError {
    let code = parsed
        .map(|p| p.error.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(if status == 401 {
            "unauthorized"
        } else {
            "http_error"
        });
    let message = parsed
        .map(|p| p.message.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("HTTP {status}"));
    AccountError::new(code, message)
}

pub fn validate_path_segment(id: &str) -> Result<&str, AccountError> {
    let s = id.trim();
    if s.is_empty()
        || s.len() > 128
        || matches!(s, "." | "..")
        || s.contains("..")
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(AccountError::new("bad_request", "invalid resource identifier"));
    }
    Ok(s)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsTrust {
    Pinned([u8; 32]),
    FirstUse,
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

fn extract_http_host(url: &str) -> Option<&str> {
    if url.is_empty()
        || url.contains(['?', '#', '\\'])
        || url.chars().any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return None;
    }
    let (is_https, rest) = if url.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")) {
        (true, &url[8..])
    } else if url.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://")) {
        (false, &url[7..])
    } else {
        return None;
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = if let Some(after_open) = authority.strip_prefix('[') {
        let (host, tail) = after_open.split_once(']')?;
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return None;
        }
        let port_ok = tail.is_empty()
            || tail
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.parse::<u16>().is_ok_and(|n| n != 0));
        if !port_ok {
            return None;
        }
        host
    } else {
        if authority.contains(['[', ']']) {
            return None;
        }
        match authority.split_once(':') {
            Some((host, port)) => {
                if host.is_empty()
                    || host.contains(':')
                    || port.is_empty()
                    || !port.parse::<u16>().is_ok_and(|n| n != 0)
                {
                    return None;
                }
                host
            }
            None => authority,
        }
    };
    if !is_https && !is_loopback_host(host) {
        return None;
    }
    Some(host)
}

pub fn is_valid_http_base(url: &str) -> bool {
    extract_http_host(url).is_some()
}

pub fn url_matches_relay_host(url: &str, relay_server: &str) -> bool {
    let Some(url_host) = extract_http_host(url) else {
        return false;
    };
    let Some((relay_host, _)) = extract_relay_host(relay_server) else {
        return false;
    };
    let bare_relay = relay_host.trim_start_matches('[').trim_end_matches(']');
    if bare_relay.is_empty() {
        return false;
    }
    if let (Ok(url_ip), Ok(relay_ip)) = (
        url_host.parse::<std::net::IpAddr>(),
        bare_relay.parse::<std::net::IpAddr>(),
    ) {
        return url_ip.to_canonical() == relay_ip.to_canonical();
    }
    url_host.eq_ignore_ascii_case(bare_relay)
}

pub fn should_use_relay_tls(url: &str, relay_server: &str, trust: TlsTrust) -> Option<TlsTrust> {
    url_matches_relay_host(url, relay_server).then_some(trust)
}

pub fn looks_like_api_response(
    status: u16,
    bytes: &[u8],
    parsed_err: Option<&ServerApiErrorBody>,
) -> bool {
    if status >= 400 {
        parsed_err.is_some_and(|e| !e.error.is_empty())
    } else {
        bytes.is_empty() || serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
    }
}

pub fn normalize_api_base(url: Option<&str>) -> Option<String> {
    url.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| is_valid_http_base(s))
        .map(str::to_string)
}

pub fn extract_relay_host(relay_server: &str) -> Option<(String, bool)> {
    let s = relay_server.trim();
    if s.is_empty()
        || s.contains("://")
        || s.contains(['/', '\\', '?', '#', '@'])
        || s
            .chars()
            .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return None;
    }
    let bare = if let Some(rest) = s.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port_ok = tail.is_empty()
            || tail
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.parse::<u16>().is_ok_and(|n| n != 0));
        if !port_ok || host.parse::<std::net::Ipv6Addr>().is_err() {
            return None;
        }
        host
    } else if s.matches(':').count() == 1 {
        let (host, port) = s.split_once(':')?;
        if host.is_empty()
            || host.contains(['[', ']'])
            || port.is_empty()
            || !port.parse::<u16>().is_ok_and(|n| n != 0)
        {
            return None;
        }
        host
    } else if s.contains(':') {
        if s.parse::<std::net::Ipv6Addr>().is_err() {
            return None;
        }
        s
    } else {
        if s.contains(['[', ']']) {
            return None;
        }
        s
    };
    let is_loopback = is_loopback_host(bare);
    let formatted = if bare.contains(':') {
        format!("[{bare}]")
    } else {
        bare.to_string()
    };
    Some((formatted, is_loopback))
}

pub fn resolve_api_url(advertised: Option<&str>, relay_server: &str) -> Result<String, AccountError> {
    if let Some(base) = normalize_api_base(advertised) {
        return Ok(base);
    }
    let (host, _) = extract_relay_host(relay_server).ok_or_else(|| {
        AccountError::new(
            "invalid_server",
            "cannot determine control-plane HTTP URL from server address",
        )
    })?;
    Ok(format!("https://{host}:{API_PORT}"))
}

pub fn candidate_api_urls(
    advertised: Option<&str>,
    relay_server: &str,
) -> Result<Vec<String>, AccountError> {
    let primary = resolve_api_url(advertised, relay_server)?;
    let mut urls = vec![primary.clone()];
    if normalize_api_base(advertised).is_none()
        && let Some((host, true)) = extract_relay_host(relay_server)
    {
        let fallback = format!("http://{host}:{API_PORT}");
        if fallback != primary {
            urls.push(fallback);
        }
    }
    Ok(urls)
}

#[derive(Debug)]
pub struct PinnedVerifier {
    expected: [u8; 32],
    algs: WebPkiSupportedAlgorithms,
}

impl PinnedVerifier {
    pub fn new(expected: [u8; 32]) -> Self {
        Self {
            expected,
            algs: rustls::crypto::ring::default_provider().signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let digest: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        if digest == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::Other(rustls::OtherError(Arc::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "server certificate fingerprint mismatch",
                )))),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
}

pub fn pinned_tls_config(expected: [u8; 32]) -> Arc<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Arc::new(
        ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(ALL_VERSIONS)
            .expect("all TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedVerifier::new(expected)))
            .with_no_client_auth(),
    )
}

#[derive(Debug)]
pub struct PinnedOrFallbackVerifier {
    expected: [u8; 32],
    fallback: Arc<dyn ServerCertVerifier>,
    algs: WebPkiSupportedAlgorithms,
}

impl PinnedOrFallbackVerifier {
    pub fn new(expected: [u8; 32], fallback: Arc<dyn ServerCertVerifier>) -> Self {
        Self {
            expected,
            fallback,
            algs: rustls::crypto::ring::default_provider().signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for PinnedOrFallbackVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let digest: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        if digest == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            self.fallback
                .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
}

pub fn pinned_or_fallback_tls_config(
    expected: [u8; 32],
    fallback: Arc<dyn ServerCertVerifier>,
) -> Arc<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Arc::new(
        ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(ALL_VERSIONS)
            .expect("all TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedOrFallbackVerifier::new(
                expected, fallback,
            )))
            .with_no_client_auth(),
    )
}

pub type SeenCertHash = Arc<Mutex<Option<[u8; 32]>>>;

#[derive(Debug)]
pub struct TofuVerifier {
    seen: SeenCertHash,
    algs: WebPkiSupportedAlgorithms,
}

impl TofuVerifier {
    pub fn new(seen: SeenCertHash) -> Self {
        Self {
            seen,
            algs: rustls::crypto::ring::default_provider().signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for TofuVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let digest: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        let mut guard = self.seen.lock().unwrap();
        match *guard {
            Some(prev) if prev != digest => Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::Other(rustls::OtherError(Arc::new(
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "server certificate changed during TOFU session",
                    ),
                ))),
            )),
            Some(_) => Ok(ServerCertVerified::assertion()),
            None => {
                *guard = Some(digest);
                Ok(ServerCertVerified::assertion())
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
}

pub fn tofu_tls_config() -> (Arc<ClientConfig>, SeenCertHash) {
    let seen = Arc::new(Mutex::new(None));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = Arc::new(
        ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(ALL_VERSIONS)
            .expect("all TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(TofuVerifier::new(Arc::clone(&seen))))
            .with_no_client_auth(),
    );
    (cfg, seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_and_validate_urls() {
        assert_eq!(
            resolve_api_url(Some("https://portal.example.com/"), "relay.example.com:4433").unwrap(),
            "https://portal.example.com"
        );
        assert_eq!(
            resolve_api_url(None, "relay.example.com:4433").unwrap(),
            "https://relay.example.com:8091"
        );
        assert_eq!(
            resolve_api_url(Some("invalid-url"), "[::1]:4433").unwrap(),
            "https://[::1]:8091"
        );
        assert_eq!(
            candidate_api_urls(None, "127.0.0.1:4433").unwrap(),
            vec![
                "https://127.0.0.1:8091".to_string(),
                "http://127.0.0.1:8091".to_string(),
            ]
        );
        assert_eq!(
            candidate_api_urls(None, "relay.example.com:4433").unwrap(),
            vec!["https://relay.example.com:8091".to_string()]
        );
        assert!(is_valid_http_base("https://[::1]:8091/api"));
        assert!(is_valid_http_base("http://127.0.0.1:8091/api"));
        assert!(is_valid_http_base("http://[::1]:8091/api"));
        assert!(is_valid_http_base("http://localhost:8091"));
        assert!(!is_valid_http_base("http://example.com"));
        assert!(!is_valid_http_base("https://example.com:0"));
        assert!(!is_valid_http_base("https://example.com?a=1"));
        assert!(!is_valid_http_base("https://example.com#frag"));
        assert!(!is_valid_http_base("https://example.com\\path"));
        assert!(!is_valid_http_base("ftp://example.com"));
        assert!(!is_valid_http_base("https://"));
        assert!(!is_valid_http_base("https://host with space"));
    }

    #[test]
    fn relay_host_matching_and_api_response_checks() {
        assert!(url_matches_relay_host(
            "https://airhand.rw2.cc:8091",
            "airhand.rw2.cc:4433"
        ));
        assert!(url_matches_relay_host(
            "https://AIRHAND.RW2.CC:8443/api/health",
            "airhand.rw2.cc:4433"
        ));
        assert!(url_matches_relay_host(
            "https://127.0.0.1:8091",
            "127.0.0.1:4433"
        ));
        assert!(url_matches_relay_host(
            "https://[::1]:8091",
            "[::1]:4433"
        ));
        assert!(url_matches_relay_host(
            "https://[2001:0db8::1]:8091",
            "[2001:db8::1]:4433"
        ));
        assert!(url_matches_relay_host(
            "http://127.0.0.1:8091",
            "[::ffff:127.0.0.1]:4433"
        ));
        assert!(extract_relay_host("https://relay.example.com:4433").is_none());
        assert!(extract_relay_host("relay.example.com:0").is_none());
        assert!(!url_matches_relay_host(
            "https://evil.airhand.rw2.cc:8091",
            "airhand.rw2.cc:4433"
        ));
        assert!(!url_matches_relay_host(
            "https://other.example.com:8091",
            "airhand.rw2.cc:4433"
        ));
        assert!(!url_matches_relay_host(
            "https://user@airhand.rw2.cc:8091",
            "airhand.rw2.cc:4433"
        ));
        assert_eq!(
            should_use_relay_tls(
                "https://airhand.rw2.cc:8091",
                "airhand.rw2.cc:4433",
                TlsTrust::FirstUse,
            ),
            Some(TlsTrust::FirstUse)
        );
        assert_eq!(
            should_use_relay_tls(
                "https://other.example.com:8091",
                "airhand.rw2.cc:4433",
                TlsTrust::Pinned([1u8; 32]),
            ),
            None
        );

        let api_err = ServerApiErrorBody {
            error: "invalid_credentials".into(),
            message: "bad password".into(),
        };
        assert!(looks_like_api_response(200, b"{\"ok\":true}", None));
        assert!(looks_like_api_response(204, b"", None));
        assert!(!looks_like_api_response(200, b"<html>hi</html>", None));
        assert!(looks_like_api_response(401, b"{}", Some(&api_err)));
        assert!(!looks_like_api_response(404, b"<html>404</html>", None));
    }

    #[test]
    fn pinned_and_tofu_verifiers_handle_sha256() {
        let cert_bytes = b"shared-account-test-cert";
        let expected: [u8; 32] = Sha256::digest(cert_bytes).into();
        let verifier = PinnedVerifier::new(expected);
        let cert = CertificateDer::from(cert_bytes.as_slice());
        let name = ServerName::try_from("localhost").unwrap();
        let now = UnixTime::now();
        assert!(verifier.verify_server_cert(&cert, &[], &name, &[], now).is_ok());
        let wrong = CertificateDer::from(b"tampered".as_slice());
        assert!(verifier.verify_server_cert(&wrong, &[], &name, &[], now).is_err());

        let seen = Arc::new(Mutex::new(None));
        let tofu = TofuVerifier::new(Arc::clone(&seen));
        assert!(tofu.verify_server_cert(&cert, &[], &name, &[], now).is_ok());
        assert!(tofu.verify_server_cert(&cert, &[], &name, &[], now).is_ok());
        assert!(tofu.verify_server_cert(&wrong, &[], &name, &[], now).is_err());
        assert_eq!(*seen.lock().unwrap(), Some(expected));
    }

    #[test]
    fn validate_path_segment_checks() {
        assert_eq!(validate_path_segment(" dev-123 ").unwrap(), "dev-123");
        for bad in ["", ".", "..", "a/b", "a\\b", "a?b", "a#b", "../x", "%2e%2e", "a b"] {
            assert!(validate_path_segment(bad).is_err(), "{bad:?}");
        }
        assert!(validate_path_segment(&"x".repeat(129)).is_err());
    }

    #[test]
    fn device_structs_preserve_preferred_node_id() {
        let owned: OwnedDevice = serde_json::from_str(
            r#"{"id":"d1","hostname":"pc","preferredNodeId":"edge-1"}"#,
        )
        .unwrap();
        assert_eq!(owned.preferred_node_id.as_deref(), Some("edge-1"));

        let saved: SavedDevice = serde_json::from_str(
            r#"{"id":"s1","code":123456,"preferredNodeId":"edge-2"}"#,
        )
        .unwrap();
        assert_eq!(saved.preferred_node_id.as_deref(), Some("edge-2"));

        let patch_set: UpdateDevicePatch =
            serde_json::from_str(r#"{"preferredNodeId":"edge-3"}"#).unwrap();
        assert_eq!(
            patch_set.preferred_node_id,
            Some(Some("edge-3".to_string()))
        );
        let patch_clear: UpdateDevicePatch =
            serde_json::from_str(r#"{"preferredNodeId":null}"#).unwrap();
        assert_eq!(patch_clear.preferred_node_id, Some(None));
        let patch_omit: UpdateDevicePatch = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(patch_omit.preferred_node_id, None);

        let upsert = UpsertSavedDeviceInput {
            group_id: None,
            code: 123456,
            alias: String::new(),
            host_name: String::new(),
            host_os: String::new(),
            host_key: String::new(),
            resume_token: None,
            prefs: None::<()>,
            preferred_node_id: Some("edge-4".into()),
        };
        let encoded = serde_json::to_value(&upsert).unwrap();
        assert_eq!(encoded["preferredNodeId"], "edge-4");
    }

    #[test]
    fn pinned_or_fallback_verifier_accepts_pin_or_valid_ca_and_rejects_untrusted() {
        let provider = Arc::new(rustls::crypto::ring::default_provider());

        let mut ca_params = rcgen::CertificateParams::default();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let ca = rcgen::CertifiedIssuer::self_signed(ca_params, ca_key).unwrap();

        let mut leaf_params = rcgen::CertificateParams::new(vec!["api.example.com".to_string()]).unwrap();
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = leaf_params.signed_by(&leaf_key, &ca).unwrap();

        let pinned_self =
            rcgen::generate_simple_self_signed(vec!["relay.internal".to_string()]).unwrap();
        let pinned_der = CertificateDer::from(pinned_self.cert.der().to_vec());
        let expected: [u8; 32] = Sha256::digest(pinned_der.as_ref()).into();

        let untrusted_self =
            rcgen::generate_simple_self_signed(vec!["api.example.com".to_string()]).unwrap();
        let untrusted_der = CertificateDer::from(untrusted_self.cert.der().to_vec());

        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca.der().clone()).unwrap();
        let fallback = rustls::client::WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots),
            provider,
        )
        .build()
        .unwrap();

        let verifier = PinnedOrFallbackVerifier::new(expected, fallback);
        let api_name = ServerName::try_from("api.example.com").unwrap();
        let wrong_name = ServerName::try_from("other.example.com").unwrap();
        let now = UnixTime::now();

        // 1. Pinned self-signed cert (not signed by CA, wrong SAN) -> accepted via pin
        assert!(
            verifier
                .verify_server_cert(&pinned_der, &[], &api_name, &[], now)
                .is_ok()
        );

        // 2. CA-signed leaf cert for matching ServerName -> accepted via fallback
        let leaf_der = leaf.der().clone();
        assert!(
            verifier
                .verify_server_cert(&leaf_der, &[], &api_name, &[], now)
                .is_ok()
        );

        // 3. CA-signed leaf cert for wrong ServerName -> rejected
        assert!(
            verifier
                .verify_server_cert(&leaf_der, &[], &wrong_name, &[], now)
                .is_err()
        );

        // 4. Unpinned self-signed cert -> rejected
        assert!(
            verifier
                .verify_server_cert(&untrusted_der, &[], &api_name, &[], now)
                .is_err()
        );
    }
}

/// Fixed routes for authenticated checkout across desktop and mobile.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PaymentAction {
    Plans,
    Checkout { plan_id: String },
    Status { order_no: String },
    Cancel { order_no: String },
}

pub enum PaymentMethod {
    Get,
    Post,
}

impl PaymentAction {
    pub fn request(self) -> Result<(PaymentMethod, String, Option<serde_json::Value>), AccountError> {
        use PaymentMethod::{Get, Post};
        Ok(match self {
            Self::Plans => (Get, "/api/account/payment-plans".into(), None),
            Self::Checkout { plan_id } => (
                Post,
                "/api/account/payments/checkout".into(),
                Some(serde_json::json!({ "planId": plan_id })),
            ),
            Self::Status { order_no } => (
                Get,
                format!("/api/account/payments/order?out_trade_no={}", encode_query_component(&order_no)),
                None,
            ),
            Self::Cancel { order_no } => (
                Post,
                format!("/api/account/payments/orders/{}/close", validate_path_segment(&order_no)?),
                None,
            ),
        })
    }
}
