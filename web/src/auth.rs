use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, RETRY_AFTER, SET_COOKIE, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use sha2::{Digest, Sha256};

use crate::http::{App, Conn};

const COOKIE_NAME: &str = "airhand_auth";
const COOKIE_TTL_SECS: u64 = 86_400;
const AUTH_FAIL_WINDOW: Duration = Duration::from_secs(60);
const AUTH_MAX_FAILS_PER_IP: usize = 20;
const MAX_AUTH_LIMITER_IPS: usize = 4096;
const FAIL_DELAY: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CookieStatus {
    Missing,
    Valid,
    Invalid,
}

pub struct Auth {
    password_hash: [u8; 32],
    signing_key: [u8; 32],
    failures: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
}

impl Auth {
    pub fn new(password: String) -> Self {
        let password_hash: [u8; 32] = Sha256::digest(password.as_bytes()).into();
        Self {
            password_hash,
            signing_key: rand::random(),
            failures: Mutex::new(HashMap::new()),
        }
    }

    fn token_for_exp(&self, exp_unix: u64) -> String {
        let mut payload = Vec::with_capacity(19 + 8 + 32);
        payload.extend_from_slice(b"airhand-web-auth-v1\0");
        payload.extend_from_slice(&exp_unix.to_be_bytes());
        payload.extend_from_slice(&self.password_hash);
        let mac = hmac_sha256(&self.signing_key, &payload);
        format!("{exp_unix:016x}.{}", hex(&mac))
    }

    fn verify_token_at(&self, token: &str, now_unix: u64) -> bool {
        let Some((exp_hex, mac_hex)) = token.split_once('.') else {
            return false;
        };
        if exp_hex.len() != 16 || !exp_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        let Ok(exp) = u64::from_str_radix(exp_hex, 16) else {
            return false;
        };
        let Some(provided_mac) = decode_hex32(mac_hex) else {
            return false;
        };
        let mut payload = Vec::with_capacity(19 + 8 + 32);
        payload.extend_from_slice(b"airhand-web-auth-v1\0");
        payload.extend_from_slice(&exp.to_be_bytes());
        payload.extend_from_slice(&self.password_hash);
        let expected_mac = hmac_sha256(&self.signing_key, &payload);
        if !ct_eq_bytes(&provided_mac, &expected_mac) {
            return false;
        }
        exp > now_unix && exp <= now_unix.saturating_add(COOKIE_TTL_SECS + 60)
    }

    fn cookie_status(&self, headers: &HeaderMap) -> CookieStatus {
        let mut found: Option<&str> = None;
        for hv in headers.get_all(COOKIE) {
            let Ok(raw) = hv.to_str() else {
                return CookieStatus::Invalid;
            };
            for kv in raw.split(';') {
                if let Some(rest) = kv.trim().strip_prefix(COOKIE_NAME)
                    && let Some(val) = rest.strip_prefix('=')
                {
                    if found.is_some() {
                        return CookieStatus::Invalid;
                    }
                    found = Some(val.trim());
                }
            }
        }
        match found {
            None => CookieStatus::Missing,
            Some(tok) if self.verify_token_at(tok, now_unix()) => CookieStatus::Valid,
            Some(_) => CookieStatus::Invalid,
        }
    }

    #[cfg(test)]
    fn cookie_ok(&self, headers: &HeaderMap) -> bool {
        matches!(self.cookie_status(headers), CookieStatus::Valid)
    }

    fn basic(&self, headers: &HeaderMap) -> Option<bool> {
        let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
        let (scheme, encoded) = value.trim().split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("basic") {
            return None;
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .ok()?;
        let decoded = String::from_utf8_lossy(&decoded);
        let password = decoded.split_once(':').map_or("", |(_, p)| p);
        let candidate: [u8; 32] = Sha256::digest(password.as_bytes()).into();
        Some(ct_eq_bytes(&candidate, &self.password_hash))
    }

    fn set_cookie(&self, secure: bool) -> HeaderValue {
        let tok = self.token_for_exp(now_unix().saturating_add(COOKIE_TTL_SECS));
        let secure = if secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{COOKIE_NAME}={tok}; Max-Age={COOKIE_TTL_SECS}; Path=/; HttpOnly; SameSite=Strict{secure}"
        ))
        .expect("valid cookie")
    }

    fn clear_cookie(secure: bool) -> HeaderValue {
        let secure = if secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{COOKIE_NAME}=; Max-Age=0; Path=/; HttpOnly; SameSite=Strict{secure}"
        ))
        .expect("valid clear cookie")
    }

    fn is_limited(&self, ip: IpAddr, now: Instant) -> Option<u64> {
        let mut map = self.failures.lock().unwrap();
        let queue = map.get_mut(&ip)?;
        while queue
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= AUTH_FAIL_WINDOW)
        {
            queue.pop_front();
        }
        if queue.is_empty() {
            map.remove(&ip);
            return None;
        }
        if queue.len() >= AUTH_MAX_FAILS_PER_IP {
            let oldest = *queue.front().unwrap();
            let rem = AUTH_FAIL_WINDOW.saturating_sub(now.saturating_duration_since(oldest));
            Some(rem.as_secs().max(1))
        } else {
            None
        }
    }

    fn record_failure(&self, ip: IpAddr, now: Instant) -> Option<u64> {
        let mut map = self.failures.lock().unwrap();
        if !map.contains_key(&ip) && map.len() >= MAX_AUTH_LIMITER_IPS {
            map.retain(|_, q| {
                while q
                    .front()
                    .is_some_and(|t| now.saturating_duration_since(*t) >= AUTH_FAIL_WINDOW)
                {
                    q.pop_front();
                }
                !q.is_empty()
            });
            if map.len() >= MAX_AUTH_LIMITER_IPS
                && let Some(oldest_ip) = map
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied().unwrap_or(now))
                    .map(|(k, _)| *k)
            {
                map.remove(&oldest_ip);
            }
        }
        let queue = map.entry(ip).or_default();
        while queue
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= AUTH_FAIL_WINDOW)
        {
            queue.pop_front();
        }
        queue.push_back(now);
        if queue.len() >= AUTH_MAX_FAILS_PER_IP {
            let oldest = *queue.front().unwrap();
            let rem = AUTH_FAIL_WINDOW.saturating_sub(now.saturating_duration_since(oldest));
            Some(rem.as_secs().max(1))
        } else {
            None
        }
    }

    fn clear_failures(&self, ip: IpAddr) {
        self.failures.lock().unwrap().remove(&ip);
    }
}

pub async fn check(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    let Some(auth) = &app.auth else {
        return next.run(req).await;
    };
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    let conn = req.extensions().get::<Conn>().copied();
    let ip = crate::http::client_ip(req.headers(), peer, app.trust_proxy);
    let secure = crate::http::is_https_request(req.headers(), conn.as_ref(), peer, app.trust_proxy);

    let status = auth.cookie_status(req.headers());
    if status == CookieStatus::Valid {
        return next.run(req).await;
    }
    let had_bad_cookie = matches!(status, CookieStatus::Invalid);

    match auth.basic(req.headers()) {
        Some(true) => {
            if let Some(retry) = auth.is_limited(ip, Instant::now()) {
                return too_many_requests(retry);
            }
            auth.clear_failures(ip);
            let mut res = next.run(req).await;
            res.headers_mut()
                .append(SET_COOKIE, auth.set_cookie(secure));
            res
        }
        Some(false) => {
            if let Some(retry) = auth.record_failure(ip, Instant::now()) {
                return too_many_requests(retry);
            }
            tokio::time::sleep(FAIL_DELAY).await;
            unauthorized(had_bad_cookie, secure)
        }
        None => {
            if had_bad_cookie {
                if let Some(retry) = auth.record_failure(ip, Instant::now()) {
                    return too_many_requests(retry);
                }
                tokio::time::sleep(FAIL_DELAY).await;
                unauthorized(true, secure)
            } else {
                unauthorized(false, secure)
            }
        }
    }
}

fn unauthorized(clear_cookie: bool, secure: bool) -> Response {
    let mut res = (
        StatusCode::UNAUTHORIZED,
        [(
            WWW_AUTHENTICATE,
            HeaderValue::from_static(r#"Basic realm="Airhand Plus", charset="UTF-8""#),
        )],
        "Airhand Plus: password required",
    )
        .into_response();
    if clear_cookie {
        res.headers_mut()
            .append(SET_COOKIE, Auth::clear_cookie(secure));
    }
    res
}

fn too_many_requests(retry_after: u64) -> Response {
    let mut res = (
        StatusCode::TOO_MANY_REQUESTS,
        "Airhand Plus: too many authentication attempts",
    )
        .into_response();
    if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
        res.headers_mut().insert(RETRY_AFTER, v);
    }
    res
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn hmac_sha256(key: &[u8; 32], msg: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..32 {
        ipad[i] ^= key[i];
        opad[i] ^= key[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    outer.finalize().into()
}

fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut acc = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        acc |= std::hint::black_box(x ^ y);
    }
    std::hint::black_box(acc) == 0
}

fn decode_hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn headers(pairs: &[(axum::http::HeaderName, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(k.clone(), HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn basic_and_cookie() {
        let auth = Auth::new("s3cret:x".into());
        let basic = |user_pass: &str| {
            let enc = base64::engine::general_purpose::STANDARD.encode(user_pass);
            auth.basic(&headers(&[(AUTHORIZATION, &format!("Basic {enc}"))]))
        };
        assert_eq!(basic("anyone:s3cret:x"), Some(true));
        assert_eq!(basic(":s3cret:x"), Some(true));
        assert_eq!(basic("anyone:wrong"), Some(false));
        assert_eq!(basic("no-colon"), Some(false));
        assert_eq!(auth.basic(&headers(&[(AUTHORIZATION, "Bearer x")])), None);
        assert_eq!(auth.basic(&HeaderMap::new()), None);

        let cookie = auth.set_cookie(true);
        let cookie = cookie.to_str().unwrap();
        assert!(cookie.contains("Max-Age=86400"), "{cookie}");
        assert!(cookie.ends_with("; Secure"), "{cookie}");
        let pair = cookie.split(';').next().unwrap();
        assert!(auth.cookie_ok(&headers(&[(COOKIE, &format!("a=b; {pair}; c=d"))])));
        // Reject duplicate airhand_auth cookies (cookie shadowing)
        assert!(!auth.cookie_ok(&headers(&[(COOKIE, &format!("{pair}; {pair}"))])));
        // Reject same-password distinct Auth instance (non-deterministic key)
        let other_same_pw = Auth::new("s3cret:x".into());
        assert!(!other_same_pw.cookie_ok(&headers(&[(COOKIE, pair)])));
        // Reject expired token even with valid HMAC
        let expired_tok = auth.token_for_exp(now_unix().saturating_sub(10));
        assert!(!auth.cookie_ok(&headers(&[(
            COOKIE,
            &format!("{COOKIE_NAME}={expired_tok}")
        )])));
        assert!(!auth.cookie_ok(&headers(&[(COOKIE, "airhand_auth=nope")])));
        assert!(!auth.cookie_ok(&HeaderMap::new()));
        assert!(!Auth::new("other".into()).cookie_ok(&headers(&[(COOKIE, pair)])));
    }

    #[test]
    fn rate_limits_per_ip_failures_and_clears_on_success() {
        let auth = Auth::new("s3cret".into());
        let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 10));
        let now = Instant::now();
        for i in 1..AUTH_MAX_FAILS_PER_IP {
            assert_eq!(
                auth.record_failure(ip, now + Duration::from_millis(i as u64)),
                None
            );
        }
        let limited = auth.record_failure(ip, now + Duration::from_millis(AUTH_MAX_FAILS_PER_IP as u64));
        assert!(limited.is_some());
        assert!(auth.is_limited(ip, now + Duration::from_secs(1)).is_some());
        auth.clear_failures(ip);
        assert_eq!(auth.is_limited(ip, now + Duration::from_secs(1)), None);
    }
}
