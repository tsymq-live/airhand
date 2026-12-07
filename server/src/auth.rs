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

pub const TICKET_TTL: Duration = Duration::from_secs(600);
const OAUTH_STATE_TTL: Duration = Duration::from_secs(600);
const AUTH_LIMIT_WINDOW: Duration = Duration::from_secs(300);
const AUTH_LIMIT_MAX_FAILS: usize = 10;
const AUTH_MAX_PAIR_FAILURES: usize = 8;
const AUTH_MAX_ID_FAILURES: usize = 30;
const MAX_TICKETS: usize = 10_000;
const MAX_LOGIN_CHALLENGES: usize = 10_000;
const MAX_OAUTH_STATES: usize = 10_000;
const MAX_RATE_KEYS: usize = 50_000;

pub const USER_SESSION_TTL_SECS: i64 = 30 * 24 * 3600;
pub const EMAIL_CODE_TTL_SECS: i64 = 600;
pub const EMAIL_CODE_MAX_ATTEMPTS: i64 = 5;
pub const EMAIL_CODE_COOLDOWN_SECS: u64 = 60;
const LOGIN_CHALLENGE_TTL: Duration = Duration::from_secs(600);
const EMAIL_IP_LIMIT_WINDOW: Duration = Duration::from_secs(600);
const EMAIL_IP_LIMIT_MAX_SENDS: usize = 15;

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

pub fn validate_password(password: &str) -> Result<(), &'static str> {
    if password.len() < 8 || password.len() > 128 {
        return Err("password must be 8 to 128 characters");
    }
    Ok(())
}

pub fn validate_email(email: &str) -> Result<(), &'static str> {
    let trimmed = email.trim();
    if trimmed.len() < 3 || trimmed.len() > 128 {
        return Err("email must be 3 to 128 characters");
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | ',' | ';'))
    {
        return Err("email contains invalid characters");
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return Err("invalid email address");
    };
    if local.is_empty() || local.len() > 64 || domain.is_empty() || domain.contains('@') {
        return Err("invalid email address");
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return Err("invalid email address");
    }
    if !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return Err("invalid email domain");
    }
    if !domain
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err("invalid email domain");
    }
    if domain
        .split('.')
        .any(|label| label.is_empty() || label.starts_with('-') || label.ends_with('-'))
    {
        return Err("invalid email domain");
    }
    Ok(())
}

pub fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

pub fn mask_email(email: &str) -> String {
    let trimmed = email.trim();
    let Some((local, domain)) = trimmed.split_once('@') else {
        return "***".to_string();
    };
    let chars: Vec<char> = local.chars().collect();
    let masked_local = match chars.len() {
        0 => "*".to_string(),
        1 => format!("{}*", chars[0]),
        2 => format!("{}*", chars[0]),
        _ => format!("{}***{}", chars[0], chars[chars.len() - 1]),
    };
    format!("{masked_local}@{domain}")
}

pub fn generate_email_code() -> String {
    const BOUND: u32 = (u32::MAX / 1_000_000) * 1_000_000;
    loop {
        let v: u32 = rand::random();
        if v < BOUND {
            return format!("{:06}", v % 1_000_000);
        }
    }
}

pub fn hash_email_code(purpose: &str, email_lower: &str, code: &str) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"airhand email code v1\0");
    h.update(purpose.as_bytes());
    h.update(b"\0");
    h.update(email_lower.as_bytes());
    h.update(b"\0");
    h.update(code.trim().as_bytes());
    h.finalize().to_vec()
}

pub fn hash_password(password: &str) -> Result<String> {
    let salt_bytes: [u8; 16] = rand::random();
    let salt =
        SaltString::encode_b64(&salt_bytes).map_err(|e| anyhow!("salt encode error: {e}"))?;
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow!("argon2 hash error: {e}"))?;
    Ok(hash.to_string())
}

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

pub fn generate_pkce_verifier() -> String {
    let bytes: [u8; 32] = rand::random();
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn random_hex(nbytes: usize) -> String {
    use rand::RngCore as _;
    let mut buf = vec![0u8; nbytes];
    rand::rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn hash_token(token: &str) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"airhand token v1\0");
    h.update(token.as_bytes());
    h.finalize().to_vec()
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(x ^ y);
    }
    std::hint::black_box(diff) == 0
}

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
        while map.len() >= MAX_TICKETS {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, v)| v.created_at)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            } else {
                break;
            }
        }
        map.insert(
            ticket_id.clone(),
            TicketEntry {
                poll_secret: poll_secret.clone(),
                client_name: client_name.trim().chars().take(64).collect(),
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

    pub fn pending_client_name(&self, ticket_id: &str) -> Option<String> {
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        let entry = map.get(ticket_id)?;
        if now - entry.created_at >= TICKET_TTL {
            map.remove(ticket_id);
            return None;
        }
        if !matches!(entry.state, TicketState::Pending) || entry.client_name.is_empty() {
            return None;
        }
        Some(entry.client_name.clone())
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

#[derive(Debug, Clone)]
pub struct LoginChallenge {
    pub user_id: String,
    pub username: String,
    pub email: String,
    pub pending_email: Option<String>,
    pub needs_email_binding: bool,
    pub client_type: String,
    pub client_name: String,
    pub ticket_id: Option<String>,
    pub created_at: Instant,
}

#[derive(Default)]
pub struct LoginChallengeStore {
    entries: Mutex<HashMap<String, LoginChallenge>>,
}

impl LoginChallengeStore {
    pub fn create(&self, mut challenge: LoginChallenge) -> String {
        let token = format!("lch_{}", generate_secret());
        let now = Instant::now();
        challenge.created_at = now;
        let mut map = self.entries.lock().unwrap();
        map.retain(|_, v| now - v.created_at < LOGIN_CHALLENGE_TTL);
        while map.len() >= MAX_LOGIN_CHALLENGES {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, v)| v.created_at)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            } else {
                break;
            }
        }
        map.insert(token.clone(), challenge);
        token
    }

    pub fn get(&self, token: &str) -> Option<LoginChallenge> {
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        if let Some(entry) = map.get(token) {
            if now - entry.created_at >= LOGIN_CHALLENGE_TTL {
                map.remove(token);
                return None;
            }
            return Some(entry.clone());
        }
        None
    }

    pub fn set_pending_email(&self, token: &str, email: String) -> Option<LoginChallenge> {
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        let entry = map.get_mut(token)?;
        if now - entry.created_at >= LOGIN_CHALLENGE_TTL {
            map.remove(token);
            return None;
        }
        entry.pending_email = Some(email);
        Some(entry.clone())
    }

    pub fn take(&self, token: &str) -> Option<LoginChallenge> {
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        map.remove(token)
            .filter(|v| now - v.created_at < LOGIN_CHALLENGE_TTL)
    }

    pub fn cleanup(&self) {
        let now = Instant::now();
        self.entries
            .lock()
            .unwrap()
            .retain(|_, v| now - v.created_at < LOGIN_CHALLENGE_TTL);
    }
}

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
    pub pkce_verifier: String,
    pub cookie_nonce: String,
    pub created_at: Instant,
}

#[derive(Default)]
pub struct OAuthStateStore {
    entries: Mutex<HashMap<String, OAuthPending>>,
}

impl OAuthStateStore {
    pub fn insert(&self, mut pending: OAuthPending) -> String {
        let state = generate_secret();
        let mut map = self.entries.lock().unwrap();
        let now = Instant::now();
        pending.created_at = now;
        map.retain(|_, v| now - v.created_at < OAUTH_STATE_TTL);
        while map.len() >= MAX_OAUTH_STATES {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, v)| v.created_at)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            } else {
                break;
            }
        }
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

fn norm_rate_id(identifier: &str) -> String {
    identifier
        .trim()
        .to_ascii_lowercase()
        .chars()
        .take(128)
        .collect()
}

fn prune_deque_map<K: Eq + std::hash::Hash + Clone>(
    map: &mut HashMap<K, VecDeque<Instant>>,
    now: Instant,
    window: Duration,
    max_keys: usize,
) {
    if map.len() < max_keys {
        return;
    }
    map.retain(|_, q| {
        while q.front().is_some_and(|t| now - *t >= window) {
            q.pop_front();
        }
        !q.is_empty()
    });
    while map.len() >= max_keys {
        let Some(oldest) = map
            .iter()
            .min_by_key(|(_, q)| q.back().copied())
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        map.remove(&oldest);
    }
}

fn push_failure_bounded<K: Eq + std::hash::Hash + Clone>(
    map: &mut HashMap<K, VecDeque<Instant>>,
    key: K,
    now: Instant,
    window: Duration,
) {
    if !map.contains_key(&key) {
        prune_deque_map(map, now, window, MAX_RATE_KEYS);
    }
    let q = map.entry(key).or_default();
    while q.front().is_some_and(|t| now - *t >= window) {
        q.pop_front();
    }
    q.push_back(now);
}

fn check_deque_limit<K: Eq + std::hash::Hash>(
    map: &mut HashMap<K, VecDeque<Instant>>,
    key: &K,
    now: Instant,
    window: Duration,
    max: usize,
) -> bool {
    let Some(q) = map.get_mut(key) else {
        return false;
    };
    while q.front().is_some_and(|t| now - *t >= window) {
        q.pop_front();
    }
    q.len() >= max
}

#[derive(Default)]
pub struct AuthRateLimiter {
    fails: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
    by_pair: Mutex<HashMap<(IpAddr, String), VecDeque<Instant>>>,
    by_id: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl AuthRateLimiter {
    pub fn is_limited(&self, ip: IpAddr) -> bool {
        let key = rate_key(ip);
        let now = Instant::now();
        let mut map = self.fails.lock().unwrap();
        check_deque_limit(&mut map, &key, now, AUTH_LIMIT_WINDOW, AUTH_LIMIT_MAX_FAILS)
    }

    pub fn is_limited_for(&self, ip: IpAddr, identifier: &str) -> bool {
        if self.is_limited(ip) {
            return true;
        }
        let norm = norm_rate_id(identifier);
        if norm.is_empty() {
            return false;
        }
        let now = Instant::now();
        let key = rate_key(ip);
        {
            let mut pairs = self.by_pair.lock().unwrap();
            if check_deque_limit(
                &mut pairs,
                &(key, norm.clone()),
                now,
                AUTH_LIMIT_WINDOW,
                AUTH_MAX_PAIR_FAILURES,
            ) {
                return true;
            }
        }
        let mut ids = self.by_id.lock().unwrap();
        check_deque_limit(&mut ids, &norm, now, AUTH_LIMIT_WINDOW, AUTH_MAX_ID_FAILURES)
    }

    pub fn record_failure(&self, ip: IpAddr) {
        let key = rate_key(ip);
        let now = Instant::now();
        let mut map = self.fails.lock().unwrap();
        push_failure_bounded(&mut map, key, now, AUTH_LIMIT_WINDOW);
    }

    pub fn record_failure_for(&self, ip: IpAddr, identifier: &str) {
        let key = rate_key(ip);
        let now = Instant::now();
        {
            let mut map = self.fails.lock().unwrap();
            push_failure_bounded(&mut map, key, now, AUTH_LIMIT_WINDOW);
        }
        let norm = norm_rate_id(identifier);
        if !norm.is_empty() {
            {
                let mut pairs = self.by_pair.lock().unwrap();
                push_failure_bounded(&mut pairs, (key, norm.clone()), now, AUTH_LIMIT_WINDOW);
            }
            let mut ids = self.by_id.lock().unwrap();
            push_failure_bounded(&mut ids, norm, now, AUTH_LIMIT_WINDOW);
        }
    }

    pub fn reset(&self, ip: IpAddr) {
        self.fails.lock().unwrap().remove(&rate_key(ip));
    }

    pub fn reset_for(&self, ip: IpAddr, identifier: &str) {
        let key = rate_key(ip);
        self.fails.lock().unwrap().remove(&key);
        let norm = norm_rate_id(identifier);
        if !norm.is_empty() {
            self.by_pair.lock().unwrap().remove(&(key, norm));
        }
    }

    pub fn cleanup(&self) {
        let now = Instant::now();
        let retain_fresh = |q: &mut VecDeque<Instant>| {
            while q.front().is_some_and(|t| now - *t >= AUTH_LIMIT_WINDOW) {
                q.pop_front();
            }
            !q.is_empty()
        };
        self.fails.lock().unwrap().retain(|_, q| retain_fresh(q));
        self.by_pair.lock().unwrap().retain(|_, q| retain_fresh(q));
        self.by_id.lock().unwrap().retain(|_, q| retain_fresh(q));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailRateLimitError {
    Cooldown(u64),
    IpLimited,
}

#[derive(Default)]
struct EmailLimiterInner {
    per_target: HashMap<(String, String), Instant>,
    per_ip: HashMap<IpAddr, VecDeque<Instant>>,
}

#[derive(Default)]
pub struct EmailSendRateLimiter {
    inner: Mutex<EmailLimiterInner>,
}

impl EmailSendRateLimiter {
    pub fn check_and_reserve(
        &self,
        ip: IpAddr,
        purpose: &str,
        email_lower: &str,
    ) -> Result<(), EmailRateLimitError> {
        let now = Instant::now();
        let cooldown = Duration::from_secs(EMAIL_CODE_COOLDOWN_SECS);
        let target_key = (purpose.to_string(), email_lower.to_string());
        let ip_key = rate_key(ip);
        let mut g = self.inner.lock().unwrap();

        if let Some(last) = g.per_target.get(&target_key).copied() {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < cooldown {
                let rem = EMAIL_CODE_COOLDOWN_SECS.saturating_sub(elapsed.as_secs()).max(1);
                return Err(EmailRateLimitError::Cooldown(rem));
            }
        }

        if !g.per_ip.contains_key(&ip_key) {
            prune_deque_map(&mut g.per_ip, now, EMAIL_IP_LIMIT_WINDOW, MAX_RATE_KEYS);
        }
        let ip_limited = {
            let q = g.per_ip.entry(ip_key).or_default();
            while q.front().is_some_and(|t| now - *t >= EMAIL_IP_LIMIT_WINDOW) {
                q.pop_front();
            }
            q.len() >= EMAIL_IP_LIMIT_MAX_SENDS
        };
        if ip_limited {
            return Err(EmailRateLimitError::IpLimited);
        }

        if !g.per_target.contains_key(&target_key) && g.per_target.len() >= MAX_RATE_KEYS {
            g.per_target
                .retain(|_, t| now.saturating_duration_since(*t) < cooldown);
            while g.per_target.len() >= MAX_RATE_KEYS {
                let Some(oldest) = g
                    .per_target
                    .iter()
                    .min_by_key(|(_, t)| **t)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                g.per_target.remove(&oldest);
            }
        }

        g.per_ip.get_mut(&ip_key).unwrap().push_back(now);
        g.per_target.insert(target_key, now);
        Ok(())
    }

    pub fn release_email_cooldown(&self, purpose: &str, email_lower: &str) {
        let key = (purpose.to_string(), email_lower.to_string());
        self.inner.lock().unwrap().per_target.remove(&key);
    }

    pub fn cleanup(&self) {
        let now = Instant::now();
        let cooldown = Duration::from_secs(EMAIL_CODE_COOLDOWN_SECS);
        let mut g = self.inner.lock().unwrap();
        g.per_target
            .retain(|_, t| now.saturating_duration_since(*t) < cooldown);
        g.per_ip.retain(|_, q| {
            while q.front().is_some_and(|t| now - *t >= EMAIL_IP_LIMIT_WINDOW) {
                q.pop_front();
            }
            !q.is_empty()
        });
    }
}
