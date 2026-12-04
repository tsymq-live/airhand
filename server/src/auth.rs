//! 密码哈希（Argon2id）、会话/设备令牌生成、桌面端 OAuth `login_ticket` 临时状态与认证防爆破。

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::oauth::OAuthProvider;

const TICKET_TTL: Duration = Duration::from_secs(300);
const OAUTH_STATE_TTL: Duration = Duration::from_secs(600);
const AUTH_LIMIT_WINDOW: Duration = Duration::from_secs(300);
const AUTH_LIMIT_MAX_FAILS: usize = 10;

pub const USER_SESSION_TTL_SECS: i64 = 30 * 24 * 3600;

/// 用户名校验：3~32 位 ASCII 字母/数字/`_`/`-`/`.`，首字符须为字母或数字。
pub fn validate_username(username: &str) -> Result<(), &'static str> {
    if username.len() < 3 || username.len() > 32 {
        return Err("username must be 3 to 32 characters");
    }
    if !username
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        return Err("username must start with an ASCII letter or digit");
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("username may only contain ASCII letters, digits, '_', '-', and '.'");
    }
    Ok(())
}

/// 密码校验：8~128 字节。
pub fn validate_password(password: &str) -> Result<(), &'static str> {
    if password.len() < 8 || password.len() > 128 {
        return Err("password must be 8 to 128 characters");
    }
    Ok(())
}

/// 使用 Argon2id 计算密码哈希（同步 CPU 密集型，异步 handler 中请配合 `spawn_blocking`）。
pub fn hash_password(password: &str) -> Result<String> {
    let salt_bytes: [u8; 16] = rand::random();
    let salt =
        SaltString::encode_b64(&salt_bytes).map_err(|e| anyhow!("salt encode error: {e}"))?;
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow!("argon2 hash error: {e}"))?;
    Ok(hash.to_string())
}

/// 校验明文密码是否匹配已存的 Argon2id 哈希。
pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn generate_user_token() -> String {
    let bytes: [u8; 32] = rand::random();
    format!("ahs_{}", URL_SAFE_NO_PAD.encode(bytes))
}

pub fn generate_device_token() -> String {
    let bytes: [u8; 32] = rand::random();
    format!("ahd_{}", URL_SAFE_NO_PAD.encode(bytes))
}

pub fn generate_relay_node_token() -> String {
    let bytes: [u8; 32] = rand::random();
    format!("ahn_{}", URL_SAFE_NO_PAD.encode(bytes))
}

pub fn generate_secret() -> String {
    let bytes: [u8; 24] = rand::random();
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn generate_invite_code() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let raw: [u8; 10] = rand::random();
    raw.iter()
        .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
        .collect()
}

pub fn hash_token(token: &str) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"airhand token v1\0");
    h.update(token.as_bytes());
    h.finalize().to_vec()
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ───────────────────────────── 桌面端登录 Ticket ─────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketUser {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: String,
}

#[derive(Clone)]
enum TicketState {
    Pending,
    Approved { token: String, user: TicketUser },
}

struct TicketEntry {
    poll_secret: String,
    #[allow(dead_code)]
    client_name: String,
    state: TicketState,
    created_at: Instant,
}

pub enum PollTicketResult {
    NotFound,
    Unauthorized,
    Pending,
    Approved { token: String, user: TicketUser },
}

/// 桌面客户端调起系统浏览器登录时使用的一次性 `login_ticket` 存储。
#[derive(Default)]
pub struct LoginTicketStore {
    entries: Mutex<HashMap<String, TicketEntry>>,
}

impl LoginTicketStore {
    pub fn create(&self, client_name: String) -> (String, String) {
        let ticket_id = format!("tkt_{}", generate_secret());
        let poll_secret = generate_secret();
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        map.retain(|_, v| now - v.created_at < TICKET_TTL);
        map.insert(
            ticket_id.clone(),
            TicketEntry {
                poll_secret: poll_secret.clone(),
                client_name,
                state: TicketState::Pending,
                created_at: now,
            },
        );
        (ticket_id, poll_secret)
    }

    pub fn is_pending(&self, ticket_id: &str) -> bool {
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        if let Some(entry) = map.get(ticket_id) {
            if now - entry.created_at >= TICKET_TTL {
                map.remove(ticket_id);
                return false;
            }
            matches!(entry.state, TicketState::Pending)
        } else {
            false
        }
    }

    pub fn approve(&self, ticket_id: &str, token: String, user: TicketUser) -> bool {
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        let Some(entry) = map.get_mut(ticket_id) else {
            return false;
        };
        if now - entry.created_at >= TICKET_TTL {
            map.remove(ticket_id);
            return false;
        }
        if !matches!(entry.state, TicketState::Pending) {
            return false;
        }
        entry.state = TicketState::Approved { token, user };
        true
    }

    pub fn poll(&self, ticket_id: &str, poll_secret: &str) -> PollTicketResult {
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        let Some(entry) = map.get(ticket_id) else {
            return PollTicketResult::NotFound;
        };
        if now - entry.created_at >= TICKET_TTL {
            map.remove(ticket_id);
            return PollTicketResult::NotFound;
        }
        if !ct_eq(entry.poll_secret.as_bytes(), poll_secret.as_bytes()) {
            return PollTicketResult::Unauthorized;
        }
        match &entry.state {
            TicketState::Pending => PollTicketResult::Pending,
            TicketState::Approved { .. } => {
                let Some(removed) = map.remove(ticket_id) else {
                    return PollTicketResult::NotFound;
                };
                match removed.state {
                    TicketState::Approved { token, user } => {
                        PollTicketResult::Approved { token, user }
                    }
                    TicketState::Pending => PollTicketResult::Pending,
                }
            }
        }
    }

    pub fn cleanup(&self) {
        let now = Instant::now();
        self.entries
            .lock()
            .unwrap()
            .retain(|_, v| now - v.created_at < TICKET_TTL);
    }
}

// ───────────────────────────── OAuth CSRF State ─────────────────────────────

#[derive(Debug, Clone)]
pub enum OAuthMode {
    Login,
    Link { user_id: String },
}

#[derive(Debug, Clone)]
pub struct OAuthPending {
    pub provider: OAuthProvider,
    pub mode: OAuthMode,
    pub ticket_id: Option<String>,
    pub invite_code: Option<String>,
    pub redirect: Option<String>,
    pub redirect_uri: String,
    pub created_at: Instant,
}

#[derive(Default)]
pub struct OAuthStateStore {
    entries: Mutex<HashMap<String, OAuthPending>>,
}

impl OAuthStateStore {
    pub fn insert(&self, pending: OAuthPending) -> String {
        let state = generate_secret();
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        map.retain(|_, v| now - v.created_at < OAUTH_STATE_TTL);
        map.insert(state.clone(), pending);
        state
    }

    pub fn take(&self, state: &str) -> Option<OAuthPending> {
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        map.remove(state)
            .filter(|v| now - v.created_at < OAUTH_STATE_TTL)
    }

    pub fn cleanup(&self) {
        let now = Instant::now();
        self.entries
            .lock()
            .unwrap()
            .retain(|_, v| now - v.created_at < OAUTH_STATE_TTL);
    }
}

// ───────────────────────────── 登录/注册防爆破限速 ─────────────────────────────

fn rate_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return IpAddr::V4(v4);
            }
            let mut seg = v6.segments();
            seg[4..].fill(0);
            IpAddr::V6(seg.into())
        }
    }
}

#[derive(Default)]
pub struct AuthRateLimiter {
    fails: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
}

impl AuthRateLimiter {
    pub fn is_limited(&self, ip: IpAddr) -> bool {
        let key = rate_key(ip);
        let now = Instant::now();
        let mut map = self.fails.lock().unwrap();
        let Some(q) = map.get_mut(&key) else {
            return false;
        };
        while q.front().is_some_and(|t| now - *t >= AUTH_LIMIT_WINDOW) {
            q.pop_front();
        }
        q.len() >= AUTH_LIMIT_MAX_FAILS
    }

    pub fn record_failure(&self, ip: IpAddr) {
        let key = rate_key(ip);
        let now = Instant::now();
        let mut map = self.fails.lock().unwrap();
        let q = map.entry(key).or_default();
        while q.front().is_some_and(|t| now - *t >= AUTH_LIMIT_WINDOW) {
            q.pop_front();
        }
        q.push_back(now);
    }

    pub fn reset(&self, ip: IpAddr) {
        self.fails.lock().unwrap().remove(&rate_key(ip));
    }

    pub fn cleanup(&self) {
        let now = Instant::now();
        self.fails.lock().unwrap().retain(|_, q| {
            while q.front().is_some_and(|t| now - *t >= AUTH_LIMIT_WINDOW) {
                q.pop_front();
            }
            !q.is_empty()
        });
    }
}
