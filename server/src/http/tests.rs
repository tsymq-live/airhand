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
        html.contains("Airhand Plus Account &amp; Admin")
            || html.contains("Airhand Plus Account &amp; Relay")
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
        .register_password_user("emailowner".into(), "password123".into(), None, None, None, None)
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
    assert_eq!(
        ov["connectionStats"]["hourly24h"].as_array().unwrap().len(),
        24
    );
    assert_eq!(
        ov["connectionStats"]["daily7d"].as_array().unwrap().len(),
        7
    );
    assert!(ov["sessionBreakdown"].is_object());
    assert!(ov["osDistribution"].is_array());
    assert!(ov["nodeLoads"].is_array());
    assert!(ov["recentConnections"].is_array());
    assert!(ov["storageStats"].is_object());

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

#[test]
fn csv_cell_escapes_quotes_and_formula_injection() {
    use super::admin::csv_cell;

    assert_eq!(csv_cell("hello"), "\"hello\"");
    assert_eq!(csv_cell("a \"b\" c"), "\"a \"\"b\"\" c\"");
    assert_eq!(csv_cell("=1+1"), "\"'=1+1\"");
    assert_eq!(csv_cell("+cmd"), "\"'+cmd\"");
    assert_eq!(csv_cell("-2+3"), "\"'-2+3\"");
    assert_eq!(csv_cell("@SUM(A1:A2)"), "\"'@SUM(A1:A2)\"");
    assert_eq!(csv_cell("\t=1"), "\"'\t=1\"");
    assert_eq!(csv_cell("\r+1"), "\"'\r+1\"");
    assert_eq!(csv_cell("   =evil()"), "\"'   =evil()\"");
}

#[tokio::test]
async fn admin_phase1_users_filter_detail_sessions_and_batch() {
    let (app, state, _broker) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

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

    let (st, _, a_res) = call_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(json!({ "username": "alice", "password": "password123", "displayName": "Alice One", "role": "user" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let alice_id = a_res["user"]["id"].as_str().unwrap().to_string();

    let (st, _, b_res) = call_json(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(json!({ "username": "bobadm", "password": "password123", "displayName": "Bob Adm", "role": "admin" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bob_id = b_res["user"]["id"].as_str().unwrap().to_string();

    // Filter by q + role + pagination
    let (st, _, filtered) = call_json(
        &app,
        Method::GET,
        "/api/admin/users?role=admin&limit=1&offset=1",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(filtered["total"], 2);
    assert_eq!(filtered["users"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["users"][0]["username"], "bobadm");

    // Batch disable must skip self (admin_id) and nonexistent id while disabling alice
    let (st, _, batch_res) = call_json(
        &app,
        Method::POST,
        "/api/admin/users/batch",
        Some(json!({
            "ids": [admin_id, alice_id, "missing-user-id"],
            "action": "disable"
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(batch_res["affected"], 1);
    assert_eq!(batch_res["skipped"], 2);

    // Re-enable alice via batch
    let (st, _, re_res) = call_json(
        &app,
        Method::POST,
        "/api/admin/users/batch",
        Some(json!({ "ids": [alice_id], "action": "enable" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(re_res["affected"], 1);

    // Log in alice twice to inspect detail & revoke sessions
    let (st, _, l1) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "alice", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tok1 = l1["sessionToken"].as_str().unwrap().to_string();

    let (st, _, l2) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "alice", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tok2 = l2["sessionToken"].as_str().unwrap().to_string();

    // Detail endpoint includes active sessions & recent audits
    let (st, _, detail) = call_json(
        &app,
        Method::GET,
        &format!("/api/admin/users/{alice_id}/detail"),
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["user"]["username"], "alice");
    let sessions = detail["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let sid_one = sessions[0]["id"].as_str().unwrap().to_string();

    // Revoke single session
    let (st, _, _) = call_json(
        &app,
        Method::DELETE,
        &format!("/api/admin/users/{alice_id}/sessions/{sid_one}"),
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Remaining session still works or wait until revoke-all removes all
    let (st, _, rev_all) = call_json(
        &app,
        Method::POST,
        &format!("/api/admin/users/{alice_id}/revoke-sessions"),
        Some(json!({})),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rev_all["revoked"], 1);

    for tok in [tok1, tok2] {
        let auth_hdr = format!("Bearer {tok}");
        let (st, _, _) = call_json(
            &app,
            Method::GET,
            "/api/auth/me",
            None,
            &[("authorization", &auth_hdr)],
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }

    // Bind a device to alice and verify host detail / batch unbind
    let bound = state
        .store
        .bind_device(crate::store::BindDeviceParams {
            user_id: alice_id.clone(),
            hostname: "Alice-Win11".into(),
            os: "Windows".into(),
            alias: Some("Office PC".into()),
            host_key: Some("k1".into()),
            code: Some(654321),
            prefs: None,
            group_id: None,
            preferred_node_id: None,
        })
        .await
        .unwrap();

    let (st, _, dev_list) = call_json(
        &app,
        Method::GET,
        "/api/admin/devices?tab=bound&q=Office&status=offline&os=windows&limit=10&offset=0",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dev_list["boundTotal"], 1);
    assert_eq!(dev_list["boundDevices"][0]["code"], 654321);

    let (st, _, h_detail) = call_json(
        &app,
        Method::GET,
        "/api/admin/hosts/654321/detail",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h_detail["boundDevice"]["id"], bound.1.id);

    let (st, _, bu_res) = call_json(
        &app,
        Method::POST,
        "/api/admin/devices/batch-unbind",
        Some(json!({ "ids": [bound.1.id, "missing-dev"] })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bu_res["unbound"], 1);
    assert_eq!(bu_res["skipped"], 1);

    // Disabling bobadm then checking last-admin guard when only root admin remains enabled
    let (st, _, b_dis) = call_json(
        &app,
        Method::POST,
        "/api/admin/users/batch",
        Some(json!({ "ids": [bob_id], "action": "disable" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b_dis["affected"], 1);
}

#[tokio::test]
async fn admin_phase1_hosts_sessions_logs_export_purge_and_storage_stats() {
    let (app, state, _broker) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    // Unknown host endpoints return 404, malformed host returns 400
    let (st, _, _) = call_json(
        &app,
        Method::GET,
        "/api/admin/hosts/999999/detail",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/admin/hosts/abc/disconnect",
        Some(json!({})),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/admin/hosts/999999/kick-sessions",
        Some(json!({})),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Session filters & batch-kick
    let (st, _, sess_list) = call_json(
        &app,
        Method::GET,
        "/api/admin/sessions?q=nonexistent&pathMode=relayed&throttled=no&sort=bps_desc",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sess_list["sessions"].as_array().unwrap().len(), 0);

    let (st, _, kick_res) = call_json(
        &app,
        Method::POST,
        "/api/admin/sessions/batch-kick",
        Some(json!({ "sessionIds": ["000000000000002a"] })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(kick_res["kicked"], 0);
    assert_eq!(kick_res["skipped"], 1);

    // Retention settings validation + persistence
    let (st, _, _) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({ "auditLogRetentionDays": 3651 })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, upd) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({ "auditLogRetentionDays": 30, "connectionLogRetentionDays": 14 })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd["settings"]["auditLogRetentionDays"], 30);
    assert_eq!(upd["settings"]["connectionLogRetentionDays"], 14);

    // Write potentially dangerous formula-injection audit & connection entries
    state
        .store
        .write_audit(
            None,
            "=CMD()".into(),
            "test_export_action".into(),
            "target-1".into(),
            "127.0.0.1".into(),
            "  @SUM(1,2)".into(),
        )
        .await
        .unwrap();

    state
        .store
        .log_connection_start(crate::store::NewConnectionLog {
            session_id: "sess_export_1".into(),
            host_code: 123456,
            host_device_id: None,
            host_user_id: None,
            host_name: "+malicious-host".into(),
            controller_user_id: None,
            controller_name: "Normal \"Ctrl\"".into(),
            controller_ip: "10.0.0.5".into(),
            same_account: false,
            guest_throttled: true,
            relay_node_id: None,
            relay_node_name: String::new(),
            started_at: crate::store::now_secs() - 20 * 86_400,
        })
        .await
        .unwrap();
    state
        .store
        .log_connection_end("sess_export_1".into(), 2048, 512, "normal".into())
        .await
        .unwrap();

    // Verify empty numeric query strings like hostCode=&fromTs=&toTs= succeed cleanly
    let (st, _, filtered_conn) = call_json(
        &app,
        Method::GET,
        "/api/admin/logs/connections?q=123456&hostCode=&fromTs=&toTs=&endReason=normal&limit=25&offset=0",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(filtered_conn["total"], 1);

    // Export audit logs CSV with BOM + formula injection escape
    let (st, hdrs, raw_csv) = call_raw(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/api/admin/logs/audit/export?action=test_export_action&format=csv")
            .header("authorization", &admin_auth)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        hdrs.get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/csv")
    );
    let csv_text = String::from_utf8(raw_csv).unwrap();
    assert!(csv_text.starts_with('\u{FEFF}'));
    assert!(csv_text.contains("\"'=CMD()\""));
    assert!(csv_text.contains("\"'  @SUM(1,2)\""));

    // Export connection logs JSON
    let (st, _, raw_json) = call_raw(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/api/admin/logs/connections/export?format=json")
            .header("authorization", &admin_auth)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let parsed: serde_json::Value = serde_json::from_slice(&raw_json).unwrap();
    assert_eq!(parsed["total"], 1);
    assert_eq!(parsed["truncated"], false);

    // Verify export wrote audit records
    let (st, _, exp_audits) = call_json(
        &app,
        Method::GET,
        "/api/admin/logs/audit?action=admin_export_audit_logs",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(exp_audits["total"], 1);

    // Check storage stats
    let (st, _, stats) = call_json(
        &app,
        Method::GET,
        "/api/admin/storage-stats",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(stats["auditLogCount"].as_i64().unwrap() >= 3);
    assert_eq!(stats["connectionLogCount"], 1);

    // Purge ended connection log immediately with olderThanDays=0
    let (st, _, purge_res) = call_json(
        &app,
        Method::POST,
        "/api/admin/logs/purge",
        Some(json!({ "target": "connections", "olderThanDays": 0 })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(purge_res["deletedAudit"], 0);
    assert_eq!(purge_res["deletedConnections"], 1);
}

#[tokio::test]
async fn admin_nodes_crud_lifecycle_and_filters() {
    let (app, state, broker) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    // 1. Create relay node -> 201 + one-time ahn_ token
    let (st, _, created) = call_json(
        &app,
        Method::POST,
        "/api/admin/nodes",
        Some(json!({
            "name": "hk-edge-1",
            "region": "ap-east",
            "publicAddr": "127.0.0.1:4433",
            "weight": 120,
            "maxBandwidthMbps": 500,
            "maxSessions": 200
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create node failed: {created}");
    let tok1 = created["nodeToken"].as_str().unwrap().to_string();
    assert!(tok1.starts_with("ahn_"));
    let node_id = created["node"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["node"]["name"], "hk-edge-1");
    assert_eq!(created["node"]["status"], "offline");
    assert_eq!(created["node"]["weight"], 120);
    assert!(created["controlCertFp"].is_string());

    // Duplicate name (case-insensitive) -> 409 node_name_taken
    let (st, _, dup) = call_json(
        &app,
        Method::POST,
        "/api/admin/nodes",
        Some(json!({ "name": "HK-EDGE-1" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(dup["error"], "node_name_taken");

    // 2. List & Patch
    let (st, _, list) = call_json(
        &app,
        Method::GET,
        "/api/admin/nodes",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["serverMode"], "full");
    assert_eq!(list["summary"]["total"], 1);
    assert_eq!(list["summary"]["offline"], 1);

    let (st, _, patched) = call_json(
        &app,
        Method::PATCH,
        &format!("/api/admin/nodes/{node_id}"),
        Some(json!({ "weight": 250, "region": "hk", "maxSessions": 300 })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched["node"]["weight"], 250);
    assert_eq!(patched["node"]["region"], "hk");
    assert_eq!(patched["node"]["maxSessions"], 300);

    // 3. Drain toggle & token reset
    let (st, _, drained) = call_json(
        &app,
        Method::POST,
        &format!("/api/admin/nodes/{node_id}/drain"),
        Some(json!({ "draining": true })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(drained["node"]["draining"], true);

    let (st, _, undrained) = call_json(
        &app,
        Method::POST,
        &format!("/api/admin/nodes/{node_id}/drain"),
        Some(json!({ "draining": false })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(undrained["node"]["draining"], false);

    let (st, _, reset) = call_json(
        &app,
        Method::POST,
        &format!("/api/admin/nodes/{node_id}/reset-token"),
        Some(json!({})),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tok2 = reset["nodeToken"].as_str().unwrap();
    assert!(tok2.starts_with("ahn_"));
    assert_ne!(tok2, tok1);

    // 4. Online guard + Overview summary + Detail
    let rec = state.store.get_relay_node(&node_id).await.unwrap().unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let seq = broker.nodes().connect_node(rec.clone(), tx);
    broker.nodes().on_hello(&node_id, seq, rec);

    let (st, _, ov) = call_json(
        &app,
        Method::GET,
        "/api/admin/overview",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ov["serverMode"], "full");
    assert_eq!(ov["nodesSummary"]["online"], 1);

    let (st, _, detail) = call_json(
        &app,
        Method::GET,
        &format!("/api/admin/nodes/{node_id}"),
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["node"]["connected"], true);
    assert!(detail["activeSessions"].is_array());

    let (st, _, del_online) = call_json(
        &app,
        Method::DELETE,
        &format!("/api/admin/nodes/{node_id}"),
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(del_online["error"], "node_online");

    assert!(broker.nodes().disconnect_node(&node_id, seq));
    let (st, _, del_ok) = call_json(
        &app,
        Method::DELETE,
        &format!("/api/admin/nodes/{node_id}"),
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_ok["ok"], true);

    // 5. Connection log nodeId filtering & CSV node columns
    let now = crate::store::now_secs();
    state
        .store
        .log_connection_start(crate::store::NewConnectionLog {
            session_id: "sess_edge_1".into(),
            host_code: 222333,
            host_device_id: None,
            host_user_id: None,
            host_name: "edge-host".into(),
            controller_user_id: None,
            controller_name: "edge-ctrl".into(),
            controller_ip: "127.0.0.1".into(),
            same_account: false,
            guest_throttled: false,
            relay_node_id: Some("node-hk-1".into()),
            relay_node_name: "HK Edge".into(),
            started_at: now,
        })
        .await
        .unwrap();
    state
        .store
        .log_connection_start(crate::store::NewConnectionLog {
            session_id: "sess_center_1".into(),
            host_code: 444555,
            host_device_id: None,
            host_user_id: None,
            host_name: "center-host".into(),
            controller_user_id: None,
            controller_name: "center-ctrl".into(),
            controller_ip: "127.0.0.2".into(),
            same_account: true,
            guest_throttled: false,
            relay_node_id: None,
            relay_node_name: String::new(),
            started_at: now,
        })
        .await
        .unwrap();

    let (st, _, edge_logs) = call_json(
        &app,
        Method::GET,
        "/api/admin/logs/connections?nodeId=node-hk-1",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(edge_logs["total"], 1);
    assert_eq!(edge_logs["logs"][0]["relayNodeName"], "HK Edge");

    let (st, _, center_logs) = call_json(
        &app,
        Method::GET,
        "/api/admin/logs/connections?nodeId=__center__",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(center_logs["total"], 1);
    assert_eq!(center_logs["logs"][0]["hostCode"], 444555);

    let (st, _, sess_res) = call_json(
        &app,
        Method::GET,
        "/api/admin/sessions?nodeId=node-hk-1",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sess_res["sessions"].as_array().unwrap().len(), 0);

    let (st, _, csv_bytes) = call_raw(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/api/admin/logs/connections/export?nodeId=node-hk-1&format=csv")
            .header("authorization", &admin_auth)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let csv_text = String::from_utf8(csv_bytes).unwrap();
    assert!(csv_text.contains("relayNodeId,relayNodeName"));
    assert!(csv_text.contains("HK Edge"));
}

#[derive(Clone, Debug)]
struct CapturedSmtpEmail {
    from: String,
    to: String,
    subject_header: String,
    text_body: String,
}

fn extract_plain_text_from_mime(raw_mime: &str) -> String {
    use base64::Engine as _;
    let lines: Vec<&str> = raw_mime.lines().collect();
    let mut i = 0usize;
    while i < lines.len() {
        if lines[i].to_ascii_lowercase().contains("content-type: text/plain") {
            while i < lines.len() && !lines[i].is_empty() {
                i += 1;
            }
            i += 1;
            let mut b64 = String::new();
            while i < lines.len() && !lines[i].starts_with("--") {
                b64.push_str(lines[i].trim());
                i += 1;
            }
            if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()) {
                return String::from_utf8_lossy(&decoded).into_owned();
            }
        }
        i += 1;
    }
    String::new()
}

fn extract_six_digit_code(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_ascii_digit()))
        .find(|w| w.len() == 6 && w.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_string)
}

async fn spawn_http_test_smtp(
    reject_rcpt: bool,
) -> (u16, Arc<std::sync::Mutex<Vec<CapturedSmtpEmail>>>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured_bg = Arc::clone(&captured);

    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let captured_conn = Arc::clone(&captured_bg);
            tokio::spawn(async move {
                let mut r = BufReader::new(stream);
                let _ = r.get_mut().write_all(b"220 mock.smtp ESMTP\r\n").await;
                let mut line = String::new();
                let mut from = String::new();
                let mut to = String::new();
                let mut in_data = false;
                let mut data_buf = String::new();
                loop {
                    line.clear();
                    let Ok(n) = r.read_line(&mut line).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    if in_data {
                        if trimmed == "." {
                            in_data = false;
                            let subject_header = data_buf
                                .lines()
                                .find(|l| l.to_ascii_lowercase().starts_with("subject:"))
                                .unwrap_or("")
                                .to_string();
                            let text_body = extract_plain_text_from_mime(&data_buf);
                            captured_conn.lock().unwrap().push(CapturedSmtpEmail {
                                from: from.clone(),
                                to: to.clone(),
                                subject_header,
                                text_body,
                            });
                            let _ = r.get_mut().write_all(b"250 2.0.0 OK\r\n").await;
                        } else {
                            let unstuffed = trimmed.strip_prefix('.').unwrap_or(trimmed);
                            data_buf.push_str(unstuffed);
                            data_buf.push('\n');
                        }
                        continue;
                    }

                    let upper = trimmed.to_ascii_uppercase();
                    if upper.starts_with("EHLO ") {
                        let _ = r
                            .get_mut()
                            .write_all(b"250-mock.smtp\r\n250 AUTH PLAIN LOGIN\r\n")
                            .await;
                    } else if upper.starts_with("AUTH PLAIN ") {
                        let _ = r.get_mut().write_all(b"235 2.7.0 OK\r\n").await;
                    } else if upper.starts_with("MAIL FROM:") {
                        from = trimmed[10..]
                            .trim()
                            .trim_matches(|c| c == '<' || c == '>')
                            .to_string();
                        let _ = r.get_mut().write_all(b"250 2.1.0 OK\r\n").await;
                    } else if upper.starts_with("RCPT TO:") {
                        to = trimmed[8..]
                            .trim()
                            .trim_matches(|c| c == '<' || c == '>')
                            .to_string();
                        if reject_rcpt {
                            let _ = r
                                .get_mut()
                                .write_all(b"550 5.1.1 Mailbox unavailable\r\n")
                                .await;
                        } else {
                            let _ = r.get_mut().write_all(b"250 2.1.5 OK\r\n").await;
                        }
                    } else if upper == "DATA" {
                        in_data = true;
                        data_buf.clear();
                        let _ = r.get_mut().write_all(b"354 End data\r\n").await;
                    } else if upper == "QUIT" {
                        let _ = r.get_mut().write_all(b"221 Bye\r\n").await;
                        break;
                    } else {
                        let _ = r.get_mut().write_all(b"500 Unknown\r\n").await;
                    }
                }
            });
        }
    });

    (port, captured)
}

#[tokio::test]
async fn email_verification_smtp_settings_and_logs_e2e() {
    let (app, state, _broker) = setup_router();
    let (admin_tok, _) = setup_admin(&app).await;
    let admin_auth = format!("Bearer {admin_tok}");

    let (smtp_port, captured) = spawn_http_test_smtp(false).await;
    let (fail_smtp_port, _fail_captured) = spawn_http_test_smtp(true).await;

    // 1. Cannot enable email verification toggles without configured SMTP
    let (st, _, h0) = call_json(&app, Method::GET, "/api/health", None, &[]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h0["email"]["configured"], false);
    assert_eq!(h0["email"]["verifyOnRegister"], false);
    assert_eq!(h0["email"]["verifyOnLogin"], false);
    assert_eq!(h0["email"]["passwordResetEnabled"], false);

    let (st, _, err_body) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({ "emailVerifyRegister": true })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err_body["error"], "invalid_settings");

    let (st, _, err_body) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({ "emailVerifyLogin": true })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err_body["error"], "invalid_settings");

    // 2. Save SMTP settings -> password is masked, preserved on omit/"********", cleared on ""
    let (st, _, saved) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({
            "registrationMode": "open",
            "smtp": {
                "enabled": true,
                "host": "127.0.0.1",
                "port": smtp_port,
                "security": "none",
                "username": "mailer@example.com",
                "password": "smtp-secret-1234",
                "fromEmail": "noreply@example.com",
                "fromName": "Airhand Test"
            }
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "save smtp failed: {saved}");
    assert_eq!(saved["settings"]["smtp"]["enabled"], true);
    assert_eq!(saved["settings"]["smtp"]["hasPassword"], true);
    assert_eq!(saved["settings"]["smtp"]["passwordHint"], "****1234");
    assert!(saved["settings"]["smtp"]["password"].is_null());

    let (st, _, kept) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({
            "smtp": {
                "enabled": true,
                "host": "127.0.0.1",
                "port": smtp_port,
                "security": "none",
                "username": "mailer@example.com",
                "password": "********",
                "fromEmail": "noreply@example.com",
                "fromName": "Airhand Test"
            }
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(kept["settings"]["smtp"]["hasPassword"], true);
    assert_eq!(kept["settings"]["smtp"]["passwordHint"], "****1234");

    let (st, _, cleared) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({
            "smtp": {
                "enabled": true,
                "host": "127.0.0.1",
                "port": smtp_port,
                "security": "none",
                "username": "mailer@example.com",
                "password": "",
                "fromEmail": "noreply@example.com",
                "fromName": "Airhand Test"
            }
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cleared["settings"]["smtp"]["hasPassword"], false);

    // Re-apply password + verify health
    let (st, _, _) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({
            "emailVerifyRegister": true,
            "smtp": {
                "enabled": true,
                "host": "127.0.0.1",
                "port": smtp_port,
                "security": "none",
                "username": "mailer@example.com",
                "password": "smtp-secret-1234",
                "fromEmail": "noreply@example.com",
                "fromName": "Airhand Test"
            }
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, h1) = call_json(&app, Method::GET, "/api/health", None, &[]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h1["email"]["configured"], true);
    assert_eq!(h1["email"]["verifyOnRegister"], true);
    assert_eq!(h1["email"]["verifyOnLogin"], false);
    assert_eq!(h1["email"]["passwordResetEnabled"], true);

    // 3. Test SMTP endpoint (success + failure)
    let (st, _, test_ok) = call_json(
        &app,
        Method::POST,
        "/api/admin/settings/smtp/test",
        Some(json!({ "toEmail": "ops@example.com", "lang": "en" })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "test_smtp failed: {test_ok}");
    assert_eq!(test_ok["ok"], true);
    assert_eq!(test_ok["log"]["status"], "sent");
    assert_eq!(test_ok["log"]["purpose"], "test");

    let (st, _, test_fail) = call_json(
        &app,
        Method::POST,
        "/api/admin/settings/smtp/test",
        Some(json!({
            "toEmail": "bounce@example.com",
            "smtp": {
                "enabled": true,
                "host": "127.0.0.1",
                "port": fail_smtp_port,
                "security": "none",
                "fromEmail": "noreply@example.com"
            }
        })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_GATEWAY);
    assert_eq!(test_fail["ok"], false);
    assert_eq!(test_fail["error"], "smtp_test_failed");
    assert_eq!(test_fail["log"]["status"], "failed");

    // 4. Registration verification: missing email / missing code / send / brute-force / valid / reuse / dup email
    let (st, _, b) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "username": "alice", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(b["error"], "email_required");

    let (st, _, b) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "username": "alice", "password": "password123", "email": "alice@example.com" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(b["error"], "email_code_required");

    let (st, _, send_res) = call_json(
        &app,
        Method::POST,
        "/api/auth/email/send-code",
        Some(json!({ "purpose": "register", "email": "Alice@Example.com", "lang": "zh-CN" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "send register code failed: {send_res}");
    assert_eq!(send_res["ok"], true);
    assert!(send_res["cooldownSecs"].as_u64().unwrap() > 0);

    // Rate limiter 60s cooldown check
    let (st, _, cool) = call_json(
        &app,
        Method::POST,
        "/api/auth/email/send-code",
        Some(json!({ "purpose": "register", "email": "alice@example.com" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(cool["error"], "email_cooldown");

    let sent_mail = captured.lock().unwrap().last().unwrap().clone();
    assert_eq!(sent_mail.from, "noreply@example.com");
    assert_eq!(sent_mail.to, "alice@example.com");
    let reg_code = extract_six_digit_code(&sent_mail.text_body).expect("6-digit code in text");
    assert!(!sent_mail.subject_header.contains(&reg_code));

    // 5 wrong attempts lock the code
    let wrong_code = if reg_code == "000000" { "999999" } else { "000000" };
    for _ in 0..5 {
        let (st, _, w) = call_json(
            &app,
            Method::POST,
            "/api/auth/register",
            Some(json!({
                "username": "alice",
                "password": "password123",
                "email": "alice@example.com",
                "emailCode": wrong_code
            })),
            &[],
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(w["error"], "email_code_invalid");
    }
    let (st, _, locked) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({
            "username": "alice",
            "password": "password123",
            "email": "alice@example.com",
            "emailCode": reg_code
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(locked["error"], "email_code_too_many_attempts");

    // Release cooldown and send a fresh code -> complete registration
    state
        .email_limiter
        .release_email_cooldown("register", "alice@example.com");
    state.auth_limiter.reset("127.0.0.1".parse().unwrap());
    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/email/send-code",
        Some(json!({ "purpose": "register", "email": "alice@example.com", "lang": "en" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let fresh_mail = captured.lock().unwrap().last().unwrap().clone();
    let fresh_reg_code = extract_six_digit_code(&fresh_mail.text_body).unwrap();

    let (st, _, reg_ok) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({
            "username": "alice",
            "password": "password123",
            "email": "Alice@Example.com",
            "emailCode": fresh_reg_code
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "register failed: {reg_ok}");
    assert_eq!(reg_ok["user"]["email"], "alice@example.com");
    assert_eq!(reg_ok["user"]["emailVerified"], true);
    let alice_tok = reg_ok["sessionToken"].as_str().unwrap().to_string();

    // Reuse same code or duplicate email rejected
    let (st, _, dup_send) = call_json(
        &app,
        Method::POST,
        "/api/auth/email/send-code",
        Some(json!({ "purpose": "register", "email": "alice@example.com" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(dup_send["error"], "email_taken");

    let (st, _, reuse) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({
            "username": "bob",
            "password": "password123",
            "email": "bob@example.com",
            "emailCode": fresh_reg_code
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(reuse["error"], "email_code_invalid");

    // Turn off register verification -> charlie can register without email
    let (st, _, _) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({ "emailVerifyRegister": false, "emailVerifyLogin": true })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, charlie_reg) = call_json(
        &app,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "username": "charlie", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(charlie_reg["user"]["email"], "");
    assert_eq!(charlie_reg["user"]["emailVerified"], false);

    // 5. Login email verification:
    // 5a. Admin without email bypasses challenge (anti-lockout)
    let (st, _, admin_login) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "admin", "password": "adminpassword123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(admin_login["sessionToken"].is_string());
    assert!(admin_login["requiresEmailVerification"].is_null());

    // 5b. Alice logs in by email with desktop ticketId -> gets challenge, ticket stays pending until verify
    let (st, _, tk) = call_json(
        &app,
        Method::POST,
        "/api/auth/ticket",
        Some(json!({ "clientName": "Test Desktop" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ticket_id = tk["ticketId"].as_str().unwrap().to_string();
    let poll_secret = tk["pollSecret"].as_str().unwrap().to_string();

    let (st, _, challenge) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({
            "username": "ALICE@EXAMPLE.COM",
            "password": "password123",
            "ticketId": ticket_id,
            "lang": "en"
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(challenge["requiresEmailVerification"], true);
    assert_eq!(challenge["needsEmailBinding"], false);
    assert_eq!(challenge["maskedEmail"], "a***e@example.com");
    let challenge_token = challenge["challengeToken"].as_str().unwrap().to_string();

    let (st, _, poll_pending) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/ticket/{ticket_id}"),
        None,
        &[("x-poll-secret", &poll_secret)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(poll_pending["status"], "pending");

    let login_mail = captured.lock().unwrap().last().unwrap().clone();
    assert_eq!(login_mail.to, "alice@example.com");
    let login_code = extract_six_digit_code(&login_mail.text_body).unwrap();
    assert!(!login_mail.subject_header.contains(&login_code));

    let (st, _, verified_login) = call_json(
        &app,
        Method::POST,
        "/api/auth/login/verify",
        Some(json!({
            "challengeToken": challenge_token,
            "code": login_code
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "verify login failed: {verified_login}");
    assert!(verified_login["sessionToken"].is_string());
    assert_eq!(verified_login["user"]["username"], "alice");

    let (st, _, poll_approved) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/ticket/{ticket_id}"),
        None,
        &[("x-poll-secret", &poll_secret)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(poll_approved["status"], "approved");

    // 5c. Non-admin without email receives needsEmailBinding=true -> send code -> bind & verify
    let (st, _, ch_charlie) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "charlie", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ch_charlie["requiresEmailVerification"], true);
    assert_eq!(ch_charlie["needsEmailBinding"], true);
    let ch_token = ch_charlie["challengeToken"].as_str().unwrap().to_string();

    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/email/send-code",
        Some(json!({
            "purpose": "login",
            "challengeToken": ch_token,
            "email": "charlie@example.com"
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let charlie_mail = captured.lock().unwrap().last().unwrap().clone();
    let charlie_code = extract_six_digit_code(&charlie_mail.text_body).unwrap();

    let (st, _, charlie_verified) = call_json(
        &app,
        Method::POST,
        "/api/auth/login/verify",
        Some(json!({
            "challengeToken": ch_token,
            "code": charlie_code
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK, "charlie verify failed: {charlie_verified}");
    assert_eq!(charlie_verified["user"]["email"], "charlie@example.com");
    assert_eq!(charlie_verified["user"]["emailVerified"], true);
    let charlie_tok = charlie_verified["sessionToken"].as_str().unwrap().to_string();

    // 6. Password reset via email (anti-enumeration + session revocation + audit)
    let before_count = captured.lock().unwrap().len();
    let (st, _, anon_reset) = call_json(
        &app,
        Method::POST,
        "/api/auth/email/send-code",
        Some(json!({ "purpose": "reset_password", "email": "nobody@example.com" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(anon_reset["ok"], true);
    assert_eq!(captured.lock().unwrap().len(), before_count);

    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/email/send-code",
        Some(json!({ "purpose": "reset_password", "email": "charlie@example.com" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let reset_mail = captured.lock().unwrap().last().unwrap().clone();
    let reset_code = extract_six_digit_code(&reset_mail.text_body).unwrap();
    assert!(!reset_mail.subject_header.contains(&reset_code));

    let (st, _, reset_res) = call_json(
        &app,
        Method::POST,
        "/api/auth/password-reset/confirm",
        Some(json!({
            "email": "charlie@example.com",
            "code": reset_code,
            "newPassword": "newpassword456"
        })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reset_res["ok"], true);

    // Charlie's previous session was revoked
    let (st, _, _) = call_json(
        &app,
        Method::GET,
        "/api/auth/me",
        None,
        &[("authorization", &format!("Bearer {charlie_tok}"))],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Disable email_verify_login and verify old/new passwords
    let (st, _, _) = call_json(
        &app,
        Method::PUT,
        "/api/admin/settings",
        Some(json!({ "emailVerifyLogin": false })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "charlie", "password": "password123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, _, new_pw_login) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "charlie", "password": "newpassword456" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(new_pw_login["sessionToken"].is_string());

    // 7. Self-service account email change resets emailVerified, then account/email/verify restores it
    let alice_auth = format!("Bearer {alice_tok}");
    let (st, _, prof_upd) = call_json(
        &app,
        Method::PATCH,
        "/api/account/profile",
        Some(json!({ "email": "alice.new@example.com" })),
        &[("authorization", &alice_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prof_upd["user"]["email"], "alice.new@example.com");
    assert_eq!(prof_upd["user"]["emailVerified"], false);

    let (st, _, _) = call_json(
        &app,
        Method::POST,
        "/api/account/email/send-code",
        Some(json!({})),
        &[("authorization", &alice_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let self_mail = captured.lock().unwrap().last().unwrap().clone();
    assert_eq!(self_mail.to, "alice.new@example.com");
    let self_code = extract_six_digit_code(&self_mail.text_body).unwrap();

    let (st, _, self_ver) = call_json(
        &app,
        Method::POST,
        "/api/account/email/verify",
        Some(json!({ "code": self_code })),
        &[("authorization", &alice_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(self_ver["user"]["emailVerified"], true);

    // 8. Admin email logs query, filter, CSV/JSON export, storage stats & purge
    let (st, _, all_email_logs) = call_json(
        &app,
        Method::GET,
        "/api/admin/logs/email",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(all_email_logs["total"].as_u64().unwrap() >= 7);
    assert!(all_email_logs["summary"]["totalSent"].as_u64().unwrap() >= 6);
    assert_eq!(all_email_logs["summary"]["totalFailed"], 1);

    let (st, _, failed_logs) = call_json(
        &app,
        Method::GET,
        "/api/admin/logs/email?status=failed&purpose=test",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(failed_logs["total"], 1);
    assert_eq!(failed_logs["logs"][0]["toEmail"], "bounce@example.com");

    let (st, _, reset_audits) = call_json(
        &app,
        Method::GET,
        "/api/admin/logs/audit?action=password_reset_email",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reset_audits["total"], 1);

    // CSV export contains BOM + column headers + never leaks codes
    let (st, _, csv_raw) = call_raw(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/api/admin/logs/email/export?format=csv")
            .header("authorization", &admin_auth)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let csv_text = String::from_utf8(csv_raw).unwrap();
    assert!(csv_text.starts_with('\u{FEFF}'));
    assert!(csv_text.contains("id,createdAt,purpose,status,toEmail"));
    assert!(!csv_text.contains(&fresh_reg_code));
    assert!(!csv_text.contains(&login_code));
    assert!(!csv_text.contains(&reset_code));

    // JSON export + storage stats + purge
    let (st, _, json_raw) = call_raw(
        &app,
        Request::builder()
            .method(Method::GET)
            .uri("/api/admin/logs/email/export?status=sent&format=json")
            .header("authorization", &admin_auth)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let exported: serde_json::Value = serde_json::from_slice(&json_raw).unwrap();
    assert_eq!(exported["summary"]["totalFailed"], 0);
    assert!(exported["logs"].as_array().unwrap().len() >= 6);

    let (st, _, st_stats) = call_json(
        &app,
        Method::GET,
        "/api/admin/storage-stats",
        None,
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let email_count = st_stats["emailLogCount"].as_u64().unwrap();
    assert!(email_count >= 7);

    let (st, _, purged) = call_json(
        &app,
        Method::POST,
        "/api/admin/logs/purge",
        Some(json!({ "target": "email", "olderThanDays": 0 })),
        &[("authorization", &admin_auth)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(purged["deletedEmail"], email_count);
    assert_eq!(purged["deletedAudit"], 0);
}
