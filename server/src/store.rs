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
    USER_SESSION_TTL_SECS, generate_device_token, generate_invite_code, generate_user_token,
    hash_password, hash_token, validate_password, validate_username, verify_password,
};
use crate::db;
use crate::oauth::{OAuthProfile, OAuthProvider};
use crate::settings::{RuntimeSettings, Settings, SettingsDefaults};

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
    pub created_at: i64,
    pub updated_at: i64,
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
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub relay_bytes: u64,
    pub file_bytes: u64,
    pub end_reason: Option<String>,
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
}

pub struct Store {
    db: Arc<Mutex<Connection>>,
    settings: Arc<RuntimeSettings>,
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
        Ok(Arc::new(Self {
            db: Arc::new(Mutex::new(conn)),
            settings: runtime,
        }))
    }

    pub fn settings(&self) -> Arc<RuntimeSettings> {
        self.settings.clone()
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
        insert_user(&tx, username, "", "", Some(&hash), "admin", false).map_err(store_to_anyhow)?;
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
            if mode == crate::settings::RegistrationMode::Invite {
                let code = invite_code.as_deref().unwrap_or("");
                consume_invite(&tx, code)?;
            }
            let user = insert_user(
                &tx,
                &username,
                &display_name,
                "",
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
        username: String,
        password: String,
    ) -> StoreResult<UserRecord> {
        let username = username.trim().to_string();
        if username.is_empty() || password.is_empty() {
            return Err(StoreError::Unauthorized(
                "invalid_credentials",
                "invalid username or password".into(),
            ));
        }

        let row = self
            .db_task(move |conn| {
                let r: Option<(UserRecord, Option<String>)> = conn
                    .query_row(
                        "SELECT id, username, display_name, email, role, disabled, password_hash,
                                created_at, updated_at, last_login_at
                         FROM users WHERE username = ?1 COLLATE NOCASE",
                        [&username],
                        |r| {
                            let hash: Option<String> = r.get(6)?;
                            Ok((
                                UserRecord {
                                    id: r.get(0)?,
                                    username: r.get(1)?,
                                    display_name: r.get(2)?,
                                    email: r.get(3)?,
                                    role: r.get(4)?,
                                    disabled: r.get::<_, i64>(5)? != 0,
                                    has_password: hash.is_some(),
                                    created_at: r.get(7)?,
                                    updated_at: r.get(8)?,
                                    last_login_at: r.get(9)?,
                                },
                                hash,
                            ))
                        },
                    )
                    .optional()?;
                Ok(r)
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
        let now = now_secs();
        let uid = user.id.clone();
        self.db_task(move |conn| {
            conn.execute(
                "UPDATE users SET last_login_at = ?1 WHERE id = ?2",
                params![now, uid],
            )?;
            Ok(())
        })
        .await?;
        user.last_login_at = Some(now);
        Ok(user)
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
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur = get_user_by_id(&tx, &user_id)?
                .ok_or_else(|| StoreError::NotFound("user_not_found", "user not found".into()))?;
            let dn = display_name
                .map(|s| s.trim().chars().take(64).collect())
                .unwrap_or(cur.display_name);
            let em = email
                .map(|s| s.trim().chars().take(128).collect())
                .unwrap_or(cur.email);
            let now = now_secs();
            tx.execute(
                "UPDATE users SET display_name = ?1, email = ?2, updated_at = ?3 WHERE id = ?4",
                params![dn, em, now, user_id],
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

    #[cfg_attr(not(test), allow(dead_code))]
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
            let mut user = insert_user(
                &tx,
                &username,
                &display_name,
                profile.email.trim(),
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

    pub async fn list_users(&self, query: Option<String>) -> StoreResult<Vec<AdminUserView>> {
        let query = query
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|q| !q.is_empty());
        self.db_task(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT u.id, u.username, u.display_name, u.email, u.role, u.disabled,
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
                        role: r.get(4)?,
                        disabled: r.get::<_, i64>(5)? != 0,
                        has_password: r.get(6)?,
                        created_at: r.get(7)?,
                        updated_at: r.get(8)?,
                        last_login_at: r.get(9)?,
                    },
                    r.get::<_, i64>(10)?,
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
        let email = email
            .unwrap_or_default()
            .trim()
            .chars()
            .take(128)
            .collect::<String>();
        let hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|e| StoreError::Internal(e.into()))??;

        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let user = insert_user(
                &tx,
                &username,
                &display_name,
                &email,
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
    ) -> StoreResult<(UserRecord, bool /* disabled_now */)> {
        let next_role = role
            .as_deref()
            .map(normalize_role)
            .transpose()?
            .map(str::to_string);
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
            let final_email = email
                .map(|s| s.trim().chars().take(128).collect())
                .unwrap_or_else(|| cur.email.clone());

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
                "UPDATE users SET role = ?1, disabled = ?2, display_name = ?3, email = ?4, updated_at = ?5 WHERE id = ?6",
                params![final_role, i64::from(final_disabled), final_dn, final_email, now, &user_id],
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
                tx.execute(
                    "INSERT INTO account_devices
                     (id, user_id, group_id, device_token_hash, code, hostname, os, alias, host_key, prefs_json, created_at, last_seen_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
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
            let row: Option<(String, String, String, i64)> = conn
                .query_row(
                    "SELECT d.id, u.id, u.username, u.disabled
                     FROM account_devices d
                     JOIN users u ON u.id = d.user_id
                     WHERE d.device_token_hash = ?1",
                    [&token_hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            Ok(row.and_then(|(device_id, user_id, username, disabled)| {
                (disabled == 0).then_some(VerifiedDevice {
                    device_id,
                    user_id,
                    username,
                })
            }))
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
                        d.alias, d.host_key, d.prefs_json, d.created_at, d.last_seen_at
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
                        d.alias, d.host_key, d.prefs_json, d.created_at, d.last_seen_at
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
            let final_alias = alias
                .map(|a| a.trim().chars().take(64).collect())
                .unwrap_or(cur.alias);
            let final_prefs = validated_prefs
                .unwrap_or_else(|| serde_json::to_string(&cur.prefs).unwrap_or_else(|_| "{}".into()));
            tx.execute(
                "UPDATE account_devices SET alias = ?1, group_id = ?2, prefs_json = ?3 WHERE id = ?4",
                params![final_alias, final_group, final_prefs, &device_id],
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
                "SELECT id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, created_at, updated_at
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
                "INSERT INTO saved_devices (id, user_id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, COALESCE(?10, '{}'), ?11, ?12)
                 ON CONFLICT(user_id, code) DO UPDATE SET
                    group_id = excluded.group_id,
                    alias = CASE WHEN excluded.alias != '' THEN excluded.alias ELSE saved_devices.alias END,
                    host_name = CASE WHEN excluded.host_name != '' THEN excluded.host_name ELSE saved_devices.host_name END,
                    host_os = CASE WHEN excluded.host_os != '' THEN excluded.host_os ELSE saved_devices.host_os END,
                    host_key = CASE WHEN excluded.host_key != '' THEN excluded.host_key ELSE saved_devices.host_key END,
                    resume_token = COALESCE(excluded.resume_token, saved_devices.resume_token),
                    prefs_json = COALESCE(?10, saved_devices.prefs_json),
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
                    now,
                    now
                ],
            )?;
            let rec = tx.query_row(
                "SELECT id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, created_at, updated_at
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
    ) -> StoreResult<SavedDeviceRecord> {
        let user_id = user_id.to_string();
        let saved_id = saved_id.to_string();
        let validated_prefs = validate_prefs_json(prefs)?;
        self.db_task(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur: Option<SavedDeviceRecord> = tx
                .query_row(
                    "SELECT id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, created_at, updated_at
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
            let final_alias = alias
                .map(|a| a.trim().chars().take(64).collect())
                .unwrap_or(cur.alias);
            let final_prefs = validated_prefs
                .unwrap_or_else(|| serde_json::to_string(&cur.prefs).unwrap_or_else(|_| "{}".into()));
            let now = now_secs();
            tx.execute(
                "UPDATE saved_devices SET alias = ?1, group_id = ?2, prefs_json = ?3, updated_at = ?4 WHERE id = ?5",
                params![final_alias, final_group, final_prefs, now, &saved_id],
            )?;
            let updated = tx.query_row(
                "SELECT id, group_id, code, alias, host_name, host_os, host_key, resume_token, prefs_json, created_at, updated_at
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
                  controller_user_id, controller_name, controller_ip, same_account, guest_throttled, started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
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
                    entry.started_at
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })
        .await
    }

    pub async fn log_connection_end(
        &self,
        session_id: String,
        relay_bytes: u64,
        file_bytes: u64,
        end_reason: String,
    ) -> StoreResult<()> {
        let now = now_secs();
        self.db_task(move |conn| {
            conn.execute(
                "UPDATE connection_logs
                 SET ended_at = ?1, relay_bytes = ?2, file_bytes = ?3, end_reason = ?4
                 WHERE session_id = ?5 AND ended_at IS NULL",
                params![
                    now,
                    relay_bytes as i64,
                    file_bytes as i64,
                    end_reason,
                    session_id
                ],
            )?;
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

fn insert_user(
    conn: &Connection,
    username: &str,
    display_name: &str,
    email: &str,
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
        "INSERT INTO users (id, username, display_name, email, password_hash, role, disabled, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            &id,
            username,
            display_name,
            email,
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
            "SELECT id, username, display_name, email, role, disabled,
                    password_hash IS NOT NULL, created_at, updated_at, last_login_at
             FROM users WHERE id = ?1",
            [user_id],
            |r| {
                Ok(UserRecord {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    display_name: r.get(2)?,
                    email: r.get(3)?,
                    role: r.get(4)?,
                    disabled: r.get::<_, i64>(5)? != 0,
                    has_password: r.get(6)?,
                    created_at: r.get(7)?,
                    updated_at: r.get(8)?,
                    last_login_at: r.get(9)?,
                })
            },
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
        created_at: r.get(10)?,
        last_seen_at: r.get(11)?,
    })
}

fn get_owned_device(conn: &Connection, device_id: &str) -> StoreResult<Option<OwnedDeviceRecord>> {
    Ok(conn
        .query_row(
            "SELECT d.id, d.user_id, u.username, d.group_id, d.code, d.hostname, d.os,
                    d.alias, d.host_key, d.prefs_json, d.created_at, d.last_seen_at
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
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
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
        started_at: r.get(11)?,
        ended_at: r.get(12)?,
        relay_bytes: r.get::<_, i64>(13)?.max(0) as u64,
        file_bytes: r.get::<_, i64>(14)?.max(0) as u64,
        end_reason: r.get(15)?,
    })
}
