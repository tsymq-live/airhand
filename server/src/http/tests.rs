//! HTTP/HTTPS 控制平面 API、CSRF 防护、桌面端 Ticket、OAuth2 引导与 RBAC 集成测试。

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::header::{COOKIE, HOST, ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::broker::{Broker, Config};
use crate::oauth::{OAuthProfile, OAuthProvider};
use crate::store::StoreError;

use super::{HttpState, router};

fn setup_router() -> (Router, HttpState, Arc<Broker>) {
    let broker = Broker::new(Config {
        max_sessions_per_host: 4,
        db: None,
        max_conns_per_ip: Config::DEFAULT_MAX_CONNS_PER_IP,
        new_codes_per_ip: Config::DEFAULT_NEW_CODES_PER_IP,
        connects_per_minute: Config::DEFAULT_CONNECTS_PER_MINUTE,
        file_limit: Some(50 << 20),
    })
    .unwrap();
    let state = HttpState::new(broker.clone()).unwrap();
    let app = router(state.clone());
    (app, state, broker)
}

async fn call_raw(app: &Router, req: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

async fn call_json(
    app: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    extra_headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let req = if let Some(json_body) = body {
        builder
            .header("content-type", "application/json")
            .body(Body::from(json_body.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let (status, headers, bytes) = call_raw(app, req).await;
    let val = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, headers, val)
}

fn extract_cookie_pair(headers: &HeaderMap) -> String {
    let set_cookie = headers
        .get(SET_COOKIE)
        .expect("missing Set-Cookie header")
        .to_str()
        .unwrap();
    set_cookie.split(';').next().unwrap().to_string()
}

async fn setup_admin(app: &Router) -> (String, String) {
    let (st, hdrs, body) = call_json(
        app,
        Method::POST,
        "/api/setup",
        Some(json!({
            "username": "admin",
            "password": "adminpassword123",
            "displayName": "Root Admin"
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup failed: {body}");
    let tok = body["sessionToken"].as_str().unwrap().to_string();
    let cookie = extract_cookie_pair(&hdrs);
    (tok, cookie)
}

#[tokio::test]
async fn setup_wizard_health_and_placeholder() {
    let (app, _, _) = setup_router();

    let (st, hdrs, raw) = call_raw(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(hdrs.get("x-frame-options").unwrap(), "DENY");
    let html = String::from_utf8(raw).unwrap();
    assert!(
        html.contains("Airhand Account &amp; Admin")
            || html.contains("Airhand Account &amp; Relay")
    );

    let (st, hdrs, health) = call_json(&app, Method::GET, "/api/health", None, &[]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("cache-control").unwrap(), "no-store");
    assert_eq!(health["ok"], true);
    assert_eq!(health["needsSetup"], true);
    assert_eq!(health["registrationMode"], "admin_only");
    assert_eq!(health["guestRelayKbps"], 1000);
    assert_eq!(health["oauth"]["google"], false);

    let (st, _, status_body) = call_json(&app, Method::GET, "/api/setup/status", None, &[]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(status_body["needsSetup"], true);

    let (_tok, _cookie) = setup_admin(&app).await;

    let (st, _, status_after) = call_json(&app, Method::GET, "/api/setup/status", None, &[]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(status_after["needsSetup"], false);

    // Replay /api/setup must return 409 setup_completed
    let (st, _, replay) = call_json(
        &app,
        Method::POST,
        "/api/setup",
        Some(json!({ "username": "admin2", "password": "adminpassword123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(replay["error"], "setup_completed");
}

#[tokio::test]
async fn registration_modes_admin_only_invite_open() {
    let (app, _, _) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    // 1. admin_only (default): registration rejected
    let (st, _, body) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "username": "alice", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "registration_disabled");

    // 2. Switch to invite mode
    let (st, _, _) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({ "registrationMode": "invite" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Missing invite -> 400
    let (st, _, body) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "username": "alice", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invite_required");

    // Invalid invite -> 400
    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "username": "alice", "password": "password123", "inviteCode": "BADCODE999" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Create 1-use invite
    let (st, _, inv) = call_json(
        &app,
        Method::POST,
        "/api/admin/invites",
        Some(json!({ "maxUses": 1, "note": "beta tester" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let code = inv["invite"]["code"].as_str().unwrap();

    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "username": "alice", "password": "password123", "inviteCode": code })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Exhausted invite -> 400
    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "username": "bob", "password": "password123", "inviteCode": code })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 3. Switch to open mode
    let (st, _, _) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({ "registrationMode": "open" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, reg_bob) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "username": "bob", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(reg_bob["user"]["username"], "bob");
}

#[tokio::test]
async fn login_csrf_cookies_bearer_logout_sessions_and_portal() {
    let (app, _, _) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(json!({ "username": "bob", "password": "password123" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Wrong password -> 401
    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "bob", "password": "wrongpassword" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Right password -> 200 + Cookie + Token
    let (st, hdrs, body) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "bob", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let bob_tok = body["sessionToken"].as_str().unwrap().to_string();
    let bob_auth = format!("Bearer {bob_tok}");
    let bob_cookie = extract_cookie_pair(&hdrs);

    // Cookie CSRF: missing Origin and X-Requested-With -> 403
    let (st, _, csrf_err) = call_json(
        &app,
        Method::PATCH,
        "/api/account/profile",
        Some(json!({ "displayName": "Bob" })),
        &[
            (COOKIE.as_str(), &bob_cookie),
            (HOST.as_str(), "localhost:8443"),
        ],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(csrf_err["error"], "csrf_failed");

    // Cookie CSRF: mismatched port on Origin -> 403
    let (st, _, _) = call_json(
        &app,
        Method::PATCH,
        "/api/account/profile",
        Some(json!({ "displayName": "Bob" })),
        &[
            (COOKIE.as_str(), &bob_cookie),
            (HOST.as_str(), "localhost:8443"),
            (ORIGIN.as_str(), "http://localhost:9999"),
        ],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Cookie CSRF: matching Origin -> 200
    let (st, _, updated) = call_json(
        &app,
        Method::PATCH,
        "/api/account/profile",
        Some(json!({ "displayName": "Bob Builder", "email": "bob@example.com" })),
        &[
            (COOKIE.as_str(), &bob_cookie),
            (HOST.as_str(), "localhost:8443"),
            (ORIGIN.as_str(), "http://localhost:8443"),
        ],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(updated["user"]["displayName"], "Bob Builder");

    // Cookie CSRF: X-Requested-With allowed
    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/account/password",
        Some(json!({ "currentPassword": "password123", "newPassword": "newpassword456" })),
        &[
            (COOKIE.as_str(), &bob_cookie),
            ("x-requested-with", "AirhandWeb"),
        ],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Bearer bypasses Origin/X-Requested-With
    let (st, _, me) = call_json(
        &app,
        Method::GET,
        "/api/auth/me",
        None,
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(me["user"]["email"], "bob@example.com");

    // Sessions list + logout invalidates session
    let (st, _, sess_list) = call_json(
        &app,
        Method::GET,
        "/api/account/sessions",
        None,
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sess_list["sessions"].as_array().unwrap().len(), 1);

    let (st, hdrs, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/logout",
        None,
        &[
            (COOKIE.as_str(), &bob_cookie),
            (HOST.as_str(), "localhost:8443"),
            (ORIGIN.as_str(), "http://localhost:8443"),
        ],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        hdrs.get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );

    // Revoked token no longer works
    let (st, _, _) = call_json(
        &app,
        Method::GET,
        "/api/auth/me",
        None,
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Connection history endpoint works with new password login
    let (st, _, login2) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "bob", "password": "newpassword456" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let bob_auth2 = format!("Bearer {}", login2["sessionToken"].as_str().unwrap());
    let (st, _, conn_logs) = call_json(
        &app,
        Method::GET,
        "/api/account/connections",
        None,
        &[("authorization", &bob_auth2)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(conn_logs["logs"].is_array());
}

#[tokio::test]
async fn desktop_login_ticket_lifecycle() {
    let (app, _, _) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(json!({ "username": "alice", "password": "password123" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // 1. Create ticket
    let (st, _, tkt) = call_json(
        &app,
        Method::POST,
        "/api/auth/ticket",
        Some(json!({ "clientName": "Alice Laptop" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tid = tkt["ticketId"].as_str().unwrap();
    let secret = tkt["pollSecret"].as_str().unwrap();

    // Missing/wrong secret -> 401
    let (st, _, _) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/ticket/{tid}"),
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, _, _) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/ticket/{tid}?pollSecret=wrong"),
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Pending
    let (st, _, poll) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/ticket/{tid}"),
        None,
        &[("x-poll-secret", secret)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(poll["status"], "pending");

    // Approve via password login with ticketId
    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({
            "username": "alice",
            "password": "password123",
            "ticketId": tid
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Poll retrieves approved desktop token once, then ticket is consumed
    let (st, _, approved) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/ticket/{tid}?pollSecret={secret}"),
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(approved["status"], "approved");
    let desktop_tok = approved["token"].as_str().unwrap();
    assert!(desktop_tok.starts_with("ahs_"));
    assert_eq!(approved["user"]["username"], "alice");

    let (st, _, _) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/ticket/{tid}?pollSecret={secret}"),
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Verify issued desktop token works on /api/auth/me
    let (st, _, me) = call_json(
        &app,
        Method::GET,
        "/api/auth/me",
        None,
        &[("authorization", &format!("Bearer {desktop_tok}"))],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(me["user"]["username"], "alice");

    // 2. Also test explicit /api/auth/ticket/{id}/approve with already-logged-in user
    let (st, _, tkt2) = call_json(&app, Method::POST, "/api/auth/ticket", None, &[]).await;
    assert_eq!(st, StatusCode::CREATED);
    let tid2 = tkt2["ticketId"].as_str().unwrap();
    let sec2 = tkt2["pollSecret"].as_str().unwrap();
    let (st, _, _) = call_json(
        &app,
        Method::POST,
        &format!("/api/auth/ticket/{tid2}/approve"),
        None,
        &[("authorization", &format!("Bearer {desktop_tok}"))],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, app2) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/ticket/{tid2}?pollSecret={sec2}"),
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(app2["status"], "approved");
}

#[tokio::test]
async fn oauth_start_urls_and_account_linking_invariants() {
    let (app, state, _) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    // Disabled by default
    let (st, _, body) = call_json(
        &app,
        Method::GET,
        "/api/auth/oauth/google/start?format=json",
        None,
        &[(HOST.as_str(), "localhost:8443")],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "oauth_disabled");

    // Enable Google, GitHub, WeChat + publicApiUrl via admin settings
    let (st, _, _) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({
            "registrationMode": "open",
            "publicApiUrl": "https://relay.example.com:8443",
            "oauthGoogle": { "enabled": true, "clientId": "g-cid", "clientSecret": "g-sec" },
            "oauthGithub": { "enabled": true, "clientId": "gh-cid", "clientSecret": "gh-sec" },
            "oauthWechat": { "enabled": true, "clientId": "wx-appid", "clientSecret": "wx-sec" }
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Health reflects enabled providers
    let (_, _, health) = call_json(&app, Method::GET, "/api/health", None, &[]).await;
    assert_eq!(
        health["oauth"],
        json!({ "google": true, "github": true, "wechat": true })
    );

    // Open redirect rejected
    let (st, _, err) = call_json(
        &app,
        Method::GET,
        "/api/auth/oauth/google/start?format=json&redirect=//evil.com",
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"], "invalid_redirect");

    // WeChat QR connect URL structure check
    let (st, _, wx) = call_json(
        &app,
        Method::GET,
        "/api/auth/oauth/wechat/start?format=json",
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let parsed = url::Url::parse(wx["authorizeUrl"].as_str().unwrap()).unwrap();
    assert_eq!(parsed.host_str(), Some("open.weixin.qq.com"));
    assert_eq!(parsed.path(), "/connect/qrconnect");
    assert_eq!(parsed.fragment(), Some("wechat_redirect"));
    let qp: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
    assert_eq!(qp.get("appid").map(String::as_str), Some("wx-appid"));
    assert_eq!(qp.get("scope").map(String::as_str), Some("snsapi_login"));
    assert_eq!(
        qp.get("redirect_uri").map(String::as_str),
        Some("https://relay.example.com:8443/api/auth/oauth/wechat/callback")
    );

    // mode=link requires authentication
    let (st, _, _) = call_json(
        &app,
        Method::GET,
        "/api/auth/oauth/github/start?mode=link",
        None,
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Store-level security invariants: never auto-merge by email, and guard last login method
    let existing = state
        .store
        .register_password_user("emailowner".into(), "password123".into(), None, None)
        .await
        .unwrap();
    state
        .store
        .update_profile(&existing.id, None, Some("shared@example.com".into()))
        .await
        .unwrap();

    let oauth_user = state
        .store
        .register_oauth_user(
            OAuthProfile {
                provider: OAuthProvider::Github,
                provider_uid: "gh-user-99".into(),
                username: "ghuser".into(),
                email: "shared@example.com".into(),
                avatar_url: String::new(),
            },
            None,
        )
        .await
        .unwrap();
    assert_ne!(
        oauth_user.id, existing.id,
        "OAuth login must NEVER auto-merge into existing user with matching email"
    );

    let (oauth_tok, _) = state
        .store
        .create_session(&oauth_user.id, "web", "Test", "127.0.0.1")
        .await
        .unwrap();
    let oauth_auth = format!("Bearer {oauth_tok}");

    // Cannot unlink sole login method
    let unlink_err = state
        .store
        .unlink_oauth_identity(&oauth_user.id, OAuthProvider::Github)
        .await
        .unwrap_err();
    assert!(matches!(
        unlink_err,
        StoreError::Conflict("last_login_method", _)
    ));

    // HTTP DELETE returns 409 as well
    let (st, _, err) = call_json(
        &app,
        Method::DELETE,
        "/api/account/oauth/github",
        None,
        &[("authorization", &oauth_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["error"], "last_login_method");

    // After setting a password, unlinking succeeds
    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/account/password",
        Some(json!({ "newPassword": "newpassword123" })),
        &[("authorization", &oauth_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = call_json(
        &app,
        Method::DELETE,
        "/api/account/oauth/github",
        None,
        &[("authorization", &oauth_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn cloud_devices_saved_devices_and_groups_crud() {
    let (app, _, _) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    let (_, _, _) = call_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(json!({ "username": "eve", "password": "password123" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    let (_, _, eve_login) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "eve", "password": "password123" })),
        &[],
    )
    .await;
    let eve_auth = format!("Bearer {}", eve_login["sessionToken"].as_str().unwrap());

    // Create group
    let (st, _, grp) = call_json(
        &app,
        Method::POST,
        "/api/devices/groups",
        Some(json!({ "name": "Office", "sortOrder": 1 })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let gid = grp["group"]["id"].as_str().unwrap().to_string();

    // Duplicate group name -> 409
    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/devices/groups",
        Some(json!({ "name": "Office" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Bind owned device into group
    let (st, _, bound) = call_json(
        &app,
        Method::POST,
        "/api/devices/bind",
        Some(json!({
            "hostname": "workstation-1",
            "os": "windows",
            "alias": "Main Rig",
            "groupId": gid
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(bound["deviceToken"].as_str().unwrap().starts_with("ahd_"));
    let did = bound["device"]["id"].as_str().unwrap().to_string();

    // Another user cannot modify/delete this device -> 404
    let (st, _, _) = call_json(
        &app,
        Method::PATCH,
        &format!("/api/devices/owned/{did}"),
        Some(json!({ "alias": "Hijacked" })),
        &[("authorization", &eve_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Clear groupId with explicit null + update alias
    let (st, _, patched) = call_json(
        &app,
        Method::PATCH,
        &format!("/api/devices/owned/{did}"),
        Some(json!({ "alias": "Home Rig", "groupId": null })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched["device"]["alias"], "Home Rig");
    assert!(patched["device"]["groupId"].is_null());

    // Saved external devices CRUD
    let (st, _, saved) = call_json(
        &app,
        Method::POST,
        "/api/devices/saved",
        Some(json!({
            "code": 654321,
            "alias": "Friend PC",
            "hostName": "FRIEND",
            "hostOs": "linux",
            "hostKey": "deadbeef"
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sid = saved["device"]["id"].as_str().unwrap().to_string();

    let (st, _, list) = call_json(
        &app,
        Method::GET,
        "/api/devices",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["ownedDevices"].as_array().unwrap().len(), 1);
    assert_eq!(list["ownedDevices"][0]["online"], false);
    assert_eq!(list["savedDevices"].as_array().unwrap().len(), 1);
    assert_eq!(list["groups"].as_array().unwrap().len(), 1);

    let (st, _, _) = call_json(
        &app,
        Method::DELETE,
        &format!("/api/devices/saved/{sid}"),
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = call_json(
        &app,
        Method::DELETE,
        &format!("/api/devices/owned/{did}"),
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = call_json(
        &app,
        Method::DELETE,
        &format!("/api/devices/groups/{gid}"),
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn device_prefs_persist_independently_preserve_on_upsert_and_validate() {
    let (app, _, _) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    let (_, _, owned1) = call_json(
        &app,
        Method::POST,
        "/api/devices/bind",
        Some(json!({ "hostname": "box-a", "os": "windows" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    let (_, _, owned2) = call_json(
        &app,
        Method::POST,
        "/api/devices/bind",
        Some(json!({ "hostname": "box-b", "os": "macos" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    let id1 = owned1["device"]["id"].as_str().unwrap().to_string();
    let id2 = owned2["device"]["id"].as_str().unwrap().to_string();

    // Update prefs independently per owned device
    let (st, _, upd1) = call_json(
        &app,
        Method::PATCH,
        &format!("/api/devices/owned/{id1}"),
        Some(json!({ "prefs": { "privacy": true, "audio": false, "updatedAt": 1000 } })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd1["device"]["prefs"]["privacy"], true);
    assert_eq!(upd1["device"]["prefs"]["audio"], false);

    let (st, _, upd2) = call_json(
        &app,
        Method::PATCH,
        &format!("/api/devices/owned/{id2}"),
        Some(json!({ "prefs": { "privacy": false, "swapCtrlCommand": true, "updatedAt": 2000 } })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd2["device"]["prefs"]["swapCtrlCommand"], true);

    // Saved device: create with prefs, update via PATCH, then upsert without prefs preserves existing prefs
    let (st, _, saved1) = call_json(
        &app,
        Method::POST,
        "/api/devices/saved",
        Some(json!({
            "code": 654321,
            "alias": "Peer A",
            "hostName": "PEER-A",
            "hostOs": "windows",
            "hostKey": "aa".repeat(32),
            "prefs": { "privacy": true, "note": "keep" }
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sid1 = saved1["device"]["id"].as_str().unwrap().to_string();
    assert_eq!(saved1["device"]["prefs"]["privacy"], true);
    assert_eq!(saved1["device"]["prefs"]["note"], "keep");

    let (st, _, patched_saved) = call_json(
        &app,
        Method::PATCH,
        &format!("/api/devices/saved/{sid1}"),
        Some(json!({ "prefs": { "privacy": true, "note": "keep", "scaleMode": "native", "zoom": 1.5 } })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched_saved["device"]["prefs"]["scaleMode"], "native");

    // Calling upsert without `prefs` (e.g. from terminal connect) must NOT wipe saved prefs
    let (st, _, reupserted) = call_json(
        &app,
        Method::POST,
        "/api/devices/saved",
        Some(json!({
            "code": 654321,
            "alias": "",
            "hostName": "PEER-A",
            "hostOs": "windows",
            "hostKey": "aa".repeat(32)
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reupserted["device"]["prefs"]["privacy"], true);
    assert_eq!(reupserted["device"]["prefs"]["note"], "keep");
    assert_eq!(reupserted["device"]["prefs"]["scaleMode"], "native");

    // GET /api/devices returns independent prefs per device
    let (st, _, list) = call_json(
        &app,
        Method::GET,
        "/api/devices",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let owned_list = list["ownedDevices"].as_array().unwrap();
    let d1 = owned_list.iter().find(|d| d["id"] == id1).unwrap();
    let d2 = owned_list.iter().find(|d| d["id"] == id2).unwrap();
    assert_eq!(d1["prefs"]["privacy"], true);
    assert_eq!(d2["prefs"]["privacy"], false);
    assert_eq!(d2["prefs"]["swapCtrlCommand"], true);
    assert_eq!(list["savedDevices"][0]["prefs"]["privacy"], true);

    // Invalid prefs (non-object and >16KB) return 400 invalid_prefs
    for bad_prefs in [
        json!(123),
        json!(["bad"]),
        json!({ "blob": "x".repeat(17_000) }),
    ] {
        let (st, _, err) = call_json(
            &app,
            Method::PATCH,
            &format!("/api/devices/owned/{id1}"),
            Some(json!({ "prefs": bad_prefs })),
            &[("authorization", &admin_auth)],
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err["error"], "invalid_prefs");

        let (st, _, err) = call_json(
            &app,
            Method::PATCH,
            &format!("/api/devices/saved/{sid1}"),
            Some(json!({ "prefs": bad_prefs })),
            &[("authorization", &admin_auth)],
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err["error"], "invalid_prefs");
    }
}

#[tokio::test]
async fn admin_rbac_users_settings_secret_masking_and_logs() {
    let (app, _, broker) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    // Unauthenticated rejected 401
    let (st, _, _) = call_json(&app, Method::GET, "/api/admin/overview", None, &[]).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Create normal user -> 403 on admin endpoints
    let (st, _, bob_rec) = call_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(json!({ "username": "bob", "password": "password123", "role": "user" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bob_id = bob_rec["user"]["id"].as_str().unwrap().to_string();

    let (_, _, bob_login) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "bob", "password": "password123" })),
        &[],
    )
    .await;
    let bob_tok = bob_login["sessionToken"].as_str().unwrap().to_string();
    let bob_auth = format!("Bearer {bob_tok}");

    let (st, _, _) = call_json(
        &app,
        Method::GET,
        "/api/admin/overview",
        None,
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Admin overview
    let (st, _, ov) = call_json(
        &app,
        Method::GET,
        "/api/admin/overview",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ov["userCount"], 2);

    // Last enabled admin guard (cannot disable/demote/delete only admin)
    let (st, _, me) = call_json(
        &app,
        Method::GET,
        "/api/auth/me",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_id = me["user"]["id"].as_str().unwrap().to_string();

    let (st, _, err) = call_json(
        &app,
        Method::PATCH,
        &format!("/api/admin/users/{admin_id}"),
        Some(json!({ "disabled": true })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["error"], "last_admin");

    let (st, _, err) = call_json(
        &app,
        Method::DELETE,
        &format!("/api/admin/users/{admin_id}"),
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["error"], "last_admin");

    // Disabling bob revokes his session token
    let (st, _, _) = call_json(
        &app,
        Method::PATCH,
        &format!("/api/admin/users/{bob_id}"),
        Some(json!({ "disabled": true })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = call_json(
        &app,
        Method::GET,
        "/api/auth/me",
        None,
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Settings update: masks OAuth secret & preserves on "********", hot-updates RuntimeSettings
    let (st, _, upd1) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({
            "guestRelayKbps": 2500,
            "guestFileLimitBytes": null,
            "oauthGoogle": {
                "enabled": true,
                "clientId": "google-cid-1",
                "clientSecret": "super-secret-9876"
            }
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd1["settings"]["oauthGoogle"]["hasClientSecret"], true);
    assert_eq!(
        upd1["settings"]["oauthGoogle"]["clientSecretHint"],
        "****9876"
    );
    assert!(!upd1.to_string().contains("super-secret-9876"));
    assert_eq!(broker.settings().guest_relay_kbps(), 2500);
    assert_eq!(broker.settings().guest_file_limit(), None);

    // Sending "********" keeps the existing secret
    let (st, _, upd2) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({
            "oauthGoogle": {
                "enabled": true,
                "clientId": "google-cid-2",
                "clientSecret": "********"
            }
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd2["settings"]["oauthGoogle"]["clientId"], "google-cid-2");
    assert_eq!(
        upd2["settings"]["oauthGoogle"]["clientSecretHint"],
        "****9876"
    );
    assert_eq!(
        broker.settings().snapshot().oauth_google.client_secret,
        "super-secret-9876"
    );

    // Audit & connection logs available to admin
    let (st, _, audit) = call_json(
        &app,
        Method::GET,
        "/api/admin/audit-logs",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(audit["logs"].as_array().unwrap().len() >= 3);
    assert!(!audit.to_string().contains("super-secret-9876"));

    let (st, _, conns) = call_json(
        &app,
        Method::GET,
        "/api/admin/connection-logs",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(conns["logs"].is_array());
}

#[tokio::test]
async fn static_spa_serving_fallback_and_api_404() {
    use super::router_with_static;

    let tmp_dir =
        std::env::temp_dir().join(format!("airhand-http-static-{}", uuid::Uuid::new_v4()));
    let assets_dir = tmp_dir.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    std::fs::write(
        tmp_dir.join("index.html"),
        "<!doctype html><html><body>SPA</body></html>",
    )
    .unwrap();
    std::fs::write(assets_dir.join("app.js"), "console.log('ok');").unwrap();

    let broker = Broker::new(Config {
        max_sessions_per_host: 4,
        db: None,
        max_conns_per_ip: Config::DEFAULT_MAX_CONNS_PER_IP,
        new_codes_per_ip: Config::DEFAULT_NEW_CODES_PER_IP,
        connects_per_minute: Config::DEFAULT_CONNECTS_PER_MINUTE,
        file_limit: Some(50 << 20),
    })
    .unwrap();
    let state = HttpState::new(broker).unwrap();
    let app = router_with_static(state, Some(tmp_dir.clone()));

    let (st, hdrs, raw) = call_raw(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("cache-control").unwrap(), "no-cache");
    assert!(String::from_utf8_lossy(&raw).contains("SPA"));

    let (st, hdrs, raw) = call_raw(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/assets/app.js")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        hdrs.get("cache-control").unwrap(),
        "public, max-age=31536000, immutable"
    );
    assert!(String::from_utf8_lossy(&raw).contains("console.log"));

    // Deep SPA route falls back to index.html with 200 OK
    let (st, hdrs, raw) = call_raw(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/admin/users")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("cache-control").unwrap(), "no-cache");
    assert!(String::from_utf8_lossy(&raw).contains("SPA"));

    // Unknown /api/* returns JSON 404 instead of index.html fallback
    let (st, hdrs, body) = call_json(&app, Method::GET, "/api/unknown", None, &[]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(hdrs.get("cache-control").unwrap(), "no-store");
    assert_eq!(body["error"], "not_found");

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
