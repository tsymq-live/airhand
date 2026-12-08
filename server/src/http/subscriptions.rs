use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::http::{AdminUser, ApiError, AuthUser, ClientCtx, HttpState, write_admin_audit};
use crate::subscriptions::{
    AssignMode, AssignSubscriptionParams, CreatePlanParams, UpdatePlanParams,
};

pub async fn account_subscription(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let active_sessions = state.broker.active_session_count_for_user(&user.user_id);
    let detail = state
        .store
        .get_user_subscription_detail(&user.user_id, active_sessions)
        .await?;
    Ok(Json(serde_json::json!({ "subscription": detail })))
}

pub async fn list_plans(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let plans = state.store.list_plans().await?;
    Ok(Json(serde_json::json!({ "plans": plans })))
}

pub async fn create_plan(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Json(req): Json<CreatePlanParams>,
) -> Result<Response, ApiError> {
    let plan = state.store.create_plan(req).await?;
    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_create_plan",
        plan.id.clone(),
        format!("slug={}, name={}", plan.slug, plan.name),
    )
    .await;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "plan": plan })),
    )
        .into_response())
}

pub async fn update_plan(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
    Json(req): Json<UpdatePlanParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let plan = state.store.update_plan(&id, req).await?;
    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_update_plan",
        plan.id.clone(),
        format!(
            "slug={}, name={}, enabled={}",
            plan.slug, plan.name, plan.enabled
        ),
    )
    .await;
    Ok(Json(serde_json::json!({ "plan": plan })))
}

pub async fn set_default_plan(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let plan = state.store.set_default_plan(&id).await?;
    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_set_default_plan",
        plan.id.clone(),
        format!("slug={}, name={}", plan.slug, plan.name),
    )
    .await;
    Ok(Json(serde_json::json!({ "plan": plan })))
}

pub async fn delete_plan(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.store.delete_plan(&id).await?;
    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_delete_plan",
        id,
        "deleted subscription plan",
    )
    .await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignUserSubscriptionRequest {
    pub plan_id: String,
    #[serde(default)]
    pub mode: AssignMode,
    #[serde(default)]
    pub duration_days: Option<i64>,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub permanent: bool,
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn assign_user_subscription(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
    Json(req): Json<AssignUserSubscriptionRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let active_sessions = state.broker.active_session_count_for_user(&id);
    let params = AssignSubscriptionParams {
        plan_id: req.plan_id,
        mode: req.mode,
        duration_days: req.duration_days,
        expires_at: req.expires_at,
        permanent: req.permanent,
        note: req.note.unwrap_or_default(),
    };
    let detail = state
        .store
        .assign_user_subscription(
            &id,
            &admin.user_id,
            &admin.username,
            params,
            active_sessions,
        )
        .await?;
    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_assign_subscription",
        id,
        format!(
            "plan={} ({}), expiresAt={:?}",
            detail.effective_plan.id,
            detail.effective_plan.name,
            detail.assignment.as_ref().and_then(|a| a.expires_at)
        ),
    )
    .await;
    Ok(Json(serde_json::json!({ "subscription": detail })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RevokeUserSubscriptionRequest {
    #[serde(default)]
    pub note: Option<String>,
}

pub async fn revoke_user_subscription(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
    body: Option<Json<RevokeUserSubscriptionRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let note = body.and_then(|Json(b)| b.note).unwrap_or_default();
    let active_sessions = state.broker.active_session_count_for_user(&id);
    let detail = state
        .store
        .revoke_user_subscription(&id, &admin.user_id, &admin.username, note, active_sessions)
        .await?;
    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_revoke_subscription",
        id,
        "revoked subscription assignment",
    )
    .await;
    Ok(Json(serde_json::json!({ "subscription": detail })))
}
