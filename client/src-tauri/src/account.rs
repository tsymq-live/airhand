#[cfg(test)]
use std::io::{Read, Write};
#[cfg(test)]
use std::sync::Arc;
use std::sync::Mutex;

pub use airhand_link::account::{
    AccountError, AccountSubscription, AccountUser, CreateTicketInput, DeviceGroup,
    LoginChallenge, ReplyTicketInput, SendEmailCodeResult, ServerAuthInfo, TicketAttachmentData,
    TicketDetail, TicketListResponse, TicketReadResponse, TicketReplyResponse, TicketSummary,
    TicketUnreadSummary, UpdateTicketStatusInput, resolve_api_url,
};
use airhand_link::account::{
    BindDeviceResponse as SharedBindDeviceResponse, DeviceWrapper as SharedDeviceWrapper,
    GroupWrapper, LoginResponse, MeResponse, PollTicketResponse,
    SavedWrapper as SharedSavedWrapper, TicketDetailWrapper, TicketResponse, TicketSummaryWrapper,
    TlsTrust, candidate_api_urls, encode_query_component, validate_path_segment,
};
#[cfg(test)]
use airhand_link::account_http::TlsCertificate;
use airhand_link::account_http::{
    HttpCallError, Method, RootCerts, request_json_with_roots, request_raw_with_roots,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tokio::sync::watch;

use crate::config::{self, AccountAuth};
use crate::status::BoundAccount;
use crate::{emit_ui, update};

pub type AccountState = airhand_link::account::AccountState<BoundAccount>;
pub type BrowserLoginPoll = airhand_link::account::BrowserLoginPoll<BoundAccount>;
pub type OwnedDevice = airhand_link::account::OwnedDevice<serde_json::Value>;
pub type SavedDevice = airhand_link::account::SavedDevice<serde_json::Value>;
pub type CloudDevicesSnapshot = airhand_link::account::CloudDevicesSnapshot<serde_json::Value>;
pub type UpdateDevicePatch = airhand_link::account::UpdateDevicePatch<serde_json::Value>;
pub type UpsertSavedDeviceInput = airhand_link::account::UpsertSavedDeviceInput<serde_json::Value>;
type BindDeviceResponse = SharedBindDeviceResponse<serde_json::Value>;
type DeviceWrapper = SharedDeviceWrapper<serde_json::Value>;
type SavedWrapper = SharedSavedWrapper<serde_json::Value>;
pub type PersistedSessionUpdate = (String, Vec<String>);
pub type RefreshedAuth = (String, Option<AccountAuth>, Vec<String>);
pub type ProfileRefresh = (AccountState, Option<RefreshedAuth>);

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
#[allow(clippy::large_enum_variant)]
pub enum LoginOutcome {
    Challenge(LoginChallenge),
    SignedIn(AccountState),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserLoginStart {
    pub ticket_id: String,
    pub expires_in_secs: u64,
}

#[derive(Clone)]
pub struct ApiClient;

impl ApiClient {
    pub fn new() -> Self {
        Self
    }

    fn proxy_for_url(target_url: &str) -> Result<Option<ureq::Proxy>, AccountError> {
        config::proxy_config()
            .to_ureq_proxy(target_url)
            .map_err(|e| AccountError::new("proxy_error", format!("{e:#}")))
    }

    #[allow(clippy::too_many_arguments)]
    fn request_raw(
        &self,
        relay_server: &str,
        base_urls: &[String],
        trust: TlsTrust,
        learned_fp: &mut Option<[u8; 32]>,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, Vec<u8>), HttpCallError> {
        self.request_raw_with_roots(
            relay_server,
            base_urls,
            trust,
            learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
            RootCerts::PlatformVerifier,
            Some(RootCerts::WebPki),
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    fn request_raw_with_default_roots(
        &self,
        relay_server: &str,
        base_urls: &[String],
        trust: TlsTrust,
        learned_fp: &mut Option<[u8; 32]>,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
        default_roots: RootCerts,
    ) -> Result<(u16, Vec<u8>), HttpCallError> {
        self.request_raw_with_roots(
            relay_server,
            base_urls,
            trust,
            learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
            default_roots,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn request_raw_with_roots(
        &self,
        relay_server: &str,
        base_urls: &[String],
        trust: TlsTrust,
        learned_fp: &mut Option<[u8; 32]>,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
        primary_roots: RootCerts,
        fallback_roots: Option<RootCerts>,
    ) -> Result<(u16, Vec<u8>), HttpCallError> {
        let resolver = Self::proxy_for_url;
        request_raw_with_roots(
            relay_server,
            base_urls,
            trust,
            learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
            &primary_roots,
            fallback_roots.as_ref(),
            Some(&resolver),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn request_json<R: DeserializeOwned>(
        &self,
        relay_server: &str,
        base_urls: &[String],
        trust: TlsTrust,
        learned_fp: &mut Option<[u8; 32]>,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<R, HttpCallError> {
        let resolver = Self::proxy_for_url;
        request_json_with_roots(
            relay_server,
            base_urls,
            trust,
            learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
            &RootCerts::PlatformVerifier,
            Some(&RootCerts::WebPki),
            Some(&resolver),
        )
    }
}

#[derive(Clone)]
struct PendingTicket {
    server: String,
    ticket_id: String,
    poll_secret: String,
}

struct AccountInner {
    server: String,
    advertised_api_url: Option<String>,
    session: Option<AccountAuth>,
    subscription: Option<AccountSubscription>,
    host_bound: Option<BoundAccount>,
    pending_ticket: Option<PendingTicket>,
}

pub struct AccountManager {
    inner: Mutex<AccountInner>,
    auth_tx: watch::Sender<Option<String>>,
    app_handle: Mutex<Option<AppHandle>>,
    client: ApiClient,
}

impl AccountManager {
    pub fn new(
        server: String,
        session: Option<AccountAuth>,
        host_bound: Option<BoundAccount>,
    ) -> Self {
        let token = session.as_ref().map(|s| s.token.clone());
        let advertised_api_url = session.as_ref().and_then(|s| s.api_url.clone());
        Self {
            inner: Mutex::new(AccountInner {
                server,
                advertised_api_url,
                session,
                subscription: None,
                host_bound,
                pending_ticket: None,
            }),
            auth_tx: watch::Sender::new(token),
            app_handle: Mutex::new(None),
            client: ApiClient::new(),
        }
    }

    pub fn attach_app(&self, handle: AppHandle) {
        *self.app_handle.lock().unwrap() = Some(handle);
    }

    pub fn subscribe_token(&self) -> watch::Receiver<Option<String>> {
        self.auth_tx.subscribe()
    }

    pub fn state(&self) -> AccountState {
        let g = self.inner.lock().unwrap();
        let resolved_api_url = resolve_api_url(g.advertised_api_url.as_deref(), &g.server).ok();
        let user = g.session.as_ref().map(|s| AccountUser {
            id: s.user_id.clone(),
            username: s.username.clone(),
            display_name: s.display_name.clone(),
            email: String::new(),
            email_verified: false,
            role: s.role.clone(),
        });
        AccountState {
            server: g.server.clone(),
            api_url: g.advertised_api_url.clone(),
            resolved_api_url,
            signed_in: g.session.is_some(),
            user,
            host_bound: g.host_bound.clone(),
            pending_ticket: g.pending_ticket.is_some(),
            subscription: g.subscription.clone(),
        }
    }

    pub fn emit_changed(&self) {
        let state = self.state();
        if let Some(app) = self.app_handle.lock().unwrap().as_ref() {
            emit_ui(app, "account-changed", &state);
        }
    }

    pub fn on_server_switched(&self, server: String) {
        let session = config::account_session(&server);
        let host_bound = config::host_binding(&server).map(|b| BoundAccount {
            device_id: b.device_id,
            user_id: b.user_id,
            username: b.username,
        });
        let advertised = session.as_ref().and_then(|s| s.api_url.clone());
        let token = session.as_ref().map(|s| s.token.clone());
        {
            let mut g = self.inner.lock().unwrap();
            g.server = server;
            g.advertised_api_url = advertised;
            g.session = session;
            g.subscription = None;
            g.host_bound = host_bound;
            g.pending_ticket = None;
        }
        let _ = self.auth_tx.send(token);
        self.emit_changed();
    }

    pub fn set_advertised_api_url(&self, api_url: Option<String>) {
        let normalized = api_url
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        let changed = {
            let mut g = self.inner.lock().unwrap();
            let diff = g.advertised_api_url != normalized;
            if diff {
                g.advertised_api_url = normalized;
            }
            diff
        };
        if changed {
            self.emit_changed();
        }
    }

    pub fn set_host_bound(&self, bound: Option<BoundAccount>) {
        let changed = {
            let mut g = self.inner.lock().unwrap();
            let diff = g.host_bound != bound;
            if diff {
                g.host_bound = bound;
            }
            diff
        };
        if changed {
            self.emit_changed();
        }
    }

    pub fn current_host_device_id(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .host_bound
            .as_ref()
            .map(|b| b.device_id.clone())
            .filter(|s| !s.is_empty())
    }

    fn base_urls_and_trust(&self) -> Result<(String, Vec<String>, TlsTrust), AccountError> {
        let (server, advertised) = {
            let g = self.inner.lock().unwrap();
            (g.server.clone(), g.advertised_api_url.clone())
        };
        let urls = candidate_api_urls(advertised.as_deref(), &server)?;
        let trust = config::current_server_tls_trust(&server);
        Ok((server, urls, trust))
    }

    fn auth_context(&self) -> Result<(String, Vec<String>, TlsTrust, String), AccountError> {
        let (server, advertised, token) = {
            let g = self.inner.lock().unwrap();
            let token = g
                .session
                .as_ref()
                .map(|s| s.token.clone())
                .ok_or_else(|| AccountError::new("unauthorized", "not signed in"))?;
            (g.server.clone(), g.advertised_api_url.clone(), token)
        };
        let urls = candidate_api_urls(advertised.as_deref(), &server)?;
        let trust = config::current_server_tls_trust(&server);
        Ok((server, urls, trust, token))
    }

    #[allow(clippy::too_many_arguments)]
    fn call_raw(
        &self,
        server: &str,
        urls: &[String],
        trust: TlsTrust,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, Vec<u8>), HttpCallError> {
        let mut learned_fp = None;
        let res = self.client.request_raw(
            server,
            urls,
            trust,
            &mut learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
        );
        if let Some(fp) = learned_fp {
            config::remember_server_fingerprint(server, fp);
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn call_json<R: DeserializeOwned>(
        &self,
        server: &str,
        urls: &[String],
        trust: TlsTrust,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<R, HttpCallError> {
        let mut learned_fp = None;
        let res = self.client.request_json(
            server,
            urls,
            trust,
            &mut learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
        );
        if let Some(fp) = learned_fp {
            config::remember_server_fingerprint(server, fp);
        }
        res
    }

    pub fn prepare_session_update(
        &self,
        server: &str,
        next: Option<&AccountAuth>,
    ) -> Result<Vec<String>, AccountError> {
        config::prepare_account_sessions(server, next)
            .map_err(|e| AccountError::new("config_error", format!("{e:#}")))
    }

    pub fn apply_session(
        &self,
        expected_server: &str,
        next: Option<AccountAuth>,
        subscription: Option<AccountSubscription>,
    ) {
        let token = {
            let mut g = self.inner.lock().unwrap();
            if g.server != expected_server {
                return;
            }
            if let Some(auth) = &next
                && auth.api_url.is_some()
            {
                g.advertised_api_url = auth.api_url.clone();
            }
            let tok = next.as_ref().map(|a| a.token.clone());
            g.session = next;
            g.subscription = if tok.is_some() { subscription } else { None };
            if tok.is_some() {
                g.pending_ticket = None;
            }
            tok
        };
        let _ = self.auth_tx.send(token);
        self.emit_changed();
    }

    pub fn refresh_profile(&self) -> Result<ProfileRefresh, AccountError> {
        let (server, urls, trust, token) = self.auth_context()?;
        match self.call_json::<MeResponse>(
            &server,
            &urls,
            trust,
            Method::GET,
            "/api/auth/me",
            Some(&token),
            None,
            None,
        ) {
            Ok(me) => {
                let advertised = self.inner.lock().unwrap().advertised_api_url.clone();
                let updated = AccountAuth {
                    server: server.clone(),
                    api_url: advertised,
                    token,
                    user_id: me.user.id,
                    username: me.user.username,
                    display_name: me.user.display_name,
                    role: me.user.role,
                };
                let entries = self.prepare_session_update(&server, Some(&updated))?;
                self.apply_session(&server, Some(updated.clone()), me.subscription);
                Ok((self.state(), Some((server, Some(updated), entries))))
            }
            Err(HttpCallError::Status {
                status: 401 | 403, ..
            }) => {
                let entries = self.prepare_session_update(&server, None)?;
                self.apply_session(&server, None, None);
                Ok((self.state(), Some((server, None, entries))))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn server_info(&self) -> Result<ServerAuthInfo, AccountError> {
        let (server, urls, trust) = self.base_urls_and_trust()?;
        let info: ServerAuthInfo =
            self.call_json(&server, &urls, trust, Method::GET, "/api/health", None, None, None)?;
        if let Some(public_url) = info.public_api_url.clone() {
            self.set_advertised_api_url(Some(public_url));
        }
        Ok(info)
    }

    fn finish_auth_session(
        &self,
        server: String,
        resp: LoginResponse,
    ) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let advertised = self.inner.lock().unwrap().advertised_api_url.clone();
        let auth = AccountAuth {
            server: server.clone(),
            api_url: advertised,
            token: resp.session_token,
            user_id: resp.user.id,
            username: resp.user.username,
            display_name: resp.user.display_name,
            role: resp.user.role,
        };
        let entries = self.prepare_session_update(&server, Some(&auth))?;
        self.apply_session(&server, Some(auth), resp.subscription);
        Ok((self.state(), server, entries))
    }

    fn post_public<R: DeserializeOwned>(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<(String, R), AccountError> {
        let (server, urls, trust) = self.base_urls_and_trust()?;
        let res = self.call_json(&server, &urls, trust, Method::POST, path, None, None, Some(body))?;
        Ok((server, res))
    }

    fn authed_json<R: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<(String, R), AccountError> {
        let (server, urls, trust, token) = self.auth_context()?;
        let res = self.call_json(
            &server,
            &urls,
            trust,
            method,
            path,
            Some(&token),
            None,
            body,
        )?;
        Ok((server, res))
    }

    fn authed_delete(&self, path: &str) -> Result<String, AccountError> {
        let (server, urls, trust, token) = self.auth_context()?;
        let _ = self.call_raw(
            &server,
            &urls,
            trust,
            Method::DELETE,
            path,
            Some(&token),
            None,
            None,
        )?;
        Ok(server)
    }

    fn to_json<T: Serialize>(value: T) -> Result<serde_json::Value, AccountError> {
        serde_json::to_value(value).map_err(|e| AccountError::new("encode_error", e.to_string()))
    }

    pub fn login_password(
        &self,
        username: String,
        password: String,
        lang: Option<String>,
    ) -> Result<(LoginOutcome, Option<PersistedSessionUpdate>), AccountError> {
        let (host_name, _) = crate::sysinfo::host_identity();
        let mut body = serde_json::json!({
            "username": username.trim(),
            "password": password,
            "clientType": "desktop",
            "clientName": host_name,
        });
        put_nonempty(&mut body, &[("lang", lang.as_deref())]);
        let (server, raw): (String, serde_json::Value) =
            self.post_public("/api/auth/login", &body)?;
        if raw
            .get("requiresEmailVerification")
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            let challenge: LoginChallenge = serde_json::from_value(raw).map_err(|e| {
                AccountError::new("decode_error", format!("invalid login challenge JSON: {e}"))
            })?;
            return Ok((LoginOutcome::Challenge(challenge), None));
        }
        let resp: LoginResponse = serde_json::from_value(raw).map_err(|e| {
            AccountError::new("decode_error", format!("invalid login response JSON: {e}"))
        })?;
        let (state, server_out, entries) = self.finish_auth_session(server, resp)?;
        Ok((LoginOutcome::SignedIn(state), Some((server_out, entries))))
    }

    pub fn verify_login_email(
        &self,
        challenge_token: String,
        code: String,
        email: Option<String>,
    ) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let mut body = serde_json::json!({
            "challengeToken": challenge_token.trim(),
            "code": code.trim(),
        });
        put_nonempty(&mut body, &[("email", email.as_deref())]);
        let (server, resp) = self.post_public("/api/auth/login/verify", &body)?;
        self.finish_auth_session(server, resp)
    }

    pub fn send_email_code(
        &self,
        purpose: String,
        email: Option<String>,
        challenge_token: Option<String>,
        lang: Option<String>,
    ) -> Result<SendEmailCodeResult, AccountError> {
        let mut body = serde_json::json!({ "purpose": purpose.trim() });
        put_nonempty(
            &mut body,
            &[
                ("email", email.as_deref()),
                ("challengeToken", challenge_token.as_deref()),
                ("lang", lang.as_deref()),
            ],
        );
        Ok(self.post_public("/api/auth/email/send-code", &body)?.1)
    }

    pub fn confirm_password_reset(
        &self,
        email: String,
        code: String,
        new_password: String,
    ) -> Result<(), AccountError> {
        let body = serde_json::json!({
            "email": email.trim(),
            "code": code.trim(),
            "newPassword": new_password,
        });
        let _: serde_json::Value = self
            .post_public("/api/auth/password-reset/confirm", &body)?
            .1;
        Ok(())
    }

    pub fn register_password(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
        invite_code: Option<String>,
        email: Option<String>,
        email_code: Option<String>,
    ) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let (host_name, _) = crate::sysinfo::host_identity();
        let mut body = serde_json::json!({
            "username": username.trim(),
            "password": password,
            "clientType": "desktop",
            "clientName": host_name,
        });
        put_nonempty(
            &mut body,
            &[
                ("displayName", display_name.as_deref()),
                ("inviteCode", invite_code.as_deref()),
                ("email", email.as_deref()),
                ("emailCode", email_code.as_deref()),
            ],
        );
        let (server, resp) = self.post_public("/api/auth/register", &body)?;
        self.finish_auth_session(server, resp)
    }

    pub fn complete_setup(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
    ) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let mut body = serde_json::json!({
            "username": username.trim(),
            "password": password,
        });
        put_nonempty(&mut body, &[("displayName", display_name.as_deref())]);
        let (server, resp) = self.post_public("/api/setup", &body)?;
        self.finish_auth_session(server, resp)
    }

    pub fn start_browser_login(&self) -> Result<BrowserLoginStart, AccountError> {
        let (host_name, _) = crate::sysinfo::host_identity();
        let body = serde_json::json!({ "clientName": host_name });
        let (server, ticket): (String, TicketResponse) =
            self.post_public("/api/auth/ticket", &body)?;
        let ticket_id = validate_path_segment(&ticket.ticket_id)?.to_string();
        let base = resolve_api_url(
            self.inner.lock().unwrap().advertised_api_url.as_deref(),
            &server,
        )?;
        let login_url = format!("{base}/manage/login?ticketId={ticket_id}");
        update::open_external_url(&login_url)
            .map_err(|e| AccountError::new("open_browser_failed", format!("{e:#}")))?;
        {
            let mut g = self.inner.lock().unwrap();
            if g.server == server {
                g.pending_ticket = Some(PendingTicket {
                    server,
                    ticket_id: ticket_id.clone(),
                    poll_secret: ticket.poll_secret,
                });
            }
        }
        self.emit_changed();
        Ok(BrowserLoginStart {
            ticket_id,
            expires_in_secs: ticket.expires_in_secs,
        })
    }

    pub fn poll_browser_login(
        &self,
    ) -> Result<(BrowserLoginPoll, Option<PersistedSessionUpdate>), AccountError> {
        let ticket = self
            .inner
            .lock()
            .unwrap()
            .pending_ticket
            .clone()
            .ok_or_else(|| AccountError::new("no_pending_ticket", "no pending browser login"))?;
        let ticket_id = validate_path_segment(&ticket.ticket_id)?.to_string();
        let (server, urls, trust) = self.base_urls_and_trust()?;
        if ticket.server != server {
            self.cancel_browser_login();
            return Err(AccountError::new(
                "ticket_expired",
                "server changed during browser login",
            ));
        }
        let path = format!("/api/auth/ticket/{ticket_id}");
        match self.call_json::<PollTicketResponse>(
            &server,
            &urls,
            trust,
            Method::GET,
            &path,
            None,
            Some(("x-poll-secret", &ticket.poll_secret)),
            None,
        ) {
            Ok(resp) => {
                if resp.status == "approved" {
                    let (Some(token), Some(user)) = (resp.token, resp.user) else {
                        self.cancel_browser_login();
                        return Err(AccountError::new(
                            "decode_error",
                            "approved ticket response missing token or user",
                        ));
                    };
                    let advertised = self.inner.lock().unwrap().advertised_api_url.clone();
                    let auth = AccountAuth {
                        server: server.clone(),
                        api_url: advertised,
                        token,
                        user_id: user.id,
                        username: user.username,
                        display_name: user.display_name,
                        role: user.role,
                    };
                    let entries = self.prepare_session_update(&server, Some(&auth))?;
                    self.apply_session(&server, Some(auth), resp.subscription);
                    return Ok((
                        BrowserLoginPoll {
                            status: "approved".into(),
                            state: Some(self.state()),
                        },
                        Some((server, entries)),
                    ));
                }
                Ok((
                    BrowserLoginPoll {
                        status: resp.status,
                        state: None,
                    },
                    None,
                ))
            }
            Err(HttpCallError::Status { status: 404, err }) => {
                self.cancel_browser_login();
                Err(err)
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn cancel_browser_login(&self) {
        let cleared = {
            let mut g = self.inner.lock().unwrap();
            g.pending_ticket.take().is_some()
        };
        if cleared {
            self.emit_changed();
        }
    }

    pub fn logout(&self) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let (server, advertised, token) = {
            let mut g = self.inner.lock().unwrap();
            g.pending_ticket = None;
            let token = g.session.as_ref().map(|s| s.token.clone());
            let server = g.server.clone();
            let advertised = g.advertised_api_url.clone();
            (server, advertised, token)
        };
        if let (Ok(urls), Some(tok)) = (candidate_api_urls(advertised.as_deref(), &server), token) {
            let trust = config::current_server_tls_trust(&server);
            let _ = self.call_raw(
                &server,
                &urls,
                trust,
                Method::POST,
                "/api/auth/logout",
                Some(&tok),
                None,
                None,
            );
        }
        let entries = self.prepare_session_update(&server, None)?;
        self.apply_session(&server, None, None);
        Ok((self.state(), server, entries))
    }

    pub fn open_portal(&self, upgrade: bool) -> Result<(), AccountError> {
        let g = self.inner.lock().unwrap();
        let url = resolve_api_url(g.advertised_api_url.as_deref(), &g.server)?;
        drop(g);
        let route = if upgrade { "/manage/account/upgrade" } else { "/manage" };
        update::open_external_url(&format!("{}{route}", url.trim_end_matches('/')))
            .map_err(|e| AccountError::new("open_browser_failed", format!("{e:#}")))
    }

    pub fn bind_host(
        &self,
        alias: Option<String>,
        host_key: Option<String>,
    ) -> Result<(OwnedDevice, config::HostBinding), AccountError> {
        let (hostname, os) = crate::sysinfo::host_identity();
        let machine_id = crate::sysinfo::machine_id()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                host_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("host:{hostname}"));
        let body = serde_json::json!({
            "hostname": hostname,
            "os": os,
            "alias": alias,
            "hostKey": host_key,
            "machineId": machine_id,
        });
        let (server, resp): (String, BindDeviceResponse) =
            self.authed_json(Method::POST, "/api/devices/bind", Some(&body))?;
        let (user_id, username) = {
            let g = self.inner.lock().unwrap();
            let s = g
                .session
                .as_ref()
                .ok_or_else(|| AccountError::new("unauthorized", "not signed in"))?;
            (s.user_id.clone(), s.username.clone())
        };
        let binding = config::HostBinding {
            server,
            device_id: resp.device.id.clone(),
            device_token: resp.device_token,
            user_id,
            username,
        };
        Ok((resp.device, binding))
    }

    pub fn payment(&self, action: airhand_link::account::PaymentAction) -> Result<serde_json::Value, AccountError> {
        let (method, path, body) = action.request()?;
        let method = match method {
            airhand_link::account::PaymentMethod::Get => Method::GET,
            airhand_link::account::PaymentMethod::Post => Method::POST,
        };
        Ok(self.authed_json(method, &path, body.as_ref())?.1)
    }

    pub fn list_devices(&self) -> Result<CloudDevicesSnapshot, AccountError> {
        Ok(self.authed_json(Method::GET, "/api/devices", None)?.1)
    }

    pub fn wake_owned(&self, id: &str) -> Result<serde_json::Value, AccountError> {
        let id = validate_path_segment(id)?;
        Ok(self.authed_json(Method::POST, &format!("/api/devices/owned/{id}/wake"), None)?.1)
    }

    pub fn update_owned(
        &self,
        id: &str,
        patch: UpdateDevicePatch,
    ) -> Result<OwnedDevice, AccountError> {
        let id = validate_path_segment(id)?;
        let body = Self::to_json(patch)?;
        let res: DeviceWrapper =
            self.authed_json(Method::PATCH, &format!("/api/devices/owned/{id}"), Some(&body))?.1;
        Ok(res.device)
    }

    pub fn unbind_owned(&self, id: &str) -> Result<String, AccountError> {
        let id = validate_path_segment(id)?;
        self.authed_delete(&format!("/api/devices/owned/{id}"))
    }

    pub fn upsert_saved(&self, input: UpsertSavedDeviceInput) -> Result<SavedDevice, AccountError> {
        let body = Self::to_json(input)?;
        let res: SavedWrapper =
            self.authed_json(Method::POST, "/api/devices/saved", Some(&body))?.1;
        Ok(res.device)
    }

    pub fn update_saved(
        &self,
        id: &str,
        patch: UpdateDevicePatch,
    ) -> Result<SavedDevice, AccountError> {
        let id = validate_path_segment(id)?;
        let body = Self::to_json(patch)?;
        let res: SavedWrapper =
            self.authed_json(Method::PATCH, &format!("/api/devices/saved/{id}"), Some(&body))?.1;
        Ok(res.device)
    }

    pub fn delete_saved(&self, id: &str) -> Result<(), AccountError> {
        let id = validate_path_segment(id)?;
        self.authed_delete(&format!("/api/devices/saved/{id}"))?;
        Ok(())
    }

    pub fn create_group(
        &self,
        name: String,
        sort_order: Option<i64>,
    ) -> Result<DeviceGroup, AccountError> {
        let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
        let res: GroupWrapper =
            self.authed_json(Method::POST, "/api/devices/groups", Some(&body))?.1;
        Ok(res.group)
    }

    pub fn update_group(
        &self,
        id: &str,
        name: Option<String>,
        sort_order: Option<i64>,
    ) -> Result<DeviceGroup, AccountError> {
        let id = validate_path_segment(id)?;
        let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
        let res: GroupWrapper =
            self.authed_json(Method::PATCH, &format!("/api/devices/groups/{id}"), Some(&body))?.1;
        Ok(res.group)
    }

    pub fn delete_group(&self, id: &str) -> Result<(), AccountError> {
        let id = validate_path_segment(id)?;
        self.authed_delete(&format!("/api/devices/groups/{id}"))?;
        Ok(())
    }

    pub fn list_tickets(
        &self,
        status: Option<String>,
        q: Option<String>,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<TicketListResponse, AccountError> {
        let mut params = Vec::new();
        if let Some(s) = status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            params.push(format!("status={}", encode_query_component(s)));
        }
        if let Some(q_val) = q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            params.push(format!("q={}", encode_query_component(q_val)));
        }
        if let Some(lim) = limit {
            params.push(format!("limit={lim}"));
        }
        if let Some(off) = offset {
            params.push(format!("offset={off}"));
        }
        let path = if params.is_empty() {
            "/api/tickets".to_string()
        } else {
            format!("/api/tickets?{}", params.join("&"))
        };
        Ok(self.authed_json(Method::GET, &path, None)?.1)
    }

    pub fn ticket_summary(&self) -> Result<TicketUnreadSummary, AccountError> {
        Ok(self.authed_json(Method::GET, "/api/tickets/summary", None)?.1)
    }

    pub fn create_ticket(&self, input: CreateTicketInput) -> Result<TicketDetail, AccountError> {
        let body = Self::to_json(input)?;
        let res: TicketDetailWrapper =
            self.authed_json(Method::POST, "/api/tickets", Some(&body))?.1;
        Ok(res.ticket)
    }

    pub fn get_ticket(&self, id: &str) -> Result<TicketDetail, AccountError> {
        let id = validate_path_segment(id)?;
        let res: TicketDetailWrapper =
            self.authed_json(Method::GET, &format!("/api/tickets/{id}"), None)?.1;
        Ok(res.ticket)
    }

    pub fn reply_ticket(
        &self,
        id: &str,
        input: ReplyTicketInput,
    ) -> Result<TicketReplyResponse, AccountError> {
        let id = validate_path_segment(id)?;
        let body = Self::to_json(input)?;
        Ok(self
            .authed_json(Method::POST, &format!("/api/tickets/{id}/messages"), Some(&body))?
            .1)
    }

    pub fn update_ticket_status(
        &self,
        id: &str,
        status: String,
    ) -> Result<TicketSummary, AccountError> {
        let id = validate_path_segment(id)?;
        let body = Self::to_json(UpdateTicketStatusInput { status })?;
        let res: TicketSummaryWrapper =
            self.authed_json(Method::PATCH, &format!("/api/tickets/{id}"), Some(&body))?.1;
        Ok(res.ticket)
    }

    pub fn mark_ticket_read(&self, id: &str) -> Result<TicketReadResponse, AccountError> {
        let id = validate_path_segment(id)?;
        let body = serde_json::json!({});
        Ok(self
            .authed_json(Method::POST, &format!("/api/tickets/{id}/read"), Some(&body))?
            .1)
    }

    pub fn get_ticket_attachment(
        &self,
        ticket_id: &str,
        attachment_id: &str,
    ) -> Result<TicketAttachmentData, AccountError> {
        let ticket_id = validate_path_segment(ticket_id)?;
        let attachment_id = validate_path_segment(attachment_id)?;
        Ok(self
            .authed_json(
                Method::GET,
                &format!("/api/tickets/{ticket_id}/attachments/{attachment_id}?format=json"),
                None,
            )?
            .1)
    }
}

fn put_nonempty(body: &mut serde_json::Value, fields: &[(&str, Option<&str>)]) {
    if let Some(obj) = body.as_object_mut() {
        for &(k, v) in fields {
            if let Some(s) = v.map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert(k.into(), serde_json::Value::String(s.to_string()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_link::account::PinnedVerifier;
    use rustls::client::danger::ServerCertVerifier;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use sha2::{Digest, Sha256};

    #[test]
    fn resolve_api_url_prefers_advertised_and_builds_fallback() {
        assert_eq!(
            resolve_api_url(
                Some("https://portal.example.com/"),
                "relay.example.com:4433"
            )
            .unwrap(),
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
    }

    #[test]
    fn pinned_verifier_accepts_matching_sha256_and_rejects_mismatch() {
        let cert_bytes = b"dummy-der-certificate-for-test";
        let expected: [u8; 32] = Sha256::digest(cert_bytes).into();
        let verifier = PinnedVerifier::new(expected);
        let cert = CertificateDer::from(cert_bytes.as_slice());
        let name = ServerName::try_from("localhost").unwrap();
        let now = UnixTime::now();

        assert!(
            verifier
                .verify_server_cert(&cert, &[], &name, &[], now)
                .is_ok()
        );

        let wrong = CertificateDer::from(b"tampered-der-cert".as_slice());
        assert!(
            verifier
                .verify_server_cert(&wrong, &[], &name, &[], now)
                .is_err()
        );
    }

    #[test]
    fn self_signed_https_pinned_mismatch_and_tofu_flows() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _ = rustls::crypto::ring::default_provider().install_default();
        let ck = rcgen::generate_simple_self_signed(vec!["airhand".into(), "localhost".into()])
            .unwrap();
        let der = CertificateDer::from(ck.cert.der().to_vec());
        let fp: [u8; 32] = Sha256::digest(der.as_ref()).into();
        let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()).into();
        let srv_cfg = Arc::new(
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![der], key)
                .unwrap(),
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let srv = std::thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let Ok((sock, _)) = listener.accept() else {
                    break;
                };
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(conn) = rustls::ServerConnection::new(Arc::clone(&srv_cfg)) else {
                    continue;
                };
                let mut stream = rustls::StreamOwned::new(conn, sock);
                let mut buf = [0u8; 2048];
                if stream.read(&mut buf).is_err() {
                    continue;
                }
                let payload = serde_json::json!({
                    "needsSetup": false,
                    "registrationMode": "admin_only",
                    "guestRelayKbps": 1000,
                    "publicApiUrl": null,
                    "oauth": { "google": false, "github": false, "wechat": false }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        struct StopGuard(Arc<AtomicBool>, std::net::SocketAddr, Option<std::thread::JoinHandle<()>>);
        impl Drop for StopGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
                let _ = std::net::TcpStream::connect(self.1);
                if let Some(h) = self.2.take() {
                    let _ = h.join();
                }
            }
        }
        let _guard = StopGuard(stop, addr, Some(srv));

        let client = ApiClient::new();
        let urls = vec![format!("https://{addr}")];

        // 1. Pinned fingerprint matches -> Ok and no learned_fp
        let mut learned = None;
        let ok = client.request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::Pinned(fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        assert!(ok.is_ok(), "expected pinned request to succeed");
        assert_eq!(learned, None);

        // 2. Pinned fingerprint mismatches -> tls_error
        let mut learned = None;
        let bad = client.request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::Pinned([0u8; 32]),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        match bad {
            Err(HttpCallError::Other(err)) => assert_eq!(err.code, "tls_error"),
            other => panic!("expected tls_error, got {:?}", other.map(|(s, _)| s)),
        }

        // 3. FirstUse on same host -> Ok and captures learned_fp
        let mut learned = None;
        let tofu = client.request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        assert!(tofu.is_ok(), "expected same-host TOFU to succeed");
        assert_eq!(learned, Some(fp));

        // 4. FirstUse on different host -> tls_error and no learned_fp
        let mut learned = None;
        let cross = client.request_raw(
            "other.example.com:4433",
            &urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        match cross {
            Err(HttpCallError::Other(err)) => assert_eq!(err.code, "tls_error"),
            other => panic!("expected tls_error, got {:?}", other.map(|(s, _)| s)),
        }
        assert_eq!(learned, None);
    }

    #[test]
    fn path_segment_rejects_traversal_and_delimiters() {
        for bad in ["", ".", "..", "../admin", "a/b", "a\\b", "x?y=1", "x#frag", "a b"] {
            assert!(
                validate_path_segment(bad).is_err(),
                "expected invalid path segment {bad:?} to be rejected"
            );
        }
        assert_eq!(validate_path_segment("dev_123-abc.ok").unwrap(), "dev_123-abc.ok");
    }

    #[test]
    fn first_use_probes_health_unauthenticated_before_sending_bearer_token() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _ = rustls::crypto::ring::default_provider().install_default();
        let ck = rcgen::generate_simple_self_signed(vec!["airhand".into(), "localhost".into()])
            .unwrap();
        let der = CertificateDer::from(ck.cert.der().to_vec());
        let fp: [u8; 32] = Sha256::digest(der.as_ref()).into();
        let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()).into();
        let srv_cfg = Arc::new(
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![der], key)
                .unwrap(),
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let seen_reqs = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_srv = Arc::clone(&seen_reqs);
        let srv = std::thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let Ok((sock, _)) = listener.accept() else {
                    break;
                };
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(conn) = rustls::ServerConnection::new(Arc::clone(&srv_cfg)) else {
                    continue;
                };
                let mut stream = rustls::StreamOwned::new(conn, sock);
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf) else {
                    continue;
                };
                if n == 0 {
                    continue;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let is_health = raw.starts_with("GET /api/health ");
                seen_srv.lock().unwrap().push(raw);
                let payload = if is_health {
                    serde_json::json!({
                        "needsSetup": false,
                        "registrationMode": "admin_only",
                        "guestRelayKbps": 1000,
                        "publicApiUrl": null,
                        "oauth": { "google": false, "github": false, "wechat": false }
                    })
                } else {
                    serde_json::json!({
                        "user": {
                            "id": "u1",
                            "username": "alice",
                            "displayName": "Alice",
                            "email": "a@example.com",
                            "emailVerified": true,
                            "role": "user"
                        }
                    })
                }
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        struct StopGuard(Arc<AtomicBool>, std::net::SocketAddr, Option<std::thread::JoinHandle<()>>);
        impl Drop for StopGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
                let _ = std::net::TcpStream::connect(self.1);
                if let Some(h) = self.2.take() {
                    let _ = h.join();
                }
            }
        }
        let _guard = StopGuard(stop, addr, Some(srv));

        let client = ApiClient::new();
        let urls = vec![format!("https://{addr}")];
        let mut learned = None;
        let res = client.request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/auth/me",
            Some("super-secret-bearer-token"),
            None,
            None,
        );
        assert!(res.is_ok(), "authenticated FirstUse flow failed: {res:?}");
        assert_eq!(learned, Some(fp));

        let reqs = seen_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 2, "expected unauthenticated /api/health probe then /api/auth/me");
        assert!(reqs[0].starts_with("GET /api/health "));
        assert!(!reqs[0].contains("super-secret-bearer-token"));
        assert!(!reqs[0].to_ascii_lowercase().contains("authorization:"));
        assert!(reqs[1].starts_with("GET /api/auth/me "));
        assert!(reqs[1].contains("super-secret-bearer-token"));
    }

    #[test]
    fn pinned_relay_accepts_ca_signed_https_and_rejects_untrusted_self_signed() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _ = rustls::crypto::ring::default_provider().install_default();

        // Build test CA and CA-signed leaf cert for 127.0.0.1
        let mut ca_params = rcgen::CertificateParams::default();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let ca = rcgen::CertifiedIssuer::self_signed(ca_params, ca_key).unwrap();

        let mut leaf_params =
            rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = leaf_params.signed_by(&leaf_key, &ca).unwrap();

        let self_signed =
            rcgen::generate_simple_self_signed(vec!["airhand".to_string()]).unwrap();
        let self_der = CertificateDer::from(self_signed.cert.der().to_vec());
        let self_fp: [u8; 32] = Sha256::digest(self_der.as_ref()).into();

        struct StopGuard(
            Arc<AtomicBool>,
            std::net::SocketAddr,
            Option<std::thread::JoinHandle<()>>,
        );
        impl Drop for StopGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
                let _ = std::net::TcpStream::connect(self.1);
                if let Some(h) = self.2.take() {
                    let _ = h.join();
                }
            }
        }

        fn spawn_https_server(
            cert: CertificateDer<'static>,
            key: PrivatePkcs8KeyDer<'static>,
        ) -> (std::net::SocketAddr, StopGuard) {
            let srv_cfg = Arc::new(
                rustls::ServerConfig::builder()
                    .with_no_client_auth()
                    .with_single_cert(vec![cert], key.into())
                    .unwrap(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_srv = Arc::clone(&stop);
            let srv = std::thread::spawn(move || {
                while !stop_srv.load(Ordering::Relaxed) {
                    let Ok((sock, _)) = listener.accept() else {
                        break;
                    };
                    if stop_srv.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(conn) = rustls::ServerConnection::new(Arc::clone(&srv_cfg)) else {
                        continue;
                    };
                    let mut stream = rustls::StreamOwned::new(conn, sock);
                    let mut buf = [0u8; 2048];
                    if stream.read(&mut buf).is_err() {
                        continue;
                    }
                    let payload = serde_json::json!({
                        "needsSetup": false,
                        "registrationMode": "admin_only",
                        "guestRelayKbps": 1000,
                        "publicApiUrl": null,
                        "oauth": { "google": false, "github": false, "wechat": false }
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
            });
            (addr, StopGuard(stop, addr, Some(srv)))
        }

        let ca_cert = TlsCertificate::from_der(ca.der().as_ref()).to_owned();
        let test_roots = RootCerts::new_with_certs(&[ca_cert]);
        let unrelated_fp = [0x42u8; 32];
        let client = ApiClient::new();

        // 1. CA-signed HTTPS server on same host as pinned relay -> succeeds with CA verifier
        let (ca_addr, _ca_guard) = spawn_https_server(
            leaf.der().clone(),
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
        );
        let ca_urls = vec![format!("https://{ca_addr}")];
        let mut learned = None;
        let ca_res = client.request_raw_with_default_roots(
            "127.0.0.1:4433",
            &ca_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            test_roots.clone(),
        );
        assert!(
            matches!(ca_res, Ok((200, _))),
            "expected CA-signed HTTPS request to succeed, got {ca_res:?}"
        );
        assert_eq!(learned, None);

        // 2 & 3. Self-signed HTTPS server -> succeeds when pinned fp matches, fails with tls_error otherwise
        let (self_addr, _self_guard) = spawn_https_server(
            self_der,
            PrivatePkcs8KeyDer::from(self_signed.signing_key.serialize_der()),
        );
        let self_urls = vec![format!("https://{self_addr}")];

        let mut learned = None;
        let self_ok = client.request_raw_with_default_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(self_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            test_roots.clone(),
        );
        assert!(
            matches!(self_ok, Ok((200, _))),
            "expected matching self-signed HTTPS request to succeed via pin fallback, got {self_ok:?}"
        );
        assert_eq!(learned, None);

        let mut learned = None;
        let self_bad = client.request_raw_with_default_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            test_roots,
        );
        match self_bad {
            Err(HttpCallError::Other(err)) => assert_eq!(err.code, "tls_error"),
            other => panic!("expected tls_error, got {other:?}"),
        }
        assert_eq!(learned, None);
    }

    #[test]
    fn platform_ca_failure_falls_back_to_webpki_and_preserves_ca_error_on_pin_mismatch() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _ = rustls::crypto::ring::default_provider().install_default();

        fn build_test_ca() -> rcgen::CertifiedIssuer<'static, rcgen::KeyPair> {
            let mut ca_params = rcgen::CertificateParams::default();
            ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            ca_params.key_usages = vec![
                rcgen::KeyUsagePurpose::KeyCertSign,
                rcgen::KeyUsagePurpose::CrlSign,
            ];
            let ca_key = rcgen::KeyPair::generate().unwrap();
            rcgen::CertifiedIssuer::self_signed(ca_params, ca_key).unwrap()
        }

        let ca_platform = build_test_ca();
        let ca_webpki = build_test_ca();

        let mut leaf_params =
            rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = leaf_params.signed_by(&leaf_key, &ca_webpki).unwrap();

        let self_signed =
            rcgen::generate_simple_self_signed(vec!["airhand".to_string()]).unwrap();
        let self_der = CertificateDer::from(self_signed.cert.der().to_vec());
        let self_fp: [u8; 32] = Sha256::digest(self_der.as_ref()).into();

        struct StopGuard(
            Arc<AtomicBool>,
            std::net::SocketAddr,
            Option<std::thread::JoinHandle<()>>,
        );
        impl Drop for StopGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
                let _ = std::net::TcpStream::connect(self.1);
                if let Some(h) = self.2.take() {
                    let _ = h.join();
                }
            }
        }

        fn spawn_https_server(
            cert: CertificateDer<'static>,
            key: PrivatePkcs8KeyDer<'static>,
        ) -> (std::net::SocketAddr, StopGuard) {
            let srv_cfg = Arc::new(
                rustls::ServerConfig::builder()
                    .with_no_client_auth()
                    .with_single_cert(vec![cert], key.into())
                    .unwrap(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_srv = Arc::clone(&stop);
            let srv = std::thread::spawn(move || {
                while !stop_srv.load(Ordering::Relaxed) {
                    let Ok((sock, _)) = listener.accept() else {
                        break;
                    };
                    if stop_srv.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(conn) = rustls::ServerConnection::new(Arc::clone(&srv_cfg)) else {
                        continue;
                    };
                    let mut stream = rustls::StreamOwned::new(conn, sock);
                    let mut buf = [0u8; 2048];
                    if stream.read(&mut buf).is_err() {
                        continue;
                    }
                    let payload = serde_json::json!({
                        "needsSetup": false,
                        "registrationMode": "admin_only",
                        "guestRelayKbps": 1000,
                        "publicApiUrl": null,
                        "oauth": { "google": false, "github": false, "wechat": false }
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
            });
            (addr, StopGuard(stop, addr, Some(srv)))
        }

        let platform_cert = TlsCertificate::from_der(ca_platform.der().as_ref()).to_owned();
        let webpki_cert = TlsCertificate::from_der(ca_webpki.der().as_ref()).to_owned();
        let primary_roots = RootCerts::new_with_certs(&[platform_cert]);
        let fallback_roots = RootCerts::new_with_certs(&[webpki_cert]);
        let unrelated_fp = [0x42u8; 32];
        let client = ApiClient::new();

        let (ca_addr, _ca_guard) = spawn_https_server(
            leaf.der().clone(),
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
        );
        let ca_urls = vec![format!("https://{ca_addr}")];

        // 1. Pinned relay, same host, primary CA rejects while fallback CA validates -> succeeds
        let mut learned = None;
        let pinned_res = client.request_raw_with_roots(
            "127.0.0.1:4433",
            &ca_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots.clone(),
            Some(fallback_roots.clone()),
        );
        assert!(
            matches!(pinned_res, Ok((200, _))),
            "expected fallback CA roots to succeed for Pinned trust, got {pinned_res:?}"
        );
        assert_eq!(learned, None);

        // 2. FirstUse, same host, primary CA rejects while fallback CA validates -> succeeds without TOFU
        let mut learned = None;
        let first_use_res = client.request_raw_with_roots(
            "127.0.0.1:4433",
            &ca_urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots.clone(),
            Some(fallback_roots.clone()),
        );
        assert!(
            matches!(first_use_res, Ok((200, _))),
            "expected fallback CA roots to succeed for FirstUse without TOFU, got {first_use_res:?}"
        );
        assert_eq!(learned, None);

        // 3. Pinned relay, cross host -> fallback CA validates
        let mut learned = None;
        let cross_host_res = client.request_raw_with_roots(
            "other.example.com:4433",
            &ca_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots.clone(),
            Some(fallback_roots.clone()),
        );
        assert!(
            matches!(cross_host_res, Ok((200, _))),
            "expected fallback CA roots to succeed for cross-host API, got {cross_host_res:?}"
        );
        assert_eq!(learned, None);

        let (self_addr, _self_guard) = spawn_https_server(
            self_der,
            PrivatePkcs8KeyDer::from(self_signed.signing_key.serialize_der()),
        );
        let self_urls = vec![format!("https://{self_addr}")];

        // 4. Untrusted self-signed cert with mismatched pin -> fails with tls_error preserving CA detail
        let mut learned = None;
        let self_bad = client.request_raw_with_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots.clone(),
            Some(fallback_roots.clone()),
        );
        match self_bad {
            Err(HttpCallError::Other(err)) => {
                assert_eq!(err.code, "tls_error");
                assert!(
                    err.message.contains("server certificate fingerprint mismatch"),
                    "unexpected error message: {}",
                    err.message
                );
                assert!(
                    err.message.contains("(CA:"),
                    "expected preserved CA detail in error message: {}",
                    err.message
                );
            }
            other => panic!("expected tls_error, got {other:?}"),
        }
        assert_eq!(learned, None);

        // 5. Matching self-signed cert with pinned fp -> succeeds via pin fallback
        let mut learned = None;
        let self_ok = client.request_raw_with_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(self_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots,
            Some(fallback_roots),
        );
        assert!(
            matches!(self_ok, Ok((200, _))),
            "expected matching self-signed HTTPS request to succeed via pin fallback, got {self_ok:?}"
        );
        assert_eq!(learned, None);
    }
}
