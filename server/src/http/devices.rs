use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::store::{BindDeviceParams, OwnedDeviceRecord, SavedDeviceUpsert};

use super::{ApiError, AuthUser, HttpState};

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedDeviceView {
    #[serde(flatten)]
    pub device: OwnedDeviceRecord,
    pub online: bool,
    pub wake_status: &'static str,
    pub active_sessions: usize,
    pub live_name: Option<String>,
    pub live_os: Option<String>,
}

pub async fn list_devices(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let owned = state.store.list_owned_devices(&user.user_id).await?;
    let saved = state.store.list_saved_devices(&user.user_id).await?;
    let groups = state.store.list_device_groups(&user.user_id).await?;
    let live = state.broker.online_device_lives();
    let targets = state.store.wake_networks(user.user_id.clone()).await?;

    let owned_views: Vec<OwnedDeviceView> = owned
        .into_iter()
        .map(|device| {
            if let Some(l) = live.get(&device.id) {
                OwnedDeviceView {
                    device,
                    online: true,
                    wake_status: "online",
                    active_sessions: l.active_sessions,
                    live_name: Some(l.name.clone()),
                    live_os: Some(l.os.clone()),
                }
            } else {
                OwnedDeviceView {
                    wake_status: targets.get(&device.id).map_or("unsupported", |networks| {
                        state
                            .broker
                            .wake_relay(&user.user_id, &device.id, networks, false)
                            .err()
                            .unwrap_or("ready")
                    }),
                    device,
                    online: false,
                    active_sessions: 0,
                    live_name: None,
                    live_os: None,
                }
            }
        })
        .collect();

    Ok(Json(serde_json::json!({
        "ownedDevices": owned_views,
        "savedDevices": saved,
        "groups": groups,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BindDeviceRequest {
    hostname: String,
    #[serde(default)]
    os: String,
    alias: Option<String>,
    host_key: Option<String>,
    #[serde(default)]
    machine_id: Option<String>,
    prefs: Option<serde_json::Value>,
    group_id: Option<String>,
    preferred_node_id: Option<String>,
}

pub async fn wake_device(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // No client-provided MAC, IP, port or relay ID is accepted.
    let targets = state.store.wake_networks(user.user_id.clone()).await?;
    let status = match state.broker.wake_relay(
        &user.user_id,
        &id,
        targets.get(&id).ok_or_else(|| ApiError::not_found("device_not_found", "Device not found"))?,
        true,
    ) {
        Err(reason) => reason,
        Ok(Some(rx)) => match tokio::time::timeout(std::time::Duration::from_secs(8), rx).await {
            Ok(Ok(true)) => "sent",
            Ok(Ok(false)) => "failed",
            _ => "timeout",
        },
        Ok(None) => "failed",
    };
    Ok(Json(serde_json::json!({"status":status})))
}

pub async fn bind_device(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Json(req): Json<BindDeviceRequest>,
) -> Result<Response, ApiError> {
    let machine_id = req
        .machine_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("invalid_machine_id", "machineId is required"))?;
    let online_device_ids = state.broker.online_device_lives().into_keys().collect();
    let (device_token, device) = state
        .store
        .bind_device(BindDeviceParams {
            user_id: user.user_id,
            hostname: req.hostname,
            os: req.os,
            alias: req.alias,
            host_key: req.host_key,
            machine_id: Some(machine_id.to_string()),
            prefs: req.prefs,
            group_id: req.group_id,
            preferred_node_id: req.preferred_node_id,
            online_device_ids,
        })
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "deviceToken": device_token,
            "device": device,
        })),
    )
        .into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDeviceRequest {
    alias: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    group_id: Option<Option<String>>,
    prefs: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    preferred_node_id: Option<Option<String>>,
}

pub async fn update_owned(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateDeviceRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let device = state
        .store
        .update_owned_device(
            &user.user_id,
            &id,
            req.alias,
            req.group_id,
            req.prefs,
            req.preferred_node_id,
        )
        .await?;
    state
        .broker
        .update_device_preferred_node(&id, device.preferred_node_id.clone());
    Ok(Json(serde_json::json!({ "device": device })))
}

pub async fn unbind_owned(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (_uid, code) = state.store.unbind_device(Some(&user.user_id), &id).await?;
    state.broker.unbind_device(&id);
    Ok(Json(serde_json::json!({
        "ok": true,
        "code": code,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertSavedDeviceRequest {
    group_id: Option<String>,
    code: u32,
    #[serde(default)]
    alias: String,
    #[serde(default)]
    host_name: String,
    #[serde(default)]
    host_os: String,
    #[serde(default)]
    host_key: String,
    resume_token: Option<Vec<u8>>,
    prefs: Option<serde_json::Value>,
    preferred_node_id: Option<String>,
}

pub async fn upsert_saved(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Json(req): Json<UpsertSavedDeviceRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let device = state
        .store
        .upsert_saved_device(SavedDeviceUpsert {
            user_id: user.user_id,
            group_id: req.group_id,
            code: req.code,
            alias: req.alias,
            host_name: req.host_name,
            host_os: req.host_os,
            host_key: req.host_key,
            resume_token: req.resume_token,
            prefs: req.prefs,
            preferred_node_id: req.preferred_node_id,
        })
        .await?;
    Ok(Json(serde_json::json!({ "device": device })))
}

pub async fn update_saved(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateDeviceRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let device = state
        .store
        .update_saved_device(
            &user.user_id,
            &id,
            req.alias,
            req.group_id,
            req.prefs,
            req.preferred_node_id,
        )
        .await?;
    Ok(Json(serde_json::json!({ "device": device })))
}

pub async fn delete_saved(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let deleted = state.store.delete_saved_device(&user.user_id, &id).await?;
    if !deleted {
        return Err(ApiError::not_found(
            "device_not_found",
            "saved device not found",
        ));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateGroupRequest {
    name: String,
    sort_order: Option<i64>,
}

pub async fn create_group(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Json(req): Json<CreateGroupRequest>,
) -> Result<Response, ApiError> {
    let group = state
        .store
        .create_device_group(&user.user_id, req.name, req.sort_order)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "group": group })),
    )
        .into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateGroupRequest {
    name: Option<String>,
    sort_order: Option<i64>,
}

pub async fn update_group(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateGroupRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let group = state
        .store
        .update_device_group(&user.user_id, &id, req.name, req.sort_order)
        .await?;
    Ok(Json(serde_json::json!({ "group": group })))
}

pub async fn delete_group(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let deleted = state.store.delete_device_group(&user.user_id, &id).await?;
    if !deleted {
        return Err(ApiError::not_found(
            "group_not_found",
            "device group not found",
        ));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}
