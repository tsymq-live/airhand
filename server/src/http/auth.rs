use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header::{ACCEPT_LANGUAGE, HeaderValue, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::auth::{
    EMAIL_CODE_COOLDOWN_SECS, EMAIL_CODE_TTL_SECS, EmailRateLimitError, LoginChallenge, OAuthMode,
    OAuthPending, PollTicketResult, TICKET_TTL, TicketUser, generate_email_code,
    generate_pkce_verifier, mask_email, normalize_email, random_hex, validate_email,
};
use crate::mailer::{self, EmailPurpose};
use crate::oauth::{self, OAuthProvider};
use crate::settings::RegistrationMode;

use super::{
    ApiError, AuthSource, AuthUser, ClientCtx, HttpState, clear_oauth_state_cookie_header,
    clear_session_cookie_header, extract_oauth_state_cookie, extract_session_token,
    set_oauth_state_cookie_header, set_session_cookie_header, verify_cookie_csrf_headers,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OAuthStatus {
    google: bool,
    github: bool,
    wechat: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EmailStatus {
    configured: bool,
    verify_on_register: bool,
    verify_on_login: bool,
    password_reset_enabled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    ok: bool,
    version: &'static str,
    signal_version: u16,
    server_mode: crate::nodes::ServerMode,
    needs_setup: bool,
    registration_mode: RegistrationMode,
    file_limit_bytes: Option<u64>,
    guest_file_limit_bytes: Option<u64>,
    guest_relay_kbps: u64,
    public_api_url: Option<String>,
    oauth: OAuthStatus,
    email: EmailStatus,
}

pub async fn health(State(state): State<HttpState>) -> Result<Json<HealthResponse>, ApiError> {
    let needs_setup = state.store.needs_setup().await?;
    let snap = state.settings.snapshot();
    let email_configured = snap.smtp.is_configured();
    Ok(Json(HealthResponse {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
        signal_version: airhand_proto::SIGNAL_VERSION,
        server_mode: state.broker.mode(),
        needs_setup,
        registration_mode: snap.registration_mode,
        file_limit_bytes: snap.file_limit_bytes,
        guest_file_limit_bytes: snap.guest_file_limit_bytes,
        guest_relay_kbps: snap.guest_relay_kbps,
        public_api_url: snap.public_api_url,
        oauth: OAuthStatus {
            google: snap.oauth_google.is_configured(),
            github: snap.oauth_github.is_configured(),
            wechat: snap.oauth_wechat.is_configured(),
        },
        email: EmailStatus {
            configured: email_configured,
            verify_on_register: snap.email_verify_register,
            verify_on_login: snap.email_verify_login,
            password_reset_enabled: email_configured,
        },
    }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupStatusResponse {
    needs_setup: bool,
}

pub async fn setup_status(
    State(state): State<HttpState>,
) -> Result<Json<SetupStatusResponse>, ApiError> {
    Ok(Json(SetupStatusResponse {
        needs_setup: state.store.needs_setup().await?,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupRequest {
    username: String,
    password: String,
    display_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthSessionResponse {
    user: crate::store::UserRecord,
    session_token: String,
    session: crate::store::UserSessionView,
    subscription: crate::subscriptions::AccountSubscription,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoginEmailChallengeResponse {
    requires_email_verification: bool,
    challenge_token: String,
    masked_email: String,
    needs_email_binding: bool,
    expires_in_secs: i64,
    cooldown_secs: u64,
}

pub async fn complete_setup(
    State(state): State<HttpState>,
    ctx: ClientCtx,
    Json(req): Json<SetupRequest>,
) -> Result<Response, ApiError> {
    if state.auth_limiter.is_limited(ctx.ip) {
        return Err(ApiError::too_many_requests(
            "rate_limited",
            "too many failed attempts, please try again later",
        ));
    }

    let user = match state
        .store
        .complete_setup(req.username, req.password, req.display_name)
        .await
    {
        Ok(u) => u,
        Err(e) => {
            if !matches!(e, crate::store::StoreError::Internal(_)) {
                state.auth_limiter.record_failure(ctx.ip);
            }
            return Err(e.into());
        }
    };
    state.auth_limiter.reset(ctx.ip);

    let (token, session) = state
        .store
        .create_session(&user.id, "web", "Setup Wizard", &ctx.ip.to_string())
        .await?;
    let _ = state
        .store
        .write_audit(
            Some(user.id.clone()),
            user.username.clone(),
            "setup_admin".into(),
            user.id.clone(),
            ctx.ip.to_string(),
            "initial administrator created via setup wizard".into(),
        )
        .await;

    let active_sessions = state.broker.active_session_count_for_user(&user.id);
    let subscription = state
        .store
        .get_user_subscription_summary(&user.id, active_sessions)
        .await?;
    let cookie = set_session_cookie_header(&token, ctx.https);
    let body = Json(AuthSessionResponse {
        user,
        session_token: token,
        session,
        subscription,
    });
    Ok((StatusCode::CREATED, [(SET_COOKIE, cookie)], body).into_response())
}

fn detect_lang(explicit: Option<&str>, headers: &HeaderMap) -> Option<String> {
    if let Some(l) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(l.to_string());
    }
    headers
        .get(ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn rate_limit_error_to_api(err: EmailRateLimitError) -> ApiError {
    match err {
        EmailRateLimitError::Cooldown(rem) => ApiError::too_many_requests(
            "email_cooldown",
            format!("please wait {rem} seconds before requesting another verification code"),
        ),
        EmailRateLimitError::IpLimited => ApiError::too_many_requests(
            "rate_limited",
            "too many verification emails requested, please try again later",
        ),
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_code_email_and_record(
    state: &HttpState,
    smtp: &crate::settings::SmtpConfig,
    purpose: EmailPurpose,
    email_norm: &str,
    user_id: Option<String>,
    username: String,
    ip: &str,
    lang: Option<&str>,
) -> Result<(), ApiError> {
    let code = generate_email_code();
    state
        .store
        .create_email_code(
            purpose.as_str(),
            email_norm,
            user_id.clone(),
            &code,
            ip,
            EMAIL_CODE_TTL_SECS,
        )
        .await?;
    let ttl_mins = (EMAIL_CODE_TTL_SECS / 60).max(1) as u64;
    let (subject, text_body, html_body) = mailer::build_code_email(purpose, &code, ttl_mins, lang);
    if let Err(boxed) = mailer::send_and_log(
        &state.store,
        smtp,
        mailer::EmailDispatch {
            purpose,
            to_email: email_norm,
            subject: &subject,
            text_body: &text_body,
            html_body: &html_body,
            user_id,
            username,
            ip: ip.to_string(),
        },
    )
    .await
    {
        let (_log, err) = *boxed;
        state
            .email_limiter
            .release_email_cooldown(purpose.as_str(), email_norm);
        warn!(
            purpose = purpose.as_str(),
            to = email_norm,
            "failed to send verification email: {err:#}"
        );
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "email_send_failed",
            "failed to send verification email",
        ));
    }
    Ok(())
}

async fn issue_user_session_response(
    state: &HttpState,
    ctx: &ClientCtx,
    user: crate::store::UserRecord,
    client_type: &str,
    client_name: &str,
    ticket_id: Option<String>,
    status: StatusCode,
) -> Result<Response, ApiError> {
    if let Some(tid) = ticket_id {
        let desktop_name = state
            .tickets
            .pending_client_name(&tid)
            .unwrap_or_else(|| "Airhand Plus Desktop".into());
        let (desktop_token, desktop_session) = state
            .store
            .create_session(&user.id, "desktop", &desktop_name, &ctx.ip.to_string())
            .await?;
        let approved = state.tickets.approve(
            &tid,
            desktop_token,
            TicketUser {
                id: user.id.clone(),
                username: user.username.clone(),
                display_name: user.display_name.clone(),
                role: user.role.clone(),
            },
        );
        if !approved {
            let _ = state
                .store
                .revoke_session(&user.id, &desktop_session.id)
                .await;
            return Err(ApiError::bad_request(
                "invalid_ticket",
                "login ticket expired before completion",
            ));
        }
    }

    let (token, session) = state
        .store
        .create_session(&user.id, client_type, client_name, &ctx.ip.to_string())
        .await?;

    let active_sessions = state.broker.active_session_count_for_user(&user.id);
    let subscription = state
        .store
        .get_user_subscription_summary(&user.id, active_sessions)
        .await?;
    let cookie = set_session_cookie_header(&token, ctx.https);
    let body = Json(AuthSessionResponse {
        user,
        session_token: token,
        session,
        subscription,
    });
    Ok((status, [(SET_COOKIE, cookie)], body).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisterRequest {
    username: String,
    password: String,
    display_name: Option<String>,
    invite_code: Option<String>,
    email: Option<String>,
    email_code: Option<String>,
    client_type: Option<String>,
    client_name: Option<String>,
    ticket_id: Option<String>,
}

pub async fn register(
    State(state): State<HttpState>,
    ctx: ClientCtx,
    Json(req): Json<RegisterRequest>,
) -> Result<Response, ApiError> {
    if state.auth_limiter.is_limited(ctx.ip) {
        return Err(ApiError::too_many_requests(
            "rate_limited",
            "too many failed attempts, please try again later",
        ));
    }

    let ticket_id = req
        .ticket_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(tid) = &ticket_id
        && !state.tickets.is_pending(tid)
    {
        return Err(ApiError::bad_request(
            "invalid_ticket",
            "login ticket is invalid or expired",
        ));
    }

    let user = match state
        .store
        .register_password_user(
            req.username,
            req.password,
            req.display_name,
            req.invite_code,
            req.email,
            req.email_code,
        )
        .await
    {
        Ok(u) => u,
        Err(e) => {
            if !matches!(e, crate::store::StoreError::Internal(_)) {
                state.auth_limiter.record_failure(ctx.ip);
            }
            return Err(e.into());
        }
    };
    state.auth_limiter.reset(ctx.ip);

    let client_type = req
        .client_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("web");
    let client_name = req
        .client_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Web Browser");

    issue_user_session_response(
        &state,
        &ctx,
        user,
        client_type,
        client_name,
        ticket_id,
        StatusCode::CREATED,
    )
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    username: String,
    password: String,
    client_type: Option<String>,
    client_name: Option<String>,
    ticket_id: Option<String>,
    lang: Option<String>,
}

pub async fn login(
    State(state): State<HttpState>,
    ctx: ClientCtx,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    if state.auth_limiter.is_limited_for(ctx.ip, &req.username) {
        return Err(ApiError::too_many_requests(
            "rate_limited",
            "too many failed login attempts, please try again later",
        ));
    }

    let ticket_id = req
        .ticket_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(tid) = &ticket_id
        && !state.tickets.is_pending(tid)
    {
        return Err(ApiError::bad_request(
            "invalid_ticket",
            "login ticket is invalid or expired",
        ));
    }

    let login_id = req.username.clone();
    let mut user = match state
        .store
        .authenticate_password(req.username, req.password, false)
        .await
    {
        Ok(u) => u,
        Err(e) => {
            if !matches!(e, crate::store::StoreError::Internal(_)) {
                state.auth_limiter.record_failure_for(ctx.ip, &login_id);
            }
            return Err(e.into());
        }
    };
    state.auth_limiter.reset_for(ctx.ip, &login_id);

    let client_type = req
        .client_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("web");
    let client_name = req
        .client_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Web Browser");

    let snap = state.settings.snapshot();
    if !snap.email_verify_login || (user.email.trim().is_empty() && user.role == "admin") {
        let ts = state.store.touch_user_last_login(&user.id).await?;
        user.last_login_at = Some(ts);
        return issue_user_session_response(
            &state,
            &ctx,
            user,
            client_type,
            client_name,
            ticket_id,
            StatusCode::OK,
        )
        .await;
    }

    if !snap.smtp.is_configured() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "smtp_not_configured",
            "outgoing email (SMTP) is not configured on this server",
        ));
    }

    let needs_email_binding = user.email.trim().is_empty();
    let email_norm = if needs_email_binding {
        String::new()
    } else {
        normalize_email(&user.email)
    };
    let masked_email = if needs_email_binding {
        String::new()
    } else {
        mask_email(&email_norm)
    };

    let challenge_token = state.login_challenges.create(LoginChallenge {
        user_id: user.id.clone(),
        username: user.username.clone(),
        email: email_norm.clone(),
        pending_email: None,
        needs_email_binding,
        client_type: client_type.to_string(),
        client_name: client_name.to_string(),
        ticket_id,
        created_at: std::time::Instant::now(),
    });

    let mut cooldown_secs = 0u64;
    if !needs_email_binding {
        match state
            .email_limiter
            .check_and_reserve(ctx.ip, "login", &email_norm)
        {
            Ok(()) => {
                let lang = detect_lang(req.lang.as_deref(), &headers);
                if let Err(err) = send_code_email_and_record(
                    &state,
                    &snap.smtp,
                    EmailPurpose::Login,
                    &email_norm,
                    Some(user.id),
                    user.username,
                    &ctx.ip.to_string(),
                    lang.as_deref(),
                )
                .await
                {
                    state.login_challenges.take(&challenge_token);
                    return Err(err);
                }
                cooldown_secs = EMAIL_CODE_COOLDOWN_SECS;
            }
            Err(EmailRateLimitError::Cooldown(rem)) => {
                cooldown_secs = rem;
            }
            Err(EmailRateLimitError::IpLimited) => {
                state.login_challenges.take(&challenge_token);
                return Err(rate_limit_error_to_api(EmailRateLimitError::IpLimited));
            }
        }
    }

    Ok(Json(LoginEmailChallengeResponse {
        requires_email_verification: true,
        challenge_token,
        masked_email,
        needs_email_binding,
        expires_in_secs: EMAIL_CODE_TTL_SECS,
        cooldown_secs,
    })
    .into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendEmailCodeRequest {
    purpose: String,
    email: Option<String>,
    challenge_token: Option<String>,
    lang: Option<String>,
}

fn parse_valid_email(raw: Option<&str>) -> Result<String, ApiError> {
    let raw = raw.map(str::trim).unwrap_or("");
    if raw.is_empty() {
        return Err(ApiError::bad_request(
            "email_required",
            "email address is required",
        ));
    }
    validate_email(raw).map_err(|m| ApiError::bad_request("invalid_email", m))?;
    Ok(normalize_email(raw))
}

async fn ensure_email_available(
    state: &HttpState,
    email_norm: &str,
    exclude_user_id: Option<&str>,
) -> Result<(), ApiError> {
    if state.store.email_exists(email_norm, exclude_user_id).await? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "email_taken",
            "email address is already registered",
        ));
    }
    Ok(())
}

fn email_code_ok_json() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "ok": true,
        "expiresInSecs": EMAIL_CODE_TTL_SECS,
        "cooldownSecs": EMAIL_CODE_COOLDOWN_SECS,
    }))
}

pub async fn send_email_code(
    State(state): State<HttpState>,
    ctx: ClientCtx,
    headers: HeaderMap,
    Json(req): Json<SendEmailCodeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let snap = state.settings.snapshot();
    if !snap.smtp.is_configured() {
        return Err(ApiError::bad_request(
            "smtp_not_configured",
            "outgoing email (SMTP) is not configured on this server",
        ));
    }

    let purpose = EmailPurpose::parse(&req.purpose).ok_or_else(|| {
        ApiError::bad_request(
            "invalid_purpose",
            "purpose must be register, login, or reset_password",
        )
    })?;
    let lang = detect_lang(req.lang.as_deref(), &headers);
    let ip_str = ctx.ip.to_string();

    match purpose {
        EmailPurpose::Register => {
            if snap.registration_mode == RegistrationMode::AdminOnly {
                return Err(ApiError::forbidden(
                    "registration_disabled",
                    "public registration is disabled on this server",
                ));
            }
            let email_norm = parse_valid_email(req.email.as_deref())?;
            ensure_email_available(&state, &email_norm, None).await?;
            state
                .email_limiter
                .check_and_reserve(ctx.ip, purpose.as_str(), &email_norm)
                .map_err(rate_limit_error_to_api)?;
            send_code_email_and_record(
                &state,
                &snap.smtp,
                purpose,
                &email_norm,
                None,
                String::new(),
                &ip_str,
                lang.as_deref(),
            )
            .await?;
        }
        EmailPurpose::ResetPassword => {
            let email_norm = parse_valid_email(req.email.as_deref())?;
            state
                .email_limiter
                .check_and_reserve(ctx.ip, purpose.as_str(), &email_norm)
                .map_err(rate_limit_error_to_api)?;

            if let Ok(Some(user)) = state.store.find_user_by_email(&email_norm).await
                && !user.disabled
                && user.email_verified
            {
                send_code_email_and_record(
                    &state,
                    &snap.smtp,
                    purpose,
                    &email_norm,
                    Some(user.id),
                    user.username,
                    &ip_str,
                    lang.as_deref(),
                )
                .await?;
            }
        }
        EmailPurpose::Login => {
            let ct = req
                .challenge_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "invalid_login_challenge",
                        "login challenge token is required",
                    )
                })?;
            let challenge = state.login_challenges.get(ct).ok_or_else(|| {
                ApiError::bad_request(
                    "invalid_login_challenge",
                    "login verification challenge is invalid or expired",
                )
            })?;

            let target_email = if challenge.needs_email_binding {
                let norm = parse_valid_email(req.email.as_deref())?;
                ensure_email_available(&state, &norm, Some(&challenge.user_id)).await?;
                state.login_challenges.set_pending_email(ct, norm.clone());
                norm
            } else {
                challenge.email
            };

            state
                .email_limiter
                .check_and_reserve(ctx.ip, purpose.as_str(), &target_email)
                .map_err(rate_limit_error_to_api)?;
            send_code_email_and_record(
                &state,
                &snap.smtp,
                purpose,
                &target_email,
                Some(challenge.user_id),
                challenge.username,
                &ip_str,
                lang.as_deref(),
            )
            .await?;
        }
        EmailPurpose::VerifyEmail | EmailPurpose::Test | EmailPurpose::TicketNotify => {
            return Err(ApiError::bad_request(
                "invalid_purpose",
                "purpose must be register, login, or reset_password",
            ));
        }
    }

    Ok(email_code_ok_json())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyLoginEmailRequest {
    challenge_token: String,
    code: String,
    email: Option<String>,
}

pub async fn verify_login_email(
    State(state): State<HttpState>,
    ctx: ClientCtx,
    Json(req): Json<VerifyLoginEmailRequest>,
) -> Result<Response, ApiError> {
    if state.auth_limiter.is_limited(ctx.ip) {
        return Err(ApiError::too_many_requests(
            "rate_limited",
            "too many failed attempts, please try again later",
        ));
    }

    let ct = req.challenge_token.trim();
    let challenge = state.login_challenges.get(ct).ok_or_else(|| {
        ApiError::bad_request(
            "invalid_login_challenge",
            "login verification challenge is invalid or expired",
        )
    })?;

    let target_email = if challenge.needs_email_binding {
        parse_valid_email(
            req.email
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or(challenge.pending_email.as_deref()),
        )?
    } else {
        challenge.email.clone()
    };

    let code_id = match state
        .store
        .verify_email_code_step("login", &target_email, &req.code, Some(&challenge.user_id))
        .await
    {
        Ok(id) => id,
        Err(e) => {
            if !matches!(e, crate::store::StoreError::Internal(_)) {
                state.auth_limiter.record_failure(ctx.ip);
            }
            return Err(e.into());
        }
    };

    let bind_email = challenge.needs_email_binding.then_some(target_email);
    let user = state
        .store
        .complete_login_email_verification(&code_id, &challenge.user_id, bind_email)
        .await?;

    state.login_challenges.take(ct);
    state.auth_limiter.reset(ctx.ip);

    issue_user_session_response(
        &state,
        &ctx,
        user,
        &challenge.client_type,
        &challenge.client_name,
        challenge.ticket_id,
        StatusCode::OK,
    )
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmPasswordResetRequest {
    email: String,
    code: String,
    new_password: String,
}

pub async fn confirm_password_reset(
    State(state): State<HttpState>,
    ctx: ClientCtx,
    Json(req): Json<ConfirmPasswordResetRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if state.auth_limiter.is_limited_for(ctx.ip, &req.email) {
        return Err(ApiError::too_many_requests(
            "rate_limited",
            "too many failed attempts, please try again later",
        ));
    }

    let reset_email = req.email.clone();
    let user = match state
        .store
        .confirm_password_reset_by_email(req.email, req.code, req.new_password)
        .await
    {
        Ok(u) => u,
        Err(e) => {
            if !matches!(e, crate::store::StoreError::Internal(_)) {
                state.auth_limiter.record_failure_for(ctx.ip, &reset_email);
            }
            return Err(e.into());
        }
    };

    state.auth_limiter.reset_for(ctx.ip, &reset_email);
    state.broker.disconnect_user(&user.id);
    state.broker.kick_user_sessions(&user.id);

    let _ = state
        .store
        .write_audit(
            Some(user.id.clone()),
            user.username.clone(),
            "password_reset_email".into(),
            user.id,
            ctx.ip.to_string(),
            format!("password reset via verified email {}", user.email),
        )
        .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn logout(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    ctx: ClientCtx,
) -> Result<Response, ApiError> {
    state
        .store
        .revoke_session(&user.user_id, &user.session_id)
        .await?;
    state
        .broker
        .disconnect_user_session(&user.user_id, &user.session_id);
    let cookie = clear_session_cookie_header(ctx.https);
    Ok((
        [(SET_COOKIE, cookie)],
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response())
}

pub async fn me(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let record = state.store.get_user(&user.user_id).await?;
    let active_sessions = state.broker.active_session_count_for_user(&user.user_id);
    let subscription = state
        .store
        .get_user_subscription_summary(&user.user_id, active_sessions)
        .await?;
    Ok(Json(serde_json::json!({
        "user": record,
        "subscription": subscription,
    })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CreateTicketRequest {
    client_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateTicketResponse {
    ticket_id: String,
    poll_secret: String,
    expires_in_secs: u64,
}

pub async fn create_ticket(
    State(state): State<HttpState>,
    body: Option<Json<CreateTicketRequest>>,
) -> Result<Response, ApiError> {
    let client_name = body
        .and_then(|Json(b)| b.client_name)
        .unwrap_or_else(|| "Airhand Plus Desktop".into())
        .trim()
        .chars()
        .take(64)
        .collect::<String>();
    let (ticket_id, poll_secret) = state.tickets.create(client_name);
    Ok((
        StatusCode::CREATED,
        Json(CreateTicketResponse {
            ticket_id,
            poll_secret,
            expires_in_secs: TICKET_TTL.as_secs(),
        }),
    )
        .into_response())
}

pub async fn poll_ticket(
    State(state): State<HttpState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let secret = headers
        .get("x-poll-secret")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::unauthorized("missing_poll_secret", "missing pollSecret"))?;

    match state.tickets.poll(&id, secret) {
        PollTicketResult::NotFound => Err(ApiError::not_found(
            "ticket_not_found",
            "login ticket not found or expired",
        )),
        PollTicketResult::Unauthorized => Err(ApiError::unauthorized(
            "invalid_poll_secret",
            "invalid poll secret",
        )),
        PollTicketResult::Pending => Ok(Json(serde_json::json!({ "status": "pending" }))),
        PollTicketResult::Approved { token, user } => {
            let active_sessions = state.broker.active_session_count_for_user(&user.id);
            let subscription = state
                .store
                .get_user_subscription_summary(&user.id, active_sessions)
                .await
                .ok();
            Ok(Json(serde_json::json!({
                "status": "approved",
                "token": token,
                "user": user,
                "subscription": subscription,
            })))
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ApproveTicketRequest {
    client_name: Option<String>,
}

pub async fn approve_ticket(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
    body: Option<Json<ApproveTicketRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let pending_name = state.tickets.pending_client_name(&id);
    if !state.tickets.is_pending(&id) {
        return Err(ApiError::not_found(
            "ticket_not_found",
            "login ticket not found or expired",
        ));
    }
    let client_name = body
        .and_then(|Json(b)| b.client_name)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or(pending_name)
        .unwrap_or_else(|| "Airhand Plus Desktop".into());
    let (token, session) = state
        .store
        .create_session(&user.user_id, "desktop", &client_name, &ctx.ip.to_string())
        .await?;
    let approved = state.tickets.approve(
        &id,
        token,
        TicketUser {
            id: user.user_id.clone(),
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            role: user.role.clone(),
        },
    );
    if !approved {
        let _ = state.store.revoke_session(&user.user_id, &session.id).await;
        return Err(ApiError::not_found(
            "ticket_not_found",
            "login ticket expired before approval",
        ));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OAuthStartQuery {
    mode: Option<String>,
    ticket_id: Option<String>,
    invite_code: Option<String>,
    redirect: Option<String>,
    format: Option<String>,
}

fn validate_safe_redirect(redirect: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(raw) = redirect
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if !raw.starts_with('/')
        || raw.starts_with("//")
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
    {
        return Err(ApiError::bad_request(
            "invalid_redirect",
            "redirect must be a relative path starting with '/'",
        ));
    }
    Ok(Some(raw))
}

fn is_safe_host_header(host: &str) -> bool {
    !host.is_empty()
        && !host
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '\\' | '@' | '?' | '#' | '<' | '>'))
}

fn oauth_callback_uri(
    snap: &crate::settings::Settings,
    ctx: &ClientCtx,
    provider: OAuthProvider,
) -> Result<String, ApiError> {
    if let Some(base) = snap
        .public_api_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(format!(
            "{}/api/auth/oauth/{}/callback",
            base.trim_end_matches('/'),
            provider.as_str()
        ));
    }
    let host = ctx.host.as_deref().unwrap_or("").trim();
    if !is_safe_host_header(host) {
        return Err(ApiError::bad_request(
            "missing_api_url",
            "cannot infer OAuth callback URL; configure publicApiUrl or send a valid Host header",
        ));
    }
    let scheme = if ctx.https { "https" } else { "http" };
    Ok(format!(
        "{scheme}://{host}/api/auth/oauth/{}/callback",
        provider.as_str()
    ))
}

pub async fn oauth_start(
    State(state): State<HttpState>,
    method: Method,
    Path(provider_raw): Path<String>,
    Query(q): Query<OAuthStartQuery>,
    ctx: ClientCtx,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let provider = OAuthProvider::parse(&provider_raw)
        .ok_or_else(|| ApiError::not_found("unknown_oauth_provider", "unknown OAuth provider"))?;

    let snap = state.settings.snapshot();
    let cfg = provider.config(&snap);
    if !cfg.is_configured() {
        return Err(ApiError::bad_request(
            "oauth_disabled",
            format!("{} OAuth is not enabled on this server", provider.as_str()),
        ));
    }

    let mode = match q.mode.as_deref().map(str::trim) {
        None | Some("") | Some("login") => OAuthMode::Login,
        Some("link") => {
            let (tok, source) = extract_session_token(&headers).ok_or_else(|| {
                ApiError::unauthorized("unauthorized", "sign in required to link OAuth provider")
            })?;
            let user = state.store.verify_user_token(&tok).await?.ok_or_else(|| {
                ApiError::unauthorized("unauthorized", "invalid or expired session")
            })?;
            if source == AuthSource::Cookie {
                if method != Method::POST {
                    return Err(ApiError::forbidden(
                        "csrf_failed",
                        "cookie-authenticated OAuth account linking requires POST",
                    ));
                }
                verify_cookie_csrf_headers(&headers, &ctx)?;
            }
            OAuthMode::Link {
                user_id: user.user_id,
            }
        }
        Some(_) => {
            return Err(ApiError::bad_request(
                "invalid_oauth_mode",
                "mode must be 'login' or 'link'",
            ));
        }
    };

    let ticket_id = q
        .ticket_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if matches!(mode, OAuthMode::Link { .. }) && ticket_id.is_some() {
        return Err(ApiError::bad_request(
            "invalid_oauth_mode",
            "ticketId cannot be combined with mode=link",
        ));
    }
    if let Some(tid) = &ticket_id
        && !state.tickets.is_pending(tid)
    {
        return Err(ApiError::bad_request(
            "invalid_ticket",
            "login ticket is invalid or expired",
        ));
    }

    let redirect = validate_safe_redirect(q.redirect)?;
    let redirect_uri = oauth_callback_uri(&snap, &ctx, provider)?;
    let invite_code = q
        .invite_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let pkce_verifier = generate_pkce_verifier();
    let pkce_challenge = oauth::pkce_challenge_s256(&pkce_verifier);
    let cookie_nonce = random_hex(32);

    let oauth_state = state.oauth_states.insert(OAuthPending {
        provider,
        mode,
        ticket_id,
        invite_code,
        redirect,
        redirect_uri: redirect_uri.clone(),
        pkce_verifier,
        cookie_nonce: cookie_nonce.clone(),
        created_at: std::time::Instant::now(),
    });

    let authorize_url =
        oauth::authorization_url(provider, cfg, &redirect_uri, &oauth_state, &pkce_challenge)
            .map_err(|e| ApiError::bad_request("oauth_config_error", e.to_string()))?;
    let state_cookie = set_oauth_state_cookie_header(&cookie_nonce, ctx.https);

    if q.format.as_deref() == Some("json") {
        let mut resp = Json(serde_json::json!({
            "authorizeUrl": authorize_url,
            "state": oauth_state,
            "redirectUri": redirect_uri,
        }))
        .into_response();
        resp.headers_mut().append(SET_COOKIE, state_cookie);
        return Ok(resp);
    }

    let loc = HeaderValue::from_str(&authorize_url)
        .map_err(|_| ApiError::bad_request("invalid_redirect", "invalid OAuth redirect URL"))?;
    Ok((
        StatusCode::FOUND,
        [(SET_COOKIE, state_cookie), (LOCATION, loc)],
    )
        .into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OAuthCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

fn with_clear_oauth_cookie(https: bool, mut resp: Response) -> Response {
    resp.headers_mut()
        .append(SET_COOKIE, clear_oauth_state_cookie_header(https));
    resp
}

pub async fn oauth_callback(
    State(state): State<HttpState>,
    Path(provider_raw): Path<String>,
    Query(q): Query<OAuthCallbackQuery>,
    ctx: ClientCtx,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let provider = OAuthProvider::parse(&provider_raw)
        .ok_or_else(|| ApiError::not_found("unknown_oauth_provider", "unknown OAuth provider"))?;

    if let Some(err) = q.error.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let desc = q.error_description.as_deref().unwrap_or(err);
        return Ok(with_clear_oauth_cookie(
            ctx.https,
            ApiError::bad_request(
                "oauth_provider_error",
                format!("OAuth authorization failed: {desc}"),
            )
            .into_response(),
        ));
    }

    let state_param = q
        .state
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("invalid_oauth_state", "missing OAuth state"))?;
    let code = q
        .code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("missing_oauth_code", "missing OAuth code"))?;

    let state_cookie = extract_oauth_state_cookie(&headers);
    let Some(pending) = state
        .oauth_states
        .take(state_param)
        .filter(|p| p.provider == provider)
    else {
        return Ok(with_clear_oauth_cookie(
            ctx.https,
            ApiError::bad_request("invalid_oauth_state", "OAuth state is invalid or expired")
                .into_response(),
        ));
    };

    if !state_cookie
        .as_deref()
        .is_some_and(|c| crate::auth::ct_eq(c.as_bytes(), pending.cookie_nonce.as_bytes()))
    {
        return Ok(with_clear_oauth_cookie(
            ctx.https,
            ApiError::bad_request(
                "invalid_oauth_state",
                "OAuth browser state cookie is missing or invalid",
            )
            .into_response(),
        ));
    }

    let snap = state.settings.snapshot();
    let cfg = provider.config(&snap);
    if !cfg.is_configured() {
        return Ok(with_clear_oauth_cookie(
            ctx.https,
            ApiError::bad_request("oauth_disabled", "OAuth provider is no longer enabled")
                .into_response(),
        ));
    }

    let profile = match oauth::exchange_code(
        &state.http_client,
        provider,
        cfg,
        &pending.redirect_uri,
        code,
        &pending.pkce_verifier,
    )
    .await
    {
        Ok(p) => p,
        Err(e) => {
            warn!(
                "OAuth code exchange failed for {}: {e:#}",
                provider.as_str()
            );
            return Ok(with_clear_oauth_cookie(
                ctx.https,
                ApiError::new(
                    StatusCode::BAD_GATEWAY,
                    "oauth_exchange_failed",
                    "failed to verify authorization code with OAuth provider",
                )
                .into_response(),
            ));
        }
    };

    match pending.mode {
        OAuthMode::Link { user_id } => {
            state.store.link_oauth_identity(&user_id, profile).await?;
            if let Some(redir) = pending.redirect {
                let loc = HeaderValue::from_str(&redir).map_err(|_| {
                    ApiError::bad_request("invalid_redirect", "invalid redirect path")
                })?;
                return Ok(with_clear_oauth_cookie(
                    ctx.https,
                    (StatusCode::FOUND, [(LOCATION, loc)]).into_response(),
                ));
            }
            Ok(with_clear_oauth_cookie(
                ctx.https,
                Html(oauth_done_html(
                    "Account Linked",
                    "Your third-party identity has been linked. You can return to Airhand Plus.",
                ))
                .into_response(),
            ))
        }
        OAuthMode::Login => {
            let user = match state.store.find_oauth_user(&profile).await? {
                Some(u) => u,
                None => {
                    state
                        .store
                        .register_oauth_user(profile, pending.invite_code)
                        .await?
                }
            };

            let (token, _session) = state
                .store
                .create_session(&user.id, "web", "Web Browser (OAuth)", &ctx.ip.to_string())
                .await?;
            let cookie = set_session_cookie_header(&token, ctx.https);

            if let Some(tid) = pending.ticket_id {
                let encoded_tid: String =
                    url::form_urlencoded::byte_serialize(tid.as_bytes()).collect();
                let consent_path = format!("/manage/login?ticketId={encoded_tid}");
                let loc = HeaderValue::from_str(&consent_path).map_err(|_| {
                    ApiError::bad_request("invalid_redirect", "invalid redirect path")
                })?;
                return Ok(with_clear_oauth_cookie(
                    ctx.https,
                    (StatusCode::FOUND, [(SET_COOKIE, cookie), (LOCATION, loc)]).into_response(),
                ));
            }

            if let Some(redir) = pending.redirect {
                let loc = HeaderValue::from_str(&redir).map_err(|_| {
                    ApiError::bad_request("invalid_redirect", "invalid redirect path")
                })?;
                return Ok(with_clear_oauth_cookie(
                    ctx.https,
                    (StatusCode::FOUND, [(SET_COOKIE, cookie), (LOCATION, loc)]).into_response(),
                ));
            }
            Ok(with_clear_oauth_cookie(
                ctx.https,
                (
                    [(SET_COOKIE, cookie)],
                    Html(oauth_done_html(
                        "Sign-in Complete",
                        "You are now signed in to Airhand Plus.",
                    )),
                )
                    .into_response(),
            ))
        }
    }
}

fn oauth_done_html(title: &str, body: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; max-width: 480px; margin: 72px auto; padding: 0 20px; color: #1f2328; background: #f6f8fa; }}
  .card {{ background: #fff; border: 1px solid #d0d7de; border-radius: 12px; padding: 28px; text-align: center; }}
  h1 {{ margin-top: 0; font-size: 1.3rem; color: #1a7f37; }}
  p {{ color: #57606a; line-height: 1.6; }}
</style>
</head>
<body>
  <div class="card">
    <h1>{title}</h1>
    <p>{body}</p>
  </div>
</body>
</html>"#
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProfileRequest {
    display_name: Option<String>,
    email: Option<String>,
}

pub async fn update_profile(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Json(req): Json<UpdateProfileRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let updated = state
        .store
        .update_profile(&user.user_id, req.display_name, req.email)
        .await?;
    Ok(Json(serde_json::json!({ "user": updated })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccountSendEmailCodeRequest {
    email: Option<String>,
    lang: Option<String>,
}

pub async fn account_send_email_code(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    ctx: ClientCtx,
    headers: HeaderMap,
    body: Option<Json<AccountSendEmailCodeRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let snap = state.settings.snapshot();
    if !snap.smtp.is_configured() {
        return Err(ApiError::bad_request(
            "smtp_not_configured",
            "outgoing email (SMTP) is not configured on this server",
        ));
    }

    let record = state
        .store
        .get_user(&user.user_id)
        .await?
        .ok_or_else(|| ApiError::not_found("user_not_found", "user not found"))?;
    let email_norm = parse_valid_email(
        req.email
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(Some(record.email.as_str())),
    )?;
    ensure_email_available(&state, &email_norm, Some(&user.user_id)).await?;

    state
        .email_limiter
        .check_and_reserve(ctx.ip, EmailPurpose::VerifyEmail.as_str(), &email_norm)
        .map_err(rate_limit_error_to_api)?;

    let lang = detect_lang(req.lang.as_deref(), &headers);
    send_code_email_and_record(
        &state,
        &snap.smtp,
        EmailPurpose::VerifyEmail,
        &email_norm,
        Some(user.user_id),
        user.username,
        &ctx.ip.to_string(),
        lang.as_deref(),
    )
    .await?;

    Ok(email_code_ok_json())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountVerifyEmailRequest {
    email: Option<String>,
    code: String,
}

pub async fn account_verify_email(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Json(req): Json<AccountVerifyEmailRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let record = state
        .store
        .get_user(&user.user_id)
        .await?
        .ok_or_else(|| ApiError::not_found("user_not_found", "user not found"))?;
    let email_norm = parse_valid_email(
        req.email
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(Some(record.email.as_str())),
    )?;

    let code_id = state
        .store
        .verify_email_code_step(
            EmailPurpose::VerifyEmail.as_str(),
            &email_norm,
            &req.code,
            Some(&user.user_id),
        )
        .await?;
    let updated = state
        .store
        .complete_account_email_verification(&code_id, &user.user_id, &email_norm)
        .await?;
    Ok(Json(serde_json::json!({ "user": updated })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangePasswordRequest {
    current_password: Option<String>,
    new_password: String,
}

pub async fn change_password(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    ctx: ClientCtx,
    Json(req): Json<ChangePasswordRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if state.auth_limiter.is_limited_for(ctx.ip, &user.user_id) {
        return Err(ApiError::too_many_requests(
            "rate_limited",
            "too many failed attempts, please try again later",
        ));
    }

    if let Err(e) = state
        .store
        .change_password(&user.user_id, req.current_password, req.new_password)
        .await
    {
        if !matches!(e, crate::store::StoreError::Internal(_)) {
            state.auth_limiter.record_failure_for(ctx.ip, &user.user_id);
        }
        return Err(e.into());
    }
    state.auth_limiter.reset_for(ctx.ip, &user.user_id);

    state
        .store
        .revoke_other_user_sessions(&user.user_id, &user.session_id)
        .await?;
    state
        .broker
        .disconnect_other_user_sessions(&user.user_id, &user.session_id);
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_oauth(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let identities = state.store.list_oauth_identities(&user.user_id).await?;
    Ok(Json(serde_json::json!({ "identities": identities })))
}

pub async fn unlink_oauth(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(provider_raw): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let provider = OAuthProvider::parse(&provider_raw)
        .ok_or_else(|| ApiError::not_found("unknown_oauth_provider", "unknown OAuth provider"))?;
    state
        .store
        .unlink_oauth_identity(&user.user_id, provider)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_sessions(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let sessions = state
        .store
        .list_user_sessions(&user.user_id, &user.session_id)
        .await?;
    Ok(Json(serde_json::json!({ "sessions": sessions })))
}

pub async fn revoke_session(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let deleted = state.store.revoke_session(&user.user_id, &id).await?;
    if !deleted {
        return Err(ApiError::not_found(
            "session_not_found",
            "session not found",
        ));
    }
    state.broker.disconnect_user_session(&user.user_id, &id);
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PaginationQuery {
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

pub async fn list_connections(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Query(q): Query<PaginationQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let limit = q.limit.unwrap_or(50);
    let offset = q.offset.unwrap_or(0);
    let logs = state
        .store
        .list_user_connection_logs(&user.user_id, limit, offset)
        .await?;
    Ok(Json(serde_json::json!({ "logs": logs })))
}
