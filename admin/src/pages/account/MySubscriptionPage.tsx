import { useCallback, useEffect, useRef, useState } from "react";
import { IconPlan, IconRefresh } from "../../components/Icons";
import { PageHeader } from "../../components/Ui";
import { api, isAbortError } from "../../lib/api";
import { formatBytes, formatKbps, formatPrice, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { BillingPeriod, UserSubscriptionDetail } from "../../lib/types";

export function MySubscriptionPage() {
  const { lang, t } = useI18n();
  const tRef = useRef(t);
  tRef.current = t;
  const locale = lang === "zh" ? "zh-CN" : "en-US";
  const [detail, setDetail] = useState<UserSubscriptionDetail | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const reqSeqRef = useRef(0);

  const load = useCallback(async () => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    const seq = ++reqSeqRef.current;
    setLoading(true);
    try {
      const res = await api.accountSubscription(ac.signal);
      if (reqSeqRef.current !== seq) return;
      setDetail(res.subscription);
      setError(null);
    } catch (err) {
      if (isAbortError(err) || reqSeqRef.current !== seq) return;
      setError(apiErrorMessage(err, tRef.current));
    } finally {
      if (reqSeqRef.current === seq) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    return () => {
      reqSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
    };
  }, [load]);

  const periodLabel = (period: BillingPeriod, durationDays: number | null) => {
    switch (period) {
      case "free":
        return t.plans.periodFree;
      case "monthly":
        return t.plans.periodMonthly;
      case "quarterly":
        return t.plans.periodQuarterly;
      case "yearly":
        return t.plans.periodYearly;
      case "lifetime":
        return t.plans.periodLifetime;
      case "custom_days":
        return durationDays ? `${durationDays}d` : t.plans.periodCustomDays;
    }
  };

  const actionLabel = (action: string) => {
    switch (action) {
      case "assigned":
        return <span className="badge badge-accent">{t.mySubscription.actionAssigned}</span>;
      case "renewed":
        return <span className="badge badge-good">{t.mySubscription.actionRenewed}</span>;
      case "revoked":
        return <span className="badge badge-warn">{t.mySubscription.actionRevoked}</span>;
      case "invite_granted":
        return <span className="badge badge-teal">{t.mySubscription.actionInviteGranted}</span>;
      default:
        return <span className="badge badge-neutral">{action}</span>;
    }
  };

  const statusBadge = (d: UserSubscriptionDetail) => {
    if (d.adminExempt) {
      return <span className="badge badge-accent">{t.mySubscription.statusAdminExempt}</span>;
    }
    if (d.status === "active") {
      return <span className="badge badge-good">{t.mySubscription.statusActive}</span>;
    }
    if (d.status === "expired") {
      return <span className="badge badge-warn">{t.mySubscription.statusExpired}</span>;
    }
    return <span className="badge badge-neutral">{t.mySubscription.statusDefault}</span>;
  };

  const renderMeterCard = (label: string, used: number, limit: number | null, exempt: boolean) => {
    const cap = exempt ? null : limit;
    const pct = cap != null && cap > 0 ? Math.min(100, Math.round((used / cap) * 100)) : null;
    const over = cap != null && used >= cap;
    const fillClass = over ? "quota-fill danger" : pct != null && pct >= 80 ? "quota-fill warn" : "quota-fill";
    return (
      <div className="quota-card">
        <div className="field-label">{label}</div>
        <div className="num" style={{ fontSize: "20px", fontWeight: 700 }}>
          {used} <span className="muted" style={{ fontSize: "13px", fontWeight: 500 }}>/ {cap == null ? t.common.unlimited : cap}</span>
        </div>
        {pct != null ? (
          <div className="quota-track" aria-hidden="true">
            <div className={fillClass} style={{ width: `${pct}%` }} />
          </div>
        ) : null}
        {over ? <div className="small" style={{ color: "var(--danger)" }}>{t.mySubscription.overLimitWarn}</div> : null}
      </div>
    );
  };

  return (
    <div>
      <PageHeader title={t.mySubscription.title} desc={t.mySubscription.desc}>
        <a className="btn btn-primary btn-sm" href="/manage/account/upgrade">{t.upgrade.openPage}</a>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load()}>
          <IconRefresh /><span>{t.common.refresh}</span>
        </button>
      </PageHeader>

      {error ? <div className="alert alert-danger" style={{ marginBottom: "16px" }}>{error}</div> : null}

      {loading && !detail ? (
        <div className="card"><div className="empty-state">{t.common.loading}</div></div>
      ) : detail ? (
        <div className="form-stack" style={{ gap: "18px" }}>
          <div className="card">
            <div className="card-header">
              <div style={{ display: "flex", alignItems: "center", gap: "10px", flexWrap: "wrap" }}>
                <IconPlan />
                <h2 className="card-title">{detail.effectivePlan.name}</h2>
                {detail.effectivePlan.badge ? (
                  <span className="badge badge-teal">{detail.effectivePlan.badge}</span>
                ) : null}
                {statusBadge(detail)}
              </div>
              <div className="num" style={{ fontWeight: 700 }}>
                {formatPrice(detail.effectivePlan.priceCents, detail.effectivePlan.currency, t.plans.badgeFree)}
                {" · "}
                <span className="muted small">{periodLabel(detail.effectivePlan.billingPeriod, detail.effectivePlan.durationDays)}</span>
              </div>
            </div>

            {detail.effectivePlan.description ? (
              <p className="muted small" style={{ margin: "0 0 12px" }}>{detail.effectivePlan.description}</p>
            ) : null}

            {detail.adminExempt ? (
              <div className="alert alert-info" style={{ marginBottom: "12px" }}>{t.mySubscription.adminExemptHint}</div>
            ) : null}

            {detail.status === "expired" && detail.assignment?.expiresAt ? (
              <div className="alert alert-warn" style={{ marginBottom: "12px" }}>
                {t.mySubscription.expiredHint.replace("{date}", formatTimestamp(detail.assignment.expiresAt, locale))}
              </div>
            ) : null}

            <div className="kv-list">
              <div className="kv-row">
                <span className="kv-key">{t.mySubscription.currentPlan}</span>
                <span className="kv-val">{detail.effectivePlan.name}</span>
              </div>
              <div className="kv-row">
                <span className="kv-key">{t.mySubscription.expiresAt}</span>
                <span className="kv-val num">
                  {detail.assignment && detail.status === "active"
                    ? detail.assignment.expiresAt
                      ? formatTimestamp(detail.assignment.expiresAt, locale)
                      : t.mySubscription.permanent
                    : t.mySubscription.defaultPlanValidity}
                </span>
              </div>
              {detail.assignment?.assignedByUsername ? (
                <div className="kv-row">
                  <span className="kv-key">{t.mySubscription.assignedBy}</span>
                  <span className="kv-val">@{detail.assignment.assignedByUsername}</span>
                </div>
              ) : null}
            </div>
          </div>

          <div className="card">
            <div className="card-header">
              <h2 className="card-title">{t.mySubscription.quotasTitle}</h2>
            </div>
            <div className="quota-meter-grid">
              {renderMeterCard(
                t.mySubscription.usageDevices,
                detail.usage.boundDevices,
                detail.resolvedQuotas.maxOwnedDevices,
                detail.adminExempt,
              )}
              {renderMeterCard(
                t.mySubscription.usageSessions,
                detail.usage.activeSessions,
                detail.resolvedQuotas.maxConcurrentSessions,
                detail.adminExempt,
              )}
              <div className="quota-card">
                <div className="field-label">{t.mySubscription.quotaBandwidth}</div>
                <div className="num" style={{ fontSize: "18px", fontWeight: 700 }}>
                  {detail.adminExempt
                    ? t.common.unlimited
                    : formatKbps(detail.resolvedQuotas.maxRelayKbps, t.common.unlimited)}
                </div>
              </div>
              <div className="quota-card">
                <div className="field-label">{t.mySubscription.quotaFileLimit}</div>
                <div className="num" style={{ fontSize: "18px", fontWeight: 700 }}>
                  {detail.resolvedQuotas.fileLimitBytes == null
                    ? t.common.unlimited
                    : detail.resolvedQuotas.fileLimitBytes === 0
                      ? t.common.disabled
                      : formatBytes(detail.resolvedQuotas.fileLimitBytes)}
                </div>
              </div>
            </div>
          </div>

          <div className="card">
            <div className="card-header">
              <h2 className="card-title">{t.mySubscription.featuresTitle}</h2>
            </div>
            {detail.effectivePlan.features.length === 0 ? (
              <div className="empty-state">{t.mySubscription.featuresEmpty}</div>
            ) : (
              <ul className="plan-feature-list">
                {detail.effectivePlan.features.map((f, idx) => (
                  <li key={idx} className="plan-feature-item">
                    <span className="plan-feature-main">
                      <span className={`plan-feature-mark ${f.included ? "yes" : "no"}`}>
                        {f.included ? "✓" : "✗"}
                      </span>
                      <span className={f.included ? undefined : "muted"}>{f.label}</span>
                    </span>
                    {f.value ? <span className="small muted num">{f.value}</span> : null}
                  </li>
                ))}
              </ul>
            )}
          </div>

          <div className="card">
            <div className="card-header">
              <h2 className="card-title">{t.mySubscription.historyTitle}</h2>
            </div>
            {detail.events.length === 0 ? (
              <div className="empty-state">{t.mySubscription.historyEmpty}</div>
            ) : (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>{t.mySubscription.colTime}</th>
                      <th>{t.mySubscription.colAction}</th>
                      <th>{t.mySubscription.colTransition}</th>
                      <th>{t.mySubscription.colExpiry}</th>
                      <th>{t.mySubscription.colActor}</th>
                      <th>{t.mySubscription.colNote}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {detail.events.map((ev) => (
                      <tr key={ev.id}>
                        <td className="small muted num">{formatTimestamp(ev.createdAt, locale)}</td>
                        <td>{actionLabel(ev.action)}</td>
                        <td>
                          {ev.previousPlanName ? <span className="muted">{ev.previousPlanName} → </span> : null}
                          <strong>{ev.planName || "—"}</strong>
                        </td>
                        <td className="small muted num">
                          {ev.expiresAt ? formatTimestamp(ev.expiresAt, locale) : t.mySubscription.permanent}
                        </td>
                        <td className="small muted">{ev.actorUsername ? `@${ev.actorUsername}` : "—"}</td>
                        <td className="small muted">{ev.note || "—"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      ) : null}
    </div>
  );
}
