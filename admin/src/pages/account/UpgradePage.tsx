import { useCallback, useEffect, useMemo, useState } from "react";
import QRCode from "qrcode";
import { IconMessageSquare, IconPlan, IconSessions } from "../../components/Icons";
import { PageHeader } from "../../components/Ui";
import { api, ApiRequestError } from "../../lib/api";
import { formatPrice } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { PaymentOrderRecord, SubscriptionPlanRecord } from "../../lib/types";

export function UpgradePage() {
  const { t } = useI18n();
  const [currentPlan, setCurrentPlan] = useState<{ name: string; badge: string } | null>(null);
  const [plans, setPlans] = useState<SubscriptionPlanRecord[]>([]);
  const [busyPlanId, setBusyPlanId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [order, setOrder] = useState<PaymentOrderRecord | null>(null);
  const [qrCode, setQrCode] = useState<string | null>(null);
  const [qrImage, setQrImage] = useState<string | null>(null);
  const [activeOrderNo, setActiveOrderNo] = useState<string | null>(null);
  const orderNo = useMemo(() => new URLSearchParams(window.location.search).get("out_trade_no"), []);
  const watchedOrderNo = orderNo ?? activeOrderNo;

  const load = useCallback(async () => {
    setError(null);
    try {
      const [subscription, available] = await Promise.all([api.accountSubscription(), api.accountPaidPlans()]);
      setCurrentPlan({ name: subscription.subscription.effectivePlan.name, badge: subscription.subscription.effectivePlan.badge });
      setPlans(available.plans);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    }
  }, [t]);

  useEffect(() => { void load(); }, [load]);

  useEffect(() => {
    if (!watchedOrderNo) return;
    let active = true;
    let timer = 0;
    const check = async () => {
      try {
        const result = await api.accountPaymentOrder(watchedOrderNo);
        if (!active) return;
        setOrder(result.order);
        if (result.order.status === "paid") {
          setNotice(t.upgrade.paymentPaid);
          await load();
          return;
        }
        if (result.order.status === "pending") timer = window.setTimeout(() => void check(), 3000);
      } catch (err) {
        if (active) setError(apiErrorMessage(err, t));
      }
    };
    void check();
    return () => { active = false; window.clearTimeout(timer); };
  }, [load, watchedOrderNo, t]);

  useEffect(() => {
    let active = true;
    if (!qrCode) { setQrImage(null); return () => { active = false; }; }
    void QRCode.toDataURL(qrCode, { width: 256, margin: 2, errorCorrectionLevel: "M" })
      .then((image) => { if (active) setQrImage(image); })
      .catch(() => { if (active) setError(t.upgrade.paymentUnavailable); });
    return () => { active = false; };
  }, [qrCode, t]);

  const purchase = async (plan: SubscriptionPlanRecord) => {
    setBusyPlanId(plan.id);
    setError(null);
    setNotice(null);
    try {
      const result = await api.createPaymentCheckout(plan.id);
      setOrder(result.order);
      setActiveOrderNo(result.order.outTradeNo);
      setQrCode(result.qrCode);
    } catch (err) {
      if (err instanceof ApiRequestError && err.code === "payment_not_configured") setError(t.upgrade.paymentUnavailable);
      else setError(apiErrorMessage(err, t));
    } finally {
      setBusyPlanId(null);
    }
  };

  const periodLabel = (plan: SubscriptionPlanRecord) => {
    switch (plan.billingPeriod) {
      case "free": return t.plans.periodFree;
      case "monthly": return t.plans.periodMonthly;
      case "quarterly": return t.plans.periodQuarterly;
      case "yearly": return t.plans.periodYearly;
      case "lifetime": return t.plans.periodLifetime;
      case "custom_days": return plan.durationDays ? `${plan.durationDays}d` : t.plans.periodCustomDays;
    }
  };

  return (
    <div className="upgrade-page">
      <PageHeader title={t.upgrade.title} desc={t.upgrade.description} />
      <section className="upgrade-hero card">
        <div className="upgrade-hero-mark"><IconPlan /></div>
        <span className="badge badge-accent">{t.upgrade.eyebrow}</span>
        <h2>{t.upgrade.headline}</h2>
        <p>{t.upgrade.body}</p>
        <div className="upgrade-benefits">
          <div><IconPlan /><span>{t.upgrade.benefitDevices}</span></div>
          <div><IconSessions /><span>{t.upgrade.benefitSessions}</span></div>
          <div><IconMessageSquare /><span>{t.upgrade.benefitRelay}</span></div>
        </div>
        {currentPlan && (
          <div className="upgrade-current-plan">
            <span className="muted small">{t.upgrade.currentPlan}</span>
            <strong>{currentPlan.name}</strong>
            {currentPlan.badge && <span className="badge badge-teal">{currentPlan.badge}</span>}
            <a href="/manage/account/subscription">{t.upgrade.viewPlan}</a>
          </div>
        )}
        {order?.status === "pending" && <div className="upgrade-note">{t.upgrade.paymentPending}: <span className="mono">{order.outTradeNo}</span></div>}
        {notice && <div className="upgrade-feedback success">{notice}</div>}
        {error && <div className="upgrade-feedback error">{error}</div>}
        <div className="upgrade-plan-grid">
          {plans.map((plan) => (
            <article className="upgrade-plan-card" key={plan.id}>
              <div className="upgrade-plan-heading">
                <div><h3>{plan.name}</h3>{plan.badge && <span className="badge badge-teal">{plan.badge}</span>}</div>
                <span className="upgrade-price">{formatPrice(plan.priceCents, plan.currency, t.plans.periodFree)}<small> / {periodLabel(plan)}</small></span>
              </div>
              {plan.description && <p className="upgrade-plan-description">{plan.description}</p>}
              {plan.features.length > 0 && <ul>{plan.features.map((feature, index) => <li key={`${plan.id}-${index}`}>{feature.included ? "✓" : "–"} {feature.label}{feature.value ? ` · ${feature.value}` : ""}</li>)}</ul>}
              <button className="btn btn-primary btn-full" disabled={busyPlanId !== null} onClick={() => void purchase(plan)}>
                {busyPlanId === plan.id ? t.upgrade.purchasing : t.upgrade.purchase}
              </button>
            </article>
          ))}
          {plans.length === 0 && <div className="upgrade-plan-empty">{t.upgrade.noPlans}</div>}
        </div>
        <div className="upgrade-note">{t.upgrade.paymentHelp}</div>
      </section>
      {qrCode && order?.status === "pending" && (
        <div className="payment-qr-overlay" role="presentation" onMouseDown={(event) => { if (event.target === event.currentTarget) setQrCode(null); }}>
          <section className="payment-qr-dialog" role="dialog" aria-modal="true" aria-labelledby="payment-qr-title">
            <button type="button" className="payment-qr-close" aria-label={t.common.close} onClick={() => setQrCode(null)}>×</button>
            <h2 id="payment-qr-title">{t.upgrade.qrTitle}</h2>
            <p>{t.upgrade.qrInstruction}</p>
            <div className="payment-qr-box">{qrImage ? <img src={qrImage} alt={t.upgrade.qrAlt} /> : <span>{t.upgrade.qrLoading}</span>}</div>
            <strong>{formatPrice(order.totalAmountCents, "CNY", t.plans.periodFree)}</strong>
            <small>{t.upgrade.qrOrder}：{order.outTradeNo}</small>
            <div className="payment-qr-status">{t.upgrade.qrAutoUpdate}</div>
          </section>
        </div>
      )}
    </div>
  );
}
