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
        Some(json!({ "username": "admin", "password": "adminpassword123", "displayName": "Root Admin" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "setup failed: {body}");
    (body["sessionToken"].as_str().unwrap().to_string(), extract_cookie_pair(&hdrs))
}

async fn setup_admin_auth(app: &Router) -> String {
    format!("Bearer {}", setup_admin(app).await.0)
}

async fn jreq(app: &Router, method: Method, uri: &str, body: Option<Value>, auth: Option<&str>) -> (StatusCode, Value) {
    let hdrs: Vec<(&str, &str)> = auth.into_iter().map(|a| ("authorization", a)).collect();
    let (st, _, v) = call_json(app, method, uri, body, &hdrs).await;
    (st, v)
}

async fn jget(app: &Router, uri: &str, auth: Option<&str>) -> (StatusCode, Value) {
    jreq(app, Method::GET, uri, None, auth).await
}

async fn jpost(app: &Router, uri: &str, body: Value, auth: Option<&str>) -> (StatusCode, Value) {
    jreq(app, Method::POST, uri, Some(body), auth).await
}

async fn jput(app: &Router, uri: &str, body: Value, auth: Option<&str>) -> (StatusCode, Value) {
    jreq(app, Method::PUT, uri, Some(body), auth).await
}

async fn jpatch(app: &Router, uri: &str, body: Value, auth: Option<&str>) -> (StatusCode, Value) {
    jreq(app, Method::PATCH, uri, Some(body), auth).await
}

async fn jdel(app: &Router, uri: &str, auth: Option<&str>) -> (StatusCode, Value) {
    jreq(app, Method::DELETE, uri, None, auth).await
}

async fn raw_get(app: &Router, uri: &str, auth: Option<&str>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut b = Request::builder().method(Method::GET).uri(uri);
    if let Some(a) = auth {
        b = b.header("authorization", a);
    }
    call_raw(app, b.body(Body::empty()).unwrap()).await
}

async fn create_user(app: &Router, admin_auth: &str, body: Value) -> (StatusCode, Value) {
    jpost(app, "/api/admin/users", body, Some(admin_auth)).await
}

async fn login_bearer(app: &Router, username: &str, password: &str) -> String {
    let (st, body) = jpost(app, "/api/auth/login", json!({ "username": username, "password": password }), None).await;
    assert_eq!(st, StatusCode::OK, "login failed: {body}");
    format!("Bearer {}", body["sessionToken"].as_str().unwrap())
}

#[tokio::test]
async fn setup_wizard_health_and_placeholder() {
    let (app, _, _) = setup_router();

    let (st, hdrs, raw) = raw_get(&app, "/", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(hdrs.get("x-frame-options").unwrap(), "DENY");
    let html = String::from_utf8(raw).unwrap();
    assert!(html.contains("Airhand Plus Account &amp; Admin") || html.contains("Airhand Plus Account &amp; Relay"));

    let (st, hdrs, health) = call_json(&app, Method::GET, "/api/health", None, &[]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("cache-control").unwrap(), "no-store");
    assert_eq!(health["ok"], true);
    assert_eq!(health["needsSetup"], true);
    assert_eq!(health["registrationMode"], "admin_only");
    assert_eq!(health["guestRelayKbps"], 1000);
    assert_eq!(health["oauth"]["google"], false);

    let (st, status_body) = jget(&app, "/api/setup/status", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(status_body["needsSetup"], true);

    let (_tok, _cookie) = setup_admin(&app).await;

    let (st, status_after) = jget(&app, "/api/setup/status", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(status_after["needsSetup"], false);

    let (st, replay) = jpost(&app, "/api/setup", json!({ "username": "admin2", "password": "adminpassword123" }), None).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(replay["error"], "setup_completed");
}

#[tokio::test]
async fn registration_modes_admin_only_invite_open() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    let (st, body) = jpost(&app, "/api/auth/register", json!({ "username": "alice", "password": "password123" }), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "registration_disabled");

    assert_eq!(jput(&app, "/api/admin/settings", json!({ "registrationMode": "invite" }), Some(&admin_auth)).await.0, StatusCode::OK);

    let (st, body) = jpost(&app, "/api/auth/register", json!({ "username": "alice", "password": "password123" }), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invite_required");

    assert_eq!(jpost(&app, "/api/auth/register", json!({ "username": "alice", "password": "password123", "inviteCode": "BADCODE999" }), None).await.0, StatusCode::BAD_REQUEST);

    let (st, inv) = jpost(&app, "/api/admin/invites", json!({ "maxUses": 1, "note": "beta tester" }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::CREATED);
    let code = inv["invite"]["code"].as_str().unwrap();

    assert_eq!(jpost(&app, "/api/auth/register", json!({ "username": "alice", "password": "password123", "inviteCode": code }), None).await.0, StatusCode::CREATED);
    assert_eq!(jpost(&app, "/api/auth/register", json!({ "username": "bob", "password": "password123", "inviteCode": code }), None).await.0, StatusCode::BAD_REQUEST);

    assert_eq!(jput(&app, "/api/admin/settings", json!({ "registrationMode": "open" }), Some(&admin_auth)).await.0, StatusCode::OK);

    let (st, reg_bob) = jpost(&app, "/api/auth/register", json!({ "username": "bob", "password": "password123" }), None).await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(reg_bob["user"]["username"], "bob");
}

#[tokio::test]
async fn login_csrf_cookies_bearer_logout_sessions_and_portal() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    assert_eq!(create_user(&app, &admin_auth, json!({ "username": "bob", "password": "password123" })).await.0, StatusCode::CREATED);
    assert_eq!(jpost(&app, "/api/auth/login", json!({ "username": "bob", "password": "wrongpassword" }), None).await.0, StatusCode::UNAUTHORIZED);

    let (st, hdrs, body) = call_json(&app, Method::POST, "/api/auth/login", Some(json!({ "username": "bob", "password": "password123" })), &[]).await;
    assert_eq!(st, StatusCode::OK);
    let bob_auth = format!("Bearer {}", body["sessionToken"].as_str().unwrap());
    let bob_cookie = extract_cookie_pair(&hdrs);

    let (st, _, csrf_err) = call_json(&app, Method::PATCH, "/api/account/profile", Some(json!({ "displayName": "Bob" })), &[(COOKIE.as_str(), &bob_cookie), (HOST.as_str(), "localhost:8443")]).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(csrf_err["error"], "csrf_failed");

    let (st, _, _) = call_json(&app, Method::PATCH, "/api/account/profile", Some(json!({ "displayName": "Bob" })), &[(COOKIE.as_str(), &bob_cookie), (HOST.as_str(), "localhost:8443"), (ORIGIN.as_str(), "http://localhost:9999")]).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, updated) = call_json(&app, Method::PATCH, "/api/account/profile", Some(json!({ "displayName": "Bob Builder", "email": "bob@example.com" })), &[(COOKIE.as_str(), &bob_cookie), (HOST.as_str(), "localhost:8443"), (ORIGIN.as_str(), "http://localhost:8443")]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(updated["user"]["displayName"], "Bob Builder");

    let (st, _, _) = call_json(&app, Method::POST, "/api/account/password", Some(json!({ "currentPassword": "password123", "newPassword": "newpassword456" })), &[(COOKIE.as_str(), &bob_cookie), ("x-requested-with", "AirhandWeb")]).await;
    assert_eq!(st, StatusCode::OK);

    let (st, me) = jget(&app, "/api/auth/me", Some(&bob_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(me["user"]["email"], "bob@example.com");

    let (st, sess_list) = jget(&app, "/api/account/sessions", Some(&bob_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sess_list["sessions"].as_array().unwrap().len(), 1);

    let (st, hdrs, _) = call_json(&app, Method::POST, "/api/auth/logout", None, &[(COOKIE.as_str(), &bob_cookie), (HOST.as_str(), "localhost:8443"), (ORIGIN.as_str(), "http://localhost:8443")]).await;
    assert_eq!(st, StatusCode::OK);
    assert!(hdrs.get(SET_COOKIE).unwrap().to_str().unwrap().contains("Max-Age=0"));

    assert_eq!(jget(&app, "/api/auth/me", Some(&bob_auth)).await.0, StatusCode::UNAUTHORIZED);

    let bob_auth2 = login_bearer(&app, "bob", "newpassword456").await;
    let (st, conn_logs) = jget(&app, "/api/account/connections", Some(&bob_auth2)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(conn_logs["logs"].is_array());
}

#[tokio::test]
async fn desktop_login_ticket_lifecycle() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    assert_eq!(create_user(&app, &admin_auth, json!({ "username": "alice", "password": "password123" })).await.0, StatusCode::CREATED);

    let (st, tkt) = jpost(&app, "/api/auth/ticket", json!({ "clientName": "Alice Laptop" }), None).await;
    assert_eq!(st, StatusCode::CREATED);
    let tid = tkt["ticketId"].as_str().unwrap();
    let secret = tkt["pollSecret"].as_str().unwrap();

    assert_eq!(jget(&app, &format!("/api/auth/ticket/{tid}"), None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(jget(&app, &format!("/api/auth/ticket/{tid}?pollSecret={secret}"), None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        call_json(&app, Method::GET, &format!("/api/auth/ticket/{tid}"), None, &[("x-poll-secret", "wrong")]).await.0,
        StatusCode::UNAUTHORIZED
    );

    let (st, _, poll) = call_json(&app, Method::GET, &format!("/api/auth/ticket/{tid}"), None, &[("x-poll-secret", secret)]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(poll["status"], "pending");

    assert_eq!(jpost(&app, "/api/auth/login", json!({ "username": "alice", "password": "password123", "ticketId": tid }), None).await.0, StatusCode::OK);

    let (st, _, approved) = call_json(&app, Method::GET, &format!("/api/auth/ticket/{tid}"), None, &[("x-poll-secret", secret)]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(approved["status"], "approved");
    let desktop_tok = approved["token"].as_str().unwrap();
    assert!(desktop_tok.starts_with("ahs_"));
    assert_eq!(approved["user"]["username"], "alice");

    assert_eq!(
        call_json(&app, Method::GET, &format!("/api/auth/ticket/{tid}"), None, &[("x-poll-secret", secret)]).await.0,
        StatusCode::NOT_FOUND
    );

    let desktop_auth = format!("Bearer {desktop_tok}");
    let (st, me) = jget(&app, "/api/auth/me", Some(&desktop_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(me["user"]["username"], "alice");

    let (st, tkt2) = jreq(&app, Method::POST, "/api/auth/ticket", None, None).await;
    assert_eq!(st, StatusCode::CREATED);
    let tid2 = tkt2["ticketId"].as_str().unwrap();
    let sec2 = tkt2["pollSecret"].as_str().unwrap();
    assert_eq!(jreq(&app, Method::POST, &format!("/api/auth/ticket/{tid2}/approve"), None, Some(&desktop_auth)).await.0, StatusCode::OK);
    let (st, _, app2) = call_json(&app, Method::GET, &format!("/api/auth/ticket/{tid2}"), None, &[("x-poll-secret", sec2)]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(app2["status"], "approved");
}

#[tokio::test]
async fn oauth_start_urls_and_account_linking_invariants() {
    let (app, state, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    let (st, _, body) = call_json(&app, Method::GET, "/api/auth/oauth/google/start?format=json", None, &[(HOST.as_str(), "localhost:8443")]).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "oauth_disabled");

    assert_eq!(
        jput(
            &app,
            "/api/admin/settings",
            json!({
                "registrationMode": "open",
                "publicApiUrl": "https://relay.example.com:8443",
                "oauthGoogle": { "enabled": true, "clientId": "g-cid", "clientSecret": "g-sec" },
                "oauthGithub": { "enabled": true, "clientId": "gh-cid", "clientSecret": "gh-sec" },
                "oauthWechat": { "enabled": true, "clientId": "wx-appid", "clientSecret": "wx-sec" }
            }),
            Some(&admin_auth),
        )
        .await
        .0,
        StatusCode::OK
    );

    let (_, health) = jget(&app, "/api/health", None).await;
    assert_eq!(health["oauth"], json!({ "google": true, "github": true, "wechat": true }));

    let (st, err) = jget(&app, "/api/auth/oauth/google/start?format=json&redirect=//evil.com", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"], "invalid_redirect");

    let (st, wx) = jget(&app, "/api/auth/oauth/wechat/start?format=json", None).await;
    assert_eq!(st, StatusCode::OK);
    let parsed = url::Url::parse(wx["authorizeUrl"].as_str().unwrap()).unwrap();
    assert_eq!(parsed.host_str(), Some("open.weixin.qq.com"));
    assert_eq!(parsed.path(), "/connect/qrconnect");
    assert_eq!(parsed.fragment(), Some("wechat_redirect"));
    let qp: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
    assert_eq!(qp.get("appid").map(String::as_str), Some("wx-appid"));
    assert_eq!(qp.get("scope").map(String::as_str), Some("snsapi_login"));
    assert_eq!(qp.get("redirect_uri").map(String::as_str), Some("https://relay.example.com:8443/api/auth/oauth/wechat/callback"));

    assert_eq!(jget(&app, "/api/auth/oauth/github/start?mode=link", None).await.0, StatusCode::UNAUTHORIZED);

    let existing = state.store.register_password_user("emailowner".into(), "password123".into(), None, None, None, None).await.unwrap();
    state.store.update_profile(&existing.id, None, Some("shared@example.com".into())).await.unwrap();

    let oauth_user = state
        .store
        .register_oauth_user(
            OAuthProfile {
                provider: OAuthProvider::Github,
                provider_uid: "gh-user-99".into(),
                username: "ghuser".into(),
                email: "shared@example.com".into(),
                email_verified: true,
                avatar_url: String::new(),
            },
            None,
        )
        .await
        .unwrap();
    assert_ne!(oauth_user.id, existing.id, "OAuth login must NEVER auto-merge into existing user with matching email");

    let (oauth_tok, _) = state.store.create_session(&oauth_user.id, "web", "Test", "127.0.0.1").await.unwrap();
    let oauth_auth = format!("Bearer {oauth_tok}");

    let unlink_err = state.store.unlink_oauth_identity(&oauth_user.id, OAuthProvider::Github).await.unwrap_err();
    assert!(matches!(unlink_err, StoreError::Conflict("last_login_method", _)));

    let (st, err) = jdel(&app, "/api/account/oauth/github", Some(&oauth_auth)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["error"], "last_login_method");

    assert_eq!(jpost(&app, "/api/account/password", json!({ "newPassword": "newpassword123" }), Some(&oauth_auth)).await.0, StatusCode::OK);
    assert_eq!(jdel(&app, "/api/account/oauth/github", Some(&oauth_auth)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn cloud_devices_saved_devices_and_groups_crud() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    let _ = create_user(&app, &admin_auth, json!({ "username": "eve", "password": "password123" })).await;
    let eve_auth = login_bearer(&app, "eve", "password123").await;

    let (st, grp) = jpost(&app, "/api/devices/groups", json!({ "name": "Office", "sortOrder": 1 }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::CREATED);
    let gid = grp["group"]["id"].as_str().unwrap().to_string();

    assert_eq!(jpost(&app, "/api/devices/groups", json!({ "name": "Office" }), Some(&admin_auth)).await.0, StatusCode::CONFLICT);

    let (st, bound) = jpost(&app, "/api/devices/bind", json!({ "hostname": "workstation-1", "os": "windows", "alias": "Main Rig", "machineId": "m-workstation-1", "groupId": gid }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(bound["deviceToken"].as_str().unwrap().starts_with("ahd_"));
    let did = bound["device"]["id"].as_str().unwrap().to_string();

    let wake = format!("/api/devices/owned/{did}/wake");
    assert_eq!(jpost(&app, &wake, json!({}), None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(jpost(&app, &wake, json!({}), Some(&eve_auth)).await.0, StatusCode::NOT_FOUND);
    let (status, reply) = jpost(&app, &wake, json!({"mac":"02:00:00:00:00:01"}), Some(&admin_auth)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reply["status"], "unsupported");

    assert_eq!(jpatch(&app, &format!("/api/devices/owned/{did}"), json!({ "alias": "Hijacked" }), Some(&eve_auth)).await.0, StatusCode::NOT_FOUND);

    let (st, patched) = jpatch(&app, &format!("/api/devices/owned/{did}"), json!({ "alias": "Home Rig", "groupId": null }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched["device"]["alias"], "Home Rig");
    assert!(patched["device"]["groupId"].is_null());

    let (st, saved) = jpost(&app, "/api/devices/saved", json!({ "code": 654321, "alias": "Friend PC", "hostName": "FRIEND", "hostOs": "linux", "hostKey": "deadbeef" }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let sid = saved["device"]["id"].as_str().unwrap().to_string();

    let (st, list) = jget(&app, "/api/devices", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["ownedDevices"].as_array().unwrap().len(), 1);
    assert_eq!(list["ownedDevices"][0]["online"], false);
    assert_eq!(list["savedDevices"].as_array().unwrap().len(), 1);
    assert_eq!(list["groups"].as_array().unwrap().len(), 1);

    assert_eq!(jdel(&app, &format!("/api/devices/saved/{sid}"), Some(&admin_auth)).await.0, StatusCode::OK);
    assert_eq!(jdel(&app, &format!("/api/devices/owned/{did}"), Some(&admin_auth)).await.0, StatusCode::OK);
    assert_eq!(jdel(&app, &format!("/api/devices/groups/{gid}"), Some(&admin_auth)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn device_prefs_persist_independently_preserve_on_upsert_and_validate() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    let (_, owned1) = jpost(&app, "/api/devices/bind", json!({ "hostname": "box-a", "os": "windows", "machineId": "m-box-a" }), Some(&admin_auth)).await;
    let (_, owned2) = jpost(&app, "/api/devices/bind", json!({ "hostname": "box-b", "os": "macos", "machineId": "m-box-b" }), Some(&admin_auth)).await;
    let id1 = owned1["device"]["id"].as_str().unwrap().to_string();
    let id2 = owned2["device"]["id"].as_str().unwrap().to_string();

    let (st, upd1) = jpatch(&app, &format!("/api/devices/owned/{id1}"), json!({ "prefs": { "privacy": true, "audio": false, "updatedAt": 1000 } }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd1["device"]["prefs"]["privacy"], true);
    assert_eq!(upd1["device"]["prefs"]["audio"], false);

    let (st, upd2) = jpatch(&app, &format!("/api/devices/owned/{id2}"), json!({ "prefs": { "privacy": false, "swapCtrlCommand": true, "updatedAt": 2000 } }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd2["device"]["prefs"]["swapCtrlCommand"], true);

    let (st, saved1) = jpost(&app, "/api/devices/saved", json!({ "code": 654321, "alias": "Peer A", "hostName": "PEER-A", "hostOs": "windows", "hostKey": "aa".repeat(32), "prefs": { "privacy": true, "note": "keep" } }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let sid1 = saved1["device"]["id"].as_str().unwrap().to_string();
    assert_eq!(saved1["device"]["prefs"]["privacy"], true);
    assert_eq!(saved1["device"]["prefs"]["note"], "keep");

    let (st, patched_saved) = jpatch(&app, &format!("/api/devices/saved/{sid1}"), json!({ "prefs": { "privacy": true, "note": "keep", "scaleMode": "native", "zoom": 1.5 } }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched_saved["device"]["prefs"]["scaleMode"], "native");

    let (st, reupserted) = jpost(&app, "/api/devices/saved", json!({ "code": 654321, "alias": "", "hostName": "PEER-A", "hostOs": "windows", "hostKey": "aa".repeat(32) }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reupserted["device"]["prefs"]["privacy"], true);
    assert_eq!(reupserted["device"]["prefs"]["note"], "keep");
    assert_eq!(reupserted["device"]["prefs"]["scaleMode"], "native");

    let (st, list) = jget(&app, "/api/devices", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let owned_list = list["ownedDevices"].as_array().unwrap();
    let d1 = owned_list.iter().find(|d| d["id"] == id1).unwrap();
    let d2 = owned_list.iter().find(|d| d["id"] == id2).unwrap();
    assert_eq!(d1["prefs"]["privacy"], true);
    assert_eq!(d2["prefs"]["privacy"], false);
    assert_eq!(d2["prefs"]["swapCtrlCommand"], true);
    assert_eq!(list["savedDevices"][0]["prefs"]["privacy"], true);

    for bad_prefs in [json!(123), json!(["bad"]), json!({ "blob": "x".repeat(17_000) })] {
        for path in [format!("/api/devices/owned/{id1}"), format!("/api/devices/saved/{sid1}")] {
            let (st, err) = jpatch(&app, &path, json!({ "prefs": bad_prefs }), Some(&admin_auth)).await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
            assert_eq!(err["error"], "invalid_prefs");
        }
    }
}

#[tokio::test]
async fn admin_rbac_users_settings_secret_masking_and_logs() {
    let (app, _, broker) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    assert_eq!(jget(&app, "/api/admin/overview", None).await.0, StatusCode::UNAUTHORIZED);

    let (st, bob_rec) = create_user(&app, &admin_auth, json!({ "username": "bob", "password": "password123", "role": "user" })).await;
    assert_eq!(st, StatusCode::CREATED);
    let bob_id = bob_rec["user"]["id"].as_str().unwrap().to_string();

    let bob_auth = login_bearer(&app, "bob", "password123").await;
    assert_eq!(jget(&app, "/api/admin/overview", Some(&bob_auth)).await.0, StatusCode::FORBIDDEN);

    let (st, ov) = jget(&app, "/api/admin/overview", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ov["userCount"], 2);
    assert_eq!(ov["connectionStats"]["hourly24h"].as_array().unwrap().len(), 24);
    assert_eq!(ov["connectionStats"]["daily7d"].as_array().unwrap().len(), 7);
    assert!(ov["sessionBreakdown"].is_object());
    assert!(ov["osDistribution"].is_array());
    assert!(ov["nodeLoads"].is_array());
    assert!(ov["recentConnections"].is_array());
    assert!(ov["storageStats"].is_object());

    let (st, me) = jget(&app, "/api/auth/me", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let admin_id = me["user"]["id"].as_str().unwrap().to_string();

    let (st, err) = jpatch(&app, &format!("/api/admin/users/{admin_id}"), json!({ "disabled": true }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["error"], "last_admin");

    let (st, err) = jdel(&app, &format!("/api/admin/users/{admin_id}"), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["error"], "last_admin");

    assert_eq!(jpatch(&app, &format!("/api/admin/users/{bob_id}"), json!({ "disabled": true }), Some(&admin_auth)).await.0, StatusCode::OK);
    assert_eq!(jget(&app, "/api/auth/me", Some(&bob_auth)).await.0, StatusCode::UNAUTHORIZED);

    let (st, upd1) = jput(
        &app,
        "/api/admin/settings",
        json!({
            "guestRelayKbps": 2500,
            "guestFileLimitBytes": null,
            "oauthGoogle": { "enabled": true, "clientId": "google-cid-1", "clientSecret": "super-secret-9876" }
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd1["settings"]["oauthGoogle"]["hasClientSecret"], true);
    assert_eq!(upd1["settings"]["oauthGoogle"]["clientSecretHint"], "********");
    assert!(!upd1.to_string().contains("super-secret-9876"));
    assert_eq!(broker.settings().guest_relay_kbps(), 2500);
    assert_eq!(broker.settings().guest_file_limit(), None);

    let (st, upd2) = jput(&app, "/api/admin/settings", json!({ "oauthGoogle": { "enabled": true, "clientId": "google-cid-2", "clientSecret": "********" } }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd2["settings"]["oauthGoogle"]["clientId"], "google-cid-2");
    assert_eq!(upd2["settings"]["oauthGoogle"]["clientSecretHint"], "********");
    assert_eq!(broker.settings().snapshot().oauth_google.client_secret, "super-secret-9876");

    let (st, audit) = jget(&app, "/api/admin/logs/audit", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(audit["logs"].as_array().unwrap().len() >= 3);
    assert!(!audit.to_string().contains("super-secret-9876"));

    let (st, conns) = jget(&app, "/api/admin/logs/connections", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(conns["logs"].is_array());

    assert_eq!(jget(&app, "/api/admin/audit-logs", Some(&admin_auth)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(jget(&app, "/api/admin/connection-logs", Some(&admin_auth)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(jget(&app, "/api/admin/email-logs", Some(&admin_auth)).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn static_spa_serving_fallback_and_api_404() {
    use super::router_with_static;

    let tmp_dir = std::env::temp_dir().join(format!("airhand-http-static-{}", uuid::Uuid::new_v4()));
    let assets_dir = tmp_dir.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    std::fs::write(tmp_dir.join("index.html"), "<!doctype html><html><body>SPA</body></html>").unwrap();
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
    let app = router_with_static(HttpState::new(broker).unwrap(), Some(tmp_dir.clone()));

    let (st, hdrs, raw) = raw_get(&app, "/", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("cache-control").unwrap(), "no-cache");
    assert!(String::from_utf8_lossy(&raw).contains("SPA"));

    let (st, hdrs, raw) = raw_get(&app, "/assets/app.js", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("cache-control").unwrap(), "public, max-age=31536000, immutable");
    assert!(String::from_utf8_lossy(&raw).contains("console.log"));

    let (st, hdrs, raw) = raw_get(&app, "/admin/users", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("cache-control").unwrap(), "no-cache");
    assert!(String::from_utf8_lossy(&raw).contains("SPA"));

    for manage_path in ["/features", "/download", "/manage", "/manage/admin/users"] {
        let (st, hdrs, raw) = raw_get(&app, manage_path, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(hdrs.get("cache-control").unwrap(), "no-cache");
        assert!(String::from_utf8_lossy(&raw).contains("SPA"));
    }

    let (st, hdrs, _) = raw_get(&app, "/assets/missing.js", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(hdrs.get("cache-control").unwrap(), "no-store");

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
    let admin_auth = setup_admin_auth(&app).await;

    let (st, me) = jget(&app, "/api/auth/me", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let admin_id = me["user"]["id"].as_str().unwrap().to_string();

    let (st, a_res) = create_user(&app, &admin_auth, json!({ "username": "alice", "password": "password123", "displayName": "Alice One", "role": "user" })).await;
    assert_eq!(st, StatusCode::CREATED);
    let alice_id = a_res["user"]["id"].as_str().unwrap().to_string();

    let (st, b_res) = create_user(&app, &admin_auth, json!({ "username": "bobadm", "password": "password123", "displayName": "Bob Adm", "role": "admin" })).await;
    assert_eq!(st, StatusCode::CREATED);
    let bob_id = b_res["user"]["id"].as_str().unwrap().to_string();

    let (st, filtered) = jget(&app, "/api/admin/users?role=admin&limit=1&offset=1", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(filtered["total"], 2);
    assert_eq!(filtered["users"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["users"][0]["username"], "bobadm");

    let (st, batch_res) = jpost(&app, "/api/admin/users/batch", json!({ "ids": [admin_id, alice_id, "missing-user-id"], "action": "disable" }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(batch_res["affected"], 1);
    assert_eq!(batch_res["skipped"], 2);

    let (st, re_res) = jpost(&app, "/api/admin/users/batch", json!({ "ids": [alice_id], "action": "enable" }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(re_res["affected"], 1);

    let auth1 = login_bearer(&app, "alice", "password123").await;
    let auth2 = login_bearer(&app, "alice", "password123").await;

    let (st, detail) = jget(&app, &format!("/api/admin/users/{alice_id}/detail"), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["user"]["username"], "alice");
    let sessions = detail["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let sid_one = sessions[0]["id"].as_str().unwrap().to_string();

    assert_eq!(jdel(&app, &format!("/api/admin/users/{alice_id}/sessions/{sid_one}"), Some(&admin_auth)).await.0, StatusCode::OK);

    let (st, rev_all) = jpost(&app, &format!("/api/admin/users/{alice_id}/revoke-sessions"), json!({}), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rev_all["revoked"], 1);

    for auth_hdr in [auth1, auth2] {
        assert_eq!(jget(&app, "/api/auth/me", Some(&auth_hdr)).await.0, StatusCode::UNAUTHORIZED);
    }

    let bound = state
        .store
        .bind_device(crate::store::BindDeviceParams {
            user_id: alice_id.clone(),
            hostname: "Alice-Win11".into(),
            os: "Windows".into(),
            alias: Some("Office PC".into()),
            host_key: Some("k1".into()),
            machine_id: None,
            prefs: None,
            group_id: None,
            preferred_node_id: None,
            online_device_ids: Default::default(),
        })
        .await
        .unwrap();
    state
        .store
        .record_device_registered(
            &bound.1.id,
            654321,
            "Alice-Win11".into(),
            "Windows".into(),
            None,
        )
        .await
        .unwrap();

    let (st, dev_list) = jget(&app, "/api/admin/devices?tab=bound&q=Office&status=offline&os=windows&limit=10&offset=0", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dev_list["boundTotal"], 1);
    assert_eq!(dev_list["boundDevices"][0]["code"], 654321);

    let (st, h_detail) = jget(&app, "/api/admin/hosts/654321/detail", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h_detail["boundDevice"]["id"], bound.1.id);

    let (st, bu_res) = jpost(&app, "/api/admin/devices/batch-unbind", json!({ "ids": [bound.1.id, "missing-dev"] }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bu_res["unbound"], 1);
    assert_eq!(bu_res["skipped"], 1);

    let (st, b_dis) = jpost(&app, "/api/admin/users/batch", json!({ "ids": [bob_id], "action": "disable" }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b_dis["affected"], 1);
}

#[tokio::test]
async fn admin_phase1_hosts_sessions_logs_export_purge_and_storage_stats() {
    let (app, state, _broker) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    assert_eq!(jget(&app, "/api/admin/hosts/999999/detail", Some(&admin_auth)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(jpost(&app, "/api/admin/hosts/abc/disconnect", json!({}), Some(&admin_auth)).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(jpost(&app, "/api/admin/hosts/999999/kick-sessions", json!({}), Some(&admin_auth)).await.0, StatusCode::NOT_FOUND);

    let (st, sess_list) = jget(&app, "/api/admin/sessions?q=nonexistent&pathMode=relayed&throttled=no&sort=bps_desc", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sess_list["sessions"].as_array().unwrap().len(), 0);

    let (st, kick_res) = jpost(&app, "/api/admin/sessions/batch-kick", json!({ "sessionIds": ["000000000000002a"] }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(kick_res["kicked"], 0);
    assert_eq!(kick_res["skipped"], 1);

    assert_eq!(jput(&app, "/api/admin/settings", json!({ "auditLogRetentionDays": 3651 }), Some(&admin_auth)).await.0, StatusCode::BAD_REQUEST);

    let (st, upd) = jput(&app, "/api/admin/settings", json!({ "auditLogRetentionDays": 30, "connectionLogRetentionDays": 14 }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd["settings"]["auditLogRetentionDays"], 30);
    assert_eq!(upd["settings"]["connectionLogRetentionDays"], 14);

    state.store.write_audit(None, "=CMD()".into(), "test_export_action".into(), "target-1".into(), "127.0.0.1".into(), "  @SUM(1,2)".into()).await.unwrap();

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
    state.store.log_connection_end("sess_export_1".into(), 2048, 512, "normal".into()).await.unwrap();

    let (st, filtered_conn) = jget(&app, "/api/admin/logs/connections?q=123456&hostCode=&fromTs=&toTs=&endReason=normal&limit=25&offset=0", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(filtered_conn["total"], 1);

    let (st, hdrs, raw_csv) = raw_get(&app, "/api/admin/logs/audit/export?action=test_export_action&format=csv", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(hdrs.get("content-type").unwrap().to_str().unwrap().starts_with("text/csv"));
    let csv_text = String::from_utf8(raw_csv).unwrap();
    assert!(csv_text.starts_with('\u{FEFF}'));
    assert!(csv_text.contains("\"'=CMD()\""));
    assert!(csv_text.contains("\"'  @SUM(1,2)\""));

    let (st, _, raw_json) = raw_get(&app, "/api/admin/logs/connections/export?format=json", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let parsed: serde_json::Value = serde_json::from_slice(&raw_json).unwrap();
    assert_eq!(parsed["total"], 1);
    assert_eq!(parsed["truncated"], false);

    let (st, exp_audits) = jget(&app, "/api/admin/logs/audit?action=admin_export_audit_logs", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(exp_audits["total"], 1);

    let (st, stats) = jget(&app, "/api/admin/storage-stats", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(stats["auditLogCount"].as_i64().unwrap() >= 3);
    assert_eq!(stats["connectionLogCount"], 1);

    let (st, purge_res) = jpost(&app, "/api/admin/logs/purge", json!({ "target": "connections", "olderThanDays": 0 }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(purge_res["deletedAudit"], 0);
    assert_eq!(purge_res["deletedConnections"], 1);
}

#[tokio::test]
async fn admin_nodes_crud_lifecycle_and_filters() {
    let (app, state, broker) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    let (st, created) = jpost(
        &app,
        "/api/admin/nodes",
        json!({ "name": "hk-edge-1", "region": "ap-east", "publicAddr": "127.0.0.1:4433", "weight": 120, "maxBandwidthMbps": 500, "maxSessions": 200 }),
        Some(&admin_auth),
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

    let (st, dup) = jpost(&app, "/api/admin/nodes", json!({ "name": "HK-EDGE-1" }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(dup["error"], "node_name_taken");

    let (st, list) = jget(&app, "/api/admin/nodes", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["serverMode"], "full");
    assert_eq!(list["summary"]["total"], 1);
    assert_eq!(list["summary"]["offline"], 1);

    let (st, patched) = jpatch(&app, &format!("/api/admin/nodes/{node_id}"), json!({ "weight": 250, "region": "hk", "maxSessions": 300 }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched["node"]["weight"], 250);
    assert_eq!(patched["node"]["region"], "hk");
    assert_eq!(patched["node"]["maxSessions"], 300);

    let (st, drained) = jpost(&app, &format!("/api/admin/nodes/{node_id}/drain"), json!({ "draining": true }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(drained["node"]["draining"], true);

    let (st, undrained) = jpost(&app, &format!("/api/admin/nodes/{node_id}/drain"), json!({ "draining": false }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(undrained["node"]["draining"], false);

    let (st, reset) = jpost(&app, &format!("/api/admin/nodes/{node_id}/reset-token"), json!({}), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let tok2 = reset["nodeToken"].as_str().unwrap();
    assert!(tok2.starts_with("ahn_"));
    assert_ne!(tok2, tok1);

    let rec = state.store.get_relay_node(&node_id).await.unwrap().unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let (seq, _close_rx) = broker.nodes().connect_node(rec.clone(), tx);
    broker.nodes().on_hello(&node_id, seq, rec);

    let (st, ov) = jget(&app, "/api/admin/overview", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ov["serverMode"], "full");
    assert_eq!(ov["nodesSummary"]["online"], 1);

    let (st, detail) = jget(&app, &format!("/api/admin/nodes/{node_id}"), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["node"]["connected"], true);
    assert!(detail["activeSessions"].is_array());

    let (st, del_online) = jdel(&app, &format!("/api/admin/nodes/{node_id}"), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(del_online["error"], "node_online");

    assert!(broker.nodes().disconnect_node(&node_id, seq));
    let (st, del_ok) = jdel(&app, &format!("/api/admin/nodes/{node_id}"), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_ok["ok"], true);

    let now = crate::store::now_secs();
    for (sid, code, hname, cname, ip, same_acct, nid, nname) in [
        ("sess_edge_1", 222333, "edge-host", "edge-ctrl", "127.0.0.1", false, Some("node-hk-1"), "HK Edge"),
        ("sess_center_1", 444555, "center-host", "center-ctrl", "127.0.0.2", true, None, ""),
    ] {
        state
            .store
            .log_connection_start(crate::store::NewConnectionLog {
                session_id: sid.into(),
                host_code: code,
                host_device_id: None,
                host_user_id: None,
                host_name: hname.into(),
                controller_user_id: None,
                controller_name: cname.into(),
                controller_ip: ip.into(),
                same_account: same_acct,
                guest_throttled: false,
                relay_node_id: nid.map(str::to_string),
                relay_node_name: nname.into(),
                started_at: now,
            })
            .await
            .unwrap();
    }

    let (st, edge_logs) = jget(&app, "/api/admin/logs/connections?nodeId=node-hk-1", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(edge_logs["total"], 1);
    assert_eq!(edge_logs["logs"][0]["relayNodeName"], "HK Edge");

    let (st, center_logs) = jget(&app, "/api/admin/logs/connections?nodeId=__center__", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(center_logs["total"], 1);
    assert_eq!(center_logs["logs"][0]["hostCode"], 444555);

    let (st, sess_res) = jget(&app, "/api/admin/sessions?nodeId=node-hk-1", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sess_res["sessions"].as_array().unwrap().len(), 0);

    let (st, _, csv_bytes) = raw_get(&app, "/api/admin/logs/connections/export?nodeId=node-hk-1&format=csv", Some(&admin_auth)).await;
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
    let admin_auth = setup_admin_auth(&app).await;

    let (smtp_port, captured) = spawn_http_test_smtp(false).await;
    let (fail_smtp_port, _fail_captured) = spawn_http_test_smtp(true).await;

    let (st, h0) = jget(&app, "/api/health", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h0["email"]["configured"], false);
    assert_eq!(h0["email"]["verifyOnRegister"], false);
    assert_eq!(h0["email"]["verifyOnLogin"], false);
    assert_eq!(h0["email"]["passwordResetEnabled"], false);

    for bad_flag in [json!({ "emailVerifyRegister": true }), json!({ "emailVerifyLogin": true })] {
        let (st, err_body) = jput(&app, "/api/admin/settings", bad_flag, Some(&admin_auth)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err_body["error"], "invalid_settings");
    }

    let smtp_cfg = |pw: &str| {
        json!({
            "enabled": true,
            "host": "127.0.0.1",
            "port": smtp_port,
            "security": "none",
            "username": "mailer@example.com",
            "password": pw,
            "fromEmail": "noreply@example.com",
            "fromName": "Airhand Test"
        })
    };

    let (st, saved) = jput(&app, "/api/admin/settings", json!({ "registrationMode": "open", "smtp": smtp_cfg("smtp-secret-1234") }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK, "save smtp failed: {saved}");
    assert_eq!(saved["settings"]["smtp"]["enabled"], true);
    assert_eq!(saved["settings"]["smtp"]["hasPassword"], true);
    assert_eq!(saved["settings"]["smtp"]["passwordHint"], "********");
    assert!(saved["settings"]["smtp"]["password"].is_null());

    let (st, kept) = jput(&app, "/api/admin/settings", json!({ "smtp": smtp_cfg("********") }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(kept["settings"]["smtp"]["hasPassword"], true);
    assert_eq!(kept["settings"]["smtp"]["passwordHint"], "********");

    let (st, cleared) = jput(&app, "/api/admin/settings", json!({ "smtp": smtp_cfg("") }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cleared["settings"]["smtp"]["hasPassword"], false);

    assert_eq!(jput(&app, "/api/admin/settings", json!({ "emailVerifyRegister": true, "smtp": smtp_cfg("smtp-secret-1234") }), Some(&admin_auth)).await.0, StatusCode::OK);

    let (st, h1) = jget(&app, "/api/health", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h1["email"]["configured"], true);
    assert_eq!(h1["email"]["verifyOnRegister"], true);
    assert_eq!(h1["email"]["verifyOnLogin"], false);
    assert_eq!(h1["email"]["passwordResetEnabled"], true);

    let (st, test_ok) = jpost(&app, "/api/admin/settings/smtp/test", json!({ "toEmail": "ops@example.com", "lang": "en" }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK, "test_smtp failed: {test_ok}");
    assert_eq!(test_ok["ok"], true);
    assert_eq!(test_ok["log"]["status"], "sent");
    assert_eq!(test_ok["log"]["purpose"], "test");

    let (st, test_fail) = jpost(
        &app,
        "/api/admin/settings/smtp/test",
        json!({ "toEmail": "bounce@example.com", "smtp": { "enabled": true, "host": "127.0.0.1", "port": fail_smtp_port, "security": "none", "fromEmail": "noreply@example.com" } }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_GATEWAY);
    assert_eq!(test_fail["ok"], false);
    assert_eq!(test_fail["error"], "smtp_test_failed");
    assert_eq!(test_fail["log"]["status"], "failed");

    let (st, b) = jpost(&app, "/api/auth/register", json!({ "username": "alice", "password": "password123" }), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(b["error"], "email_required");

    let (st, b) = jpost(&app, "/api/auth/register", json!({ "username": "alice", "password": "password123", "email": "alice@example.com" }), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(b["error"], "email_code_required");

    let (st, send_res) = jpost(&app, "/api/auth/email/send-code", json!({ "purpose": "register", "email": "Alice@Example.com", "lang": "zh-CN" }), None).await;
    assert_eq!(st, StatusCode::OK, "send register code failed: {send_res}");
    assert_eq!(send_res["ok"], true);
    assert!(send_res["cooldownSecs"].as_u64().unwrap() > 0);

    let (st, cool) = jpost(&app, "/api/auth/email/send-code", json!({ "purpose": "register", "email": "alice@example.com" }), None).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(cool["error"], "email_cooldown");

    let sent_mail = captured.lock().unwrap().last().unwrap().clone();
    assert_eq!(sent_mail.from, "noreply@example.com");
    assert_eq!(sent_mail.to, "alice@example.com");
    let reg_code = extract_six_digit_code(&sent_mail.text_body).expect("6-digit code in text");
    assert!(!sent_mail.subject_header.contains(&reg_code));

    let wrong_code = if reg_code == "000000" { "999999" } else { "000000" };
    for _ in 0..5 {
        let (st, w) = jpost(&app, "/api/auth/register", json!({ "username": "alice", "password": "password123", "email": "alice@example.com", "emailCode": wrong_code }), None).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(w["error"], "email_code_invalid");
    }
    let (st, locked) = jpost(&app, "/api/auth/register", json!({ "username": "alice", "password": "password123", "email": "alice@example.com", "emailCode": reg_code }), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(locked["error"], "email_code_too_many_attempts");

    state.email_limiter.release_email_cooldown("register", "alice@example.com");
    state.auth_limiter.reset("127.0.0.1".parse().unwrap());
    assert_eq!(jpost(&app, "/api/auth/email/send-code", json!({ "purpose": "register", "email": "alice@example.com", "lang": "en" }), None).await.0, StatusCode::OK);
    let fresh_mail = captured.lock().unwrap().last().unwrap().clone();
    let fresh_reg_code = extract_six_digit_code(&fresh_mail.text_body).unwrap();

    let (st, reg_ok) = jpost(&app, "/api/auth/register", json!({ "username": "alice", "password": "password123", "email": "Alice@Example.com", "emailCode": fresh_reg_code }), None).await;
    assert_eq!(st, StatusCode::CREATED, "register failed: {reg_ok}");
    assert_eq!(reg_ok["user"]["email"], "alice@example.com");
    assert_eq!(reg_ok["user"]["emailVerified"], true);
    let alice_auth = format!("Bearer {}", reg_ok["sessionToken"].as_str().unwrap());

    let (st, dup_send) = jpost(&app, "/api/auth/email/send-code", json!({ "purpose": "register", "email": "alice@example.com" }), None).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(dup_send["error"], "email_taken");

    let (st, reuse) = jpost(&app, "/api/auth/register", json!({ "username": "bob", "password": "password123", "email": "bob@example.com", "emailCode": fresh_reg_code }), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(reuse["error"], "email_code_invalid");

    assert_eq!(jput(&app, "/api/admin/settings", json!({ "emailVerifyRegister": false, "emailVerifyLogin": true }), Some(&admin_auth)).await.0, StatusCode::OK);

    let (st, charlie_reg) = jpost(&app, "/api/auth/register", json!({ "username": "charlie", "password": "password123" }), None).await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(charlie_reg["user"]["email"], "");
    assert_eq!(charlie_reg["user"]["emailVerified"], false);

    let (st, admin_login) = jpost(&app, "/api/auth/login", json!({ "username": "admin", "password": "adminpassword123" }), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(admin_login["sessionToken"].is_string());
    assert!(admin_login["requiresEmailVerification"].is_null());

    let (st, tk) = jpost(&app, "/api/auth/ticket", json!({ "clientName": "Test Desktop" }), None).await;
    assert_eq!(st, StatusCode::CREATED);
    let ticket_id = tk["ticketId"].as_str().unwrap().to_string();
    let poll_secret = tk["pollSecret"].as_str().unwrap().to_string();

    let (st, challenge) = jpost(&app, "/api/auth/login", json!({ "username": "ALICE@EXAMPLE.COM", "password": "password123", "ticketId": ticket_id, "lang": "en" }), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(challenge["requiresEmailVerification"], true);
    assert_eq!(challenge["needsEmailBinding"], false);
    assert_eq!(challenge["maskedEmail"], "a***e@example.com");
    let challenge_token = challenge["challengeToken"].as_str().unwrap().to_string();

    let (st, _, poll_pending) = call_json(&app, Method::GET, &format!("/api/auth/ticket/{ticket_id}"), None, &[("x-poll-secret", &poll_secret)]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(poll_pending["status"], "pending");

    let login_mail = captured.lock().unwrap().last().unwrap().clone();
    assert_eq!(login_mail.to, "alice@example.com");
    let login_code = extract_six_digit_code(&login_mail.text_body).unwrap();
    assert!(!login_mail.subject_header.contains(&login_code));

    let (st, verified_login) = jpost(&app, "/api/auth/login/verify", json!({ "challengeToken": challenge_token, "code": login_code }), None).await;
    assert_eq!(st, StatusCode::OK, "verify login failed: {verified_login}");
    assert!(verified_login["sessionToken"].is_string());
    assert_eq!(verified_login["user"]["username"], "alice");

    let (st, _, poll_approved) = call_json(&app, Method::GET, &format!("/api/auth/ticket/{ticket_id}"), None, &[("x-poll-secret", &poll_secret)]).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(poll_approved["status"], "approved");

    let (st, ch_charlie) = jpost(&app, "/api/auth/login", json!({ "username": "charlie", "password": "password123" }), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ch_charlie["requiresEmailVerification"], true);
    assert_eq!(ch_charlie["needsEmailBinding"], true);
    let ch_token = ch_charlie["challengeToken"].as_str().unwrap().to_string();

    assert_eq!(jpost(&app, "/api/auth/email/send-code", json!({ "purpose": "login", "challengeToken": ch_token, "email": "charlie@example.com" }), None).await.0, StatusCode::OK);
    let charlie_mail = captured.lock().unwrap().last().unwrap().clone();
    let charlie_code = extract_six_digit_code(&charlie_mail.text_body).unwrap();

    let (st, charlie_verified) = jpost(&app, "/api/auth/login/verify", json!({ "challengeToken": ch_token, "code": charlie_code }), None).await;
    assert_eq!(st, StatusCode::OK, "charlie verify failed: {charlie_verified}");
    assert_eq!(charlie_verified["user"]["email"], "charlie@example.com");
    assert_eq!(charlie_verified["user"]["emailVerified"], true);
    let charlie_auth = format!("Bearer {}", charlie_verified["sessionToken"].as_str().unwrap());

    let before_count = captured.lock().unwrap().len();
    let (st, anon_reset) = jpost(&app, "/api/auth/email/send-code", json!({ "purpose": "reset_password", "email": "nobody@example.com" }), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(anon_reset["ok"], true);
    assert_eq!(captured.lock().unwrap().len(), before_count);

    assert_eq!(jpost(&app, "/api/auth/email/send-code", json!({ "purpose": "reset_password", "email": "charlie@example.com" }), None).await.0, StatusCode::OK);
    let reset_mail = captured.lock().unwrap().last().unwrap().clone();
    let reset_code = extract_six_digit_code(&reset_mail.text_body).unwrap();
    assert!(!reset_mail.subject_header.contains(&reset_code));

    let (st, reset_res) = jpost(&app, "/api/auth/password-reset/confirm", json!({ "email": "charlie@example.com", "code": reset_code, "newPassword": "newpassword456" }), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reset_res["ok"], true);

    assert_eq!(jget(&app, "/api/auth/me", Some(&charlie_auth)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(jput(&app, "/api/admin/settings", json!({ "emailVerifyLogin": false }), Some(&admin_auth)).await.0, StatusCode::OK);
    assert_eq!(jpost(&app, "/api/auth/login", json!({ "username": "charlie", "password": "password123" }), None).await.0, StatusCode::UNAUTHORIZED);

    let (st, new_pw_login) = jpost(&app, "/api/auth/login", json!({ "username": "charlie", "password": "newpassword456" }), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(new_pw_login["sessionToken"].is_string());

    let (st, prof_upd) = jpatch(&app, "/api/account/profile", json!({ "email": "alice.new@example.com" }), Some(&alice_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(prof_upd["user"]["email"], "alice.new@example.com");
    assert_eq!(prof_upd["user"]["emailVerified"], false);

    assert_eq!(jpost(&app, "/api/account/email/send-code", json!({}), Some(&alice_auth)).await.0, StatusCode::OK);
    let self_mail = captured.lock().unwrap().last().unwrap().clone();
    assert_eq!(self_mail.to, "alice.new@example.com");
    let self_code = extract_six_digit_code(&self_mail.text_body).unwrap();

    let (st, self_ver) = jpost(&app, "/api/account/email/verify", json!({ "code": self_code }), Some(&alice_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(self_ver["user"]["emailVerified"], true);

    let (st, all_email_logs) = jget(&app, "/api/admin/logs/email", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert!(all_email_logs["total"].as_u64().unwrap() >= 7);
    assert!(all_email_logs["summary"]["totalSent"].as_u64().unwrap() >= 6);
    assert_eq!(all_email_logs["summary"]["totalFailed"], 1);

    let (st, failed_logs) = jget(&app, "/api/admin/logs/email?status=failed&purpose=test", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(failed_logs["total"], 1);
    assert_eq!(failed_logs["logs"][0]["toEmail"], "bounce@example.com");

    let (st, reset_audits) = jget(&app, "/api/admin/logs/audit?action=password_reset_email", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reset_audits["total"], 1);

    let (st, _, csv_raw) = raw_get(&app, "/api/admin/logs/email/export?format=csv", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let csv_text = String::from_utf8(csv_raw).unwrap();
    assert!(csv_text.starts_with('\u{FEFF}'));
    assert!(csv_text.contains("id,createdAt,purpose,status,toEmail"));
    assert!(!csv_text.contains(&fresh_reg_code));
    assert!(!csv_text.contains(&login_code));
    assert!(!csv_text.contains(&reset_code));

    let (st, _, json_raw) = raw_get(&app, "/api/admin/logs/email/export?status=sent&format=json", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let exported: serde_json::Value = serde_json::from_slice(&json_raw).unwrap();
    assert_eq!(exported["summary"]["totalFailed"], 0);
    assert!(exported["logs"].as_array().unwrap().len() >= 6);

    let (st, st_stats) = jget(&app, "/api/admin/storage-stats", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let email_count = st_stats["emailLogCount"].as_u64().unwrap();
    assert!(email_count >= 7);

    let (st, purged) = jpost(&app, "/api/admin/logs/purge", json!({ "target": "email", "olderThanDays": 0 }), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(purged["deletedEmail"], email_count);
    assert_eq!(purged["deletedAudit"], 0);
}

#[tokio::test]
async fn device_bind_deduplicates_on_reinstall_and_saved_device_deduplicates_by_host_key() {
    let (app, state, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    let (st, grp) = jpost(
        &app,
        "/api/devices/groups",
        json!({ "name": "Studio", "sortOrder": 1 }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let gid = grp["group"]["id"].as_str().unwrap().to_string();

    // 1. Bind with machineId, then re-bind with the same machineId (new hostKey)
    let (st, b1) = jpost(
        &app,
        "/api/devices/bind",
        json!({
            "hostname": "Workstation-1",
            "os": "Windows 11 23H2",
            "alias": "Main Rig",
            "hostKey": "aa".repeat(32),
            "machineId": "m-alpha-1",
            "groupId": gid
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let id1 = b1["device"]["id"].as_str().unwrap().to_string();
    let tok1 = b1["deviceToken"].as_str().unwrap().to_string();

    // Missing or blank machineId is rejected by the HTTP API
    assert_eq!(
        jpost(
            &app,
            "/api/devices/bind",
            json!({ "hostname": "NoId", "os": "Linux" }),
            Some(&admin_auth),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        jpost(
            &app,
            "/api/devices/bind",
            json!({ "hostname": "BlankId", "os": "Linux", "machineId": "   " }),
            Some(&admin_auth),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    let (st, _) = jpatch(
        &app,
        &format!("/api/devices/owned/{id1}"),
        json!({ "alias": "Renamed Rig", "prefs": { "privacy": true, "updatedAt": 123 } }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, b2) = jpost(
        &app,
        "/api/devices/bind",
        json!({
            "hostname": "Workstation-1",
            "os": "Windows 11 24H2",
            "hostKey": "bb".repeat(32),
            "machineId": "M-ALPHA-1"
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(b2["device"]["id"].as_str().unwrap(), id1);
    let tok2 = b2["deviceToken"].as_str().unwrap().to_string();
    assert_ne!(tok2, tok1);
    assert_eq!(b2["device"]["alias"], "Renamed Rig");
    assert_eq!(b2["device"]["groupId"], gid);
    assert_eq!(b2["device"]["prefs"]["privacy"], true);
    assert_eq!(b2["device"]["code"], 0);
    assert!(state.store.verify_device_token(&tok1).await.unwrap().is_none());
    assert_eq!(
        state.store.verify_device_token(&tok2).await.unwrap().unwrap().device_id,
        id1
    );

    state
        .store
        .record_device_registered(&id1, 333444, "Workstation-1".into(), "Windows 11 24H2".into(), None)
        .await
        .unwrap();

    let (_, list) = jget(&app, "/api/devices", Some(&admin_auth)).await;
    assert_eq!(list["ownedDevices"].as_array().unwrap().len(), 1);
    assert_eq!(list["ownedDevices"][0]["code"], 333444);

    // 2. Re-bind by same hostKey (case-insensitive) preserves QUIC-registered code
    let (st, b3) = jpost(
        &app,
        "/api/devices/bind",
        json!({
            "hostname": "Other-Name",
            "os": "Windows 11",
            "hostKey": "BB".repeat(32),
            "machineId": "m-rebound-new"
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(b3["device"]["id"].as_str().unwrap(), id1);
    assert_eq!(b3["device"]["code"], 333444);

    // 3. Two distinct machines with identical hostname & OS but different non-empty machineIds stay separate,
    //    and QUIC-registering a reused code clears stale bindings on the previous device
    let (_, d_other) = jpost(
        &app,
        "/api/devices/bind",
        json!({
            "hostname": "Workstation-1",
            "os": "Windows 11 24H2",
            "hostKey": "dd".repeat(32),
            "machineId": "m-beta-2"
        }),
        Some(&admin_auth),
    )
    .await;
    let id_other = d_other["device"]["id"].as_str().unwrap().to_string();
    assert_ne!(id_other, id1);
    state
        .store
        .record_device_registered(&id_other, 333444, "Workstation-1".into(), "Windows 11 24H2".into(), None)
        .await
        .unwrap();
    let (_, list_after_move) = jget(&app, "/api/devices", Some(&admin_auth)).await;
    let devs = list_after_move["ownedDevices"].as_array().unwrap();
    assert_eq!(devs.iter().find(|d| d["id"] == id1).unwrap()["code"], 0);
    assert_eq!(devs.iter().find(|d| d["id"] == id_other).unwrap()["code"], 333444);

    // 4. Legacy DB row without machineId is reused & backfilled when offline with matching (hostname, os_family)
    let admin_me = jget(&app, "/api/auth/me", Some(&admin_auth)).await.1;
    let owner_uid = admin_me["user"]["id"].as_str().unwrap().to_string();
    let (_, legacy_dev) = state
        .store
        .bind_device(crate::store::BindDeviceParams {
            user_id: owner_uid.clone(),
            hostname: "Legacy-Mac".into(),
            os: "macOS 14.5".into(),
            alias: None,
            host_key: Some("ee".repeat(32)),
            machine_id: None,
            prefs: None,
            group_id: None,
            preferred_node_id: None,
            online_device_ids: Default::default(),
        })
        .await
        .unwrap();
    let legacy_id = legacy_dev.id;
    let (st, _) = jpatch(
        &app,
        &format!("/api/devices/owned/{legacy_id}"),
        json!({ "alias": "Living Room Mac", "prefs": { "audio": false } }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Online guard via store.bind_device must NOT hijack an active online legacy row
    let (_, online_guard_res) = state
        .store
        .bind_device(crate::store::BindDeviceParams {
            user_id: owner_uid.clone(),
            hostname: "Legacy-Mac".into(),
            os: "macOS 15.0".into(),
            alias: None,
            host_key: Some("ff".repeat(32)),
            machine_id: Some("m-online-diff".into()),
            prefs: None,
            group_id: None,
            preferred_node_id: None,
            online_device_ids: std::collections::HashSet::from([legacy_id.clone()]),
        })
        .await
        .unwrap();
    assert_ne!(online_guard_res.id, legacy_id);

    // When legacy_id is offline, matching (hostname, os_family) + empty stored machineId reuses legacy_id and backfills machineId
    let (st, reclaimed) = jpost(
        &app,
        "/api/devices/bind",
        json!({
            "hostname": "legacy-mac",
            "os": "macOS 15.1",
            "hostKey": "11".repeat(32),
            "machineId": "m-legacy-mac"
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(reclaimed["device"]["id"].as_str().unwrap(), legacy_id);
    assert_eq!(reclaimed["device"]["alias"], "Living Room Mac");
    assert_eq!(reclaimed["device"]["prefs"]["audio"], false);

    // 5. saved_devices upserts by hostKey when control code changes and keeps alias & prefs
    let (st, s1) = jpost(
        &app,
        "/api/devices/saved",
        json!({
            "code": 600001,
            "alias": "Saved Office",
            "hostName": "OFFICE-PC",
            "hostOs": "Windows 11",
            "hostKey": "ab".repeat(32),
            "prefs": { "privacy": true, "gamepad": true }
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sid = s1["device"]["id"].as_str().unwrap().to_string();

    let (st, s2) = jpost(
        &app,
        "/api/devices/saved",
        json!({
            "code": 600002,
            "alias": "",
            "hostName": "OFFICE-PC-V2",
            "hostOs": "Windows 11",
            "hostKey": "AB".repeat(32)
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s2["device"]["id"].as_str().unwrap(), sid);
    assert_eq!(s2["device"]["code"], 600002);
    assert_eq!(s2["device"]["alias"], "Saved Office");
    assert_eq!(s2["device"]["prefs"]["privacy"], true);
    assert_eq!(s2["device"]["prefs"]["gamepad"], true);

    let (_, final_list) = jget(&app, "/api/devices", Some(&admin_auth)).await;
    assert_eq!(final_list["savedDevices"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn admin_session_debug_requires_admin_and_handles_missing_session() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    let (st, _) = jget(&app, "/api/admin/sessions/0000000000000001/debug", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, _) = create_user(
        &app,
        &admin_auth,
        json!({ "username": "bob", "password": "bobpassword123", "displayName": "Bob" }),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let user_auth = login_bearer(&app, "bob", "bobpassword123").await;
    let (st, _) = jget(
        &app,
        "/api/admin/sessions/0000000000000001/debug",
        Some(&user_auth),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, body) = jget(
        &app,
        "/api/admin/sessions/not-hex/debug",
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_session_id");

    let (st, body) = jget(
        &app,
        "/api/admin/sessions/0000000000000099/debug",
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "session_not_found");
}

#[test]
fn releases_parser_filters_non_https_assets_and_builds_fallback() {
    use super::releases::{fallback_release, parse_github_release};

    let fb = fallback_release("tsymq-live/airhand");
    assert_eq!(fb.repo, "tsymq-live/airhand");
    assert_eq!(fb.tag_name, None);
    assert!(fb.assets.is_empty());
    assert_eq!(fb.release_url, "https://github.com/tsymq-live/airhand/releases");
    assert_eq!(fb.fallback_url, "https://github.com/tsymq-live/airhand/releases");

    let payload = serde_json::json!({
        "tag_name": "v0.4.7",
        "name": "Airhand Plus v0.4.7",
        "published_at": "2026-12-06T00:00:00Z",
        "html_url": "https://github.com/tsymq-live/airhand/releases/tag/v0.4.7",
        "assets": [
            {
                "name": "AirhandPlus_0.4.7_windows-x64-setup.exe",
                "size": 5797275,
                "browser_download_url": "https://github.com/tsymq-live/airhand/releases/download/v0.4.7/AirhandPlus_0.4.7_windows-x64-setup.exe"
            },
            {
                "name": "insecure.exe",
                "size": 123,
                "browser_download_url": "http://example.com/insecure.exe"
            },
            {
                "name": "",
                "size": 123,
                "browser_download_url": "https://example.com/empty.exe"
            }
        ]
    });

    let parsed = parse_github_release("tsymq-live/airhand", &payload).expect("valid release");
    assert_eq!(parsed.tag_name.as_deref(), Some("v0.4.7"));
    assert_eq!(parsed.name.as_deref(), Some("Airhand Plus v0.4.7"));
    assert_eq!(
        parsed.release_url,
        "https://github.com/tsymq-live/airhand/releases/tag/v0.4.7"
    );
    assert_eq!(parsed.assets.len(), 1);
    assert_eq!(parsed.assets[0].name, "AirhandPlus_0.4.7_windows-x64-setup.exe");
    assert_eq!(parsed.assets[0].size, 5797275);
}

#[tokio::test]
async fn oauth_pkce_state_cookie_and_link_csrf_are_enforced() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    assert_eq!(
        jput(
            &app,
            "/api/admin/settings",
            json!({
                "publicApiUrl": "https://relay.example.com:8443",
                "oauthGoogle": { "enabled": true, "clientId": "g-cid", "clientSecret": "g-sec" }
            }),
            Some(&admin_auth),
        )
        .await
        .0,
        StatusCode::OK
    );

    let (st, setup_hdrs, body) = call_json(
        &app,
        Method::POST,
        "/api/auth/login",
        Some(json!({ "username": "admin", "password": "adminpassword123" })),
        &[],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(body["sessionToken"].is_string());
    let sess_cookie = extract_cookie_pair(&setup_hdrs);

    // Bad redirects including backslash or control chars must be rejected
    for bad_redir in ["/\\evil.com", "/ok\r\nLocation: https://evil.com"] {
        let (st, _, err) = call_json(
            &app,
            Method::GET,
            &format!("/api/auth/oauth/google/start?format=json&redirect={}", url::form_urlencoded::byte_serialize(bad_redir.as_bytes()).collect::<String>()),
            None,
            &[(HOST.as_str(), "localhost:8443")],
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "bad redirect {bad_redir:?}");
        assert_eq!(err["error"], "invalid_redirect");
    }

    // OAuth start sets PKCE challenge & HttpOnly airhand_oauth_state cookie
    let (st, hdrs, start_body) = call_json(
        &app,
        Method::GET,
        "/api/auth/oauth/google/start?format=json",
        None,
        &[(HOST.as_str(), "localhost:8443")],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let auth_url = url::Url::parse(start_body["authorizeUrl"].as_str().unwrap()).unwrap();
    let qp: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
    assert_eq!(qp.get("code_challenge_method").map(String::as_str), Some("S256"));
    assert!(qp.get("code_challenge").is_some_and(|v| !v.is_empty()));
    let state_param = start_body["state"].as_str().unwrap().to_string();
    let set_cookie = hdrs.get(SET_COOKIE).unwrap().to_str().unwrap();
    assert!(set_cookie.contains("airhand_oauth_state="));

    // Cookie-authenticated GET mode=link must be blocked (CSRF)
    let (st, _, err) = call_json(
        &app,
        Method::GET,
        "/api/auth/oauth/google/start?mode=link&format=json",
        None,
        &[(COOKIE.as_str(), &sess_cookie), (HOST.as_str(), "localhost:8443")],
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(err["error"], "csrf_failed");

    // Cookie-authenticated POST mode=link with Origin succeeds
    let (st, _, link_res) = call_json(
        &app,
        Method::POST,
        "/api/auth/oauth/google/start?mode=link&format=json",
        None,
        &[
            (COOKIE.as_str(), &sess_cookie),
            (HOST.as_str(), "localhost:8443"),
            (ORIGIN.as_str(), "http://localhost:8443"),
        ],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(link_res["authorizeUrl"].is_string());

    // OAuth callback without matching airhand_oauth_state cookie must be rejected
    let (st, _, err) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/oauth/google/callback?state={state_param}&code=fake"),
        None,
        &[(HOST.as_str(), "localhost:8443")],
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"], "invalid_oauth_state");
}

#[tokio::test]
async fn bind_device_cannot_spoof_other_users_code() {
    let (app, state, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;
    assert_eq!(
        create_user(&app, &admin_auth, json!({ "username": "alice", "password": "password123" })).await.0,
        StatusCode::CREATED
    );
    assert_eq!(
        create_user(&app, &admin_auth, json!({ "username": "bob", "password": "password123" })).await.0,
        StatusCode::CREATED
    );
    let alice_auth = login_bearer(&app, "alice", "password123").await;
    let bob_auth = login_bearer(&app, "bob", "password123").await;
    let bob_me = jget(&app, "/api/auth/me", Some(&bob_auth)).await.1;
    let bob_uid = bob_me["user"]["id"].as_str().unwrap().to_string();

    let (st, alice_dev) = jpost(
        &app,
        "/api/devices/bind",
        json!({ "hostname": "AlicePC", "os": "Linux", "machineId": "m-alice-pc" }),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let alice_did = alice_dev["device"]["id"].as_str().unwrap();
    state
        .store
        .record_device_registered(alice_did, 424242, "AlicePC".into(), "Linux".into(), None)
        .await
        .unwrap();

    // Attacker Bob attempts to spoof Alice's live host code in /api/devices/bind (extra code field is ignored)
    let (st, bob_dev) = jpost(
        &app,
        "/api/devices/bind",
        json!({ "hostname": "AttackerPC", "os": "Linux", "machineId": "m-attacker-pc", "code": 424242 }),
        Some(&bob_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(bob_dev["device"]["code"], 0);
    assert!(!state.store.is_code_owned_by(&bob_uid, 424242).await.unwrap());
}

#[tokio::test]
async fn ticket_approval_and_change_password_session_isolation() {
    let (app, state, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;
    assert_eq!(
        create_user(&app, &admin_auth, json!({ "username": "carol", "password": "password123" })).await.0,
        StatusCode::CREATED
    );

    // Ticket login issues distinct web session vs desktop session
    let (st, tkt) = jpost(&app, "/api/auth/ticket", json!({ "clientName": "Carol Desk" }), None).await;
    assert_eq!(st, StatusCode::CREATED);
    let tid = tkt["ticketId"].as_str().unwrap();
    let secret = tkt["pollSecret"].as_str().unwrap();
    assert!(tkt["expiresInSecs"].as_u64().unwrap() >= 600);

    let (st, login_res) = jpost(
        &app,
        "/api/auth/login",
        json!({ "username": "carol", "password": "password123", "ticketId": tid }),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let web_tok = login_res["sessionToken"].as_str().unwrap().to_string();
    let web_auth = format!("Bearer {web_tok}");

    let (st, _, polled) = call_json(
        &app,
        Method::GET,
        &format!("/api/auth/ticket/{tid}"),
        None,
        &[("x-poll-secret", secret)],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let desktop_tok = polled["token"].as_str().unwrap().to_string();
    assert_ne!(desktop_tok, web_tok);
    let desktop_auth = format!("Bearer {desktop_tok}");

    // Logging out of web session leaves desktop session alive
    assert_eq!(jpost(&app, "/api/auth/logout", json!({}), Some(&web_auth)).await.0, StatusCode::OK);
    assert_eq!(jget(&app, "/api/auth/me", Some(&web_auth)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(jget(&app, "/api/auth/me", Some(&desktop_auth)).await.0, StatusCode::OK);

    // Changing password keeps current session alive and revokes other sessions
    let other_tok = login_bearer(&app, "carol", "password123").await;
    assert_eq!(
        jpost(
            &app,
            "/api/account/password",
            json!({ "currentPassword": "password123", "newPassword": "newpassword789" }),
            Some(&desktop_auth),
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(jget(&app, "/api/auth/me", Some(&desktop_auth)).await.0, StatusCode::OK);
    assert_eq!(jget(&app, "/api/auth/me", Some(&other_tok)).await.0, StatusCode::UNAUTHORIZED);

    // Unverified email cannot use reset_password
    let carol_id = jget(&app, "/api/auth/me", Some(&desktop_auth)).await.1["user"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    state
        .store
        .update_profile(&carol_id, None, Some("carol@example.com".into()))
        .await
        .unwrap();
    state
        .store
        .create_email_code(
            "reset_password",
            "carol@example.com",
            Some(carol_id.clone()),
            "111222",
            "127.0.0.1",
            600,
        )
        .await
        .unwrap();
    let (st, err) = jpost(
        &app,
        "/api/auth/password-reset/confirm",
        json!({ "email": "carol@example.com", "code": "111222", "newPassword": "anotherpassword" }),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"], "email_not_verified");

    // Admin password reset revokes all user sessions immediately
    assert_eq!(
        jpatch(
            &app,
            &format!("/api/admin/users/{carol_id}"),
            json!({ "password": "adminsetpassword" }),
            Some(&admin_auth),
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(jget(&app, "/api/auth/me", Some(&desktop_auth)).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn smtp_endpoint_change_clears_password_and_saved_device_preserves_group() {
    use crate::settings::{SmtpConfig, SmtpConfigUpdate, SmtpSecurity, merge_smtp};
    use crate::store::SavedDeviceUpsert;

    let cur = SmtpConfig {
        enabled: true,
        host: "smtp.example.com".into(),
        port: 465,
        security: SmtpSecurity::Tls,
        username: "bot".into(),
        password: "secret-smtp-password".into(),
        from_email: "noreply@example.com".into(),
        from_name: "Test".into(),
    };
    let same_endpoint = merge_smtp(
        &cur,
        SmtpConfigUpdate {
            enabled: true,
            host: "smtp.example.com".into(),
            port: 465,
            security: SmtpSecurity::Tls,
            username: "bot".into(),
            password: Some("********".into()),
            from_email: "noreply@example.com".into(),
            from_name: "Test".into(),
        },
    )
    .unwrap();
    assert_eq!(same_endpoint.password, "secret-smtp-password");

    let changed_host = merge_smtp(
        &cur,
        SmtpConfigUpdate {
            enabled: true,
            host: "attacker.example.com".into(),
            port: 465,
            security: SmtpSecurity::Tls,
            username: "bot".into(),
            password: Some("********".into()),
            from_email: "noreply@example.com".into(),
            from_name: "Test".into(),
        },
    )
    .unwrap();
    assert!(changed_host.password.is_empty());

    let (app, state, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;
    let admin_uid = jget(&app, "/api/auth/me", Some(&admin_auth)).await.1["user"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let grp = state
        .store
        .create_device_group(&admin_uid, "Work".into(), Some(1))
        .await
        .unwrap();

    state
        .store
        .upsert_saved_device(SavedDeviceUpsert {
            user_id: admin_uid.clone(),
            code: 654321,
            group_id: Some(grp.id.clone()),
            alias: "Box".into(),
            host_name: "BOX".into(),
            host_os: "Linux".into(),
            host_key: String::new(),
            resume_token: None,
            prefs: None,
            preferred_node_id: None,
        })
        .await
        .unwrap();

    // Omitting group_id on subsequent upsert for same code must preserve existing group_id
    let updated = state
        .store
        .upsert_saved_device(SavedDeviceUpsert {
            user_id: admin_uid.clone(),
            code: 654321,
            group_id: None,
            alias: "Box2".into(),
            host_name: "BOX".into(),
            host_os: "Linux".into(),
            host_key: String::new(),
            resume_token: Some(vec![1, 2, 3]),
            prefs: None,
            preferred_node_id: None,
        })
        .await
        .unwrap();
    assert_eq!(updated.group_id.as_deref(), Some(grp.id.as_str()));

    let too_long_resume = state
        .store
        .upsert_saved_device(SavedDeviceUpsert {
            user_id: admin_uid,
            code: 654321,
            group_id: None,
            alias: String::new(),
            host_name: String::new(),
            host_os: String::new(),
            host_key: String::new(),
            resume_token: Some(vec![0u8; 300]),
            prefs: None,
            preferred_node_id: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(too_long_resume, StoreError::BadRequest("invalid_resume_token", _)));
}

#[tokio::test]
async fn subscription_plans_crud_and_delete_protections() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;
    assert_eq!(
        create_user(
            &app,
            &admin_auth,
            json!({ "username": "alice", "password": "password123" }),
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let alice_auth = login_bearer(&app, "alice", "password123").await;
    let alice_id = jget(&app, "/api/auth/me", Some(&alice_auth)).await.1["user"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Regular user cannot call admin plan routes
    let (st, err) = jget(&app, "/api/admin/plans", Some(&alice_auth)).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(err["error"], "admin_required");

    // Seeded default plan is present
    let (st, listed) = jget(&app, "/api/admin/plans", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    let plans = listed["plans"].as_array().unwrap();
    assert!(plans.iter().any(|p| p["id"] == "plan_default_free" && p["isDefault"] == true));

    // Create Pro plan with structured quotas + customizable feature list
    let (st, created) = jpost(
        &app,
        "/api/admin/plans",
        json!({
            "name": "Pro",
            "slug": "pro",
            "badge": "HOT",
            "priceCents": 2900,
            "currency": "CNY",
            "billingPeriod": "monthly",
            "maxOwnedDevices": 5,
            "maxRelayKbps": 20480,
            "fileLimitMode": "custom",
            "fileLimitBytes": 104_857_600u64,
            "maxConcurrentSessions": 3,
            "features": [
                { "label": "Bound Devices", "value": "5", "included": true },
                { "label": "Dedicated SLA", "value": "", "included": false }
            ],
            "sortOrder": 20
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create plan failed: {created}");
    let pro_id = created["plan"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["plan"]["maxOwnedDevices"], 5);
    assert_eq!(created["plan"]["maxRelayKbps"], 20480);
    assert_eq!(created["plan"]["features"].as_array().unwrap().len(), 2);

    // Update plan
    let (st, updated) = jpatch(
        &app,
        &format!("/api/admin/plans/{pro_id}"),
        json!({
            "name": "Pro Plus",
            "maxConcurrentSessions": 4,
            "features": [
                { "label": "Dedicated SLA", "value": "99.9%", "included": true }
            ]
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(updated["plan"]["name"], "Pro Plus");
    assert_eq!(updated["plan"]["maxConcurrentSessions"], 4);
    assert_eq!(updated["plan"]["features"][0]["label"], "Dedicated SLA");

    // Default plan cannot be deleted
    let (st, err) = jdel(&app, "/api/admin/plans/plan_default_free", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"], "plan_is_default");

    // Assign Pro Plus to alice -> cannot delete plan while assigned
    let (st, _) = jput(
        &app,
        &format!("/api/admin/users/{alice_id}/subscription"),
        json!({ "planId": pro_id }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, err) = jdel(&app, &format!("/api/admin/plans/{pro_id}"), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["error"], "plan_in_use");

    // Invite reference blocks plan deletion until invite is deleted
    let (st, starter) = jpost(
        &app,
        "/api/admin/plans",
        json!({ "name": "Starter", "slug": "starter", "billingPeriod": "monthly" }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let starter_id = starter["plan"]["id"].as_str().unwrap().to_string();
    let (st, inv) = jpost(
        &app,
        "/api/admin/invites",
        json!({ "maxUses": 2, "planId": starter_id, "planDurationDays": 7 }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let inv_code = inv["invite"]["code"].as_str().unwrap().to_string();
    let (st, err) = jdel(&app, &format!("/api/admin/plans/{starter_id}"), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["error"], "plan_in_use");

    assert_eq!(
        jdel(&app, &format!("/api/admin/invites/{inv_code}"), Some(&admin_auth)).await.0,
        StatusCode::OK
    );
    assert_eq!(
        jdel(&app, &format!("/api/admin/plans/{starter_id}"), Some(&admin_auth)).await.0,
        StatusCode::OK
    );

    // Promote Pro Plus to default
    let (st, promoted) = jpost(
        &app,
        &format!("/api/admin/plans/{pro_id}/default"),
        json!({}),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(promoted["plan"]["isDefault"], true);
    assert_eq!(
        jdel(&app, "/api/admin/plans/plan_default_free", Some(&admin_auth)).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn subscription_device_limit_admin_exemption_and_downgrade_retention() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;
    for uname in ["alice", "bob"] {
        assert_eq!(
            create_user(
                &app,
                &admin_auth,
                json!({ "username": uname, "password": "password123" }),
            )
            .await
            .0,
            StatusCode::CREATED
        );
    }
    let alice_auth = login_bearer(&app, "alice", "password123").await;
    let bob_auth = login_bearer(&app, "bob", "password123").await;
    let alice_id = jget(&app, "/api/auth/me", Some(&alice_auth)).await.1["user"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let bob_id = jget(&app, "/api/auth/me", Some(&bob_auth)).await.1["user"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Create 1-device plan and make it default, plus a 3-device plan
    let (st, tiny) = jpost(
        &app,
        "/api/admin/plans",
        json!({
            "name": "Tiny",
            "slug": "tiny",
            "maxOwnedDevices": 1,
            "isDefault": true
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tiny_id = tiny["plan"]["id"].as_str().unwrap().to_string();

    let (st, plus) = jpost(
        &app,
        "/api/admin/plans",
        json!({
            "name": "Plus3",
            "slug": "plus3",
            "maxOwnedDevices": 3
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let plus_id = plus["plan"]["id"].as_str().unwrap().to_string();

    // Alice (using 1-device default plan): 1st bind OK, 2nd fails with device_limit_reached
    assert_eq!(
        jpost(&app, "/api/devices/bind", json!({ "hostname": "a1", "os": "linux", "machineId": "m-a1" }), Some(&alice_auth)).await.0,
        StatusCode::CREATED
    );
    let (st, err) = jpost(
        &app,
        "/api/devices/bind",
        json!({ "hostname": "a2", "os": "linux", "machineId": "m-a2" }),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(err["error"], "device_limit_reached");

    // Admin is exempt even when default plan allows only 1 device
    assert_eq!(
        jpost(&app, "/api/devices/bind", json!({ "hostname": "adm1", "os": "linux", "machineId": "m-adm1" }), Some(&admin_auth)).await.0,
        StatusCode::CREATED
    );
    assert_eq!(
        jpost(&app, "/api/devices/bind", json!({ "hostname": "adm2", "os": "macos", "machineId": "m-adm2" }), Some(&admin_auth)).await.0,
        StatusCode::CREATED
    );

    // Bob binds 2 devices on Plus3, then is downgraded to Tiny: existing 2 stay bound, 3rd blocked
    assert_eq!(
        jput(&app, &format!("/api/admin/users/{bob_id}/subscription"), json!({ "planId": plus_id }), Some(&admin_auth)).await.0,
        StatusCode::OK
    );
    assert_eq!(
        jpost(&app, "/api/devices/bind", json!({ "hostname": "b1", "os": "windows", "machineId": "m-b1" }), Some(&bob_auth)).await.0,
        StatusCode::CREATED
    );
    assert_eq!(
        jpost(&app, "/api/devices/bind", json!({ "hostname": "b2", "os": "windows", "machineId": "m-b2" }), Some(&bob_auth)).await.0,
        StatusCode::CREATED
    );
    assert_eq!(
        jput(&app, &format!("/api/admin/users/{bob_id}/subscription"), json!({ "planId": tiny_id }), Some(&admin_auth)).await.0,
        StatusCode::OK
    );
    let (_, bob_devs) = jget(&app, "/api/devices", Some(&bob_auth)).await;
    assert_eq!(bob_devs["ownedDevices"].as_array().unwrap().len(), 2);
    let (_, bob_sub) = jget(&app, "/api/account/subscription", Some(&bob_auth)).await;
    assert_eq!(bob_sub["subscription"]["usage"]["boundDevices"], 2);
    assert_eq!(bob_sub["subscription"]["resolvedQuotas"]["maxOwnedDevices"], 1);
    let (st, err) = jpost(
        &app,
        "/api/devices/bind",
        json!({ "hostname": "b3", "os": "windows", "machineId": "m-b3" }),
        Some(&bob_auth),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(err["error"], "device_limit_reached");
    let _ = alice_id;
}

#[tokio::test]
async fn subscription_invite_grants_and_user_lifecycle() {
    let (app, _, _) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    let (st, vip_res) = jpost(
        &app,
        "/api/admin/plans",
        json!({
            "name": "VIP",
            "slug": "vip",
            "badge": "VIP",
            "priceCents": 9900,
            "billingPeriod": "monthly",
            "maxOwnedDevices": 20,
            "maxRelayKbps": 51200
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let vip_id = vip_res["plan"]["id"].as_str().unwrap().to_string();

    // 1. Invite mode grant (custom 14d override)
    assert_eq!(
        jput(&app, "/api/admin/settings", json!({ "registrationMode": "invite" }), Some(&admin_auth)).await.0,
        StatusCode::OK
    );
    let (_, inv1) = jpost(
        &app,
        "/api/admin/invites",
        json!({ "maxUses": 1, "planId": vip_id, "planDurationDays": 14, "note": "vip invite" }),
        Some(&admin_auth),
    )
    .await;
    let code1 = inv1["invite"]["code"].as_str().unwrap().to_string();
    let (st, reg1) = jpost(
        &app,
        "/api/auth/register",
        json!({ "username": "carol", "password": "password123", "inviteCode": code1 }),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let carol_id = reg1["user"]["id"].as_str().unwrap().to_string();
    assert_eq!(reg1["subscription"]["planId"], vip_id);
    let carol_auth = format!("Bearer {}", reg1["sessionToken"].as_str().unwrap());
    let (_, carol_me) = jget(&app, "/api/auth/me", Some(&carol_auth)).await;
    assert_eq!(carol_me["subscription"]["planName"], "VIP");
    let (_, carol_sub) = jget(&app, "/api/account/subscription", Some(&carol_auth)).await;
    assert_eq!(carol_sub["subscription"]["status"], "active");
    assert_eq!(carol_sub["subscription"]["events"][0]["action"], "invite_granted");

    // 2. Open mode grant with optional invite vs without invite
    assert_eq!(
        jput(&app, "/api/admin/settings", json!({ "registrationMode": "open" }), Some(&admin_auth)).await.0,
        StatusCode::OK
    );
    let (_, inv2) = jpost(
        &app,
        "/api/admin/invites",
        json!({ "maxUses": 1, "planId": vip_id }),
        Some(&admin_auth),
    )
    .await;
    let code2 = inv2["invite"]["code"].as_str().unwrap().to_string();
    let (st, reg2) = jpost(
        &app,
        "/api/auth/register",
        json!({ "username": "dave", "password": "password123", "inviteCode": code2 }),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let dave_id = reg2["user"]["id"].as_str().unwrap().to_string();
    assert_eq!(reg2["subscription"]["planId"], vip_id);

    let (st, reg3) = jpost(
        &app,
        "/api/auth/register",
        json!({ "username": "eve", "password": "password123" }),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let eve_id = reg3["user"]["id"].as_str().unwrap().to_string();
    assert_eq!(reg3["subscription"]["planId"], "plan_default_free");

    // 3. Assign, Renew (extends expiry), Filter by planId, Batch assign, Overview, Revoke
    let (st, assigned) = jput(
        &app,
        &format!("/api/admin/users/{eve_id}/subscription"),
        json!({ "planId": vip_id, "mode": "assign", "durationDays": 10, "note": "manual grant" }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let exp1 = assigned["subscription"]["assignment"]["expiresAt"].as_i64().unwrap();

    let (st, renewed) = jput(
        &app,
        &format!("/api/admin/users/{eve_id}/subscription"),
        json!({ "planId": vip_id, "mode": "renew", "durationDays": 5, "note": "renew +5d" }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let exp2 = renewed["subscription"]["assignment"]["expiresAt"].as_i64().unwrap();
    assert_eq!(exp2, exp1 + 5 * 86400);

    // Filter users by planId
    let (_, filtered) = jget(&app, &format!("/api/admin/users?planId={vip_id}"), Some(&admin_auth)).await;
    let uids: Vec<&str> = filtered["users"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["id"].as_str().unwrap())
        .collect();
    assert!(uids.contains(&carol_id.as_str()));
    assert!(uids.contains(&dave_id.as_str()));
    assert!(uids.contains(&eve_id.as_str()));

    // Overview includes planDistribution
    let (_, overview) = jget(&app, "/api/admin/overview", Some(&admin_auth)).await;
    let dist = overview["planDistribution"].as_array().unwrap();
    let vip_dist = dist.iter().find(|d| d["planId"] == vip_id).unwrap();
    assert_eq!(vip_dist["activeSubscribers"], 3);

    // Batch revoke/assign and DELETE revoke back to default plan
    let (st, batch_res) = jpost(
        &app,
        "/api/admin/users/batch",
        json!({ "ids": [carol_id, dave_id], "action": "assign_plan", "planId": "plan_default_free", "permanent": true }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(batch_res["affected"], 2);

    let (st, detail) = jget(&app, &format!("/api/admin/users/{eve_id}/detail"), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["subscription"]["effectivePlan"]["id"], vip_id);

    let (st, revoked) = jdel(
        &app,
        &format!("/api/admin/users/{eve_id}/subscription"),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(revoked["subscription"]["effectivePlan"]["id"], "plan_default_free");
    assert_eq!(revoked["subscription"]["status"], "default");
}

#[tokio::test]
async fn support_tickets_lifecycle_isolation_attachments_and_admin_workflow() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as B64;

    let (app, _state, _broker) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;

    for uname in ["alice", "bob"] {
        let (st, _) = create_user(
            &app,
            &admin_auth,
            json!({
                "username": uname,
                "password": "password1234",
                "displayName": format!("User {uname}"),
                "email": format!("{uname}@example.com"),
                "emailVerified": true
            }),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }
    let alice_auth = login_bearer(&app, "alice", "password1234").await;
    let bob_auth = login_bearer(&app, "bob", "password1234").await;

    let png_bytes = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00,
    ];
    let jpeg_bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00];

    // Invalid attachment magic bytes rejected
    let (st, err_body) = jpost(
        &app,
        "/api/tickets",
        json!({
            "category": "connection",
            "subject": "Bad image",
            "body": "Trying svg",
            "attachments": [{
                "filename": "evil.svg",
                "mimeType": "image/png",
                "dataBase64": B64.encode(b"<svg onload=alert(1)></svg>")
            }]
        }),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err_body["error"], "unsupported_attachment_type");

    // Alice creates ticket #1001 with redacted diagnostics & valid PNG screenshot
    let (st, created) = jpost(
        &app,
        "/api/tickets",
        json!({
            "category": "connection",
            "subject": "Cannot connect over relay",
            "body": "Always times out at 90%",
            "clientPlatform": "desktop",
            "clientVersion": "0.6.0",
            "clientOs": "Windows 11",
            "diagnosticsJson": "{\"platform\":\"desktop\",\"version\":\"0.6.0\"}",
            "diagnosticsLog": "INFO connecting\nAuthorization: Bearer topsecret_jwt\ntoken=abc12345",
            "attachments": [{
                "filename": "../../dir/screenshot.png",
                "mimeType": "image/png",
                "dataBase64": format!("data:image/png;base64,{}", B64.encode(&png_bytes))
            }]
        }),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create failed: {created}");
    let ticket_id = created["ticket"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["ticket"]["ticketNo"], 1001);
    assert_eq!(created["ticket"]["status"], "open");
    assert_eq!(created["ticket"]["userUnread"], 0);
    let log_saved = created["ticket"]["diagnosticsLog"].as_str().unwrap();
    assert!(!log_saved.contains("topsecret_jwt"));
    assert!(!log_saved.contains("abc12345"));
    assert!(log_saved.contains("[REDACTED]"));
    let att_id = created["ticket"]["messages"][0]["attachments"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        created["ticket"]["messages"][0]["attachments"][0]["filename"],
        "screenshot.png"
    );

    // Bob cannot view, reply, mark read, patch status, or fetch attachments of Alice's ticket
    assert_eq!(
        jget(&app, &format!("/api/tickets/{ticket_id}"), Some(&bob_auth))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        jpost(
            &app,
            &format!("/api/tickets/{ticket_id}/messages"),
            json!({ "body": "hijack" }),
            Some(&bob_auth),
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        jpost(
            &app,
            &format!("/api/tickets/{ticket_id}/read"),
            json!({}),
            Some(&bob_auth),
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        jpatch(
            &app,
            &format!("/api/tickets/{ticket_id}"),
            json!({ "status": "resolved" }),
            Some(&bob_auth),
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        raw_get(
            &app,
            &format!("/api/tickets/{ticket_id}/attachments/{att_id}"),
            Some(&bob_auth),
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Overview includes ticketStats and admin list returns Alice's ticket with plan metadata
    let (st, ov) = jget(&app, "/api/admin/overview", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ov["ticketStats"]["open"], 1);
    assert_eq!(ov["ticketStats"]["unread"], 1);
    assert_eq!(ov["ticketStats"]["active"], 1);

    let (st, admin_list) = jget(&app, "/api/admin/tickets?unreadOnly=1", Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(admin_list["total"], 1);
    assert_eq!(admin_list["tickets"][0]["username"], "alice");
    assert_eq!(admin_list["tickets"][0]["planName"], "免费版");

    // Admin adds internal note with an attachment: hidden from Alice
    let (st, note_res) = jpost(
        &app,
        &format!("/api/admin/tickets/{ticket_id}/messages"),
        json!({
            "body": "Internal investigation: check edge node logs",
            "isInternal": true,
            "attachments": [{
                "filename": "internal.jpg",
                "mimeType": "image/jpeg",
                "dataBase64": B64.encode(&jpeg_bytes)
            }]
        }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(note_res["message"]["isInternal"], true);
    let internal_att_id = note_res["message"]["attachments"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (st, alice_detail) = jget(&app, &format!("/api/tickets/{ticket_id}"), Some(&alice_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(alice_detail["ticket"]["messages"].as_array().unwrap().len(), 1);
    assert_eq!(alice_detail["ticket"]["userUnread"], 0);
    assert_eq!(
        raw_get(
            &app,
            &format!("/api/tickets/{ticket_id}/attachments/{internal_att_id}"),
            Some(&alice_auth),
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Admin public reply moves status open -> waiting_user and increments userUnread
    let (st, pub_res) = jpost(
        &app,
        &format!("/api/admin/tickets/{ticket_id}/messages"),
        json!({ "body": "Please try switching relay node and check again." }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(pub_res["ticket"]["status"], "waiting_user");
    assert_eq!(pub_res["ticket"]["userUnread"], 1);

    let (st, summary) = jget(&app, "/api/tickets/summary", Some(&alice_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(summary["unreadCount"], 1);
    assert_eq!(summary["openCount"], 1);

    let (st, read_res) = jpost(
        &app,
        &format!("/api/tickets/{ticket_id}/read"),
        json!({}),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(read_res["unreadCount"], 0);

    // Attachment download supports raw binary and ?format=json
    let (st, hdrs, raw_bytes) = raw_get(
        &app,
        &format!("/api/tickets/{ticket_id}/attachments/{att_id}"),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get("content-type").unwrap(), "image/png");
    assert_eq!(hdrs.get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(raw_bytes, png_bytes);

    let (st, json_att) = jget(
        &app,
        &format!("/api/tickets/{ticket_id}/attachments/{att_id}?format=json"),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(json_att["mimeType"], "image/png");
    assert!(json_att["dataUrl"].as_str().unwrap().starts_with("data:image/png;base64,"));

    // Image-only user reply reopens waiting_user -> open
    let (st, img_reply) = jpost(
        &app,
        &format!("/api/tickets/{ticket_id}/messages"),
        json!({
            "body": "",
            "attachments": [{
                "filename": "proof.jpg",
                "mimeType": "image/jpeg",
                "dataBase64": B64.encode(&jpeg_bytes)
            }]
        }),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(img_reply["ticket"]["status"], "open");
    assert_eq!(img_reply["message"]["attachments"].as_array().unwrap().len(), 1);

    // Alice resolves and admin updates + closes ticket
    let (st, res_patch) = jpatch(
        &app,
        &format!("/api/tickets/{ticket_id}"),
        json!({ "status": "resolved" }),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res_patch["ticket"]["status"], "resolved");

    let (st, adm_patch) = jpatch(
        &app,
        &format!("/api/admin/tickets/{ticket_id}"),
        json!({ "status": "closed", "priority": "high", "category": "display_input" }),
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(adm_patch["ticket"]["status"], "closed");
    assert_eq!(adm_patch["ticket"]["priority"], "high");
    assert_eq!(adm_patch["ticket"]["category"], "display_input");

    // Closed ticket guards
    let (st, closed_err) = jpost(
        &app,
        &format!("/api/tickets/{ticket_id}/messages"),
        json!({ "body": "reply after close" }),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(closed_err["error"], "ticket_closed");
    assert_eq!(
        jpatch(
            &app,
            &format!("/api/tickets/{ticket_id}"),
            json!({ "status": "open" }),
            Some(&alice_auth),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Large payload (> 2 MiB JSON via 3 ~510 KiB PNGs) passes ticket upload body limit override
    let mut big_png = png_bytes.clone();
    big_png.resize(510 * 1024, 0x42);
    let big_b64 = B64.encode(&big_png);
    let (st, big_res) = jpost(
        &app,
        "/api/tickets",
        json!({
            "category": "other",
            "subject": "Three large screenshots",
            "body": "Testing 4MiB route limit override",
            "attachments": [
                { "filename": "1.png", "dataBase64": big_b64 },
                { "filename": "2.png", "dataBase64": big_b64 },
                { "filename": "3.png", "dataBase64": big_b64 },
            ]
        }),
        Some(&alice_auth),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "large upload failed: {big_res}");
    assert_eq!(big_res["ticket"]["ticketNo"], 1002);

    // Admin deletes ticket #1001 and audit log records it
    let (st, del_res) = jdel(&app, &format!("/api/admin/tickets/{ticket_id}"), Some(&admin_auth)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(del_res["ticketNo"], 1001);

    let (st, audits) = jget(
        &app,
        "/api/admin/logs/audit?action=admin_delete_ticket",
        Some(&admin_auth),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(audits["logs"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn support_tickets_rate_limit_prevents_flooding() {
    let (app, _state, _broker) = setup_router();
    let admin_auth = setup_admin_auth(&app).await;
    let (st, _) = create_user(
        &app,
        &admin_auth,
        json!({ "username": "spammer", "password": "password1234" }),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let auth = login_bearer(&app, "spammer", "password1234").await;

    for i in 1..=5 {
        let (st, _) = jpost(
            &app,
            "/api/tickets",
            json!({ "category": "other", "subject": format!("Ticket #{i}"), "body": "spam test" }),
            Some(&auth),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    let (st, body) = jpost(
        &app,
        "/api/tickets",
        json!({ "category": "other", "subject": "Ticket #6", "body": "should be throttled" }),
        Some(&auth),
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], "rate_limited");
}
