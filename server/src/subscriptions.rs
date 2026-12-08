use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize};

use crate::store::{StoreError, StoreResult};

pub const MAX_PLAN_FEATURES: usize = 50;
pub const MAX_PLAN_DURATION_DAYS: i64 = 36_500;
pub const MIN_PLAN_RELAY_KBPS: u64 = 64;
pub const MAX_PLAN_RELAY_KBPS: u64 = 10_000_000;
pub const DEFAULT_FALLBACK_MAX_OWNED_DEVICES: i64 = 100;

pub fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BillingPeriod {
    Free,
    #[default]
    Monthly,
    Quarterly,
    Yearly,
    Lifetime,
    CustomDays,
}

impl BillingPeriod {
    pub fn as_str(self) -> &'static str {
        match self {
            BillingPeriod::Free => "free",
            BillingPeriod::Monthly => "monthly",
            BillingPeriod::Quarterly => "quarterly",
            BillingPeriod::Yearly => "yearly",
            BillingPeriod::Lifetime => "lifetime",
            BillingPeriod::CustomDays => "custom_days",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "free" => Some(BillingPeriod::Free),
            "monthly" => Some(BillingPeriod::Monthly),
            "quarterly" => Some(BillingPeriod::Quarterly),
            "yearly" => Some(BillingPeriod::Yearly),
            "lifetime" => Some(BillingPeriod::Lifetime),
            "custom_days" => Some(BillingPeriod::CustomDays),
            _ => None,
        }
    }

    pub fn default_duration_days(self, custom_days: Option<i64>) -> Option<i64> {
        match self {
            BillingPeriod::Free | BillingPeriod::Lifetime => None,
            BillingPeriod::Monthly => Some(30),
            BillingPeriod::Quarterly => Some(90),
            BillingPeriod::Yearly => Some(365),
            BillingPeriod::CustomDays => custom_days,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FileLimitMode {
    #[default]
    Inherit,
    Unlimited,
    Disabled,
    Custom,
}

impl FileLimitMode {
    pub fn as_str(self) -> &'static str {
        match self {
            FileLimitMode::Inherit => "inherit",
            FileLimitMode::Unlimited => "unlimited",
            FileLimitMode::Disabled => "disabled",
            FileLimitMode::Custom => "custom",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "inherit" => Some(FileLimitMode::Inherit),
            "unlimited" => Some(FileLimitMode::Unlimited),
            "disabled" => Some(FileLimitMode::Disabled),
            "custom" => Some(FileLimitMode::Custom),
            _ => None,
        }
    }

    pub fn resolve(self, custom_bytes: Option<u64>, global_file_limit: Option<u64>) -> Option<u64> {
        match self {
            FileLimitMode::Inherit => global_file_limit,
            FileLimitMode::Unlimited => None,
            FileLimitMode::Disabled => Some(0),
            FileLimitMode::Custom => custom_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanFeatureItem {
    pub label: String,
    #[serde(default)]
    pub value: String,
    #[serde(default = "default_true")]
    pub included: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionPlanRecord {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub badge: String,
    pub price_cents: i64,
    pub currency: String,
    pub billing_period: BillingPeriod,
    pub duration_days: Option<i64>,
    pub max_owned_devices: Option<i64>,
    pub max_relay_kbps: Option<u64>,
    pub file_limit_mode: FileLimitMode,
    pub file_limit_bytes: Option<u64>,
    pub max_concurrent_sessions: Option<i64>,
    pub features: Vec<PlanFeatureItem>,
    pub sort_order: i64,
    pub enabled: bool,
    pub is_default: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminPlanView {
    #[serde(flatten)]
    pub plan: SubscriptionPlanRecord,
    pub active_subscriber_count: i64,
    pub effective_user_count: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePlanParams {
    pub slug: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub badge: String,
    #[serde(default)]
    pub price_cents: i64,
    #[serde(default = "default_currency")]
    pub currency: String,
    #[serde(default)]
    pub billing_period: BillingPeriod,
    #[serde(default)]
    pub duration_days: Option<i64>,
    #[serde(default)]
    pub max_owned_devices: Option<i64>,
    #[serde(default)]
    pub max_relay_kbps: Option<u64>,
    #[serde(default)]
    pub file_limit_mode: FileLimitMode,
    #[serde(default)]
    pub file_limit_bytes: Option<u64>,
    #[serde(default)]
    pub max_concurrent_sessions: Option<i64>,
    #[serde(default)]
    pub features: Vec<PlanFeatureItem>,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub is_default: bool,
}

fn default_currency() -> String {
    "CNY".to_string()
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePlanParams {
    pub slug: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub badge: Option<String>,
    pub price_cents: Option<i64>,
    pub currency: Option<String>,
    pub billing_period: Option<BillingPeriod>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub duration_days: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub max_owned_devices: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub max_relay_kbps: Option<Option<u64>>,
    pub file_limit_mode: Option<FileLimitMode>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub file_limit_bytes: Option<Option<u64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub max_concurrent_sessions: Option<Option<i64>>,
    pub features: Option<Vec<PlanFeatureItem>>,
    pub sort_order: Option<i64>,
    pub enabled: Option<bool>,
    pub is_default: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserSubscriptionRecord {
    pub user_id: String,
    pub plan_id: String,
    pub plan_name: String,
    pub status: String,
    pub started_at: i64,
    pub expires_at: Option<i64>,
    pub assigned_by: Option<String>,
    pub assigned_by_username: Option<String>,
    pub note: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserSubscriptionBadge {
    pub plan_id: String,
    pub plan_name: String,
    pub plan_badge: String,
    pub status: String,
    pub expires_at: Option<i64>,
    pub is_default: bool,
    pub admin_exempt: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountSubscription {
    pub plan_id: String,
    pub plan_name: String,
    #[serde(default)]
    pub plan_badge: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub admin_exempt: bool,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub max_owned_devices: Option<i64>,
    #[serde(default)]
    pub bound_devices: i64,
    #[serde(default)]
    pub max_relay_kbps: Option<u64>,
    #[serde(default)]
    pub file_limit_bytes: Option<u64>,
    #[serde(default)]
    pub max_concurrent_sessions: Option<i64>,
    #[serde(default)]
    pub active_sessions: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionEventEntry {
    pub id: i64,
    pub created_at: i64,
    pub user_id: String,
    pub plan_id: Option<String>,
    pub plan_name: String,
    pub action: String,
    pub previous_plan_id: Option<String>,
    pub previous_plan_name: String,
    pub expires_at: Option<i64>,
    pub actor_user_id: Option<String>,
    pub actor_username: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedQuotas {
    pub max_owned_devices: Option<i64>,
    pub max_relay_kbps: Option<u64>,
    pub file_limit_bytes: Option<u64>,
    pub max_concurrent_sessions: Option<i64>,
    pub admin_exempt: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionUsage {
    pub bound_devices: i64,
    pub active_sessions: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserSubscriptionDetail {
    pub effective_plan: SubscriptionPlanRecord,
    pub assignment: Option<UserSubscriptionRecord>,
    pub status: String,
    pub admin_exempt: bool,
    pub resolved_quotas: ResolvedQuotas,
    pub usage: SubscriptionUsage,
    pub events: Vec<SubscriptionEventEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewPlanItem {
    pub plan_id: String,
    pub plan_name: String,
    pub badge: String,
    pub is_default: bool,
    pub active_subscribers: i64,
    pub effective_users: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignMode {
    #[default]
    Assign,
    Renew,
}

#[derive(Debug, Clone, Default)]
pub struct AssignSubscriptionParams {
    pub plan_id: String,
    pub mode: AssignMode,
    pub duration_days: Option<i64>,
    pub expires_at: Option<i64>,
    pub permanent: bool,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveQuotas {
    pub admin_exempt: bool,
    pub max_owned_devices: Option<i64>,
    pub max_relay_kbps: Option<u64>,
    pub file_limit_bytes: Option<u64>,
    pub max_concurrent_sessions: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct CachedUserSub {
    pub plan_id: String,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Default)]
pub struct SubscriptionCache {
    pub plans: HashMap<String, SubscriptionPlanRecord>,
    pub default_plan_id: Option<String>,
    pub user_subs: HashMap<String, CachedUserSub>,
    pub admin_user_ids: HashSet<String>,
}

impl SubscriptionCache {
    pub fn effective_quotas(
        &self,
        user_id: &str,
        global_file_limit: Option<u64>,
        now: i64,
    ) -> EffectiveQuotas {
        if self.admin_user_ids.contains(user_id) {
            return EffectiveQuotas {
                admin_exempt: true,
                max_owned_devices: None,
                max_relay_kbps: None,
                file_limit_bytes: global_file_limit,
                max_concurrent_sessions: None,
            };
        }

        let explicit_plan = self.user_subs.get(user_id).and_then(|sub| {
            let active = sub.expires_at.is_none_or(|exp| exp > now);
            if !active {
                return None;
            }
            self.plans.get(&sub.plan_id).filter(|p| p.enabled)
        });

        let plan = explicit_plan.or_else(|| {
            self.default_plan_id
                .as_deref()
                .and_then(|id| self.plans.get(id))
        });

        match plan {
            Some(p) => EffectiveQuotas {
                admin_exempt: false,
                max_owned_devices: p.max_owned_devices,
                max_relay_kbps: p.max_relay_kbps,
                file_limit_bytes: p.file_limit_mode.resolve(p.file_limit_bytes, global_file_limit),
                max_concurrent_sessions: p
                    .max_concurrent_sessions
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n > 0),
            },
            None => EffectiveQuotas {
                admin_exempt: false,
                max_owned_devices: Some(DEFAULT_FALLBACK_MAX_OWNED_DEVICES),
                max_relay_kbps: None,
                file_limit_bytes: global_file_limit,
                max_concurrent_sessions: None,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionQuotaDecision {
    pub throttle_kbps: Option<u64>,
    pub file_limit: Option<u64>,
    pub session_limits: Vec<(String, usize)>,
}

fn more_generous_limit(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (None, _) | (_, None) => None,
        (Some(x), Some(y)) => Some(x.max(y)),
    }
}

pub fn resolve_session_quotas(
    host_uid: Option<&str>,
    ctrl_uid: Option<&str>,
    lookup: impl Fn(&str) -> EffectiveQuotas,
) -> SessionQuotaDecision {
    match (host_uid, ctrl_uid) {
        (Some(h), Some(c)) if h == c => {
            let q = lookup(h);
            let session_limits = if !q.admin_exempt {
                q.max_concurrent_sessions
                    .map(|l| vec![(h.to_string(), l)])
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            SessionQuotaDecision {
                throttle_kbps: q.max_relay_kbps,
                file_limit: q.file_limit_bytes,
                session_limits,
            }
        }
        (Some(h), Some(c)) => {
            let hq = lookup(h);
            let cq = lookup(c);
            let mut session_limits = Vec::new();
            if !hq.admin_exempt
                && let Some(l) = hq.max_concurrent_sessions
            {
                session_limits.push((h.to_string(), l));
            }
            if !cq.admin_exempt
                && let Some(l) = cq.max_concurrent_sessions
            {
                session_limits.push((c.to_string(), l));
            }
            SessionQuotaDecision {
                throttle_kbps: more_generous_limit(hq.max_relay_kbps, cq.max_relay_kbps),
                file_limit: more_generous_limit(hq.file_limit_bytes, cq.file_limit_bytes),
                session_limits,
            }
        }
        (Some(u), None) | (None, Some(u)) => {
            let q = lookup(u);
            let session_limits = if !q.admin_exempt {
                q.max_concurrent_sessions
                    .map(|l| vec![(u.to_string(), l)])
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            SessionQuotaDecision {
                throttle_kbps: q.max_relay_kbps,
                file_limit: q.file_limit_bytes,
                session_limits,
            }
        }
        (None, None) => SessionQuotaDecision {
            throttle_kbps: None,
            file_limit: None,
            session_limits: Vec::new(),
        },
    }
}

pub fn normalize_plan_name(raw: &str) -> StoreResult<String> {
    let trimmed: String = raw.trim().chars().take(64).collect();
    if trimmed.is_empty() {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            "plan name is required".into(),
        ));
    }
    Ok(trimmed)
}

pub fn normalize_explicit_slug(raw: &str) -> StoreResult<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() || s.len() > 64 {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            "plan slug must be 1 to 64 characters".into(),
        ));
    }
    if !s
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            "plan slug must start with an ASCII letter or digit and contain only a-z, 0-9, -, _".into(),
        ));
    }
    Ok(s)
}

pub fn derive_slug_from_name(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !out.is_empty() && !last_dash && out.len() < 48 {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 48 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        let short = &uuid::Uuid::new_v4().simple().to_string()[..8];
        format!("plan-{short}")
    } else {
        out
    }
}

pub fn normalize_currency(raw: &str) -> StoreResult<String> {
    let cur = raw.trim().to_ascii_uppercase();
    if cur.is_empty() {
        return Ok("CNY".into());
    }
    if cur.len() > 8 || !cur.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            "currency must be 1 to 8 ASCII alphanumeric characters".into(),
        ));
    }
    Ok(cur)
}

pub fn normalize_features(items: Vec<PlanFeatureItem>) -> StoreResult<Vec<PlanFeatureItem>> {
    if items.len() > MAX_PLAN_FEATURES {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            format!("features cannot exceed {MAX_PLAN_FEATURES} items"),
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let label: String = item.label.trim().chars().take(120).collect();
        if label.is_empty() {
            return Err(StoreError::BadRequest(
                "invalid_plan",
                "feature label cannot be empty".into(),
            ));
        }
        let value: String = item.value.trim().chars().take(120).collect();
        out.push(PlanFeatureItem {
            label,
            value,
            included: item.included,
        });
    }
    Ok(out)
}

pub fn validate_plan_fields(
    price_cents: i64,
    billing_period: BillingPeriod,
    duration_days: Option<i64>,
    max_owned_devices: Option<i64>,
    max_relay_kbps: Option<u64>,
    file_limit_mode: FileLimitMode,
    file_limit_bytes: Option<u64>,
    max_concurrent_sessions: Option<i64>,
) -> StoreResult<(Option<i64>, Option<u64>)> {
    if !(0..=100_000_000).contains(&price_cents) {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            "priceCents must be between 0 and 100000000".into(),
        ));
    }
    let normalized_duration = match billing_period {
        BillingPeriod::Free | BillingPeriod::Lifetime => None,
        BillingPeriod::Monthly => Some(duration_days.unwrap_or(30)),
        BillingPeriod::Quarterly => Some(duration_days.unwrap_or(90)),
        BillingPeriod::Yearly => Some(duration_days.unwrap_or(365)),
        BillingPeriod::CustomDays => {
            let Some(d) = duration_days else {
                return Err(StoreError::BadRequest(
                    "invalid_plan",
                    "durationDays is required when billingPeriod is custom_days".into(),
                ));
            };
            Some(d)
        }
    };
    if let Some(d) = normalized_duration
        && !(1..=MAX_PLAN_DURATION_DAYS).contains(&d)
    {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            format!("durationDays must be between 1 and {MAX_PLAN_DURATION_DAYS}"),
        ));
    }
    if let Some(dev) = max_owned_devices
        && !(1..=1_000_000).contains(&dev)
    {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            "maxOwnedDevices must be >= 1 when set".into(),
        ));
    }
    if let Some(kbps) = max_relay_kbps
        && !(MIN_PLAN_RELAY_KBPS..=MAX_PLAN_RELAY_KBPS).contains(&kbps)
    {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            format!(
                "maxRelayKbps must be between {MIN_PLAN_RELAY_KBPS} and {MAX_PLAN_RELAY_KBPS} when set"
            ),
        ));
    }
    if let Some(sess) = max_concurrent_sessions
        && !(1..=100_000).contains(&sess)
    {
        return Err(StoreError::BadRequest(
            "invalid_plan",
            "maxConcurrentSessions must be >= 1 when set".into(),
        ));
    }
    let normalized_file_bytes = match file_limit_mode {
        FileLimitMode::Custom => {
            let Some(b) = file_limit_bytes.filter(|&b| b > 0) else {
                return Err(StoreError::BadRequest(
                    "invalid_plan",
                    "fileLimitBytes must be > 0 when fileLimitMode is custom".into(),
                ));
            };
            if b > i64::MAX as u64 {
                return Err(StoreError::BadRequest(
                    "invalid_plan",
                    "fileLimitBytes is too large".into(),
                ));
            }
            Some(b)
        }
        FileLimitMode::Inherit | FileLimitMode::Unlimited | FileLimitMode::Disabled => None,
    };
    Ok((normalized_duration, normalized_file_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_quotas(
        admin_exempt: bool,
        max_owned_devices: Option<i64>,
        max_relay_kbps: Option<u64>,
        file_limit_bytes: Option<u64>,
        max_concurrent_sessions: Option<usize>,
    ) -> EffectiveQuotas {
        EffectiveQuotas {
            admin_exempt,
            max_owned_devices,
            max_relay_kbps,
            file_limit_bytes,
            max_concurrent_sessions,
        }
    }

    #[test]
    fn cross_account_quotas_pick_generous_bandwidth_and_check_both_sessions() {
        let q = resolve_session_quotas(Some("u1"), Some("u2"), |uid| match uid {
            "u1" => mk_quotas(false, Some(5), Some(1500), Some(0), Some(2)),
            "u2" => mk_quotas(false, Some(20), Some(4000), Some(50 << 20), Some(5)),
            _ => unreachable!(),
        });
        assert_eq!(q.throttle_kbps, Some(4000));
        assert_eq!(q.file_limit, Some(50 << 20));
        assert_eq!(q.session_limits, vec![("u1".into(), 2), ("u2".into(), 5)]);

        let q_unlim = resolve_session_quotas(Some("u1"), Some("admin"), |uid| match uid {
            "u1" => mk_quotas(false, Some(5), Some(1500), Some(10 << 20), Some(1)),
            "admin" => mk_quotas(true, None, None, None, None),
            _ => unreachable!(),
        });
        assert_eq!(q_unlim.throttle_kbps, None);
        assert_eq!(q_unlim.file_limit, None);
        assert_eq!(q_unlim.session_limits, vec![("u1".into(), 1)]);
    }

    #[test]
    fn same_account_counts_once() {
        let q = resolve_session_quotas(Some("u1"), Some("u1"), |_| {
            mk_quotas(false, Some(3), Some(2000), Some(20 << 20), Some(2))
        });
        assert_eq!(q.throttle_kbps, Some(2000));
        assert_eq!(q.file_limit, Some(20 << 20));
        assert_eq!(q.session_limits, vec![("u1".into(), 2)]);
    }

    #[test]
    fn account_subscription_matches_client_wire_format() {
        let server_sub = AccountSubscription {
            plan_id: "plan-pro".into(),
            plan_name: "Pro".into(),
            plan_badge: "PRO".into(),
            status: "active".into(),
            is_default: false,
            admin_exempt: true,
            expires_at: Some(1_800_000_000),
            max_owned_devices: Some(25),
            bound_devices: 4,
            max_relay_kbps: Some(8000),
            file_limit_bytes: Some(100 << 20),
            max_concurrent_sessions: Some(3),
            active_sessions: 2,
        };
        let json = serde_json::to_string(&server_sub).unwrap();
        let client_sub: airhand_link::account::AccountSubscription =
            serde_json::from_str(&json).unwrap();
        assert_eq!(client_sub.plan_id, server_sub.plan_id);
        assert_eq!(client_sub.plan_name, server_sub.plan_name);
        assert_eq!(client_sub.plan_badge, server_sub.plan_badge);
        assert_eq!(client_sub.status, server_sub.status);
        assert_eq!(client_sub.is_default, server_sub.is_default);
        assert_eq!(client_sub.admin_exempt, server_sub.admin_exempt);
        assert_eq!(client_sub.expires_at, server_sub.expires_at);
        assert_eq!(client_sub.max_owned_devices, server_sub.max_owned_devices);
        assert_eq!(client_sub.bound_devices, server_sub.bound_devices);
        assert_eq!(client_sub.max_relay_kbps, server_sub.max_relay_kbps);
        assert_eq!(client_sub.file_limit_bytes, server_sub.file_limit_bytes);
        assert_eq!(
            client_sub.max_concurrent_sessions,
            server_sub.max_concurrent_sessions
        );
        assert_eq!(client_sub.active_sessions, server_sub.active_sessions);
    }
}
