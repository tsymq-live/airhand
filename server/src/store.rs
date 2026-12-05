//! SQLite 数据访问层：用户、OAuth 绑定、会话、邀请码、云端设备与分组、热配置、审计与连接日志。
//!
//! 所有方法通过 `tokio::task::spawn_blocking` 访问 SQLite，绝不在异步执行器线程或 Broker 锁内阻塞磁盘 IO。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::{
    EMAIL_CODE_MAX_ATTEMPTS, USER_SESSION_TTL_SECS, ct_eq, generate_device_token,
    generate_invite_code, generate_relay_node_token, generate_user_token, hash_email_code,
    hash_password, hash_token, normalize_email, validate_email, validate_password,
    validate_username, verify_password,
};
use crate::db;
use crate::oauth::{OAuthProfile, OAuthProvider};
use crate::settings::{RuntimeSettings, Settings, SettingsDefaults};
use crate::ticket::TicketSigner;

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[derive(Debug)]
pub enum StoreError {
    BadRequest(&'static str, String),
    Unauthorized(&'static str, String),
    Forbidden(&'static str, String),
    NotFound(&'static str, String),
    Conflict(&'static str, String),
    Internal(anyhow::Error),
}

impl From<anyhow::Error> for StoreError {
    fn from(err: anyhow::Error) -> Self {
        StoreError::Internal(err)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        StoreError::Internal(err.into())
    }
}

pub type StoreResult<T> = std::result::Result<T, StoreError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserRecord {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub role: String,
    pub disabled: bool,
    pub has_password: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_login_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminUserView {
    #[serde(flatten)]
    pub user: UserRecord,
    pub device_count: i64,
    pub oauth_providers: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct VerifiedUser {
    pub user_id: String,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserSessionView {
    pub id: String,
    pub client_type: String,
    pub client_name: String,
    pub ip: String,
    pub created_at: i64,
    pub last_used_at: i64,
    pub expires_at: i64,
    pub is_current: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthIdentityView {
    pub id: String,
    pub provider: String,
    pub provider_uid: String,
    pub provider_username: String,
    pub provider_email: String,
    pub avatar_url: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteCodeView {
    pub code: String,
    pub created_by: Option<String>,
    pub created_by_username: Option<String>,
    pub max_uses: i64,
    pub used_count: i64,
    pub expires_at: Option<i64>,
    pub note: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct VerifiedDevice {
    pub device_id: String,
    pub user_id: String,
    pub username: String,
    pub preferred_node_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedDeviceRecord {
    pub id: String,
    pub user_id: String,
    pub owner_username: String,
    pub group_id: Option<String>,
    pub code: u32,
    pub hostname: String,
    pub os: String,
    pub alias: String,
    pub host_key: String,
    pub prefs: serde_json::Value,
    pub preferred_node_id: Option<String>,
    pub created_at: i64,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceGroupRecord {
    pub id: String,
    pub name: String,
    pub sort_order: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedDeviceRecord {
    pub id: String,
    pub group_id: Option<String>,
    pub code: u32,
    pub alias: String,
    pub host_name: String,
    pub host_os: String,
    pub host_key: String,
    pub resume_token: Option<Vec<u8>>,
    pub prefs: serde_json::Value,
    pub preferred_node_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayNodeRecord {
    pub id: String,
    pub name: String,
    pub region: String,
    pub public_addr: String,
    pub cert_fp: String,
    pub weight: i64,
    pub max_bandwidth_mbps: i64,
    pub max_sessions: i64,
    pub draining: bool,
    pub disabled: bool,
    pub status: String,
    pub version: String,
    pub last_heartbeat_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct CreateRelayNodeParams {
    pub name: String,
    pub region: String,
    pub public_addr: String,
    pub weight: Option<i64>,
    pub max_bandwidth_mbps: Option<i64>,
    pub max_sessions: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateRelayNodeParams {
    pub name: Option<String>,
    pub region: Option<String>,
    pub public_addr: Option<String>,
    pub weight: Option<i64>,
    pub max_bandwidth_mbps: Option<i64>,
    pub max_sessions: Option<i64>,
    pub draining: Option<bool>,
    pub disabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub id: i64,
    pub created_at: i64,
    pub actor_user_id: Option<String>,
    pub actor_username: String,
    pub action: String,
    pub target: String,
    pub ip: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct NewConnectionLog {
    pub session_id: String,
    pub host_code: u32,
    pub host_device_id: Option<String>,
    pub host_user_id: Option<String>,
    pub host_name: String,
    pub controller_user_id: Option<String>,
    pub controller_name: String,
    pub controller_ip: String,
    pub same_account: bool,
    pub guest_throttled: bool,
    pub relay_node_id: Option<String>,
    pub relay_node_name: String,
    pub started_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionLogEntry {
    pub id: i64,
    pub session_id: String,
    pub host_code: u32,
    pub host_device_id: Option<String>,
    pub host_user_id: Option<String>,
    pub host_name: String,
    pub controller_user_id: Option<String>,
    pub controller_name: String,
    pub controller_ip: String,
    pub same_account: bool,
    pub guest_throttled: bool,
    pub relay_node_id: Option<String>,
    pub relay_node_name: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub relay_bytes: u64,
    pub file_bytes: u64,
    pub end_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewTrendBucket {
    pub bucket_ts: i64,
    pub connections: u64,
    pub account_connections: u64,
    pub guest_connections: u64,
    pub relay_bytes: u64,
    pub file_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewCountItem {
    pub key: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewConnectionStats {
    pub hourly_24h: Vec<OverviewTrendBucket>,
    pub daily_7d: Vec<OverviewTrendBucket>,
    pub connections_24h: u64,
    pub connections_7d: u64,
    pub account_connections_7d: u64,
    pub guest_connections_7d: u64,
    pub relay_bytes_7d: u64,
    pub file_bytes_7d: u64,
    pub end_reasons_7d: Vec<OverviewCountItem>,
}

pub struct BindDeviceParams {
    pub user_id: String,
    pub hostname: String,
    pub os: String,
    pub alias: Option<String>,
    pub host_key: Option<String>,
    pub code: Option<u32>,
    pub prefs: Option<serde_json::Value>,
    pub group_id: Option<String>,
    pub preferred_node_id: Option<String>,
}

pub struct SavedDeviceUpsert {
    pub user_id: String,
    pub group_id: Option<String>,
    pub code: u32,
    pub alias: String,
    pub host_name: String,
    pub host_os: String,
    pub host_key: String,
    pub resume_token: Option<Vec<u8>>,
    pub prefs: Option<serde_json::Value>,
    pub preferred_node_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UserFilter {
    pub query: Option<String>,
    pub role: Option<String>,
    pub status: Option<String>,
    pub limit: Option<usize>,
    pub offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchUsersAction {
    Disable,
    Enable,
    RevokeSessions,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchUsersResult {
    pub affected: usize,
    pub skipped: usize,
    #[serde(skip_serializing)]
    pub affected_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserDetailData {
    pub user: AdminUserView,
    pub bound_devices: Vec<OwnedDeviceRecord>,
    pub sessions: Vec<UserSessionView>,
    pub oauth_identities: Vec<OAuthIdentityView>,
    pub recent_connections: Vec<ConnectionLogEntry>,
    pub recent_audits: Vec<AuditLogEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct AuditLogFilter {
    pub query: Option<String>,
    pub actor: Option<String>,
    pub action: Option<String>,
    pub ip: Option<String>,
    pub from_ts: Option<i64>,
    pub to_ts: Option<i64>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ConnectionLogFilter {
    pub query: Option<String>,
    pub user: Option<String>,
    pub host_code: Option<u32>,
    pub ip: Option<String>,
    pub node_id: Option<String>,
    pub end_reason: Option<String>,
    pub from_ts: Option<i64>,
    pub to_ts: Option<i64>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone)]
pub struct NewEmailLog {
    pub purpose: String,
    pub to_email: String,
    pub from_email: String,
    pub subject: String,
    pub status: String,
    pub error_message: String,
    pub user_id: Option<String>,
    pub username: String,
    pub ip: String,
    pub smtp_host: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailLogEntry {
    pub id: i64,
    pub created_at: i64,
    pub purpose: String,
    pub to_email: String,
    pub from_email: String,
    pub subject: String,
    pub status: String,
    pub error_message: String,
    pub user_id: Option<String>,
    pub username: String,
    pub ip: String,
    pub smtp_host: String,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct EmailLogFilter {
    pub query: Option<String>,
    pub to_email: Option<String>,
    pub purpose: Option<String>,
    pub status: Option<String>,
    pub from_ts: Option<i64>,
    pub to_ts: Option<i64>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailLogSummary {
    pub total_sent: usize,
    pub total_failed: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeLogsResult {
    pub deleted_audit: usize,
    pub deleted_connections: usize,
    pub deleted_email: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageStats {
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub audit_log_count: i64,
    pub connection_log_count: i64,
    pub email_log_count: i64,
}

pub struct Store {
    db: Arc<Mutex<Connection>>,
    settings: Arc<RuntimeSettings>,
    ticket_signer: Arc<TicketSigner>,
}

impl Store {
    pub fn open(path: Option<&Path>, defaults: SettingsDefaults) -> Result<Arc<Self>> {
        let conn = match path {
            Some(p) => db::open_and_migrate(p)
                .with_context(|| format!("can't open database at {}", p.display()))?,
            None => db::open_memory().context("can't open in-memory database")?,
        };
        let mut settings = Settings::from_defaults(&defaults);
        let rows = load_settings_rows(&conn)?;
        settings.apply_db_rows(&rows);
        let runtime = RuntimeSettings::new(settings);

        let existing_pkcs8: Option<Vec<u8>> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'relay_ticket_ed25519_pkcs8'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let prev_pub: Option<Vec<u8>> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'relay_ticket_prev_pubkey'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let (ticket_signer, created_pkcs8) =
            TicketSigner::from_pkcs8_or_generate(existing_pkcs8.as_deref(), prev_pub)?;
        if let Some(pkcs8) = created_pkcs8 {
            conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('relay_ticket_ed25519_pkcs8', ?1)",
                [pkcs8],
            )?;
        }
        // 启动时将所有边缘节点持久化状态归位为 offline，等待 WSS 心跳恢复。
        let _ = conn.execute("UPDATE relay_nodes SET status = 'offline'", []);

        Ok(Arc::new(Self {
            db: Arc::new(Mutex::new(conn)),
            settings: runtime,
            ticket_signer: Arc::new(ticket_signer),
        }))
    }

    pub fn settings(&self) -> Arc<RuntimeSettings> {
        self.settings.clone()
    }

    pub fn ticket_signer(&self) -> Arc<TicketSigner> {
        self.ticket_signer.clone()
    }

    async fn db_task<F, T>(&self, f: F) -> StoreResult<T>
    where
        F: FnOnce(&mut Connection) -> StoreResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = db
                .lock()
                .map_err(|_| anyhow::anyhow!("db mutex poisoned"))?;
            f(&mut conn)
        })
        .await
        .map_err(|e| StoreError::Internal(e.into()))?
    }

    // ───────────────────────────── Setup & Bootstrap ─────────────────────────────

    pub async fn needs_setup(&self) -> StoreResult<bool> {
        self.db_task(|conn| Ok(admin_count(conn)? == 0)).await
    }

    pub async fn complete_setup(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
    ) -> StoreResult<UserRecord> {
        let username = username.trim().to_string();
        validate_username(&username)
            .map_err(|m| StoreError::BadRequest("invalid_username", m.into()))?;
        validate_password(&password)
            .map_err(|m| StoreError::BadRequest("invalid_password", m.into()))?;
        let display_name = display_name.unwrap_or_default().trim().to_string();
        let hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|e| StoreError::Internal(e.into()))??;

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let admins: i64 =
                tx.query_row("SELECT COUNT(*) FROM users WHERE role = 'admin'", [], |r| {
                    r.get(0)
                })?;
            if admins > 0 {
                return Err(StoreError::Conflict(
                    "setup_completed",
                    "initial setup has already been completed".into(),
                ));
            }
            let user = insert_user(
                &tx,
                &username,
                &display_name,
                "",
                false,
                Some(&hash),
                "admin",
                false,
            )?;
            tx.commit()?;
            Ok(user)
        })
        .await
    }

    pub async fn bootstrap_env_admin(&self, username: &str, password: &str) -> Result<bool> {
        if !self.needs_setup().await.map_err(store_to_anyhow)? {
            return Ok(false);
        }
        match self
            .complete_setup(username.to_string(), password.to_string(), None)
            .await
        {
            Ok(_) => Ok(true),
            Err(StoreError::Conflict("setup_completed", _)) => Ok(false),
            Err(e) => Err(store_to_anyhow(e)),
        }
    }

    pub fn cli_create_admin(&self, username: &str, password: &str) -> Result<()> {
        let username = username.trim();
        validate_username(username).map_err(|m| anyhow::anyhow!(m))?;
        validate_password(password).map_err(|m| anyhow::anyhow!(m))?;
        let hash = hash_password(password)?;
        let mut conn = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("db mutex poisoned"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if user_exists_by_username(&tx, username)? {
            anyhow::bail!("username '{username}' already exists");
        }
        insert_user(&tx, username, "", "", false, Some(&hash), "admin", false)
            .map_err(store_to_anyhow)?;
        tx.commit()?;
        Ok(())
    }

    pub fn cli_reset_password(&self, username: &str, new_password: &str) -> Result<()> {
        let username = username.trim();
        validate_password(new_password).map_err(|m| anyhow::anyhow!(m))?;
        let hash = hash_password(new_password)?;
        let now = now_secs();
        let mut conn = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("db mutex poisoned"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let user_id: Option<String> = tx
            .query_row(
                "SELECT id FROM users WHERE username = ?1 COLLATE NOCASE",
                [username],
                |r| r.get(0),
            )
            .optional()?;
        let Some(user_id) = user_id else {
            anyhow::bail!("user '{username}' not found");
        };
        tx.execute(
            "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
            params![hash, now, user_id],
        )?;
        tx.execute("DELETE FROM user_sessions WHERE user_id = ?1", [&user_id])?;
        tx.commit()?;
        Ok(())
    }

    // ───────────────────────────── Password Auth & Profile ─────────────────────────────

    pub async fn register_password_user(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
        invite_code: Option<String>,
        email: Option<String>,
        email_code: Option<String>,
    ) -> StoreResult<UserRecord> {
        let mode = self.settings.registration_mode();
        match mode {
            crate::settings::RegistrationMode::AdminOnly => {
                return Err(StoreError::Forbidden(
                    "registration_disabled",
                    "public registration is disabled on this server".into(),
                ));
            }
            crate::settings::RegistrationMode::Invite => {
                if invite_code
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    return Err(StoreError::BadRequest(
                        "invite_required",
                        "an invite code is required to register".into(),
                    ));
                }
            }
            crate::settings::RegistrationMode::Open => {}
        }

        let username = username.trim().to_string();
        validate_username(&username)
            .map_err(|m| StoreError::BadRequest("invalid_username", m.into()))?;
        validate_password(&password)
            .map_err(|m| StoreError::BadRequest("invalid_password", m.into()))?;
        let display_name = display_name.unwrap_or_default().trim().to_string();
        let invite_code = invite_code.map(|c| c.trim().to_string());
        let email_norm = validate_and_normalize_optional_email(email)?;

        let verify_email = self.settings.email_verify_register();
        let verified_code_id = if verify_email {
            if email_norm.is_empty() {
                return Err(StoreError::BadRequest(
                    "email_required",
                    "email address is required for registration".into(),
                ));
            }
            if self.email_exists(&email_norm, None).await? {
                return Err(StoreError::Conflict(
                    "email_taken",
                    "email address is already registered".into(),
                ));
            }
            let code = email_code.as_deref().map(str::trim).unwrap_or("");
            if code.is_empty() {
                return Err(StoreError::BadRequest(
                    "email_code_required",
                    "email verification code is required".into(),
                ));
            }
            Some(
                self.verify_email_code_step("register", &email_norm, code, None)
                    .await?,
            )
        } else {
            None
        };

        let hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|e| StoreError::Internal(e.into()))??;

        let settings = self.settings.clone();
        self.db_task(move |conn| {
            let mode = settings.registration_mode();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if mode == crate::settings::RegistrationMode::AdminOnly {
                return Err(StoreError::Forbidden(
                    "registration_disabled",
                    "public registration is disabled on this server".into(),
                ));
            }
            if settings.email_verify_register() && verified_code_id.is_none() {
                return Err(StoreError::BadRequest(
                    "email_code_required",
                    "email verification code is required".into(),
                ));
            }
            let now = now_secs();
            let email_verified = if let Some(cid) = verified_code_id.as_deref() {
                consume_verified_code_tx(&tx, cid, now)?;
                true
            } else {
                false
            };
            if mode == crate::settings::RegistrationMode::Invite {
                let code = invite_code.as_deref().unwrap_or("");
                consume_invite(&tx, code)?;
            }
            if !email_norm.is_empty() && email_in_use(&tx, &email_norm, None)? {
                return Err(StoreError::Conflict(
                    "email_taken",
                    "email address is already registered".into(),
                ));
            }
            let user = insert_user(
                &tx,
                &username,
                &display_name,
                &email_norm,
                email_verified,
                Some(&hash),
                "user",
                false,
            )?;
            tx.commit()?;
            Ok(user)
        })
        .await
    }

    pub async fn authenticate_password(
        &self,
        identifier: String,
        password: String,
        touch_last_login: bool,
    ) -> StoreResult<UserRecord> {
        let identifier = identifier.trim().to_string();
        if identifier.is_empty() || password.is_empty() {
            return Err(StoreError::Unauthorized(
                "invalid_credentials",
                "invalid username or password".into(),
            ));
        }

        let row = self
            .db_task(move |conn| {
                let by_username: Option<(UserRecord, Option<String>)> = conn
                    .query_row(
                        "SELECT id, username, display_name, email, email_verified, role, disabled,
                                password_hash, created_at, updated_at, last_login_at
                         FROM users WHERE username = ?1 COLLATE NOCASE",
                        [&identifier],
                        map_user_with_hash,
                    )
                    .optional()?;
                if by_username.is_some() {
                    return Ok(by_username);
                }
                if identifier.contains('@') {
                    let mut stmt = conn.prepare(
                        "SELECT id, username, display_name, email, email_verified, role, disabled,
                                password_hash, created_at, updated_at, last_login_at
                         FROM users WHERE email != '' AND email = ?1 COLLATE NOCASE LIMIT 2",
                    )?;
                    let mut rows = stmt
                        .query_map([&identifier], map_user_with_hash)?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    if rows.len() > 1 {
                        return Err(StoreError::Conflict(
                            "ambiguous_email",
                            "multiple accounts share this email; sign in with your username".into(),
                        ));
                    }
                    return Ok(rows.pop());
                }
                Ok(None)
            })
            .await?;

        let Some((mut user, Some(hash))) = row else {
            return Err(StoreError::Unauthorized(
                "invalid_credentials",
                "invalid username or password".into(),
            ));
        };

        let ok = tokio::task::spawn_blocking(move || verify_password(&password, &hash))
            .await
            .map_err(|e| StoreError::Internal(e.into()))?;
        if !ok {
            return Err(StoreError::Unauthorized(
                "invalid_credentials",
                "invalid username or password".into(),
            ));
        }
        if user.disabled {
            return Err(StoreError::Forbidden(
                "account_disabled",
                "this account has been disabled".into(),
            ));
        }
        if touch_last_login {
            let now = self.touch_user_last_login(&user.id).await?;
            user.last_login_at = Some(now);
        }
        Ok(user)
    }

    pub async fn touch_user_last_login(&self, user_id: &str) -> StoreResult<i64> {
        let now = now_secs();
        let uid = user_id.to_string();
        self.db_task(move |conn| {
            conn.execute(
                "UPDATE users SET last_login_at = ?1 WHERE id = ?2",
                params![now, uid],
            )?;
            Ok(now)
        })
        .await
    }

    pub async fn get_user(&self, user_id: &str) -> StoreResult<Option<UserRecord>> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| get_user_by_id(conn, &user_id))
            .await
    }

    pub async fn update_profile(
        &self,
        user_id: &str,
        display_name: Option<String>,
        email: Option<String>,
    ) -> StoreResult<UserRecord> {
        let user_id = user_id.to_string();
        let next_email = email
            .map(|e| validate_and_normalize_optional_email(Some(e)))
            .transpose()?;
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur = get_user_by_id(&tx, &user_id)?
                .ok_or_else(|| StoreError::NotFound("user_not_found", "user not found".into()))?;
            let dn = display_name
                .map(|s| s.trim().chars().take(64).collect())
                .unwrap_or(cur.display_name);
            let (em, email_verified) = match next_email {
                Some(em) => {
                    if !em.is_empty() && email_in_use(&tx, &em, Some(&user_id))? {
                        return Err(StoreError::Conflict(
                            "email_taken",
                            "email address is already registered".into(),
                        ));
                    }
                    let verified = if em.eq_ignore_ascii_case(&cur.email) && !em.is_empty() {
                        cur.email_verified
                    } else {
                        false
                    };
                    (em, verified)
                }
                None => (cur.email, cur.email_verified),
            };
            let now = now_secs();
            tx.execute(
                "UPDATE users SET display_name = ?1, email = ?2, email_verified = ?3, updated_at = ?4 WHERE id = ?5",
                params![dn, em, i64::from(email_verified), now, user_id],
            )?;
            let updated = get_user_by_id(&tx, &user_id)?.expect("user exists");
            tx.commit()?;
            Ok(updated)
        })
        .await
    }

    pub async fn change_password(
        &self,
        user_id: &str,
        current_password: Option<String>,
        new_password: String,
    ) -> StoreResult<()> {
        validate_password(&new_password)
            .map_err(|m| StoreError::BadRequest("invalid_password", m.into()))?;
        let uid = user_id.to_string();
        let existing_hash = self
            .db_task(move |conn| {
                let row: Option<Option<String>> = conn
                    .query_row(
                        "SELECT password_hash FROM users WHERE id = ?1",
                        [&uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                row.ok_or_else(|| StoreError::NotFound("user_not_found", "user not found".into()))
            })
            .await?;

        if let Some(existing) = existing_hash {
            let cur = current_password.unwrap_or_default();
            let valid = tokio::task::spawn_blocking(move || verify_password(&cur, &existing))
                .await
                .map_err(|e| StoreError::Internal(e.into()))?;
            if !valid {
                return Err(StoreError::Unauthorized(
                    "wrong_password",
                    "current password is incorrect".into(),
                ));
            }
        }

        let new_hash = tokio::task::spawn_blocking(move || hash_password(&new_password))
            .await
            .map_err(|e| StoreError::Internal(e.into()))??;
        let uid = user_id.to_string();
        let now = now_secs();
        self.db_task(move |conn| {
            conn.execute(
                "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
                params![new_hash, now, uid],
            )?;
            Ok(())
        })
        .await
    }

    // ───────────────────────────── Email Codes & Password Reset ─────────────────────────────

    pub async fn find_user_by_email(&self, email: &str) -> StoreResult<Option<UserRecord>> {
        let email_norm = normalize_email(email);
        if email_norm.is_empty() {
            return Ok(None);
        }
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, username, display_name, email, email_verified, role, disabled,
                        password_hash IS NOT NULL, created_at, updated_at, last_login_at
                 FROM users WHERE email != '' AND email = ?1 COLLATE NOCASE LIMIT 2",
            )?;
            let mut rows = stmt
                .query_map([&email_norm], map_user_record)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if rows.len() > 1 {
                return Err(StoreError::Conflict(
                    "ambiguous_email",
                    "multiple accounts share this email".into(),
                ));
            }
            Ok(rows.pop())
        })
        .await
    }

    pub async fn email_exists(
        &self,
        email: &str,
        exclude_user_id: Option<&str>,
    ) -> StoreResult<bool> {
        let email_norm = normalize_email(email);
        if email_norm.is_empty() {
            return Ok(false);
        }
        let excl = exclude_user_id.map(str::to_string);
        self.db_task(move |conn| Ok(email_in_use(conn, &email_norm, excl.as_deref())?))
            .await
    }

    pub async fn create_email_code(
        &self,
        purpose: &str,
        email: &str,
        user_id: Option<String>,
        code: &str,
        ip: &str,
        ttl_secs: i64,
    ) -> StoreResult<String> {
        let purpose = purpose.to_string();
        let email_norm = normalize_email(email);
        let code_hash = hash_email_code(&purpose, &email_norm, code);
        let ip: String = ip.trim().chars().take(64).collect();
        let id = Uuid::new_v4().to_string();
        let now = now_secs();
        let expires_at = now + ttl_secs.max(60);
        let id_ret = id.clone();

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "UPDATE email_verification_codes
                 SET used_at = ?1
                 WHERE purpose = ?2 AND email = ?3 COLLATE NOCASE AND used_at IS NULL",
                params![now, &purpose, &email_norm],
            )?;
            tx.execute(
                "INSERT INTO email_verification_codes
                 (id, purpose, email, user_id, code_hash, attempts, ip, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8)",
                params![id, purpose, email_norm, user_id, code_hash, ip, now, expires_at],
            )?;
            tx.commit()?;
            Ok(id_ret)
        })
        .await
    }

    pub async fn verify_email_code_step(
        &self,
        purpose: &str,
        email: &str,
        code: &str,
        expected_user_id: Option<&str>,
    ) -> StoreResult<String> {
        let purpose = purpose.to_string();
        let email_norm = normalize_email(email);
        let code = code.trim().to_string();
        if code.is_empty() {
            return Err(StoreError::BadRequest(
                "email_code_required",
                "email verification code is required".into(),
            ));
        }
        let expected_hash = hash_email_code(&purpose, &email_norm, &code);
        let expected_uid = expected_user_id.map(str::to_string);
        let now = now_secs();

        self.db_task(move |conn| {
            let row: Option<(String, Option<String>, Vec<u8>, i64, i64)> = conn
                .query_row(
                    "SELECT id, user_id, code_hash, attempts, expires_at
                     FROM email_verification_codes
                     WHERE purpose = ?1 AND email = ?2 COLLATE NOCASE AND used_at IS NULL
                     ORDER BY created_at DESC LIMIT 1",
                    params![&purpose, &email_norm],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((code_id, row_uid, stored_hash, attempts, expires_at)) = row else {
                return Err(StoreError::BadRequest(
                    "email_code_invalid",
                    "verification code is invalid or expired".into(),
                ));
            };
            if let Some(exp_uid) = expected_uid.as_deref()
                && row_uid.as_deref() != Some(exp_uid)
            {
                return Err(StoreError::BadRequest(
                    "email_code_invalid",
                    "verification code does not match this account".into(),
                ));
            }
            if expires_at <= now {
                return Err(StoreError::BadRequest(
                    "email_code_expired",
                    "verification code has expired; please request a new one".into(),
                ));
            }
            if attempts >= EMAIL_CODE_MAX_ATTEMPTS {
                return Err(StoreError::BadRequest(
                    "email_code_too_many_attempts",
                    "too many incorrect attempts; please request a new verification code".into(),
                ));
            }
            if !ct_eq(&stored_hash, &expected_hash) {
                conn.execute(
                    "UPDATE email_verification_codes SET attempts = attempts + 1 WHERE id = ?1",
                    [&code_id],
                )?;
                return Err(StoreError::BadRequest(
                    "email_code_invalid",
                    "verification code is incorrect".into(),
                ));
            }
            Ok(code_id)
        })
        .await
    }

    pub async fn complete_login_email_verification(
        &self,
        code_id: &str,
        user_id: &str,
        bind_email: Option<String>,
    ) -> StoreResult<UserRecord> {
        let code_id = code_id.to_string();
        let user_id = user_id.to_string();
        let bind_email = bind_email
            .map(|e| validate_and_normalize_optional_email(Some(e)))
            .transpose()?;
        let now = now_secs();

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            consume_verified_code_tx(&tx, &code_id, now)?;
            let user = get_user_by_id(&tx, &user_id)?
                .ok_or_else(|| StoreError::NotFound("user_not_found", "user not found".into()))?;
            if user.disabled {
                return Err(StoreError::Forbidden(
                    "account_disabled",
                    "this account has been disabled".into(),
                ));
            }
            if let Some(em) = bind_email.filter(|s| !s.is_empty()) {
                if email_in_use(&tx, &em, Some(&user_id))? {
                    return Err(StoreError::Conflict(
                        "email_taken",
                        "email address is already registered".into(),
                    ));
                }
                tx.execute(
                    "UPDATE users SET email = ?1, email_verified = 1, updated_at = ?2, last_login_at = ?2 WHERE id = ?3",
                    params![em, now, &user_id],
                )?;
            } else {
                tx.execute(
                    "UPDATE users SET email_verified = 1, last_login_at = ?1 WHERE id = ?2",
                    params![now, &user_id],
                )?;
            }
            let updated = get_user_by_id(&tx, &user_id)?.expect("user exists");
            tx.commit()?;
            Ok(updated)
        })
        .await
    }

    pub async fn complete_account_email_verification(
        &self,
        code_id: &str,
        user_id: &str,
        email: &str,
    ) -> StoreResult<UserRecord> {
        let code_id = code_id.to_string();
        let user_id = user_id.to_string();
        let email_norm = normalize_email(email);
        validate_email(&email_norm)
            .map_err(|m| StoreError::BadRequest("invalid_email", m.into()))?;
        let now = now_secs();

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            consume_verified_code_tx(&tx, &code_id, now)?;
            if get_user_by_id(&tx, &user_id)?.is_none() {
                return Err(StoreError::NotFound("user_not_found", "user not found".into()));
            }
            if email_in_use(&tx, &email_norm, Some(&user_id))? {
                return Err(StoreError::Conflict(
                    "email_taken",
                    "email address is already registered".into(),
                ));
            }
            tx.execute(
                "UPDATE users SET email = ?1, email_verified = 1, updated_at = ?2 WHERE id = ?3",
                params![email_norm, now, &user_id],
            )?;
            let updated = get_user_by_id(&tx, &user_id)?.expect("user exists");
            tx.commit()?;
            Ok(updated)
        })
        .await
    }

    pub async fn confirm_password_reset_by_email(
        &self,
        email: String,
        code: String,
        new_password: String,
    ) -> StoreResult<UserRecord> {
        let email_norm = normalize_email(&email);
        validate_email(&email_norm)
            .map_err(|m| StoreError::BadRequest("invalid_email", m.into()))?;
        validate_password(&new_password)
            .map_err(|m| StoreError::BadRequest("invalid_password", m.into()))?;
        let code_id = self
            .verify_email_code_step("reset_password", &email_norm, &code, None)
            .await?;
        let new_hash = tokio::task::spawn_blocking(move || hash_password(&new_password))
            .await
            .map_err(|e| StoreError::Internal(e.into()))??;
        let now = now_secs();

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            consume_verified_code_tx(&tx, &code_id, now)?;
            let mut stmt = tx.prepare(
                "SELECT id, username, display_name, email, email_verified, role, disabled,
                        password_hash IS NOT NULL, created_at, updated_at, last_login_at
                 FROM users WHERE email != '' AND email = ?1 COLLATE NOCASE LIMIT 2",
            )?;
            let mut rows = stmt
                .query_map([&email_norm], map_user_record)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            if rows.len() > 1 {
                return Err(StoreError::Conflict(
                    "ambiguous_email",
                    "multiple accounts share this email; contact an administrator".into(),
                ));
            }
            let Some(user) = rows.pop() else {
                return Err(StoreError::NotFound(
                    "user_not_found",
                    "no account found for this email address".into(),
                ));
            };
            if user.disabled {
                return Err(StoreError::Forbidden(
                    "account_disabled",
                    "this account has been disabled".into(),
                ));
            }
            tx.execute(
                "UPDATE users SET password_hash = ?1, email_verified = 1, updated_at = ?2 WHERE id = ?3",
                params![new_hash, now, &user.id],
            )?;
            tx.execute("DELETE FROM user_sessions WHERE user_id = ?1", [&user.id])?;
            let updated = get_user_by_id(&tx, &user.id)?.expect("user exists");
            tx.commit()?;
            Ok(updated)
        })
        .await
    }

    pub async fn cleanup_expired_email_codes(&self) -> StoreResult<usize> {
        let cutoff = now_secs().saturating_sub(3600);
        self.db_task(move |conn| {
            let n = conn.execute(
                "DELETE FROM email_verification_codes WHERE expires_at <= ?1 OR used_at IS NOT NULL AND used_at <= ?1",
                [cutoff],
            )?;
            Ok(n)
        })
        .await
    }

    // ───────────────────────────── User Sessions ─────────────────────────────

    pub async fn create_session(
        &self,
        user_id: &str,
        client_type: &str,
        client_name: &str,
        ip: &str,
    ) -> StoreResult<(String, UserSessionView)> {
        let user_id = user_id.to_string();
        let client_type = client_type.trim().chars().take(32).collect::<String>();
        let client_name = client_name.trim().chars().take(64).collect::<String>();
        let ip = ip.trim().chars().take(64).collect::<String>();
        let raw_token = generate_user_token();
        let token_hash = hash_token(&raw_token);
        let session_id = Uuid::new_v4().to_string();
        let now = now_secs();
        let expires_at = now + USER_SESSION_TTL_SECS;

        let sid_clone = session_id.clone();
        let ct = client_type.clone();
        let cn = client_name.clone();
        let ip_c = ip.clone();
        self.db_task(move |conn| {
            conn.execute(
                "INSERT INTO user_sessions (id, user_id, token_hash, client_type, client_name, ip, created_at, last_used_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![sid_clone, user_id, token_hash, ct, cn, ip_c, now, now, expires_at],
            )?;
            Ok(())
        })
        .await?;

        Ok((
            raw_token,
            UserSessionView {
                id: session_id,
                client_type,
                client_name,
                ip,
                created_at: now,
                last_used_at: now,
                expires_at,
                is_current: true,
            },
        ))
    }

    pub async fn verify_user_token(&self, raw_token: &str) -> StoreResult<Option<VerifiedUser>> {
        if !raw_token.starts_with("ahs_") {
            return Ok(None);
        }
        let token_hash = hash_token(raw_token);
        let now = now_secs();
        self.db_task(move |conn| {
            let row: Option<(String, String, String, String, String, i64, i64, i64)> = conn
                .query_row(
                    "SELECT s.id, u.id, u.username, u.display_name, u.role, u.disabled, s.last_used_at, s.expires_at
                     FROM user_sessions s
                     JOIN users u ON u.id = s.user_id
                     WHERE s.token_hash = ?1",
                    [&token_hash],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )
                .optional()?;
            let Some((session_id, user_id, username, display_name, role, disabled, last_used, expires_at)) = row else {
                return Ok(None);
            };
            if disabled != 0 || expires_at <= now {
                return Ok(None);
            }
            if now - last_used >= 300 {
                let _ = conn.execute(
                    "UPDATE user_sessions SET last_used_at = ?1 WHERE id = ?2",
                    params![now, &session_id],
                );
            }
            Ok(Some(VerifiedUser {
                user_id,
                username,
                display_name,
                role,
                session_id,
            }))
        })
        .await
    }

    pub async fn list_user_sessions(
        &self,
        user_id: &str,
        current_session_id: &str,
    ) -> StoreResult<Vec<UserSessionView>> {
        let user_id = user_id.to_string();
        let cur = current_session_id.to_string();
        let now = now_secs();
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, client_type, client_name, ip, created_at, last_used_at, expires_at
                 FROM user_sessions
                 WHERE user_id = ?1 AND expires_at > ?2
                 ORDER BY last_used_at DESC",
            )?;
            let rows = stmt
                .query_map(params![user_id, now], |r| {
                    let id: String = r.get(0)?;
                    Ok(UserSessionView {
                        is_current: id == cur,
                        id,
                        client_type: r.get(1)?,
                        client_name: r.get(2)?,
                        ip: r.get(3)?,
                        created_at: r.get(4)?,
                        last_used_at: r.get(5)?,
                        expires_at: r.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn revoke_session(&self, user_id: &str, session_id: &str) -> StoreResult<bool> {
        let user_id = user_id.to_string();
        let session_id = session_id.to_string();
        self.db_task(move |conn| {
            let n = conn.execute(
                "DELETE FROM user_sessions WHERE id = ?1 AND user_id = ?2",
                params![session_id, user_id],
            )?;
            Ok(n > 0)
        })
        .await
    }

    pub async fn revoke_all_user_sessions(&self, user_id: &str) -> StoreResult<usize> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| {
            let n = conn.execute("DELETE FROM user_sessions WHERE user_id = ?1", [&user_id])?;
            Ok(n)
        })
        .await
    }

    pub async fn cleanup_expired_sessions(&self) -> StoreResult<usize> {
        let now = now_secs();
        self.db_task(move |conn| {
            let n = conn.execute("DELETE FROM user_sessions WHERE expires_at <= ?1", [now])?;
            Ok(n)
        })
        .await
    }

    // ───────────────────────────── OAuth Identities ─────────────────────────────

    pub async fn find_oauth_user(&self, profile: &OAuthProfile) -> StoreResult<Option<UserRecord>> {
        let provider = profile.provider.as_str().to_string();
        let uid = profile.provider_uid.clone();
        let puname = profile.username.clone();
        let pemail = profile.email.clone();
        let avatar = profile.avatar_url.clone();
        let now = now_secs();

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let found: Option<(String, String)> = tx
                .query_row(
                    "SELECT id, user_id FROM oauth_identities WHERE provider = ?1 AND provider_uid = ?2",
                    params![provider, uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((oid, user_id)) = found else {
                return Ok(None);
            };
            let user = get_user_by_id(&tx, &user_id)?;
            let Some(mut user) = user else {
                return Ok(None);
            };
            if user.disabled {
                return Err(StoreError::Forbidden(
                    "account_disabled",
                    "this account has been disabled".into(),
                ));
            }
            tx.execute(
                "UPDATE oauth_identities
                 SET provider_username = ?1, provider_email = ?2, avatar_url = ?3
                 WHERE id = ?4",
                params![puname, pemail, avatar, oid],
            )?;
            tx.execute(
                "UPDATE users SET last_login_at = ?1 WHERE id = ?2",
                params![now, user_id],
            )?;
            tx.commit()?;
            user.last_login_at = Some(now);
            Ok(Some(user))
        })
        .await
    }

    /// 首次 OAuth 登录自动建号（绝不按邮箱自动合并到已有账号，避免接管风险）。
    pub async fn register_oauth_user(
        &self,
        profile: OAuthProfile,
        invite_code: Option<String>,
    ) -> StoreResult<UserRecord> {
        let settings = self.settings.clone();
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let provider = profile.provider.as_str();
            // 并发保护：若期间同一第三方身份已建号，直接返回该账号。
            if let Some(existing_uid) = tx
                .query_row(
                    "SELECT user_id FROM oauth_identities WHERE provider = ?1 AND provider_uid = ?2",
                    params![provider, &profile.provider_uid],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                let user = get_user_by_id(&tx, &existing_uid)?.ok_or_else(|| {
                    StoreError::NotFound("user_not_found", "user not found".into())
                })?;
                if user.disabled {
                    return Err(StoreError::Forbidden(
                        "account_disabled",
                        "this account has been disabled".into(),
                    ));
                }
                return Ok(user);
            }

            match settings.registration_mode() {
                crate::settings::RegistrationMode::AdminOnly => {
                    return Err(StoreError::Forbidden(
                        "registration_disabled",
                        "automatic account creation via OAuth is disabled; ask an administrator to create your account first, then link it in personal settings".into(),
                    ));
                }
                crate::settings::RegistrationMode::Invite => {
                    let code = invite_code.as_deref().unwrap_or("");
                    consume_invite(&tx, code)?;
                }
                crate::settings::RegistrationMode::Open => {}
            }

            let username = unique_oauth_username(&tx, profile.provider, &profile.username)?;
            let display_name = if !profile.username.trim().is_empty() {
                profile.username.trim().chars().take(64).collect()
            } else {
                username.clone()
            };
            let raw_email = profile.email.trim();
            let user_email = if !raw_email.is_empty()
                && validate_email(raw_email).is_ok()
                && !email_in_use(&tx, &normalize_email(raw_email), None)?
            {
                normalize_email(raw_email)
            } else {
                String::new()
            };
            let mut user = insert_user(
                &tx,
                &username,
                &display_name,
                &user_email,
                false,
                None,
                "user",
                false,
            )?;
            let now = now_secs();
            let oid = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO oauth_identities
                 (id, user_id, provider, provider_uid, provider_username, provider_email, avatar_url, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    oid,
                    &user.id,
                    provider,
                    &profile.provider_uid,
                    &profile.username,
                    &profile.email,
                    &profile.avatar_url,
                    now
                ],
            )?;
            tx.execute(
                "UPDATE users SET last_login_at = ?1 WHERE id = ?2",
                params![now, &user.id],
            )?;
            user.last_login_at = Some(now);
            tx.commit()?;
            Ok(user)
        })
        .await
    }

    pub async fn link_oauth_identity(
        &self,
        user_id: &str,
        profile: OAuthProfile,
    ) -> StoreResult<OAuthIdentityView> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if get_user_by_id(&tx, &user_id)?.is_none() {
                return Err(StoreError::NotFound("user_not_found", "user not found".into()));
            }
            let provider = profile.provider.as_str();
            let owner_of_uid: Option<(String, String)> = tx
                .query_row(
                    "SELECT id, user_id FROM oauth_identities WHERE provider = ?1 AND provider_uid = ?2",
                    params![provider, &profile.provider_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((oid, owner)) = owner_of_uid {
                if owner != user_id {
                    return Err(StoreError::Conflict(
                        "oauth_already_linked",
                        "this third-party account is already linked to another user".into(),
                    ));
                }
                tx.execute(
                    "UPDATE oauth_identities
                     SET provider_username = ?1, provider_email = ?2, avatar_url = ?3
                     WHERE id = ?4",
                    params![&profile.username, &profile.email, &profile.avatar_url, oid],
                )?;
                let view = get_oauth_identity(&tx, &oid)?;
                tx.commit()?;
                return Ok(view);
            }

            let existing_for_user: Option<String> = tx
                .query_row(
                    "SELECT id FROM oauth_identities WHERE user_id = ?1 AND provider = ?2",
                    params![&user_id, provider],
                    |r| r.get(0),
                )
                .optional()?;
            if existing_for_user.is_some() {
                return Err(StoreError::Conflict(
                    "provider_already_linked",
                    "this account already has a linked identity for this provider; unlink it first".into(),
                ));
            }

            let oid = Uuid::new_v4().to_string();
            let now = now_secs();
            tx.execute(
                "INSERT INTO oauth_identities
                 (id, user_id, provider, provider_uid, provider_username, provider_email, avatar_url, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    &oid,
                    &user_id,
                    provider,
                    &profile.provider_uid,
                    &profile.username,
                    &profile.email,
                    &profile.avatar_url,
                    now
                ],
            )?;
            let view = get_oauth_identity(&tx, &oid)?;
            tx.commit()?;
            Ok(view)
        })
        .await
    }

    pub async fn list_oauth_identities(
        &self,
        user_id: &str,
    ) -> StoreResult<Vec<OAuthIdentityView>> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, provider, provider_uid, provider_username, provider_email, avatar_url, created_at
                 FROM oauth_identities WHERE user_id = ?1 ORDER BY created_at ASC",
            )?;
            let rows = stmt
                .query_map([&user_id], |r| {
                    Ok(OAuthIdentityView {
                        id: r.get(0)?,
                        provider: r.get(1)?,
                        provider_uid: r.get(2)?,
                        provider_username: r.get(3)?,
                        provider_email: r.get(4)?,
                        avatar_url: r.get(5)?,
                        created_at: r.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn unlink_oauth_identity(
        &self,
        user_id: &str,
        provider: OAuthProvider,
    ) -> StoreResult<()> {
        let user_id = user_id.to_string();
        let prov = provider.as_str().to_string();
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let has_pw: Option<bool> = tx
                .query_row(
                    "SELECT password_hash IS NOT NULL FROM users WHERE id = ?1",
                    [&user_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(has_pw) = has_pw else {
                return Err(StoreError::NotFound("user_not_found", "user not found".into()));
            };
            let existing: Option<String> = tx
                .query_row(
                    "SELECT id FROM oauth_identities WHERE user_id = ?1 AND provider = ?2",
                    params![&user_id, &prov],
                    |r| r.get(0),
                )
                .optional()?;
            if existing.is_none() {
                return Err(StoreError::NotFound(
                    "oauth_not_linked",
                    "provider is not linked to this account".into(),
                ));
            }
            let other_oauth_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM oauth_identities WHERE user_id = ?1 AND provider != ?2",
                params![&user_id, &prov],
                |r| r.get(0),
            )?;
            if !has_pw && other_oauth_count == 0 {
                return Err(StoreError::Conflict(
                    "last_login_method",
                    "cannot unlink the last login method; set a password or link another provider first".into(),
                ));
            }
            tx.execute(
                "DELETE FROM oauth_identities WHERE user_id = ?1 AND provider = ?2",
                params![&user_id, &prov],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    // ───────────────────────────── Invite Codes ─────────────────────────────

    pub async fn create_invite(
        &self,
        created_by: &str,
        max_uses: i64,
        expires_in_secs: Option<i64>,
        note: String,
    ) -> StoreResult<InviteCodeView> {
        if max_uses <= 0 {
            return Err(StoreError::BadRequest(
                "invalid_max_uses",
                "maxUses must be >= 1".into(),
            ));
        }
        let created_by = created_by.to_string();
        let note = note.trim().chars().take(128).collect::<String>();
        let now = now_secs();
        let expires_at = expires_in_secs.filter(|s| *s > 0).map(|s| now + s);

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let code = loop {
                let candidate = generate_invite_code();
                let exists: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM invite_codes WHERE code = ?1",
                    [&candidate],
                    |r| r.get(0),
                )?;
                if exists == 0 {
                    break candidate;
                }
            };
            tx.execute(
                "INSERT INTO invite_codes (code, created_by, max_uses, used_count, expires_at, note, created_at)
                 VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6)",
                params![&code, &created_by, max_uses, expires_at, &note, now],
            )?;
            let creator_name: Option<String> = tx
                .query_row("SELECT username FROM users WHERE id = ?1", [&created_by], |r| r.get(0))
                .optional()?;
            tx.commit()?;
            Ok(InviteCodeView {
                code,
                created_by: Some(created_by),
                created_by_username: creator_name,
                max_uses,
                used_count: 0,
                expires_at,
                note,
                created_at: now,
            })
        })
        .await
    }

    pub async fn list_invites(&self) -> StoreResult<Vec<InviteCodeView>> {
        self.db_task(|conn| {
            let mut stmt = conn.prepare(
                "SELECT i.code, i.created_by, u.username, i.max_uses, i.used_count, i.expires_at, i.note, i.created_at
                 FROM invite_codes i
                 LEFT JOIN users u ON u.id = i.created_by
                 ORDER BY i.created_at DESC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(InviteCodeView {
                        code: r.get(0)?,
                        created_by: r.get(1)?,
                        created_by_username: r.get(2)?,
                        max_uses: r.get(3)?,
                        used_count: r.get(4)?,
                        expires_at: r.get(5)?,
                        note: r.get(6)?,
                        created_at: r.get(7)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn delete_invite(&self, code: &str) -> StoreResult<bool> {
        let code = code.trim().to_string();
        self.db_task(move |conn| {
            let n = conn.execute("DELETE FROM invite_codes WHERE code = ?1", [&code])?;
            Ok(n > 0)
        })
        .await
    }

    // ───────────────────────────── Admin Users CRUD ─────────────────────────────

    #[allow(dead_code)]
    pub async fn list_users(&self, query: Option<String>) -> StoreResult<Vec<AdminUserView>> {
        let query = query
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|q| !q.is_empty());
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT u.id, u.username, u.display_name, u.email, u.email_verified, u.role, u.disabled,
                        u.password_hash IS NOT NULL, u.created_at, u.updated_at, u.last_login_at,
                        (SELECT COUNT(*) FROM account_devices d WHERE d.user_id = u.id) AS device_count
                 FROM users u
                 ORDER BY u.created_at ASC",
            )?;
            let mut users = Vec::new();
            let mapped = stmt.query_map([], |r| {
                Ok((
                    UserRecord {
                        id: r.get(0)?,
                        username: r.get(1)?,
                        display_name: r.get(2)?,
                        email: r.get(3)?,
                        email_verified: r.get::<_, i64>(4)? != 0,
                        role: r.get(5)?,
                        disabled: r.get::<_, i64>(6)? != 0,
                        has_password: r.get(7)?,
                        created_at: r.get(8)?,
                        updated_at: r.get(9)?,
                        last_login_at: r.get(10)?,
                    },
                    r.get::<_, i64>(11)?,
                ))
            })?;
            for item in mapped {
                let (user, device_count) = item?;
                if let Some(q) = &query
                    && !user.username.to_ascii_lowercase().contains(q)
                    && !user.display_name.to_ascii_lowercase().contains(q)
                    && !user.email.to_ascii_lowercase().contains(q)
                {
                    continue;
                }
                let mut p_stmt = conn.prepare(
                    "SELECT provider FROM oauth_identities WHERE user_id = ?1 ORDER BY provider",
                )?;
                let oauth_providers = p_stmt
                    .query_map([&user.id], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                users.push(AdminUserView {
                    user,
                    device_count,
                    oauth_providers,
                });
            }
            Ok(users)
        })
        .await
    }

    pub async fn admin_create_user(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
        email: Option<String>,
        role: Option<String>,
    ) -> StoreResult<UserRecord> {
        self.admin_create_user_with_verified(username, password, display_name, email, role, None)
            .await
    }

    pub async fn admin_create_user_with_verified(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
        email: Option<String>,
        role: Option<String>,
        email_verified: Option<bool>,
    ) -> StoreResult<UserRecord> {
        let username = username.trim().to_string();
        validate_username(&username)
            .map_err(|m| StoreError::BadRequest("invalid_username", m.into()))?;
        validate_password(&password)
            .map_err(|m| StoreError::BadRequest("invalid_password", m.into()))?;
        let role = normalize_role(role.as_deref().unwrap_or("user"))?;
        let display_name = display_name
            .unwrap_or_default()
            .trim()
            .chars()
            .take(64)
            .collect::<String>();
        let email = validate_and_normalize_optional_email(email)?;
        let email_verified = if email.is_empty() {
            false
        } else {
            email_verified.unwrap_or(false)
        };
        let hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|e| StoreError::Internal(e.into()))??;

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !email.is_empty() && email_in_use(&tx, &email, None)? {
                return Err(StoreError::Conflict(
                    "email_taken",
                    "email address is already registered".into(),
                ));
            }
            let user = insert_user(
                &tx,
                &username,
                &display_name,
                &email,
                email_verified,
                Some(&hash),
                role,
                false,
            )?;
            tx.commit()?;
            Ok(user)
        })
        .await
    }

    pub async fn admin_update_user(
        &self,
        user_id: String,
        role: Option<String>,
        disabled: Option<bool>,
        display_name: Option<String>,
        email: Option<String>,
        password: Option<String>,
        email_verified: Option<bool>,
    ) -> StoreResult<(UserRecord, bool /* disabled_now */)> {
        let next_role = role
            .as_deref()
            .map(normalize_role)
            .transpose()?
            .map(str::to_string);
        let next_email = email
            .map(|e| validate_and_normalize_optional_email(Some(e)))
            .transpose()?;
        let new_hash = match password.filter(|p| !p.is_empty()) {
            Some(p) => {
                validate_password(&p)
                    .map_err(|m| StoreError::BadRequest("invalid_password", m.into()))?;
                Some(
                    tokio::task::spawn_blocking(move || hash_password(&p))
                        .await
                        .map_err(|e| StoreError::Internal(e.into()))??,
                )
            }
            None => None,
        };

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur = get_user_by_id(&tx, &user_id)?
                .ok_or_else(|| StoreError::NotFound("user_not_found", "user not found".into()))?;
            let final_role = next_role.unwrap_or_else(|| cur.role.clone());
            let final_disabled = disabled.unwrap_or(cur.disabled);
            let final_dn = display_name
                .map(|s| s.trim().chars().take(64).collect())
                .unwrap_or_else(|| cur.display_name.clone());
            let final_email = match next_email {
                Some(em) => {
                    if !em.is_empty() && email_in_use(&tx, &em, Some(&user_id))? {
                        return Err(StoreError::Conflict(
                            "email_taken",
                            "email address is already registered".into(),
                        ));
                    }
                    em
                }
                None => cur.email.clone(),
            };
            let final_email_verified = if final_email.is_empty() {
                false
            } else if let Some(ev) = email_verified {
                ev
            } else if final_email.eq_ignore_ascii_case(&cur.email) {
                cur.email_verified
            } else {
                false
            };

            let was_enabled_admin = cur.role == "admin" && !cur.disabled;
            let still_enabled_admin = final_role == "admin" && !final_disabled;
            if was_enabled_admin && !still_enabled_admin {
                let other_admins = other_enabled_admins(&tx, &user_id)?;
                if other_admins == 0 {
                    return Err(StoreError::Conflict(
                        "last_admin",
                        "cannot disable or demote the last enabled administrator".into(),
                    ));
                }
            }

            let now = now_secs();
            tx.execute(
                "UPDATE users SET role = ?1, disabled = ?2, display_name = ?3, email = ?4, email_verified = ?5, updated_at = ?6 WHERE id = ?7",
                params![
                    final_role,
                    i64::from(final_disabled),
                    final_dn,
                    final_email,
                    i64::from(final_email_verified),
                    now,
                    &user_id
                ],
            )?;
            if let Some(h) = new_hash {
                tx.execute(
                    "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
                    params![h, now, &user_id],
                )?;
            }
            if final_disabled {
                tx.execute("DELETE FROM user_sessions WHERE user_id = ?1", [&user_id])?;
            }
            let updated = get_user_by_id(&tx, &user_id)?.expect("user exists");
            tx.commit()?;
            Ok((updated, final_disabled && !cur.disabled))
        })
        .await
    }

    pub async fn admin_delete_user(&self, user_id: &str) -> StoreResult<Vec<String>> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur = get_user_by_id(&tx, &user_id)?
                .ok_or_else(|| StoreError::NotFound("user_not_found", "user not found".into()))?;
            if cur.role == "admin" && !cur.disabled && other_enabled_admins(&tx, &user_id)? == 0 {
                return Err(StoreError::Conflict(
                    "last_admin",
                    "cannot delete the last enabled administrator".into(),
                ));
            }
            let mut stmt = tx.prepare("SELECT id FROM account_devices WHERE user_id = ?1")?;
            let device_ids = stmt
                .query_map([&user_id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            drop(stmt);
            tx.execute("DELETE FROM users WHERE id = ?1", [&user_id])?;
            tx.commit()?;
            Ok(device_ids)
        })
        .await
    }

    // ───────────────────────────── Bound Devices ─────────────────────────────

    pub async fn bind_device(
        &self,
        p: BindDeviceParams,
    ) -> StoreResult<(String, OwnedDeviceRecord)> {
        let raw_token = generate_device_token();
        let token_hash = hash_token(&raw_token);
        let id = Uuid::new_v4().to_string();
        let now = now_secs();
        let prefs_json = validate_prefs_json(p.prefs)?.unwrap_or_else(|| "{}".into());

        let record = self
            .db_task(move |conn| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if let Some(gid) = &p.group_id {
                    let exists: Option<String> = tx
                        .query_row(
                            "SELECT id FROM device_groups WHERE id = ?1 AND user_id = ?2",
                            params![gid, &p.user_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if exists.is_none() {
                        return Err(StoreError::NotFound(
                            "group_not_found",
                            "device group not found".into(),
                        ));
                    }
                }
                let hostname: String = p.hostname.trim().chars().take(64).collect();
                let os: String = p.os.trim().chars().take(64).collect();
                let alias: String = p
                    .alias
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(hostname.as_str())
                    .chars()
                    .take(64)
                    .collect();
                let host_key: String = p
                    .host_key
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(128)
                    .collect();
                let code = p.code.unwrap_or(0) as i64;
                let pref_node = p
                    .preferred_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if let Some(nid) = &pref_node {
                    ensure_relay_node_exists(&tx, nid)?;
                }
                tx.execute(
                    "INSERT INTO account_devices
                     (id, user_id, group_id, device_token_hash, code, hostname, os, alias, host_key, prefs_json, preferred_node_id, created_at, last_seen_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        &id,
                        &p.user_id,
                        &p.group_id,
                        token_hash,
                        code,
                        hostname,
                        os,
                        alias,
                        host_key,
                        prefs_json,
                        pref_node,
                        now,
                        now
                    ],
                )?;
                let rec = get_owned_device(&tx, &id)?.expect("device inserted");
                tx.commit()?;
                Ok(rec)
            })
            .await?;

        Ok((raw_token, record))
    }

    pub async fn verify_device_token(
        &self,
        raw_token: &str,
    ) -> StoreResult<Option<VerifiedDevice>> {
        if !raw_token.starts_with("ahd_") {
            return Ok(None);
        }
        let token_hash = hash_token(raw_token);
        self.db_task(move |conn| {
            let row: Option<(String, String, String, Option<String>, i64)> = conn
                .query_row(
                    "SELECT d.id, u.id, u.username, d.preferred_node_id, u.disabled
                     FROM account_devices d
                     JOIN users u ON u.id = d.user_id
                     WHERE d.device_token_hash = ?1",
                    [&token_hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            Ok(row.and_then(
                |(device_id, user_id, username, preferred_node_id, disabled)| {
                    (disabled == 0).then_some(VerifiedDevice {
                        device_id,
                        user_id,
                        username,
                        preferred_node_id,
                    })
                },
            ))
        })
        .await
    }

    pub async fn record_device_registered(
        &self,
        device_id: &str,
        code: u32,
        hostname: String,
        os: String,
        host_key: Option<String>,
    ) -> StoreResult<()> {
        let device_id = device_id.to_string();
        let hostname: String = hostname.trim().chars().take(64).collect();
        let os: String = os.trim().chars().take(64).collect();
        let host_key = host_key.filter(|s| !s.is_empty());
        let now = now_secs();
        self.db_task(move |conn| {
            if let Some(hk) = host_key {
                conn.execute(
                    "UPDATE account_devices
                     SET code = ?1, hostname = CASE WHEN ?2 != '' THEN ?2 ELSE hostname END,
                         os = CASE WHEN ?3 != '' THEN ?3 ELSE os END, host_key = ?4, last_seen_at = ?5
                     WHERE id = ?6",
                    params![code as i64, hostname, os, hk, now, device_id],
                )?;
            } else {
                conn.execute(
                    "UPDATE account_devices
                     SET code = ?1, hostname = CASE WHEN ?2 != '' THEN ?2 ELSE hostname END,
                         os = CASE WHEN ?3 != '' THEN ?3 ELSE os END, last_seen_at = ?4
                     WHERE id = ?5",
                    params![code as i64, hostname, os, now, device_id],
                )?;
            }
            Ok(())
        })
        .await
    }

    pub async fn touch_device_seen(&self, device_id: &str) -> StoreResult<()> {
        let device_id = device_id.to_string();
        let now = now_secs();
        self.db_task(move |conn| {
            conn.execute(
                "UPDATE account_devices SET last_seen_at = ?1 WHERE id = ?2",
                params![now, device_id],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn is_code_owned_by(&self, user_id: &str, code: u32) -> StoreResult<bool> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| {
            let found: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM account_devices WHERE user_id = ?1 AND code = ?2 LIMIT 1",
                    params![user_id, code as i64],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(found.is_some())
        })
        .await
    }

    pub async fn list_owned_devices(&self, user_id: &str) -> StoreResult<Vec<OwnedDeviceRecord>> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT d.id, d.user_id, u.username, d.group_id, d.code, d.hostname, d.os,
                        d.alias, d.host_key, d.prefs_json, d.preferred_node_id, d.created_at, d.last_seen_at
                 FROM account_devices d
                 JOIN users u ON u.id = d.user_id
                 WHERE d.user_id = ?1
                 ORDER BY d.created_at ASC",
            )?;
            let rows = stmt
                .query_map([&user_id], map_owned_device)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn list_all_bound_devices(&self) -> StoreResult<Vec<OwnedDeviceRecord>> {
        self.db_task(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.id, d.user_id, u.username, d.group_id, d.code, d.hostname, d.os,
                        d.alias, d.host_key, d.prefs_json, d.preferred_node_id, d.created_at, d.last_seen_at
                 FROM account_devices d
                 JOIN users u ON u.id = d.user_id
                 ORDER BY d.last_seen_at DESC",
            )?;
            let rows = stmt
                .query_map([], map_owned_device)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn update_owned_device(
        &self,
        user_id: &str,
        device_id: &str,
        alias: Option<String>,
        group_id: Option<Option<String>>,
        prefs: Option<serde_json::Value>,
        preferred_node_id: Option<Option<String>>,
    ) -> StoreResult<OwnedDeviceRecord> {
        let user_id = user_id.to_string();
        let device_id = device_id.to_string();
        let validated_prefs = validate_prefs_json(prefs)?;
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur = get_owned_device(&tx, &device_id)?
                .filter(|d| d.user_id == user_id)
                .ok_or_else(|| StoreError::NotFound("device_not_found", "device not found".into()))?;
            let final_group = match group_id {
                Some(Some(gid)) => {
                    let ok: Option<String> = tx
                        .query_row(
                            "SELECT id FROM device_groups WHERE id = ?1 AND user_id = ?2",
                            params![&gid, &user_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if ok.is_none() {
                        return Err(StoreError::NotFound(
                            "group_not_found",
                            "device group not found".into(),
                        ));
                    }
                    Some(gid)
                }
                Some(None) => None,
                None => cur.group_id.clone(),
            };
            let final_pref_node = match preferred_node_id {
                Some(Some(nid)) => {
                    let trimmed = nid.trim().to_string();
                    if trimmed.is_empty() {
                        None
                    } else {
                        ensure_relay_node_exists(&tx, &trimmed)?;
                        Some(trimmed)
                    }
                }
                Some(None) => None,
                None => cur.preferred_node_id.clone(),
            };
            let final_alias = alias
                .map(|a| a.trim().chars().take(64).collect())
                .unwrap_or(cur.alias);
            let final_prefs = validated_prefs
                .unwrap_or_else(|| serde_json::to_string(&cur.prefs).unwrap_or_else(|_| "{}".into()));
            tx.execute(
                "UPDATE account_devices SET alias = ?1, group_id = ?2, prefs_json = ?3, preferred_node_id = ?4 WHERE id = ?5",
                params![final_alias, final_group, final_prefs, final_pref_node, &device_id],
            )?;
            let updated = get_owned_device(&tx, &device_id)?.expect("device exists");
            tx.commit()?;
            Ok(updated)
        })
        .await
    }

    pub async fn unbind_device(
        &self,
        owner_user_id: Option<&str>,
        device_id: &str,
    ) -> StoreResult<(String, u32)> {
        let owner = owner_user_id.map(str::to_string);
        let device_id = device_id.to_string();
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row: Option<(String, u32)> = tx
                .query_row(
                    "SELECT user_id, code FROM account_devices WHERE id = ?1",
                    [&device_id],
                    |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u32)),
                )
                .optional()?;
            let Some((uid, code)) = row else {
                return Err(StoreError::NotFound(
                    "device_not_found",
                    "device not found".into(),
                ));
            };
            if let Some(expected) = &owner
                && expected != &uid
            {
                return Err(StoreError::NotFound(
                    "device_not_found",
                    "device not found".into(),
                ));
            }
            tx.execute("DELETE FROM account_devices WHERE id = ?1", [&device_id])?;
            tx.commit()?;
            Ok((uid, code))
        })
        .await
    }

    // ───────────────────────────── Device Groups ─────────────────────────────

    pub async fn list_device_groups(&self, user_id: &str) -> StoreResult<Vec<DeviceGroupRecord>> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, sort_order, created_at
                 FROM device_groups WHERE user_id = ?1
                 ORDER BY sort_order ASC, created_at ASC",
            )?;
            let rows = stmt
                .query_map([&user_id], |r| {
                    Ok(DeviceGroupRecord {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        sort_order: r.get(2)?,
                        created_at: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn create_device_group(
        &self,
        user_id: &str,
        name: String,
        sort_order: Option<i64>,
    ) -> StoreResult<DeviceGroupRecord> {
        let user_id = user_id.to_string();
        let name: String = name.trim().chars().take(48).collect();
        if name.is_empty() {
            return Err(StoreError::BadRequest(
                "invalid_group_name",
                "group name must not be empty".into(),
            ));
        }
        let id = Uuid::new_v4().to_string();
        let now = now_secs();
        let sort_order = sort_order.unwrap_or(0);
        self.db_task(move |conn| {
            let exists: Option<String> = conn
                .query_row(
                    "SELECT id FROM device_groups WHERE user_id = ?1 AND name = ?2",
                    params![&user_id, &name],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_some() {
                return Err(StoreError::Conflict(
                    "group_exists",
                    "a group with this name already exists".into(),
                ));
            }
            conn.execute(
                "INSERT INTO device_groups (id, user_id, name, sort_order, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![&id, &user_id, &name, sort_order, now],
            )?;
            Ok(DeviceGroupRecord {
                id,
                name,
                sort_order,
                created_at: now,
            })
        })
        .await
    }

    pub async fn update_device_group(
        &self,
        user_id: &str,
        group_id: &str,
        name: Option<String>,
        sort_order: Option<i64>,
    ) -> StoreResult<DeviceGroupRecord> {
        let user_id = user_id.to_string();
        let group_id = group_id.to_string();
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur: Option<DeviceGroupRecord> = tx
                .query_row(
                    "SELECT id, name, sort_order, created_at FROM device_groups WHERE id = ?1 AND user_id = ?2",
                    params![&group_id, &user_id],
                    |r| {
                        Ok(DeviceGroupRecord {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            sort_order: r.get(2)?,
                            created_at: r.get(3)?,
                        })
                    },
                )
                .optional()?;
            let Some(cur) = cur else {
                return Err(StoreError::NotFound("group_not_found", "group not found".into()));
            };
            let final_name: String = name
                .map(|n| n.trim().chars().take(48).collect())
                .unwrap_or(cur.name);
            if final_name.is_empty() {
                return Err(StoreError::BadRequest(
                    "invalid_group_name",
                    "group name must not be empty".into(),
                ));
            }
            let final_sort = sort_order.unwrap_or(cur.sort_order);
            let clash: Option<String> = tx
                .query_row(
                    "SELECT id FROM device_groups WHERE user_id = ?1 AND name = ?2 AND id != ?3",
                    params![&user_id, &final_name, &group_id],
                    |r| r.get(0),
                )
                .optional()?;
            if clash.is_some() {
                return Err(StoreError::Conflict(
                    "group_exists",
                    "a group with this name already exists".into(),
                ));
            }
            tx.execute(
                "UPDATE device_groups SET name = ?1, sort_order = ?2 WHERE id = ?3",
                params![&final_name, final_sort, &group_id],
            )?;
            tx.commit()?;
            Ok(DeviceGroupRecord {
                id: cur.id,
                name: final_name,
                sort_order: final_sort,
                created_at: cur.created_at,
            })
        })
        .await
    }

    pub async fn delete_device_group(&self, user_id: &str, group_id: &str) -> StoreResult<bool> {
        let user_id = user_id.to_string();
        let group_id = group_id.to_string();
        self.db_task(move |conn| {
            let n = conn.execute(
                "DELETE FROM device_groups WHERE id = ?1 AND user_id = ?2",
                params![group_id, user_id],
            )?;
            Ok(n > 0)
        })
        .await
    }

    // ───────────────────────────── Saved External Devices ─────────────────────────────

    pub async fn list_saved_devices(&self, user_id: &str) -> StoreResult<Vec<SavedDeviceRecord>> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, preferred_node_id, created_at, updated_at
                 FROM saved_devices WHERE user_id = ?1
                 ORDER BY updated_at DESC",
            )?;
            let rows = stmt
                .query_map([&user_id], map_saved_device)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn upsert_saved_device(
        &self,
        s: SavedDeviceUpsert,
    ) -> StoreResult<SavedDeviceRecord> {
        if !(airhand_proto::CODE_MIN..=airhand_proto::CODE_MAX).contains(&s.code) {
            return Err(StoreError::BadRequest(
                "invalid_code",
                "control code must be 6 digits".into(),
            ));
        }
        let now = now_secs();
        let prefs_json = validate_prefs_json(s.prefs)?;

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(gid) = &s.group_id {
                let ok: Option<String> = tx
                    .query_row(
                        "SELECT id FROM device_groups WHERE id = ?1 AND user_id = ?2",
                        params![gid, &s.user_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if ok.is_none() {
                    return Err(StoreError::NotFound(
                        "group_not_found",
                        "device group not found".into(),
                    ));
                }
            }
            let pref_node = s
                .preferred_node_id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string);
            if let Some(nid) = &pref_node {
                ensure_relay_node_exists(&tx, nid)?;
            }
            let existing: Option<String> = tx
                .query_row(
                    "SELECT id FROM saved_devices WHERE user_id = ?1 AND code = ?2",
                    params![&s.user_id, s.code as i64],
                    |r| r.get(0),
                )
                .optional()?;
            let id = existing.unwrap_or_else(|| Uuid::new_v4().to_string());
            let alias: String = s.alias.trim().chars().take(64).collect();
            let host_name: String = s.host_name.trim().chars().take(64).collect();
            let host_os: String = s.host_os.trim().chars().take(64).collect();
            let host_key: String = s.host_key.trim().chars().take(128).collect();
            tx.execute(
                "INSERT INTO saved_devices (id, user_id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, preferred_node_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, COALESCE(?10, '{}'), ?11, ?12, ?13)
                 ON CONFLICT(user_id, code) DO UPDATE SET
                    group_id = excluded.group_id,
                    alias = CASE WHEN excluded.alias != '' THEN excluded.alias ELSE saved_devices.alias END,
                    host_name = CASE WHEN excluded.host_name != '' THEN excluded.host_name ELSE saved_devices.host_name END,
                    host_os = CASE WHEN excluded.host_os != '' THEN excluded.host_os ELSE saved_devices.host_os END,
                    host_key = CASE WHEN excluded.host_key != '' THEN excluded.host_key ELSE saved_devices.host_key END,
                    resume_token = COALESCE(excluded.resume_token, saved_devices.resume_token),
                    prefs_json = COALESCE(?10, saved_devices.prefs_json),
                    preferred_node_id = COALESCE(excluded.preferred_node_id, saved_devices.preferred_node_id),
                    updated_at = excluded.updated_at",
                params![
                    &id,
                    &s.user_id,
                    &s.group_id,
                    s.code as i64,
                    alias,
                    host_name,
                    host_os,
                    host_key,
                    s.resume_token,
                    prefs_json,
                    pref_node,
                    now,
                    now
                ],
            )?;
            let rec = tx.query_row(
                "SELECT id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, preferred_node_id, created_at, updated_at
                 FROM saved_devices WHERE id = ?1",
                [&id],
                map_saved_device,
            )?;
            tx.commit()?;
            Ok(rec)
        })
        .await
    }

    pub async fn update_saved_device(
        &self,
        user_id: &str,
        saved_id: &str,
        alias: Option<String>,
        group_id: Option<Option<String>>,
        prefs: Option<serde_json::Value>,
        preferred_node_id: Option<Option<String>>,
    ) -> StoreResult<SavedDeviceRecord> {
        let user_id = user_id.to_string();
        let saved_id = saved_id.to_string();
        let validated_prefs = validate_prefs_json(prefs)?;
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur: Option<SavedDeviceRecord> = tx
                .query_row(
                    "SELECT id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, preferred_node_id, created_at, updated_at
                     FROM saved_devices WHERE id = ?1 AND user_id = ?2",
                    params![&saved_id, &user_id],
                    map_saved_device,
                )
                .optional()?;
            let Some(cur) = cur else {
                return Err(StoreError::NotFound("device_not_found", "saved device not found".into()));
            };
            let final_group = match group_id {
                Some(Some(gid)) => {
                    let ok: Option<String> = tx
                        .query_row(
                            "SELECT id FROM device_groups WHERE id = ?1 AND user_id = ?2",
                            params![&gid, &user_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if ok.is_none() {
                        return Err(StoreError::NotFound(
                            "group_not_found",
                            "device group not found".into(),
                        ));
                    }
                    Some(gid)
                }
                Some(None) => None,
                None => cur.group_id.clone(),
            };
            let final_pref_node = match preferred_node_id {
                Some(Some(nid)) => {
                    let trimmed = nid.trim().to_string();
                    if trimmed.is_empty() {
                        None
                    } else {
                        ensure_relay_node_exists(&tx, &trimmed)?;
                        Some(trimmed)
                    }
                }
                Some(None) => None,
                None => cur.preferred_node_id.clone(),
            };
            let final_alias = alias
                .map(|a| a.trim().chars().take(64).collect())
                .unwrap_or(cur.alias);
            let final_prefs = validated_prefs
                .unwrap_or_else(|| serde_json::to_string(&cur.prefs).unwrap_or_else(|_| "{}".into()));
            let now = now_secs();
            tx.execute(
                "UPDATE saved_devices SET alias = ?1, group_id = ?2, prefs_json = ?3, preferred_node_id = ?4, updated_at = ?5 WHERE id = ?6",
                params![final_alias, final_group, final_prefs, final_pref_node, now, &saved_id],
            )?;
            let updated = tx.query_row(
                "SELECT id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, preferred_node_id, created_at, updated_at
                 FROM saved_devices WHERE id = ?1",
                [&saved_id],
                map_saved_device,
            )?;
            tx.commit()?;
            Ok(updated)
        })
        .await
    }

    pub async fn delete_saved_device(&self, user_id: &str, saved_id: &str) -> StoreResult<bool> {
        let user_id = user_id.to_string();
        let saved_id = saved_id.to_string();
        self.db_task(move |conn| {
            let n = conn.execute(
                "DELETE FROM saved_devices WHERE id = ?1 AND user_id = ?2",
                params![saved_id, user_id],
            )?;
            Ok(n > 0)
        })
        .await
    }

    // ───────────────────────────── Settings, Audit & Connection Logs ─────────────────────────────

    pub async fn save_settings(&self, next: Settings) -> StoreResult<()> {
        let pairs = next.to_db_pairs()?;
        let now = now_secs();
        let next_clone = next.clone();
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for (k, v) in pairs {
                tx.execute(
                    "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                    params![k, v, now],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
        self.settings.replace(next_clone);
        Ok(())
    }

    pub async fn write_audit(
        &self,
        actor_user_id: Option<String>,
        actor_username: String,
        action: String,
        target: String,
        ip: String,
        detail: String,
    ) -> StoreResult<()> {
        let now = now_secs();
        self.db_task(move |conn| {
            conn.execute(
                "INSERT INTO audit_logs (created_at, actor_user_id, actor_username, action, target, ip, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![now, actor_user_id, actor_username, action, target, ip, detail],
            )?;
            Ok(())
        })
        .await
    }

    #[allow(dead_code)]
    pub async fn list_audit_logs(
        &self,
        limit: usize,
        offset: usize,
    ) -> StoreResult<Vec<AuditLogEntry>> {
        let limit = limit.clamp(1, 200) as i64;
        let offset = offset as i64;
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, created_at, actor_user_id, actor_username, action, target, ip, detail
                 FROM audit_logs ORDER BY id DESC LIMIT ?1 OFFSET ?2",
            )?;
            let rows = stmt
                .query_map(params![limit, offset], |r| {
                    Ok(AuditLogEntry {
                        id: r.get(0)?,
                        created_at: r.get(1)?,
                        actor_user_id: r.get(2)?,
                        actor_username: r.get(3)?,
                        action: r.get(4)?,
                        target: r.get(5)?,
                        ip: r.get(6)?,
                        detail: r.get(7)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn log_connection_start(&self, entry: NewConnectionLog) -> StoreResult<i64> {
        self.db_task(move |conn| {
            conn.execute(
                "INSERT INTO connection_logs
                 (session_id, host_code, host_device_id, host_user_id, host_name,
                  controller_user_id, controller_name, controller_ip, same_account, guest_throttled,
                  relay_node_id, relay_node_name, started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    entry.session_id,
                    entry.host_code as i64,
                    entry.host_device_id,
                    entry.host_user_id,
                    entry.host_name,
                    entry.controller_user_id,
                    entry.controller_name,
                    entry.controller_ip,
                    i64::from(entry.same_account),
                    i64::from(entry.guest_throttled),
                    entry.relay_node_id,
                    entry.relay_node_name,
                    entry.started_at
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })
        .await
    }

    pub async fn update_connection_log_node(
        &self,
        session_id: String,
        relay_node_id: Option<String>,
        relay_node_name: String,
    ) -> StoreResult<()> {
        self.db_task(move |conn| {
            conn.execute(
                "UPDATE connection_logs SET relay_node_id = ?1, relay_node_name = ?2 WHERE session_id = ?3",
                params![relay_node_id, relay_node_name, session_id],
            )?;
            Ok(())
        })
        .await
    }

    #[allow(dead_code)]
    pub async fn log_connection_end(
        &self,
        session_id: String,
        relay_bytes: u64,
        file_bytes: u64,
        end_reason: String,
    ) -> StoreResult<()> {
        self.log_connection_end_with_node(
            session_id,
            relay_bytes,
            file_bytes,
            end_reason,
            None,
            None,
        )
        .await
    }

    pub async fn log_connection_end_with_node(
        &self,
        session_id: String,
        relay_bytes: u64,
        file_bytes: u64,
        end_reason: String,
        relay_node_id: Option<String>,
        relay_node_name: Option<String>,
    ) -> StoreResult<()> {
        let now = now_secs();
        self.db_task(move |conn| {
            let n = conn.execute(
                "UPDATE connection_logs
                 SET ended_at = ?1, relay_bytes = ?2, file_bytes = ?3, end_reason = ?4,
                     relay_node_id = COALESCE(?5, relay_node_id),
                     relay_node_name = COALESCE(?6, relay_node_name)
                 WHERE session_id = ?7 AND ended_at IS NULL",
                params![
                    now,
                    relay_bytes as i64,
                    file_bytes as i64,
                    end_reason,
                    relay_node_id,
                    relay_node_name,
                    session_id
                ],
            )?;
            // 管理员先发 KickSession 关闭中心会话后，边缘 SessionEnded 稍后送达精确总流量时允许补刷新字节统计。
            if n == 0 {
                conn.execute(
                    "UPDATE connection_logs
                     SET relay_bytes = MAX(relay_bytes, ?1),
                         file_bytes = MAX(file_bytes, ?2),
                         relay_node_id = COALESCE(?3, relay_node_id),
                         relay_node_name = CASE WHEN ?4 IS NOT NULL AND ?4 != '' THEN ?4 ELSE relay_node_name END
                     WHERE session_id = ?5",
                    params![
                        relay_bytes as i64,
                        file_bytes as i64,
                        relay_node_id,
                        relay_node_name,
                        session_id
                    ],
                )?;
            }
            Ok(())
        })
        .await
    }

    pub async fn list_connection_logs(
        &self,
        limit: usize,
        offset: usize,
    ) -> StoreResult<Vec<ConnectionLogEntry>> {
        let limit = limit.clamp(1, 200) as i64;
        let offset = offset as i64;
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, session_id, host_code, host_device_id, host_user_id, host_name,
                        controller_user_id, controller_name, controller_ip, same_account, guest_throttled,
                        relay_node_id, relay_node_name,
                        started_at, ended_at, relay_bytes, file_bytes, end_reason
                 FROM connection_logs ORDER BY id DESC LIMIT ?1 OFFSET ?2",
            )?;
            let rows = stmt
                .query_map(params![limit, offset], map_connection_log)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn list_user_connection_logs(
        &self,
        user_id: &str,
        limit: usize,
        offset: usize,
    ) -> StoreResult<Vec<ConnectionLogEntry>> {
        let user_id = user_id.to_string();
        let limit = limit.clamp(1, 200) as i64;
        let offset = offset as i64;
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, session_id, host_code, host_device_id, host_user_id, host_name,
                        controller_user_id, controller_name, controller_ip, same_account, guest_throttled,
                        relay_node_id, relay_node_name,
                        started_at, ended_at, relay_bytes, file_bytes, end_reason
                 FROM connection_logs
                 WHERE host_user_id = ?1 OR controller_user_id = ?1
                 ORDER BY id DESC LIMIT ?2 OFFSET ?3",
            )?;
            let rows = stmt
                .query_map(params![user_id, limit, offset], map_connection_log)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn user_count(&self) -> StoreResult<i64> {
        self.db_task(|conn| {
            let n: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
            Ok(n)
        })
        .await
    }

    pub async fn user_exists(&self, user_id: &str) -> StoreResult<bool> {
        let user_id = user_id.to_string();
        self.db_task(move |conn| {
            let found: Option<String> = conn
                .query_row("SELECT id FROM users WHERE id = ?1", [&user_id], |r| {
                    r.get(0)
                })
                .optional()?;
            Ok(found.is_some())
        })
        .await
    }

    pub async fn list_users_filtered(
        &self,
        filter: UserFilter,
    ) -> StoreResult<(Vec<AdminUserView>, usize)> {
        self.db_task(move |conn| {
            let mut clauses = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();

            if let Some(q) = filter.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let pat = like_pattern(q);
                let idx1 = bind.len() + 1;
                let idx2 = bind.len() + 2;
                let idx3 = bind.len() + 3;
                clauses.push(format!(
                    "(LOWER(u.username) LIKE ?{idx1} ESCAPE '\\' \
                     OR LOWER(u.display_name) LIKE ?{idx2} ESCAPE '\\' \
                     OR LOWER(u.email) LIKE ?{idx3} ESCAPE '\\')"
                ));
                bind.push(pat.clone().into());
                bind.push(pat.clone().into());
                bind.push(pat.into());
            }
            if let Some(role) = filter
                .role
                .as_deref()
                .map(str::trim)
                .filter(|s| matches!(*s, "admin" | "user"))
            {
                let idx = bind.len() + 1;
                clauses.push(format!("u.role = ?{idx}"));
                bind.push(role.to_string().into());
            }
            if let Some(status) = filter.status.as_deref().map(str::trim) {
                match status {
                    "active" => clauses.push("u.disabled = 0".to_string()),
                    "disabled" => clauses.push("u.disabled != 0".to_string()),
                    _ => {}
                }
            }

            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", clauses.join(" AND "))
            };

            let count_sql = format!("SELECT COUNT(*) FROM users u {where_sql}");
            let total: i64 =
                conn.query_row(&count_sql, rusqlite::params_from_iter(bind.iter()), |r| {
                    r.get(0)
                })?;

            let mut sql = format!(
                "SELECT u.id, u.username, u.display_name, u.email, u.email_verified, u.role, u.disabled,
                        u.password_hash IS NOT NULL, u.created_at, u.updated_at, u.last_login_at,
                        (SELECT COUNT(*) FROM account_devices d WHERE d.user_id = u.id) AS device_count
                 FROM users u
                 {where_sql}
                 ORDER BY u.created_at ASC"
            );
            if let Some(limit) = filter.limit {
                let lim_idx = bind.len() + 1;
                let off_idx = bind.len() + 2;
                sql.push_str(&format!(" LIMIT ?{lim_idx} OFFSET ?{off_idx}"));
                bind.push((limit.clamp(1, 200) as i64).into());
                bind.push((filter.offset as i64).into());
            }

            let mut stmt = conn.prepare(&sql)?;
            let mapped = stmt.query_map(rusqlite::params_from_iter(bind.iter()), |r| {
                Ok((
                    UserRecord {
                        id: r.get(0)?,
                        username: r.get(1)?,
                        display_name: r.get(2)?,
                        email: r.get(3)?,
                        email_verified: r.get::<_, i64>(4)? != 0,
                        role: r.get(5)?,
                        disabled: r.get::<_, i64>(6)? != 0,
                        has_password: r.get(7)?,
                        created_at: r.get(8)?,
                        updated_at: r.get(9)?,
                        last_login_at: r.get(10)?,
                    },
                    r.get::<_, i64>(11)?,
                ))
            })?;

            let mut p_stmt = conn.prepare(
                "SELECT provider FROM oauth_identities WHERE user_id = ?1 ORDER BY provider",
            )?;
            let mut users = Vec::new();
            for item in mapped {
                let (user, device_count) = item?;
                let oauth_providers = p_stmt
                    .query_map([&user.id], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                users.push(AdminUserView {
                    user,
                    device_count,
                    oauth_providers,
                });
            }
            Ok((users, total.max(0) as usize))
        })
        .await
    }

    pub async fn get_user_detail(
        &self,
        user_id: &str,
        viewer_session_id: &str,
    ) -> StoreResult<UserDetailData> {
        let user_id = user_id.to_string();
        let viewer_session_id = viewer_session_id.to_string();
        let now = now_secs();
        self.db_task(move |conn| {
            let user = get_user_by_id(conn, &user_id)?
                .ok_or_else(|| StoreError::NotFound("user_not_found", "user not found".into()))?;
            let device_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM account_devices WHERE user_id = ?1",
                [&user.id],
                |r| r.get(0),
            )?;
            let mut p_stmt = conn.prepare(
                "SELECT provider FROM oauth_identities WHERE user_id = ?1 ORDER BY provider",
            )?;
            let oauth_providers = p_stmt
                .query_map([&user.id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;

            let mut dev_stmt = conn.prepare(
                "SELECT d.id, d.user_id, u.username, d.group_id, d.code, d.hostname, d.os,
                        d.alias, d.host_key, d.prefs_json, d.preferred_node_id, d.created_at, d.last_seen_at
                 FROM account_devices d
                 JOIN users u ON u.id = d.user_id
                 WHERE d.user_id = ?1
                 ORDER BY d.last_seen_at DESC
                 LIMIT 20",
            )?;
            let bound_devices = dev_stmt
                .query_map([&user.id], map_owned_device)?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut sess_stmt = conn.prepare(
                "SELECT id, client_type, client_name, ip, created_at, last_used_at, expires_at
                 FROM user_sessions
                 WHERE user_id = ?1 AND expires_at > ?2
                 ORDER BY last_used_at DESC
                 LIMIT 20",
            )?;
            let sessions = sess_stmt
                .query_map(params![&user.id, now], |r| {
                    let id: String = r.get(0)?;
                    Ok(UserSessionView {
                        is_current: id == viewer_session_id,
                        id,
                        client_type: r.get(1)?,
                        client_name: r.get(2)?,
                        ip: r.get(3)?,
                        created_at: r.get(4)?,
                        last_used_at: r.get(5)?,
                        expires_at: r.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut oa_stmt = conn.prepare(
                "SELECT id, provider, provider_uid, provider_username, provider_email, avatar_url, created_at
                 FROM oauth_identities
                 WHERE user_id = ?1
                 ORDER BY created_at DESC
                 LIMIT 20",
            )?;
            let oauth_identities = oa_stmt
                .query_map([&user.id], |r| {
                    Ok(OAuthIdentityView {
                        id: r.get(0)?,
                        provider: r.get(1)?,
                        provider_uid: r.get(2)?,
                        provider_username: r.get(3)?,
                        provider_email: r.get(4)?,
                        avatar_url: r.get(5)?,
                        created_at: r.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut conn_stmt = conn.prepare(
                "SELECT id, session_id, host_code, host_device_id, host_user_id, host_name,
                        controller_user_id, controller_name, controller_ip, same_account, guest_throttled,
                        relay_node_id, relay_node_name, started_at, ended_at, relay_bytes, file_bytes, end_reason
                 FROM connection_logs
                 WHERE host_user_id = ?1 OR controller_user_id = ?1
                 ORDER BY id DESC
                 LIMIT 20",
            )?;
            let recent_connections = conn_stmt
                .query_map([&user.id], map_connection_log)?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut aud_stmt = conn.prepare(
                "SELECT id, created_at, actor_user_id, actor_username, action, target, ip, detail
                 FROM audit_logs
                 WHERE actor_user_id = ?1 OR target = ?1 OR actor_username = ?2
                 ORDER BY id DESC
                 LIMIT 20",
            )?;
            let recent_audits = aud_stmt
                .query_map(params![&user.id, &user.username], |r| {
                    Ok(AuditLogEntry {
                        id: r.get(0)?,
                        created_at: r.get(1)?,
                        actor_user_id: r.get(2)?,
                        actor_username: r.get(3)?,
                        action: r.get(4)?,
                        target: r.get(5)?,
                        ip: r.get(6)?,
                        detail: r.get(7)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            Ok(UserDetailData {
                user: AdminUserView {
                    user,
                    device_count,
                    oauth_providers,
                },
                bound_devices,
                sessions,
                oauth_identities,
                recent_connections,
                recent_audits,
            })
        })
        .await
    }

    pub async fn admin_batch_users(
        &self,
        actor_user_id: &str,
        ids: Vec<String>,
        action: BatchUsersAction,
    ) -> StoreResult<BatchUsersResult> {
        let actor_user_id = actor_user_id.to_string();
        let mut unique_ids = Vec::new();
        for id in ids {
            let id = id.trim().to_string();
            if !id.is_empty() && !unique_ids.contains(&id) {
                unique_ids.push(id);
            }
        }
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let now = now_secs();
            let mut affected = 0usize;
            let mut skipped = 0usize;
            let mut affected_ids = Vec::new();

            for id in unique_ids {
                let Some(cur) = get_user_by_id(&tx, &id)? else {
                    skipped += 1;
                    continue;
                };
                match action {
                    BatchUsersAction::Disable => {
                        if id == actor_user_id || cur.disabled {
                            skipped += 1;
                            continue;
                        }
                        if cur.role == "admin" && other_enabled_admins(&tx, &id)? == 0 {
                            skipped += 1;
                            continue;
                        }
                        tx.execute(
                            "UPDATE users SET disabled = 1, updated_at = ?1 WHERE id = ?2",
                            params![now, &id],
                        )?;
                        tx.execute("DELETE FROM user_sessions WHERE user_id = ?1", [&id])?;
                        affected += 1;
                        affected_ids.push(id);
                    }
                    BatchUsersAction::Enable => {
                        if !cur.disabled {
                            skipped += 1;
                            continue;
                        }
                        tx.execute(
                            "UPDATE users SET disabled = 0, updated_at = ?1 WHERE id = ?2",
                            params![now, &id],
                        )?;
                        affected += 1;
                        affected_ids.push(id);
                    }
                    BatchUsersAction::RevokeSessions => {
                        tx.execute("DELETE FROM user_sessions WHERE user_id = ?1", [&id])?;
                        affected += 1;
                        affected_ids.push(id);
                    }
                }
            }
            tx.commit()?;
            Ok(BatchUsersResult {
                affected,
                skipped,
                affected_ids,
            })
        })
        .await
    }

    pub async fn get_owned_device_by_code(
        &self,
        code: u32,
    ) -> StoreResult<Option<OwnedDeviceRecord>> {
        self.db_task(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT d.id, d.user_id, u.username, d.group_id, d.code, d.hostname, d.os,
                            d.alias, d.host_key, d.prefs_json, d.preferred_node_id, d.created_at, d.last_seen_at
                     FROM account_devices d
                     JOIN users u ON u.id = d.user_id
                     WHERE d.code = ?1
                     ORDER BY d.last_seen_at DESC
                     LIMIT 1",
                    [code as i64],
                    map_owned_device,
                )
                .optional()?)
        })
        .await
    }

    pub async fn list_host_connection_logs(
        &self,
        code: u32,
        limit: usize,
    ) -> StoreResult<Vec<ConnectionLogEntry>> {
        let limit = limit.clamp(1, 200) as i64;
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, session_id, host_code, host_device_id, host_user_id, host_name,
                        controller_user_id, controller_name, controller_ip, same_account, guest_throttled,
                        relay_node_id, relay_node_name, started_at, ended_at, relay_bytes, file_bytes, end_reason
                 FROM connection_logs
                 WHERE host_code = ?1
                 ORDER BY id DESC
                 LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(params![code as i64, limit], map_connection_log)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn list_audit_logs_filtered(
        &self,
        filter: AuditLogFilter,
    ) -> StoreResult<(Vec<AuditLogEntry>, usize)> {
        let limit = filter.limit.clamp(1, 50_000) as i64;
        let offset = filter.offset as i64;
        self.db_task(move |conn| {
            let mut clauses = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();

            if let Some(q) = filter
                .query
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let pat = like_pattern(q);
                let i1 = bind.len() + 1;
                let i2 = bind.len() + 2;
                let i3 = bind.len() + 3;
                let i4 = bind.len() + 4;
                let i5 = bind.len() + 5;
                clauses.push(format!(
                    "(LOWER(actor_username) LIKE ?{i1} ESCAPE '\\' \
                     OR LOWER(action) LIKE ?{i2} ESCAPE '\\' \
                     OR LOWER(target) LIKE ?{i3} ESCAPE '\\' \
                     OR LOWER(ip) LIKE ?{i4} ESCAPE '\\' \
                     OR LOWER(detail) LIKE ?{i5} ESCAPE '\\')"
                ));
                for _ in 0..5 {
                    bind.push(pat.clone().into());
                }
            }
            if let Some(actor) = filter
                .actor
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let idx = bind.len() + 1;
                clauses.push(format!("LOWER(actor_username) LIKE ?{idx} ESCAPE '\\'"));
                bind.push(like_pattern(actor).into());
            }
            if let Some(action) = filter
                .action
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let idx = bind.len() + 1;
                clauses.push(format!("action = ?{idx}"));
                bind.push(action.to_string().into());
            }
            if let Some(ip) = filter
                .ip
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let idx = bind.len() + 1;
                clauses.push(format!("LOWER(ip) LIKE ?{idx} ESCAPE '\\'"));
                bind.push(like_pattern(ip).into());
            }
            if let Some(from_ts) = filter.from_ts {
                let idx = bind.len() + 1;
                clauses.push(format!("created_at >= ?{idx}"));
                bind.push(from_ts.into());
            }
            if let Some(to_ts) = filter.to_ts {
                let idx = bind.len() + 1;
                clauses.push(format!("created_at <= ?{idx}"));
                bind.push(to_ts.into());
            }

            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", clauses.join(" AND "))
            };

            let count_sql = format!("SELECT COUNT(*) FROM audit_logs {where_sql}");
            let total: i64 =
                conn.query_row(&count_sql, rusqlite::params_from_iter(bind.iter()), |r| {
                    r.get(0)
                })?;

            let lim_idx = bind.len() + 1;
            let off_idx = bind.len() + 2;
            bind.push(limit.into());
            bind.push(offset.into());

            let sql = format!(
                "SELECT id, created_at, actor_user_id, actor_username, action, target, ip, detail
                 FROM audit_logs
                 {where_sql}
                 ORDER BY id DESC
                 LIMIT ?{lim_idx} OFFSET ?{off_idx}"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(bind.iter()), |r| {
                    Ok(AuditLogEntry {
                        id: r.get(0)?,
                        created_at: r.get(1)?,
                        actor_user_id: r.get(2)?,
                        actor_username: r.get(3)?,
                        action: r.get(4)?,
                        target: r.get(5)?,
                        ip: r.get(6)?,
                        detail: r.get(7)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((rows, total.max(0) as usize))
        })
        .await
    }

    pub async fn list_connection_logs_filtered(
        &self,
        filter: ConnectionLogFilter,
    ) -> StoreResult<(Vec<ConnectionLogEntry>, usize)> {
        let limit = filter.limit.clamp(1, 50_000) as i64;
        let offset = filter.offset as i64;
        self.db_task(move |conn| {
            let mut clauses = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();

            if let Some(q) = filter.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let pat = like_pattern(q);
                let i1 = bind.len() + 1;
                let i2 = bind.len() + 2;
                let i3 = bind.len() + 3;
                let i4 = bind.len() + 4;
                let i5 = bind.len() + 5;
                let i6 = bind.len() + 6;
                clauses.push(format!(
                    "(CAST(c.host_code AS TEXT) LIKE ?{i1} ESCAPE '\\' \
                     OR LOWER(c.host_name) LIKE ?{i2} ESCAPE '\\' \
                     OR LOWER(c.controller_name) LIKE ?{i3} ESCAPE '\\' \
                     OR LOWER(c.controller_ip) LIKE ?{i4} ESCAPE '\\' \
                     OR LOWER(COALESCE(c.end_reason, '')) LIKE ?{i5} ESCAPE '\\' \
                     OR LOWER(c.session_id) LIKE ?{i6} ESCAPE '\\')"
                ));
                for _ in 0..6 {
                    bind.push(pat.clone().into());
                }
            }
            if let Some(user) = filter.user.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let pat = like_pattern(user);
                let i1 = bind.len() + 1;
                let i2 = bind.len() + 2;
                let i3 = bind.len() + 3;
                let i4 = bind.len() + 4;
                let i5 = bind.len() + 5;
                clauses.push(format!(
                    "(LOWER(COALESCE(hu.username, '')) LIKE ?{i1} ESCAPE '\\' \
                     OR LOWER(COALESCE(cu.username, '')) LIKE ?{i2} ESCAPE '\\' \
                     OR LOWER(c.controller_name) LIKE ?{i3} ESCAPE '\\' \
                     OR c.host_user_id = ?{i4} \
                     OR c.controller_user_id = ?{i5})"
                ));
                bind.push(pat.clone().into());
                bind.push(pat.clone().into());
                bind.push(pat.into());
                bind.push(user.to_string().into());
                bind.push(user.to_string().into());
            }
            if let Some(code) = filter.host_code {
                let idx = bind.len() + 1;
                clauses.push(format!("c.host_code = ?{idx}"));
                bind.push((code as i64).into());
            }
            if let Some(ip) = filter.ip.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let idx = bind.len() + 1;
                clauses.push(format!("LOWER(c.controller_ip) LIKE ?{idx} ESCAPE '\\'"));
                bind.push(like_pattern(ip).into());
            }
            if let Some(nid) = filter
                .node_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let idx = bind.len() + 1;
                if nid == airhand_proto::CENTER_NODE_ID {
                    clauses.push(format!(
                        "(c.relay_node_id IS NULL OR c.relay_node_id = ?{idx})"
                    ));
                    bind.push(airhand_proto::CENTER_NODE_ID.to_string().into());
                } else {
                    clauses.push(format!("c.relay_node_id = ?{idx}"));
                    bind.push(nid.to_string().into());
                }
            }
            if let Some(reason) = filter
                .end_reason
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if reason == "active" {
                    clauses.push("c.ended_at IS NULL".to_string());
                } else {
                    let idx = bind.len() + 1;
                    clauses.push(format!("c.end_reason = ?{idx}"));
                    bind.push(reason.to_string().into());
                }
            }
            if let Some(from_ts) = filter.from_ts {
                let idx = bind.len() + 1;
                clauses.push(format!("c.started_at >= ?{idx}"));
                bind.push(from_ts.into());
            }
            if let Some(to_ts) = filter.to_ts {
                let idx = bind.len() + 1;
                clauses.push(format!("c.started_at <= ?{idx}"));
                bind.push(to_ts.into());
            }

            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", clauses.join(" AND "))
            };

            let join_sql = "FROM connection_logs c
                 LEFT JOIN users hu ON hu.id = c.host_user_id
                 LEFT JOIN users cu ON cu.id = c.controller_user_id";

            let count_sql = format!("SELECT COUNT(*) {join_sql} {where_sql}");
            let total: i64 =
                conn.query_row(&count_sql, rusqlite::params_from_iter(bind.iter()), |r| {
                    r.get(0)
                })?;

            let lim_idx = bind.len() + 1;
            let off_idx = bind.len() + 2;
            bind.push(limit.into());
            bind.push(offset.into());

            let sql = format!(
                "SELECT c.id, c.session_id, c.host_code, c.host_device_id, c.host_user_id, c.host_name,
                        c.controller_user_id, c.controller_name, c.controller_ip, c.same_account, c.guest_throttled,
                        c.relay_node_id, c.relay_node_name, c.started_at, c.ended_at, c.relay_bytes, c.file_bytes, c.end_reason
                 {join_sql}
                 {where_sql}
                 ORDER BY c.id DESC
                 LIMIT ?{lim_idx} OFFSET ?{off_idx}"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(bind.iter()), map_connection_log)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((rows, total.max(0) as usize))
        })
        .await
    }

    pub async fn write_email_log(&self, entry: NewEmailLog) -> StoreResult<EmailLogEntry> {
        let now = now_secs();
        let purpose: String = entry.purpose.trim().chars().take(32).collect();
        let to_email: String = entry.to_email.trim().chars().take(128).collect();
        let from_email: String = entry.from_email.trim().chars().take(128).collect();
        let subject: String = entry.subject.trim().chars().take(256).collect();
        let status: String = entry.status.trim().chars().take(16).collect();
        let error_message: String = entry.error_message.trim().chars().take(500).collect();
        let user_id = entry.user_id;
        let username: String = entry.username.trim().chars().take(64).collect();
        let ip: String = entry.ip.trim().chars().take(64).collect();
        let smtp_host: String = entry.smtp_host.trim().chars().take(128).collect();
        let duration_ms = entry.duration_ms.min(i64::MAX as u64) as i64;

        self.db_task(move |conn| {
            conn.execute(
                "INSERT INTO email_logs
                 (created_at, purpose, to_email, from_email, subject, status, error_message, user_id, username, ip, smtp_host, duration_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    now,
                    purpose,
                    to_email,
                    from_email,
                    subject,
                    status,
                    error_message,
                    user_id,
                    username,
                    ip,
                    smtp_host,
                    duration_ms
                ],
            )?;
            let id = conn.last_insert_rowid();
            Ok(EmailLogEntry {
                id,
                created_at: now,
                purpose,
                to_email,
                from_email,
                subject,
                status,
                error_message,
                user_id,
                username,
                ip,
                smtp_host,
                duration_ms,
            })
        })
        .await
    }

    pub async fn list_email_logs_filtered(
        &self,
        filter: EmailLogFilter,
    ) -> StoreResult<(Vec<EmailLogEntry>, usize, EmailLogSummary)> {
        let limit = filter.limit.clamp(1, 50_000) as i64;
        let offset = filter.offset as i64;
        self.db_task(move |conn| {
            let mut clauses = Vec::new();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();

            if let Some(q) = filter.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let pat = like_pattern(q);
                let i1 = bind.len() + 1;
                let i2 = bind.len() + 2;
                let i3 = bind.len() + 3;
                let i4 = bind.len() + 4;
                let i5 = bind.len() + 5;
                let i6 = bind.len() + 6;
                clauses.push(format!(
                    "(LOWER(to_email) LIKE ?{i1} ESCAPE '\\' \
                     OR LOWER(from_email) LIKE ?{i2} ESCAPE '\\' \
                     OR LOWER(subject) LIKE ?{i3} ESCAPE '\\' \
                     OR LOWER(username) LIKE ?{i4} ESCAPE '\\' \
                     OR LOWER(smtp_host) LIKE ?{i5} ESCAPE '\\' \
                     OR LOWER(error_message) LIKE ?{i6} ESCAPE '\\')"
                ));
                for _ in 0..6 {
                    bind.push(pat.clone().into());
                }
            }
            if let Some(to_email) = filter
                .to_email
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let idx = bind.len() + 1;
                clauses.push(format!("LOWER(to_email) LIKE ?{idx} ESCAPE '\\'"));
                bind.push(like_pattern(to_email).into());
            }
            if let Some(purpose) = filter
                .purpose
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let idx = bind.len() + 1;
                clauses.push(format!("purpose = ?{idx}"));
                bind.push(purpose.to_string().into());
            }
            if let Some(status) = filter
                .status
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let idx = bind.len() + 1;
                clauses.push(format!("status = ?{idx}"));
                bind.push(status.to_string().into());
            }
            if let Some(from_ts) = filter.from_ts {
                let idx = bind.len() + 1;
                clauses.push(format!("created_at >= ?{idx}"));
                bind.push(from_ts.into());
            }
            if let Some(to_ts) = filter.to_ts {
                let idx = bind.len() + 1;
                clauses.push(format!("created_at <= ?{idx}"));
                bind.push(to_ts.into());
            }

            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", clauses.join(" AND "))
            };

            let summary_sql = format!(
                "SELECT COUNT(*),
                        COALESCE(SUM(CASE WHEN status = 'sent' THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END), 0)
                 FROM email_logs {where_sql}"
            );
            let (total, total_sent, total_failed): (i64, i64, i64) =
                conn.query_row(&summary_sql, rusqlite::params_from_iter(bind.iter()), |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;

            let lim_idx = bind.len() + 1;
            let off_idx = bind.len() + 2;
            bind.push(limit.into());
            bind.push(offset.into());

            let sql = format!(
                "SELECT id, created_at, purpose, to_email, from_email, subject, status,
                        error_message, user_id, username, ip, smtp_host, duration_ms
                 FROM email_logs
                 {where_sql}
                 ORDER BY id DESC
                 LIMIT ?{lim_idx} OFFSET ?{off_idx}"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(bind.iter()), map_email_log)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((
                rows,
                total.max(0) as usize,
                EmailLogSummary {
                    total_sent: total_sent.max(0) as usize,
                    total_failed: total_failed.max(0) as usize,
                },
            ))
        })
        .await
    }

    pub async fn purge_expired_logs(&self) -> StoreResult<PurgeLogsResult> {
        let audit_days = self.settings.audit_log_retention_days();
        let conn_days = self.settings.connection_log_retention_days();
        let email_days = self.settings.email_log_retention_days();
        self.purge_logs_inner(
            true,
            audit_days > 0,
            audit_days,
            true,
            conn_days > 0,
            conn_days,
            true,
            email_days > 0,
            email_days,
            false,
        )
        .await
    }

    pub async fn purge_logs(
        &self,
        target: &str,
        older_than_days: Option<u64>,
    ) -> StoreResult<PurgeLogsResult> {
        let do_audit = matches!(target, "audit" | "all");
        let do_conn = matches!(target, "connections" | "all");
        let do_email = matches!(target, "email" | "all");
        if !do_audit && !do_conn && !do_email {
            return Err(StoreError::BadRequest(
                "invalid_target",
                "target must be audit, connections, email, or all".into(),
            ));
        }
        let (audit_active, audit_days, conn_active, conn_days, email_active, email_days) =
            match older_than_days {
                Some(days) => {
                    if days > crate::settings::MAX_LOG_RETENTION_DAYS {
                        return Err(StoreError::BadRequest(
                            "invalid_days",
                            format!(
                                "olderThanDays must be between 0 and {}",
                                crate::settings::MAX_LOG_RETENTION_DAYS
                            ),
                        ));
                    }
                    (true, days, true, days, true, days)
                }
                None => {
                    let a = self.settings.audit_log_retention_days();
                    let c = self.settings.connection_log_retention_days();
                    let e = self.settings.email_log_retention_days();
                    (a > 0, a, c > 0, c, e > 0, e)
                }
            };
        self.purge_logs_inner(
            do_audit,
            audit_active,
            audit_days,
            do_conn,
            conn_active,
            conn_days,
            do_email,
            email_active,
            email_days,
            true,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn purge_logs_inner(
        &self,
        do_audit: bool,
        audit_active: bool,
        audit_days: u64,
        do_conn: bool,
        conn_active: bool,
        conn_days: u64,
        do_email: bool,
        email_active: bool,
        email_days: u64,
        force_optimize: bool,
    ) -> StoreResult<PurgeLogsResult> {
        let now = now_secs();
        self.db_task(move |conn| {
            let mut deleted_audit = 0usize;
            if do_audit && audit_active {
                let cutoff = now.saturating_sub((audit_days as i64).saturating_mul(86_400));
                loop {
                    let n = conn.execute(
                        "DELETE FROM audit_logs WHERE id IN (
                            SELECT id FROM audit_logs WHERE created_at <= ?1 LIMIT 5000
                        )",
                        [cutoff],
                    )?;
                    deleted_audit += n;
                    if n < 5000 {
                        break;
                    }
                }
            }

            let mut deleted_connections = 0usize;
            if do_conn && conn_active {
                let cutoff = now.saturating_sub((conn_days as i64).saturating_mul(86_400));
                let orphan_cutoff = cutoff.saturating_sub(7 * 86_400);
                loop {
                    let n = conn.execute(
                        "DELETE FROM connection_logs WHERE id IN (
                            SELECT id FROM connection_logs
                            WHERE (ended_at IS NOT NULL AND ended_at <= ?1)
                               OR (ended_at IS NULL AND started_at <= ?2)
                            LIMIT 5000
                        )",
                        params![cutoff, orphan_cutoff],
                    )?;
                    deleted_connections += n;
                    if n < 5000 {
                        break;
                    }
                }
            }

            let mut deleted_email = 0usize;
            if do_email && email_active {
                let cutoff = now.saturating_sub((email_days as i64).saturating_mul(86_400));
                loop {
                    let n = conn.execute(
                        "DELETE FROM email_logs WHERE id IN (
                            SELECT id FROM email_logs WHERE created_at <= ?1 LIMIT 5000
                        )",
                        [cutoff],
                    )?;
                    deleted_email += n;
                    if n < 5000 {
                        break;
                    }
                }
            }

            if force_optimize || deleted_audit + deleted_connections + deleted_email >= 1000 {
                let _ = conn.execute_batch("PRAGMA optimize;");
            }

            Ok(PurgeLogsResult {
                deleted_audit,
                deleted_connections,
                deleted_email,
            })
        })
        .await
    }

    pub async fn storage_stats(&self) -> StoreResult<StorageStats> {
        self.db_task(|conn| {
            let audit_log_count: i64 =
                conn.query_row("SELECT COUNT(*) FROM audit_logs", [], |r| r.get(0))?;
            let connection_log_count: i64 =
                conn.query_row("SELECT COUNT(*) FROM connection_logs", [], |r| r.get(0))?;
            let email_log_count: i64 =
                conn.query_row("SELECT COUNT(*) FROM email_logs", [], |r| r.get(0))?;

            let mut main_file = String::new();
            let mut stmt = conn.prepare("PRAGMA database_list")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
            for item in rows {
                let (name, file) = item?;
                if name == "main" {
                    main_file = file;
                    break;
                }
            }

            let (db_bytes, wal_bytes) = if main_file.is_empty() {
                (0, 0)
            } else {
                let db_len = std::fs::metadata(&main_file).map_or(0, |m| m.len());
                let wal_len = std::fs::metadata(format!("{main_file}-wal")).map_or(0, |m| m.len());
                (db_len, wal_len)
            };

            Ok(StorageStats {
                db_bytes,
                wal_bytes,
                audit_log_count,
                connection_log_count,
                email_log_count,
            })
        })
        .await
    }

    pub async fn overview_connection_stats(
        &self,
        now: i64,
    ) -> StoreResult<OverviewConnectionStats> {
        let now = now.max(0);
        let end_hour = (now / 3600) * 3600;
        let start_24h = end_hour - 23 * 3600;
        let end_day = (now / 86400) * 86400;
        let start_7d = end_day - 6 * 86400;

        self.db_task(move |conn| {
            let mut hourly_map: HashMap<i64, OverviewTrendBucket> = HashMap::new();
            {
                let mut stmt = conn.prepare(
                    "SELECT (started_at / 3600) * 3600 AS bucket_ts,
                            COUNT(*) AS cnt,
                            COALESCE(SUM(CASE WHEN controller_user_id IS NOT NULL OR same_account = 1 THEN 1 ELSE 0 END), 0) AS acct_cnt,
                            COALESCE(SUM(relay_bytes), 0) AS rbytes,
                            COALESCE(SUM(file_bytes), 0) AS fbytes
                     FROM connection_logs
                     WHERE started_at >= ?1
                     GROUP BY bucket_ts
                     ORDER BY bucket_ts ASC",
                )?;
                let rows = stmt.query_map(params![start_24h], |r| {
                    let bucket_ts: i64 = r.get(0)?;
                    let total = r.get::<_, i64>(1)?.max(0) as u64;
                    let acct = (r.get::<_, i64>(2)?.max(0) as u64).min(total);
                    let relay_bytes = r.get::<_, i64>(3)?.max(0) as u64;
                    let file_bytes = r.get::<_, i64>(4)?.max(0) as u64;
                    Ok(OverviewTrendBucket {
                        bucket_ts,
                        connections: total,
                        account_connections: acct,
                        guest_connections: total - acct,
                        relay_bytes,
                        file_bytes,
                    })
                })?;
                for row in rows {
                    let b = row?;
                    hourly_map.insert(b.bucket_ts, b);
                }
            }

            let mut hourly_24h = Vec::with_capacity(24);
            let mut connections_24h: u64 = 0;
            for i in 0..24 {
                let ts = start_24h + i * 3600;
                let bucket = hourly_map.remove(&ts).unwrap_or(OverviewTrendBucket {
                    bucket_ts: ts,
                    connections: 0,
                    account_connections: 0,
                    guest_connections: 0,
                    relay_bytes: 0,
                    file_bytes: 0,
                });
                connections_24h = connections_24h.saturating_add(bucket.connections);
                hourly_24h.push(bucket);
            }

            let mut daily_map: HashMap<i64, OverviewTrendBucket> = HashMap::new();
            {
                let mut stmt = conn.prepare(
                    "SELECT (started_at / 86400) * 86400 AS bucket_ts,
                            COUNT(*) AS cnt,
                            COALESCE(SUM(CASE WHEN controller_user_id IS NOT NULL OR same_account = 1 THEN 1 ELSE 0 END), 0) AS acct_cnt,
                            COALESCE(SUM(relay_bytes), 0) AS rbytes,
                            COALESCE(SUM(file_bytes), 0) AS fbytes
                     FROM connection_logs
                     WHERE started_at >= ?1
                     GROUP BY bucket_ts
                     ORDER BY bucket_ts ASC",
                )?;
                let rows = stmt.query_map(params![start_7d], |r| {
                    let bucket_ts: i64 = r.get(0)?;
                    let total = r.get::<_, i64>(1)?.max(0) as u64;
                    let acct = (r.get::<_, i64>(2)?.max(0) as u64).min(total);
                    let relay_bytes = r.get::<_, i64>(3)?.max(0) as u64;
                    let file_bytes = r.get::<_, i64>(4)?.max(0) as u64;
                    Ok(OverviewTrendBucket {
                        bucket_ts,
                        connections: total,
                        account_connections: acct,
                        guest_connections: total - acct,
                        relay_bytes,
                        file_bytes,
                    })
                })?;
                for row in rows {
                    let b = row?;
                    daily_map.insert(b.bucket_ts, b);
                }
            }

            let mut daily_7d = Vec::with_capacity(7);
            let mut connections_7d: u64 = 0;
            let mut account_connections_7d: u64 = 0;
            let mut guest_connections_7d: u64 = 0;
            let mut relay_bytes_7d: u64 = 0;
            let mut file_bytes_7d: u64 = 0;
            for i in 0..7 {
                let ts = start_7d + i * 86400;
                let bucket = daily_map.remove(&ts).unwrap_or(OverviewTrendBucket {
                    bucket_ts: ts,
                    connections: 0,
                    account_connections: 0,
                    guest_connections: 0,
                    relay_bytes: 0,
                    file_bytes: 0,
                });
                connections_7d = connections_7d.saturating_add(bucket.connections);
                account_connections_7d =
                    account_connections_7d.saturating_add(bucket.account_connections);
                guest_connections_7d =
                    guest_connections_7d.saturating_add(bucket.guest_connections);
                relay_bytes_7d = relay_bytes_7d.saturating_add(bucket.relay_bytes);
                file_bytes_7d = file_bytes_7d.saturating_add(bucket.file_bytes);
                daily_7d.push(bucket);
            }

            let end_reasons_7d = {
                let mut stmt = conn.prepare(
                    "SELECT COALESCE(NULLIF(TRIM(end_reason), ''), CASE WHEN ended_at IS NULL THEN 'active' ELSE 'normal' END) AS reason,
                            COUNT(*) AS cnt
                     FROM connection_logs
                     WHERE started_at >= ?1
                     GROUP BY reason
                     ORDER BY cnt DESC
                     LIMIT 6",
                )?;
                let rows = stmt
                    .query_map(params![start_7d], |r| {
                        Ok(OverviewCountItem {
                            key: r.get(0)?,
                            count: r.get::<_, i64>(1)?.max(0) as u64,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };

            Ok(OverviewConnectionStats {
                hourly_24h,
                daily_7d,
                connections_24h,
                connections_7d,
                account_connections_7d,
                guest_connections_7d,
                relay_bytes_7d,
                file_bytes_7d,
                end_reasons_7d,
            })
        })
        .await
    }
}

fn store_to_anyhow(e: StoreError) -> anyhow::Error {
    match e {
        StoreError::BadRequest(_, m)
        | StoreError::Unauthorized(_, m)
        | StoreError::Forbidden(_, m)
        | StoreError::NotFound(_, m)
        | StoreError::Conflict(_, m) => anyhow::anyhow!(m),
        StoreError::Internal(e) => e,
    }
}

fn load_settings_rows(conn: &Connection) -> Result<HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    Ok(rows)
}

fn admin_count(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM users WHERE role = 'admin'", [], |r| {
        r.get(0)
    })
}

fn other_enabled_admins(conn: &Connection, exclude_user_id: &str) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM users WHERE role = 'admin' AND disabled = 0 AND id != ?1",
        [exclude_user_id],
        |r| r.get(0),
    )
}

fn user_exists_by_username(conn: &Connection, username: &str) -> rusqlite::Result<bool> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM users WHERE username = ?1 COLLATE NOCASE LIMIT 1",
            [username],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

fn normalize_role(role: &str) -> StoreResult<&'static str> {
    match role.trim() {
        "admin" => Ok("admin"),
        "user" => Ok("user"),
        _ => Err(StoreError::BadRequest(
            "invalid_role",
            "role must be 'admin' or 'user'".into(),
        )),
    }
}

fn email_in_use(
    conn: &Connection,
    email_lower: &str,
    exclude_user_id: Option<&str>,
) -> rusqlite::Result<bool> {
    if email_lower.is_empty() {
        return Ok(false);
    }
    let found: Option<i64> = match exclude_user_id {
        Some(excl) => conn
            .query_row(
                "SELECT 1 FROM users WHERE email != '' AND email = ?1 COLLATE NOCASE AND id != ?2 LIMIT 1",
                params![email_lower, excl],
                |r| r.get(0),
            )
            .optional()?,
        None => conn
            .query_row(
                "SELECT 1 FROM users WHERE email != '' AND email = ?1 COLLATE NOCASE LIMIT 1",
                [email_lower],
                |r| r.get(0),
            )
            .optional()?,
    };
    Ok(found.is_some())
}

fn validate_and_normalize_optional_email(email: Option<String>) -> StoreResult<String> {
    let raw = email.unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    validate_email(trimmed).map_err(|m| StoreError::BadRequest("invalid_email", m.into()))?;
    Ok(normalize_email(trimmed))
}

fn consume_verified_code_tx(conn: &Connection, code_id: &str, now: i64) -> StoreResult<()> {
    let n = conn.execute(
        "UPDATE email_verification_codes
         SET used_at = ?1
         WHERE id = ?2 AND used_at IS NULL AND expires_at > ?1",
        params![now, code_id],
    )?;
    if n == 0 {
        return Err(StoreError::BadRequest(
            "email_code_invalid",
            "verification code is invalid or expired".into(),
        ));
    }
    Ok(())
}

fn map_user_record(r: &rusqlite::Row<'_>) -> rusqlite::Result<UserRecord> {
    Ok(UserRecord {
        id: r.get(0)?,
        username: r.get(1)?,
        display_name: r.get(2)?,
        email: r.get(3)?,
        email_verified: r.get::<_, i64>(4)? != 0,
        role: r.get(5)?,
        disabled: r.get::<_, i64>(6)? != 0,
        has_password: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
        last_login_at: r.get(10)?,
    })
}

fn map_user_with_hash(r: &rusqlite::Row<'_>) -> rusqlite::Result<(UserRecord, Option<String>)> {
    let hash: Option<String> = r.get(7)?;
    Ok((
        UserRecord {
            id: r.get(0)?,
            username: r.get(1)?,
            display_name: r.get(2)?,
            email: r.get(3)?,
            email_verified: r.get::<_, i64>(4)? != 0,
            role: r.get(5)?,
            disabled: r.get::<_, i64>(6)? != 0,
            has_password: hash.is_some(),
            created_at: r.get(8)?,
            updated_at: r.get(9)?,
            last_login_at: r.get(10)?,
        },
        hash,
    ))
}

fn map_email_log(r: &rusqlite::Row<'_>) -> rusqlite::Result<EmailLogEntry> {
    Ok(EmailLogEntry {
        id: r.get(0)?,
        created_at: r.get(1)?,
        purpose: r.get(2)?,
        to_email: r.get(3)?,
        from_email: r.get(4)?,
        subject: r.get(5)?,
        status: r.get(6)?,
        error_message: r.get(7)?,
        user_id: r.get(8)?,
        username: r.get(9)?,
        ip: r.get(10)?,
        smtp_host: r.get(11)?,
        duration_ms: r.get(12)?,
    })
}

#[allow(clippy::too_many_arguments)]
fn insert_user(
    conn: &Connection,
    username: &str,
    display_name: &str,
    email: &str,
    email_verified: bool,
    password_hash: Option<&str>,
    role: &str,
    disabled: bool,
) -> StoreResult<UserRecord> {
    if user_exists_by_username(conn, username)? {
        return Err(StoreError::Conflict(
            "username_taken",
            format!("username '{username}' is already taken"),
        ));
    }
    let id = Uuid::new_v4().to_string();
    let now = now_secs();
    conn.execute(
        "INSERT INTO users (id, username, display_name, email, email_verified, password_hash, role, disabled, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            &id,
            username,
            display_name,
            email,
            i64::from(email_verified),
            password_hash,
            role,
            i64::from(disabled),
            now,
            now
        ],
    )?;
    Ok(UserRecord {
        id,
        username: username.to_string(),
        display_name: display_name.to_string(),
        email: email.to_string(),
        email_verified,
        role: role.to_string(),
        disabled,
        has_password: password_hash.is_some(),
        created_at: now,
        updated_at: now,
        last_login_at: None,
    })
}

fn get_user_by_id(conn: &Connection, user_id: &str) -> StoreResult<Option<UserRecord>> {
    Ok(conn
        .query_row(
            "SELECT id, username, display_name, email, email_verified, role, disabled,
                    password_hash IS NOT NULL, created_at, updated_at, last_login_at
             FROM users WHERE id = ?1",
            [user_id],
            map_user_record,
        )
        .optional()?)
}

fn get_oauth_identity(conn: &Connection, id: &str) -> StoreResult<OAuthIdentityView> {
    Ok(conn.query_row(
        "SELECT id, provider, provider_uid, provider_username, provider_email, avatar_url, created_at
         FROM oauth_identities WHERE id = ?1",
        [id],
        |r| {
            Ok(OAuthIdentityView {
                id: r.get(0)?,
                provider: r.get(1)?,
                provider_uid: r.get(2)?,
                provider_username: r.get(3)?,
                provider_email: r.get(4)?,
                avatar_url: r.get(5)?,
                created_at: r.get(6)?,
            })
        },
    )?)
}

fn consume_invite(conn: &Connection, code: &str) -> StoreResult<()> {
    let code = code.trim();
    if code.is_empty() {
        return Err(StoreError::BadRequest(
            "invite_required",
            "an invite code is required to register".into(),
        ));
    }
    let row: Option<(i64, i64, Option<i64>)> = conn
        .query_row(
            "SELECT max_uses, used_count, expires_at FROM invite_codes WHERE code = ?1",
            [code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((max_uses, used_count, expires_at)) = row else {
        return Err(StoreError::BadRequest(
            "invalid_invite_code",
            "invalid invite code".into(),
        ));
    };
    if let Some(exp) = expires_at
        && exp <= now_secs()
    {
        return Err(StoreError::BadRequest(
            "invite_expired",
            "invite code has expired".into(),
        ));
    }
    if used_count >= max_uses {
        return Err(StoreError::BadRequest(
            "invite_exhausted",
            "invite code has reached its usage limit".into(),
        ));
    }
    conn.execute(
        "UPDATE invite_codes SET used_count = used_count + 1 WHERE code = ?1",
        [code],
    )?;
    Ok(())
}

fn unique_oauth_username(
    conn: &Connection,
    provider: OAuthProvider,
    hint: &str,
) -> rusqlite::Result<String> {
    let mut base: String = hint
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(24)
        .collect();
    if base.len() < 3
        || !base
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        base = format!("{}_user", provider.as_str());
    }
    if !user_exists_by_username(conn, &base)? {
        return Ok(base);
    }
    for _ in 0..16 {
        let suffix = format!("{:04x}", rand::random::<u16>());
        let max_prefix = 32 - 1 - suffix.len();
        let prefix: String = base.chars().take(max_prefix).collect();
        let candidate = format!("{prefix}_{suffix}");
        if !user_exists_by_username(conn, &candidate)? {
            return Ok(candidate);
        }
    }
    Ok(format!(
        "{}_{:08x}",
        provider.as_str(),
        rand::random::<u32>()
    ))
}

fn validate_prefs_json(prefs: Option<serde_json::Value>) -> StoreResult<Option<String>> {
    let Some(v) = prefs else {
        return Ok(None);
    };
    if !v.is_object() {
        return Err(StoreError::BadRequest(
            "invalid_prefs",
            "prefs must be a JSON object".into(),
        ));
    }
    let s = serde_json::to_string(&v)
        .map_err(|_| StoreError::BadRequest("invalid_prefs", "invalid prefs JSON".into()))?;
    if s.len() > 16_384 {
        return Err(StoreError::BadRequest(
            "invalid_prefs",
            "prefs JSON exceeds 16KB limit".into(),
        ));
    }
    Ok(Some(s))
}

fn map_owned_device(r: &rusqlite::Row<'_>) -> rusqlite::Result<OwnedDeviceRecord> {
    let prefs_raw: String = r.get(9)?;
    let prefs = serde_json::from_str(&prefs_raw).unwrap_or_else(|_| serde_json::json!({}));
    Ok(OwnedDeviceRecord {
        id: r.get(0)?,
        user_id: r.get(1)?,
        owner_username: r.get(2)?,
        group_id: r.get(3)?,
        code: r.get::<_, i64>(4)? as u32,
        hostname: r.get(5)?,
        os: r.get(6)?,
        alias: r.get(7)?,
        host_key: r.get(8)?,
        prefs,
        preferred_node_id: r.get(10)?,
        created_at: r.get(11)?,
        last_seen_at: r.get(12)?,
    })
}

fn get_owned_device(conn: &Connection, device_id: &str) -> StoreResult<Option<OwnedDeviceRecord>> {
    Ok(conn
        .query_row(
            "SELECT d.id, d.user_id, u.username, d.group_id, d.code, d.hostname, d.os,
                    d.alias, d.host_key, d.prefs_json, d.preferred_node_id, d.created_at, d.last_seen_at
             FROM account_devices d
             JOIN users u ON u.id = d.user_id
             WHERE d.id = ?1",
            [device_id],
            map_owned_device,
        )
        .optional()?)
}

fn map_saved_device(r: &rusqlite::Row<'_>) -> rusqlite::Result<SavedDeviceRecord> {
    let prefs_raw: String = r.get(8)?;
    let prefs = serde_json::from_str(&prefs_raw).unwrap_or_else(|_| serde_json::json!({}));
    Ok(SavedDeviceRecord {
        id: r.get(0)?,
        group_id: r.get(1)?,
        code: r.get::<_, i64>(2)? as u32,
        alias: r.get(3)?,
        host_name: r.get(4)?,
        host_os: r.get(5)?,
        host_key: r.get(6)?,
        resume_token: r.get(7)?,
        prefs,
        preferred_node_id: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
    })
}

fn map_connection_log(r: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionLogEntry> {
    Ok(ConnectionLogEntry {
        id: r.get(0)?,
        session_id: r.get(1)?,
        host_code: r.get::<_, i64>(2)? as u32,
        host_device_id: r.get(3)?,
        host_user_id: r.get(4)?,
        host_name: r.get(5)?,
        controller_user_id: r.get(6)?,
        controller_name: r.get(7)?,
        controller_ip: r.get(8)?,
        same_account: r.get::<_, i64>(9)? != 0,
        guest_throttled: r.get::<_, i64>(10)? != 0,
        relay_node_id: r.get(11)?,
        relay_node_name: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
        started_at: r.get(13)?,
        ended_at: r.get(14)?,
        relay_bytes: r.get::<_, i64>(15)?.max(0) as u64,
        file_bytes: r.get::<_, i64>(16)?.max(0) as u64,
        end_reason: r.get(17)?,
    })
}

fn ensure_relay_node_exists(conn: &Connection, node_id: &str) -> StoreResult<()> {
    let found: Option<String> = conn
        .query_row("SELECT id FROM relay_nodes WHERE id = ?1", [node_id], |r| {
            r.get(0)
        })
        .optional()?;
    if found.is_none() {
        return Err(StoreError::BadRequest(
            "invalid_node",
            format!("relay node '{node_id}' does not exist"),
        ));
    }
    Ok(())
}

fn map_relay_node(r: &rusqlite::Row<'_>) -> rusqlite::Result<RelayNodeRecord> {
    Ok(RelayNodeRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        region: r.get(2)?,
        public_addr: r.get(3)?,
        cert_fp: r.get(4)?,
        weight: r.get(5)?,
        max_bandwidth_mbps: r.get(6)?,
        max_sessions: r.get(7)?,
        draining: r.get::<_, i64>(8)? != 0,
        disabled: r.get::<_, i64>(9)? != 0,
        status: r.get(10)?,
        version: r.get(11)?,
        last_heartbeat_at: r.get(12)?,
        created_at: r.get(13)?,
    })
}

fn get_relay_node_tx(conn: &Connection, id: &str) -> StoreResult<Option<RelayNodeRecord>> {
    Ok(conn
        .query_row(
            "SELECT id, name, region, public_addr, cert_fp, weight, max_bandwidth_mbps,
                    max_sessions, draining, disabled, status, version, last_heartbeat_at, created_at
             FROM relay_nodes WHERE id = ?1",
            [id],
            map_relay_node,
        )
        .optional()?)
}

impl Store {
    pub async fn list_relay_nodes(&self) -> StoreResult<Vec<RelayNodeRecord>> {
        self.db_task(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, region, public_addr, cert_fp, weight, max_bandwidth_mbps,
                        max_sessions, draining, disabled, status, version, last_heartbeat_at, created_at
                 FROM relay_nodes
                 ORDER BY created_at DESC, name ASC",
            )?;
            let rows = stmt
                .query_map([], map_relay_node)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn get_relay_node(&self, id: &str) -> StoreResult<Option<RelayNodeRecord>> {
        let id = id.to_string();
        self.db_task(move |conn| get_relay_node_tx(conn, &id)).await
    }

    pub async fn create_relay_node(
        &self,
        params: CreateRelayNodeParams,
    ) -> StoreResult<(String, RelayNodeRecord)> {
        let name: String = params.name.trim().chars().take(64).collect();
        if name.is_empty() {
            return Err(StoreError::BadRequest(
                "invalid_node_name",
                "relay node name is required".into(),
            ));
        }
        let region: String = params.region.trim().chars().take(64).collect();
        let public_addr: String = params.public_addr.trim().chars().take(256).collect();
        let weight = params.weight.unwrap_or(100).clamp(1, 1000);
        let max_bandwidth_mbps = params.max_bandwidth_mbps.unwrap_or(0).max(0);
        let max_sessions = params.max_sessions.unwrap_or(500).clamp(1, 100_000);
        let raw_token = generate_relay_node_token();
        let token_hash = hash_token(&raw_token);
        let id = Uuid::new_v4().to_string();
        let now = now_secs();

        let rec = self
            .db_task(move |conn| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let exists: Option<String> = tx
                    .query_row(
                        "SELECT id FROM relay_nodes WHERE name = ?1 COLLATE NOCASE LIMIT 1",
                        [&name],
                        |r| r.get(0),
                    )
                    .optional()?;
                if exists.is_some() {
                    return Err(StoreError::Conflict(
                        "node_name_taken",
                        format!("relay node name '{name}' already exists"),
                    ));
                }
                tx.execute(
                    "INSERT INTO relay_nodes
                     (id, name, region, public_addr, cert_fp, token_hash, weight, max_bandwidth_mbps,
                      max_sessions, draining, disabled, status, version, last_heartbeat_at, created_at)
                     VALUES (?1, ?2, ?3, ?4, '', ?5, ?6, ?7, ?8, 0, 0, 'offline', '', NULL, ?9)",
                    params![
                        &id,
                        &name,
                        &region,
                        &public_addr,
                        token_hash,
                        weight,
                        max_bandwidth_mbps,
                        max_sessions,
                        now
                    ],
                )?;
                let rec = get_relay_node_tx(&tx, &id)?.expect("node inserted");
                tx.commit()?;
                Ok(rec)
            })
            .await?;

        Ok((raw_token, rec))
    }

    pub async fn update_relay_node(
        &self,
        id: &str,
        params: UpdateRelayNodeParams,
    ) -> StoreResult<RelayNodeRecord> {
        let id = id.to_string();
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur = get_relay_node_tx(&tx, &id)?
                .ok_or_else(|| StoreError::NotFound("node_not_found", "relay node not found".into()))?;
            let final_name = match params.name {
                Some(raw) => {
                    let trimmed: String = raw.trim().chars().take(64).collect();
                    if trimmed.is_empty() {
                        return Err(StoreError::BadRequest(
                            "invalid_node_name",
                            "relay node name cannot be empty".into(),
                        ));
                    }
                    let conflict: Option<String> = tx
                        .query_row(
                            "SELECT id FROM relay_nodes WHERE name = ?1 COLLATE NOCASE AND id != ?2 LIMIT 1",
                            params![&trimmed, &id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if conflict.is_some() {
                        return Err(StoreError::Conflict(
                            "node_name_taken",
                            format!("relay node name '{trimmed}' already exists"),
                        ));
                    }
                    trimmed
                }
                None => cur.name,
            };
            let final_region = params
                .region
                .map(|r| r.trim().chars().take(64).collect())
                .unwrap_or(cur.region);
            let final_addr = params
                .public_addr
                .map(|a| a.trim().chars().take(256).collect())
                .unwrap_or(cur.public_addr);
            let final_weight = params.weight.unwrap_or(cur.weight).clamp(1, 1000);
            let final_bw = params.max_bandwidth_mbps.unwrap_or(cur.max_bandwidth_mbps).max(0);
            let final_sess = params.max_sessions.unwrap_or(cur.max_sessions).clamp(1, 100_000);
            let final_draining = params.draining.unwrap_or(cur.draining);
            let final_disabled = params.disabled.unwrap_or(cur.disabled);
            let final_status = if final_disabled || cur.status == "offline" {
                "offline"
            } else if final_draining {
                "draining"
            } else {
                "online"
            };
            tx.execute(
                "UPDATE relay_nodes
                 SET name = ?1, region = ?2, public_addr = ?3, weight = ?4,
                     max_bandwidth_mbps = ?5, max_sessions = ?6, draining = ?7, disabled = ?8, status = ?9
                 WHERE id = ?10",
                params![
                    final_name,
                    final_region,
                    final_addr,
                    final_weight,
                    final_bw,
                    final_sess,
                    i64::from(final_draining),
                    i64::from(final_disabled),
                    final_status,
                    &id
                ],
            )?;
            let updated = get_relay_node_tx(&tx, &id)?.expect("node exists");
            tx.commit()?;
            Ok(updated)
        })
        .await
    }

    pub async fn reset_relay_node_token(&self, id: &str) -> StoreResult<(String, RelayNodeRecord)> {
        let id = id.to_string();
        let raw_token = generate_relay_node_token();
        let token_hash = hash_token(&raw_token);
        let updated = self
            .db_task(move |conn| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let n = tx.execute(
                    "UPDATE relay_nodes SET token_hash = ?1, status = 'offline' WHERE id = ?2",
                    params![token_hash, &id],
                )?;
                if n == 0 {
                    return Err(StoreError::NotFound(
                        "node_not_found",
                        "relay node not found".into(),
                    ));
                }
                let rec = get_relay_node_tx(&tx, &id)?.expect("node exists");
                tx.commit()?;
                Ok(rec)
            })
            .await?;
        Ok((raw_token, updated))
    }

    pub async fn delete_relay_node(&self, id: &str) -> StoreResult<bool> {
        let id = id.to_string();
        self.db_task(move |conn| {
            let n = conn.execute("DELETE FROM relay_nodes WHERE id = ?1", [&id])?;
            Ok(n > 0)
        })
        .await
    }

    pub async fn verify_relay_node_token(
        &self,
        token: &str,
    ) -> StoreResult<Option<RelayNodeRecord>> {
        if !token.starts_with("ahn_") {
            return Ok(None);
        }
        let token_hash = hash_token(token);
        self.db_task(move |conn| {
            let rec = conn
                .query_row(
                    "SELECT id, name, region, public_addr, cert_fp, weight, max_bandwidth_mbps,
                            max_sessions, draining, disabled, status, version, last_heartbeat_at, created_at
                     FROM relay_nodes
                     WHERE token_hash = ?1 AND disabled = 0",
                    [&token_hash],
                    map_relay_node,
                )
                .optional()?;
            Ok(rec)
        })
        .await
    }

    pub async fn mark_relay_node_hello(
        &self,
        id: &str,
        public_addr: &str,
        cert_fp: &str,
        version: &str,
        region_hint: &str,
    ) -> StoreResult<RelayNodeRecord> {
        let id = id.to_string();
        let public_addr: String = public_addr.trim().chars().take(256).collect();
        let cert_fp: String = cert_fp.trim().chars().take(128).collect();
        let version: String = version.trim().chars().take(64).collect();
        let region_hint: String = region_hint.trim().chars().take(64).collect();
        let now = now_secs();
        self.db_task(move |conn| {
            let n = conn.execute(
                "UPDATE relay_nodes
                 SET public_addr = CASE WHEN ?1 != '' THEN ?1 ELSE public_addr END,
                     cert_fp = CASE WHEN ?2 != '' THEN ?2 ELSE cert_fp END,
                     version = CASE WHEN ?3 != '' THEN ?3 ELSE version END,
                     region = CASE WHEN region = '' AND ?4 != '' THEN ?4 ELSE region END,
                     status = CASE WHEN draining != 0 THEN 'draining' ELSE 'online' END,
                     last_heartbeat_at = ?5
                 WHERE id = ?6",
                params![public_addr, cert_fp, version, region_hint, now, &id],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(
                    "node_not_found",
                    "relay node not found".into(),
                ));
            }
            Ok(get_relay_node_tx(conn, &id)?.expect("node exists"))
        })
        .await
    }

    pub async fn touch_relay_node_heartbeat(&self, id: &str) -> StoreResult<()> {
        let id = id.to_string();
        let now = now_secs();
        self.db_task(move |conn| {
            conn.execute(
                "UPDATE relay_nodes
                 SET last_heartbeat_at = ?1,
                     status = CASE WHEN disabled != 0 THEN 'offline' WHEN draining != 0 THEN 'draining' ELSE 'online' END
                 WHERE id = ?2",
                params![now, &id],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn mark_relay_node_offline(&self, id: &str) -> StoreResult<()> {
        let id = id.to_string();
        self.db_task(move |conn| {
            conn.execute(
                "UPDATE relay_nodes SET status = 'offline' WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
    }
}

fn like_pattern(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len() + 4);
    escaped.push('%');
    for ch in raw.trim().to_ascii_lowercase().chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            c => escaped.push(c),
        }
    }
    escaped.push('%');
    escaped
}
