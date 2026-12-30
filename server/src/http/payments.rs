use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_SHA256, RsaKeyPair, UnparsedPublicKey};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::http::{AdminUser, ApiError, AuthUser, ClientCtx, HttpState, write_admin_audit};
use crate::store::PaymentOrderRecord;

const PRODUCTION_GATEWAY: &str = "https://openapi.alipay.com/gateway.do";
const SANDBOX_GATEWAY: &str = "https://openapi-sandbox.dl.alipaydev.com/gateway.do";

#[derive(Clone)]
struct AlipayConfig {
    app_id: String,
    private_key_der: Vec<u8>,
    public_key_der: Vec<u8>,
    gateway: String,
    notify_url: Option<String>,
    seller_id: Option<String>,
    seller_email: Option<String>,
}

impl AlipayConfig {
    fn from_state(state: &HttpState) -> Result<Self, ApiError> {
        let gateway = std::env::var("ALIPAY_GATEWAY").unwrap_or_else(|_| PRODUCTION_GATEWAY.into());
        if gateway != SANDBOX_GATEWAY && gateway != PRODUCTION_GATEWAY {
            return Err(config_error("ALIPAY_GATEWAY must be the official Alipay sandbox or production gateway"));
        }
        let env_key_values = ["ALIPAY_APP_ID", "ALIPAY_APP_PRIVATE_KEY", "ALIPAY_PUBLIC_KEY"]
            .map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()));
        let db = state.settings.snapshot();
        let (app_id, private_key_der, public_key_der, db_seller_id, db_seller_email, db_notify_url) =
            if !db.alipay.app_id.trim().is_empty() {
                if !db.alipay.enabled {
                    return Err(config_error("Alipay payments are disabled in admin settings"));
                }
                (
                    db.alipay.app_id.trim().to_string(),
                    decode_key_value("ALIPAY_APP_PRIVATE_KEY", &db.alipay.app_private_key)?,
                    decode_alipay_public_key("ALIPAY_PUBLIC_KEY", &db.alipay.alipay_public_key)?,
                    Some(db.alipay.seller_id.clone()),
                    Some(db.alipay.seller_email.clone()),
                    Some(db.alipay.notify_url.clone()),
                )
            } else if env_key_values.iter().all(Option::is_some) {
                (
                    env_key_values[0].as_ref().unwrap().trim().to_string(),
                    decode_key_value("ALIPAY_APP_PRIVATE_KEY", env_key_values[1].as_ref().unwrap())?,
                    decode_alipay_public_key("ALIPAY_PUBLIC_KEY", env_key_values[2].as_ref().unwrap())?,
                    None, None, None,
                )
            } else if env_key_values.iter().all(Option::is_none) && gateway == SANDBOX_GATEWAY {
                let (app_id, private_key, public_key, seller_id, seller_email) = load_sandbox_config()?;
                (app_id, private_key, public_key, seller_id, seller_email, None)
            } else {
                return Err(config_error("Configure Alipay face-to-face payments in admin settings or set all three Alipay credential environment variables"));
            };
        let notify_url = std::env::var("ALIPAY_NOTIFY_URL").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            .or_else(|| db_notify_url.filter(|s| !s.trim().is_empty()))
            .or_else(|| state.settings.public_api_url().map(|url| format!("{}/api/account/payments/notify", url.trim_end_matches('/'))));
        if let Some(url) = &notify_url {
            if !url.starts_with("https://") && !(gateway == SANDBOX_GATEWAY && (url.starts_with("http://localhost") || url.starts_with("http://127.0.0.1"))) {
                return Err(config_error("ALIPAY_NOTIFY_URL must use HTTPS (localhost HTTP is allowed in sandbox)"));
            }
        }
        let seller_id = std::env::var("ALIPAY_SELLER_ID").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            .or_else(|| db_seller_id.filter(|s| !s.trim().is_empty()));
        let seller_email = std::env::var("ALIPAY_SELLER_EMAIL").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            .or_else(|| db_seller_email.filter(|s| !s.trim().is_empty()));
        if seller_id.is_none() && seller_email.is_none() {
            return Err(config_error("Configure the expected Alipay seller ID or seller email before accepting payments"));
        }
        if gateway == PRODUCTION_GATEWAY && notify_url.is_none() {
            return Err(config_error("Production face-to-face payments require ALIPAY_NOTIFY_URL with the public HTTPS notification endpoint"));
        }
        load_app_private_key(&private_key_der)?;
        Ok(Self { app_id, private_key_der, public_key_der, gateway, notify_url, seller_id, seller_email })
    }

    fn signed_fields(&self, method: &str, biz_content: Value) -> Result<BTreeMap<String, String>, ApiError> {
        let mut fields = BTreeMap::new();
        fields.insert("app_id".into(), self.app_id.clone());
        fields.insert("method".into(), method.into());
        fields.insert("format".into(), "json".into());
        fields.insert("charset".into(), "UTF-8".into());
        fields.insert("sign_type".into(), "RSA2".into());
        fields.insert("timestamp".into(), alipay_timestamp());
        fields.insert("version".into(), "1.0".into());
        fields.insert("biz_content".into(), encode_biz_content(&biz_content));
        if let Some(url) = &self.notify_url { fields.insert("notify_url".into(), url.clone()); }
        let content = sign_content(&fields);
        let key = load_app_private_key(&self.private_key_der)?;
        let mut signature = vec![0; key.public().modulus_len()];
        key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), content.as_bytes(), &mut signature)
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "payment_sign_failed", "could not sign Alipay request"))?;
        fields.insert("sign".into(), STANDARD.encode(signature));
        Ok(fields)
    }

    fn verify_fields(&self, fields: &BTreeMap<String, String>, sign: &str) -> bool {
        self.verify_content(sign_content(fields).as_bytes(), sign)
    }

    fn verify_content(&self, content: &[u8], sign: &str) -> bool {
        let Ok(signature) = STANDARD.decode(sign) else { return false; };
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &self.public_key_der)
            .verify(content, &signature)
            .is_ok()
    }

    async fn call(&self, method: &str, biz_content: Value) -> Result<Value, ApiError> {
        let fields = self.signed_fields(method, biz_content)?;
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build()
            .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "alipay_unavailable", "could not create Alipay request client"))?;
        let response = client.post(&self.gateway)
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded; charset=UTF-8")
            .form(&fields).send().await
            .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "alipay_unavailable", "Alipay is temporarily unavailable"))?;
        if !response.status().is_success() {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_bad_response", "Alipay returned an unsuccessful HTTP status"));
        }
        let response_bytes = response.bytes().await
            .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "alipay_bad_response", "Alipay returned an unreadable response"))?;
        let response_text = String::from_utf8_lossy(&response_bytes);
        let value: Value = serde_json::from_str(&response_text)
            .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "alipay_bad_response", "Alipay returned an unreadable response"))?;
        let response_key = method.replace('.', "_") + "_response";
        let Some(body) = value.get(&response_key).and_then(Value::as_object) else {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_bad_response", "Alipay response did not contain the expected API result"));
        };
        let Some(sign) = value.get("sign").and_then(Value::as_str) else {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_unsigned_response", "Alipay response signature is missing"));
        };
        let Some(signed_response) = extract_json_object(&response_bytes, &response_key) else {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_bad_response", "Alipay response could not be isolated for signature validation"));
        };
        let mut response_content = Vec::with_capacity(response_key.len() + 1 + signed_response.len());
        response_content.extend_from_slice(response_key.as_bytes());
        response_content.push(b'=');
        response_content.extend_from_slice(signed_response);
        if !self.verify_content(&response_content, sign) && !self.verify_content(signed_response, sign) {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_invalid_signature", "Alipay response signature validation failed"));
        }
        if body.get("code").and_then(Value::as_str) != Some("10000") {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_api_error", "Alipay did not accept the operation"));
        }
        Ok(Value::Object(body.clone()))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutRequest { plan_id: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderQuery { out_trade_no: String }

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct ReturnQuery { out_trade_no: Option<String> }

pub async fn list_paid_plans(State(state): State<HttpState>, AuthUser(_user): AuthUser) -> Result<Json<Value>, ApiError> {
    let plans = state.store.list_plans().await?;
    let plans = plans.into_iter().map(|p| p.plan).filter(|p| p.enabled && !p.is_default && p.price_cents > 0 && p.currency == "CNY" && p.billing_period != crate::subscriptions::BillingPeriod::Free).collect::<Vec<_>>();
    Ok(Json(json!({ "plans": plans })))
}

pub async fn checkout(State(state): State<HttpState>, AuthUser(user): AuthUser, Json(req): Json<CheckoutRequest>) -> Result<Json<Value>, ApiError> {
    let config = AlipayConfig::from_state(&state)?;
    let out_trade_no = format!("AH{}{}", unix_seconds(), uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase());
    let order = state.store.create_payment_order(&user.user_id, &req.plan_id, out_trade_no).await?;
    let amount = format!("{}.{:02}", order.total_amount_cents / 100, order.total_amount_cents % 100);
    let result = config.call("alipay.trade.precreate", json!({
        "out_trade_no": order.out_trade_no,
        "total_amount": amount,
        "subject": safe_subject(&order.plan_name),
        "timeout_express": "15m"
    })).await?;
    if result.get("out_trade_no").and_then(Value::as_str) != Some(order.out_trade_no.as_str()) {
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_precreate_mismatch", "Alipay precreate response did not match the requested order"));
    }
    let qr_code = result.get("qr_code").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_GATEWAY, "alipay_qr_missing", "Alipay did not return a payment QR code"))?;
    Ok(Json(json!({ "qrCode": qr_code, "order": order })))
}

pub async fn order_status(State(state): State<HttpState>, AuthUser(user): AuthUser, Query(query): Query<OrderQuery>) -> Result<Json<Value>, ApiError> {
    let order = state.store.payment_order_for_user(&user.user_id, &query.out_trade_no).await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "payment_order_not_found", "payment order not found"))?;
    let mut current = order.clone();
    if current.status == "pending" {
        if let Ok(config) = AlipayConfig::from_state(&state) {
            if let Ok(result) = config.call("alipay.trade.query", json!({ "out_trade_no": current.out_trade_no })).await {
                if valid_order_result(&config, &current, &result) && matches!(result.get("trade_status").and_then(Value::as_str), Some("TRADE_SUCCESS" | "TRADE_FINISHED")) {
                    let amount = current.total_amount_cents;
                    let trade = result.get("trade_no").and_then(Value::as_str).unwrap_or("");
                    let _ = state.store.confirm_payment_order_paid(&current.out_trade_no, trade, amount, None).await?;
                    current = state.store.payment_order_for_user(&user.user_id, &query.out_trade_no).await?.unwrap_or(current);
                }
            }
        }
    }
    Ok(Json(json!({ "order": current })))
}

pub async fn close_order(State(state): State<HttpState>, AuthUser(user): AuthUser, Path(out_trade_no): Path<String>) -> Result<Json<Value>, ApiError> {
    let order = state.store.payment_order_for_user(&user.user_id, &out_trade_no).await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "payment_order_not_found", "payment order not found"))?;
    if order.status != "pending" {
        return Err(ApiError::new(StatusCode::CONFLICT, "payment_order_not_pending", "only pending orders can be closed"));
    }
    let config = AlipayConfig::from_state(&state)?;
    let result = config.call("alipay.trade.close", json!({ "out_trade_no": order.out_trade_no })).await?;
    if result.get("trade_no").and_then(Value::as_str).is_none_or(str::is_empty) {
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_close_mismatch", "Alipay close response did not include the expected trade result"));
    }
    let _ = state.store.close_payment_order(&user.user_id, &out_trade_no).await?;
    let current = state.store.payment_order_for_user(&user.user_id, &out_trade_no).await?.unwrap_or(order);
    Ok(Json(json!({ "order": current })))
}

pub async fn admin_refund(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(out_trade_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let config = AlipayConfig::from_state(&state)?;
    let order = state.store.payment_order_any(&out_trade_no).await?;
    let out_request_no = format!("RF{}", order.out_trade_no);
    if let Some(existing) = state.store.payment_refund(&out_trade_no).await? {
        if existing.status == "success" {
            return Ok(Json(json!({ "refund": existing })));
        }
    }
    let refund = state.store.create_full_refund(&out_trade_no, out_request_no).await?;
    if refund.status == "success" {
        return Ok(Json(json!({ "refund": refund })));
    }
    let amount = format!("{}.{:02}", refund.refund_amount_cents / 100, refund.refund_amount_cents % 100);
    let result = config.call("alipay.trade.refund", json!({
        "out_trade_no": refund.out_trade_no,
        "refund_amount": amount,
        "out_request_no": refund.out_request_no
    })).await?;
    if result.get("out_trade_no").and_then(Value::as_str) != Some(out_trade_no.as_str())
        || result.get("out_request_no").and_then(Value::as_str) != Some(refund.out_request_no.as_str())
        || result.get("refund_fee").and_then(Value::as_str).and_then(parse_amount_cents) != Some(refund.refund_amount_cents)
    {
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_refund_mismatch", "Alipay refund response did not match the requested order and amount"));
    }
    let alipay_refund_no = result.get("trade_no").and_then(Value::as_str).unwrap_or("");
    if result.get("fund_change").and_then(Value::as_str) == Some("Y") {
        state.store.finish_full_refund(
            &refund.out_trade_no,
            &refund.out_request_no,
            alipay_refund_no,
            &admin.user_id,
            &admin.username,
        ).await?;
        write_admin_audit(
            &state,
            &admin,
            &ctx,
            "admin_alipay_full_refund",
            refund.out_trade_no.clone(),
            format!("amount_cents={}", refund.refund_amount_cents),
        ).await;
    }
    let refund = state.store.payment_refund(&refund.out_trade_no).await?.unwrap_or(refund);
    Ok(Json(json!({ "refund": refund })))
}

pub async fn admin_refund_query(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    Path(out_trade_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let config = AlipayConfig::from_state(&state)?;
    let refund = state.store.payment_refund(&out_trade_no).await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "payment_refund_not_found", "payment refund not found"))?;
    let elapsed = unix_seconds().saturating_sub(refund.created_at.max(0) as u64);
    if elapsed < 10 {
        return Err(ApiError::new(StatusCode::CONFLICT, "payment_refund_query_too_soon", "wait at least 10 seconds after requesting the refund before querying its result"));
    }
    let result = config.call("alipay.trade.fastpay.refund.query", json!({
        "out_trade_no": refund.out_trade_no,
        "out_request_no": refund.out_request_no
    })).await?;
    if result.get("out_trade_no").and_then(Value::as_str) != Some(refund.out_trade_no.as_str())
        || result.get("out_request_no").and_then(Value::as_str) != Some(refund.out_request_no.as_str())
        || result.get("refund_amount").and_then(Value::as_str).and_then(parse_amount_cents) != Some(refund.refund_amount_cents)
    {
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, "alipay_refund_mismatch", "Alipay refund query response did not match the local refund"));
    }
    if result.get("refund_status").and_then(Value::as_str) == Some("REFUND_SUCCESS") && refund.status != "success" {
        let refund_no = result.get("trade_no").and_then(Value::as_str).unwrap_or("");
        state.store.finish_full_refund(
            &refund.out_trade_no,
            &refund.out_request_no,
            refund_no,
            &admin.user_id,
            &admin.username,
        ).await?;
    }
    let refund = state.store.payment_refund(&out_trade_no).await?.unwrap_or(refund);
    Ok(Json(json!({ "refund": refund, "alipayStatus": result.get("refund_status").cloned().unwrap_or(Value::Null) })))
}

pub async fn notify(State(state): State<HttpState>, Form(fields): Form<BTreeMap<String, String>>) -> Response {
    let fail = || (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")], "fail").into_response();
    let Some(sign) = fields.get("sign") else { return fail(); };
    let Ok(config) = AlipayConfig::from_state(&state) else { return fail(); };
    if fields.get("sign_type").map(String::as_str) != Some("RSA2")
        || fields.get("app_id").map(String::as_str) != Some(config.app_id.as_str())
        || !config.verify_fields(&fields.iter().filter(|(k, _)| k.as_str() != "sign" && k.as_str() != "sign_type").map(|(k, v)| (k.clone(), v.clone())).collect(), sign)
    { return fail(); }
    let Some(out_trade_no) = fields.get("out_trade_no") else { return fail(); };
    let Some(trade_no) = fields.get("trade_no") else { return fail(); };
    if let Some(expected) = &config.seller_id {
        if fields.get("seller_id") != Some(expected) { return fail(); }
    }
    if let Some(expected) = &config.seller_email {
        if fields.get("seller_email") != Some(expected) { return fail(); }
    }
    let Ok(cents) = fields.get("total_amount").ok_or(()).and_then(|v| parse_amount_cents(v).ok_or(())) else { return fail(); };
    let paid = matches!(fields.get("trade_status").map(String::as_str), Some("TRADE_SUCCESS" | "TRADE_FINISHED"))
        && !fields.contains_key("out_biz_no") && !fields.contains_key("gmt_refund") && !fields.contains_key("refund_fee");
    if paid {
        if state.store.confirm_payment_order_paid(out_trade_no, trade_no, cents, fields.get("notify_id").cloned()).await.is_err() { return fail(); }
    } else {
        // Authenticated non-payment notifications are acknowledged without granting access.
        if state.store.payment_order_any(out_trade_no).await.is_err() { return fail(); }
    }
    (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")], "success").into_response()
}

pub async fn payment_return(Query(query): Query<ReturnQuery>) -> Redirect {
    match query.out_trade_no.filter(|s| !s.is_empty()) {
        Some(order) => {
            let encoded = url::form_urlencoded::byte_serialize(order.as_bytes()).collect::<String>();
            Redirect::temporary(&format!("/manage/account/upgrade?out_trade_no={encoded}"))
        }
        None => Redirect::temporary("/manage/account/upgrade?payment=returned"),
    }
}

pub fn start_reconciliation(state: HttpState) {
    if tokio::runtime::Handle::try_current().is_err() { return; }
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(45));
        loop {
            timer.tick().await;
            let Ok(config) = AlipayConfig::from_state(&state) else { continue; };
            let Ok(orders) = state.store.pending_payment_orders(50).await else { continue; };
            for order in orders {
                let Ok(result) = config.call("alipay.trade.query", json!({ "out_trade_no": order.out_trade_no })).await else { continue; };
                if !valid_order_result(&config, &order, &result) { continue; }
                match result.get("trade_status").and_then(Value::as_str) {
                    Some("TRADE_SUCCESS" | "TRADE_FINISHED") => {
                        let trade = result.get("trade_no").and_then(Value::as_str).unwrap_or("");
                        let _ = state.store.confirm_payment_order_paid(&order.out_trade_no, trade, order.total_amount_cents, None).await;
                    }
                    _ => {}
                }
            }
        }
    });
}

fn valid_order_result(config: &AlipayConfig, order: &PaymentOrderRecord, result: &Value) -> bool {
    result.get("out_trade_no").and_then(Value::as_str) == Some(order.out_trade_no.as_str())
        && result.get("app_id").and_then(Value::as_str) == Some(config.app_id.as_str())
        && result.get("total_amount").and_then(Value::as_str).and_then(parse_amount_cents) == Some(order.total_amount_cents)
        && config.seller_id.as_ref().is_none_or(|v| result.get("seller_id").and_then(Value::as_str) == Some(v.as_str()))
        && config.seller_email.as_ref().is_none_or(|v| result.get("seller_email").and_then(Value::as_str) == Some(v.as_str()))
}

fn load_app_private_key(der: &[u8]) -> Result<RsaKeyPair, ApiError> {
    RsaKeyPair::from_der(der)
        .or_else(|_| RsaKeyPair::from_pkcs8(der))
        .map_err(|_| config_error("Alipay application private key must be a valid RSA2 PKCS#1 or PKCS#8 key"))
}

fn decode_key_value(name: &str, raw: &str) -> Result<Vec<u8>, ApiError> {
    STANDARD.decode(raw.trim().as_bytes()).map_err(|_| config_error(&format!("{name} must be Base64-encoded key material without PEM headers")))
}

fn load_sandbox_config() -> Result<(String, Vec<u8>, Vec<u8>, Option<String>, Option<String>), ApiError> {
    let root = std::env::var("AIRHAND_PROJECT_ROOT").ok().map(std::path::PathBuf::from)
        .or_else(|| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().map(std::path::Path::to_path_buf))
        .ok_or_else(|| config_error("could not resolve the Airhand project root for sandbox configuration"))?;
    let path = root.join(".alipay-sandbox.json");
    let contents = std::fs::read_to_string(path).map_err(|_| config_error("verified Alipay sandbox configuration is unavailable"))?;
    let value: Value = serde_json::from_str(&contents).map_err(|_| config_error("verified Alipay sandbox configuration could not be parsed"))?;
    let app = value.get("appIds").and_then(Value::as_array).and_then(|items| items.first())
        .ok_or_else(|| config_error("verified Alipay sandbox configuration has no application entry"))?;
    let app_id = app.get("appId").and_then(Value::as_str).filter(|s| !s.is_empty())
        .ok_or_else(|| config_error("verified Alipay sandbox configuration has no application ID"))?.to_string();
    let private_key = app.get("appPrivatePkcsKey").and_then(Value::as_str).filter(|s| !s.is_empty())
        .ok_or_else(|| config_error("verified Alipay sandbox configuration has no PKCS#1 application private key"))?;
    let public_key = app.get("alipayPublicKey").and_then(Value::as_str).filter(|s| !s.is_empty())
        .ok_or_else(|| config_error("verified Alipay sandbox configuration has no Alipay public key"))?;
    let partner = value.get("sandboxAccounts").and_then(|a| a.get("partner"));
    let seller_id = partner.and_then(|p| p.get("userId")).and_then(Value::as_str).map(str::to_string);
    let seller_email = partner.and_then(|p| p.get("email")).and_then(Value::as_str).map(str::to_string);
    Ok((app_id, decode_key_value("appPrivatePkcsKey", private_key)?, decode_alipay_public_key("alipayPublicKey", public_key)?, seller_id, seller_email))
}

fn config_error(message: &str) -> ApiError { ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "payment_not_configured", message) }

fn decode_alipay_public_key(name: &str, raw: &str) -> Result<Vec<u8>, ApiError> {
    let der = decode_key_value(name, raw)?;
    normalize_rsa_public_key(&der).ok_or_else(|| config_error(&format!("{name} must contain a valid RSA public key")))
}

fn normalize_rsa_public_key(der: &[u8]) -> Option<Vec<u8>> {
    fn item(input: &[u8], at: usize) -> Option<(u8, usize, usize, usize)> {
        let tag = *input.get(at)?;
        let first_len = *input.get(at.checked_add(1)?)?;
        let (len, header_len) = if first_len < 0x80 {
            (first_len as usize, 2usize)
        } else {
            let count = (first_len & 0x7f) as usize;
            if count == 0 || count > 4 { return None; }
            let mut len = 0usize;
            for byte in input.get(at + 2..at + 2 + count)? { len = len.checked_mul(256)?.checked_add(*byte as usize)?; }
            (len, 2 + count)
        };
        let start = at.checked_add(header_len)?;
        let end = start.checked_add(len)?;
        if end > input.len() { return None; }
        Some((tag, start, end, end))
    }
    fn is_pkcs1_sequence(input: &[u8]) -> bool {
        let Some((0x30, start, end, full_end)) = item(input, 0) else { return false; };
        if full_end != input.len() { return false; }
        let Some((0x02, _, _, next)) = item(input, start) else { return false; };
        let Some((0x02, _, _, last)) = item(input, next) else { return false; };
        last == end
    }

    if is_pkcs1_sequence(der) { return Some(der.to_vec()); }
    let Some((0x30, outer_start, outer_end, outer_full)) = item(der, 0) else { return None; };
    if outer_full != der.len() { return None; }
    let Some((0x30, _, _, algorithm_end)) = item(der, outer_start) else { return None; };
    let Some((0x03, bits_start, bits_end, bits_full)) = item(der, algorithm_end) else { return None; };
    if bits_full != outer_end || bits_start >= bits_end || der[bits_start] != 0 { return None; }
    let bit_string = der.get(bits_start + 1..bits_end)?;
    if !is_pkcs1_sequence(bit_string) { return None; }
    Some(bit_string.to_vec())
}

fn sign_content(fields: &BTreeMap<String, String>) -> String {
    fields.iter().filter(|(key, value)| key.as_str() != "sign" && !value.is_empty())
        .map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join("&")
}

fn extract_json_object<'a>(raw: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let needle = format!("\"{key}\"").into_bytes();
    let mut search_from = 0;
    loop {
        let key_start = raw[search_from..].windows(needle.len()).position(|window| window == needle)? + search_from;
        let mut value_start = key_start + needle.len();
        while raw.get(value_start).is_some_and(u8::is_ascii_whitespace) { value_start += 1; }
        if raw.get(value_start) != Some(&b':') {
            search_from = key_start + needle.len();
            continue;
        }
        value_start += 1;
        while raw.get(value_start).is_some_and(u8::is_ascii_whitespace) { value_start += 1; }
        if raw.get(value_start) != Some(&b'{') {
            search_from = key_start + needle.len();
            continue;
        }
        let mut depth = 0usize;
        let mut in_string = false;
        let mut escaped = false;
        for (offset, byte) in raw[value_start..].iter().copied().enumerate() {
            if in_string {
                if escaped { escaped = false; }
                else if byte == b'\\' { escaped = true; }
                else if byte == b'"' { in_string = false; }
                continue;
            }
            match byte {
                b'"' => in_string = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 { return raw.get(value_start..=value_start + offset); }
                }
                _ => {}
            }
        }
        return None;
    }
}

fn parse_amount_cents(value: &str) -> Option<i64> {
    let mut parts = value.split('.');
    let units = parts.next()?.parse::<i64>().ok()?;
    let decimals = parts.next().unwrap_or("0");
    if parts.next().is_some() || decimals.len() > 2 || decimals.chars().any(|c| !c.is_ascii_digit()) { return None; }
    let decimal = if decimals.is_empty() { 0 } else { decimals.parse::<i64>().ok()? * if decimals.len() == 1 { 10 } else { 1 } };
    units.checked_mul(100)?.checked_add(decimal)
}

// Escape non-ASCII code units before signing so the gateway receives an
// ASCII JSON string and decodes the original Unicode when parsing biz_content.
fn encode_biz_content(value: &Value) -> String {
    use std::fmt::Write;
    let json = value.to_string();
    let mut encoded = String::with_capacity(json.len());
    for unit in json.encode_utf16() {
        if unit <= 0x7f {
            encoded.push(unit as u8 as char);
        } else {
            write!(encoded, r"\u{unit:04x}").expect("writing to String cannot fail");
        }
    }
    encoded
}

#[cfg(test)]
#[test]
fn biz_content_preserves_unicode_through_form_encoding() {
    let content = json!({ "subject": r#"Airhand Plus 中文年付 "套装" 🚀"# });
    let encoded = encode_biz_content(&content);
    assert!(encoded.is_ascii());
    let wire = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("biz_content", &encoded)
        .finish();
    let (_, gateway_value) = url::form_urlencoded::parse(wire.as_bytes()).next().unwrap();
    assert_eq!(serde_json::from_str::<Value>(&gateway_value).unwrap(), content);
}

fn safe_subject(raw: &str) -> String {
    let clean = raw.chars().filter(|c| !matches!(c, '/' | '=' | '&') && !c.is_control()).take(100).collect::<String>();
    if clean.is_empty() { "Airhand Plus 套餐".into() } else { clean }
}

fn unix_seconds() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

fn alipay_timestamp() -> String {
    let secs = unix_seconds() as i64;
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", day_secs / 3600, (day_secs % 3600) / 60, day_secs % 60)
}

#[cfg(test)]
mod tests {
    use super::extract_json_object;

    #[test]
    fn response_signature_slice_preserves_raw_bytes_and_nested_json() {
        let raw = b"{\"alipay_trade_query_response\": {\"msg\":\"x } \\\" y\",\"nested\":{\"n\":1},\"bytes\":\"\xff\"},\"sign\":\"abc\"}";
        assert_eq!(
            extract_json_object(raw, "alipay_trade_query_response"),
            Some(&b"{\"msg\":\"x } \\\" y\",\"nested\":{\"n\":1},\"bytes\":\"\xff\"}"[..]),
        );
    }
}
