import { useEffect, useRef, useState } from "react";
import QRCode from "qrcode";
import { api, type PaymentOrder, type PaymentPlan } from "../lib/api";
import { refreshAccountState } from "../lib/actions";
import { getLang } from "../lib/i18n";
import { IconCheck, IconClose, IconMonitor, IconGrid, IconBolt, IconArrowRight } from "./Icons";
import "./Paywall.css";

export function Paywall({ currentPlan, onClose }: { currentPlan?: string; onClose: () => void }) {
  const zh = getLang() === "zh";
  const tr = (cn: string, en: string) => zh ? cn : en;
  const account = api.account!;
  const dialog = useRef<HTMLDialogElement>(null);
  const [plans, setPlans] = useState<PaymentPlan[]>();
  const [selected, setSelected] = useState("");
  const [revision, reload] = useState(0);
  const [order, setOrder] = useState<PaymentOrder>();
  const [qr, setQR] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const plan = plans?.find((item) => item.id === selected);
  const groups = new Map<string, PaymentPlan[]>();
  for (const item of plans ?? []) {
    const name = item.name.trim();
    const group = groups.get(name);
    if (group) group.push(item);
    else groups.set(name, [item]);
  }
  const variants = plan ? groups.get(plan.name.trim()) ?? [] : [];
  const choosePlan = (options: PaymentPlan[]) => {
    const samePeriod = options.find((item) => item.billingPeriod === plan?.billingPeriod);
    setSelected((samePeriod ?? options.find((item) => item.billingPeriod === "yearly") ?? options[0]).id);
  };
  const code = order?.status === "pending" ? order.outTradeNo : "";
  const price = (cents: number, currency = "CNY") =>
    new Intl.NumberFormat(zh ? "zh-CN" : "en", { style: "currency", currency: /^[A-Z]{3}$/.test(currency) ? currency : "CNY" }).format(cents / 100);
  const limit = (value: number | null) => value ?? tr("不限", "Unlimited");

  const period = (p: PaymentPlan) => {
    switch (p.billingPeriod) {
      case "monthly": return tr("按月", "Monthly");
      case "quarterly": return tr("按季度", "Quarterly");
      case "yearly": return tr("按年", "Yearly");
      default: return p.durationDays ? tr(`${p.durationDays} 天`, `${p.durationDays} days`) : tr("一次性", "One-time");
    }
  };

  useEffect(() => {
    const element = dialog.current!;
    element.showModal();
    return () => element.close();
  }, []);

  useEffect(() => {
    let active = true;
    account.payment({ action: "plans" }).then(({ plans = [] }) => {
      if (active) { setPlans(plans); setSelected((plans.find((p) => p.billingPeriod === "yearly") ?? plans[0])?.id ?? ""); }
    }).catch(() => { if (active) setError(zh ? "无法加载套餐，请重试。" : "Could not load plans. Try again."); });
    return () => { active = false; };
  }, [account, revision, zh]);

  useEffect(() => {
    if (!code) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const check = async () => {
      try {
        const result = await account.payment({ action: "status", orderNo: code });
        if (!active) return;
        setError("");
        if (result.order) setOrder(result.order);
        if (result.order?.status === "paid") void refreshAccountState().catch(() => {});
        if (result.order && result.order.status !== "pending") return;
      } catch {
        if (active) setError(zh ? "暂时无法确认付款，正在重试。" : "Could not confirm payment. Retrying.");
      }
      if (active) timer = setTimeout(check, 4000);
    };
    timer = setTimeout(check, 3000);
    return () => { active = false; clearTimeout(timer); };
  }, [account, code, zh]);

  async function buy() {
    if (!plan || busy || order) return;
    setBusy(true); setError(""); setQR("");
    try {
      const result = await account.payment({ action: "checkout", planId: plan.id });
      if (!result.order) throw new Error("missing order");
      setOrder(result.order);
      if (result.qrCode) setQR(await QRCode.toDataURL(result.qrCode, { width: 256, margin: 4 }));
    } catch { setError(tr("无法生成付款二维码，请取消未完成的订单后重试。", "Could not create the payment QR code. Cancel any open order and try again.")); }
    finally { setBusy(false); }
  }

  async function cancel() {
    if (!code || busy) return;
    setBusy(true);
    try {
      const { order: confirmed } = await account.payment({ action: "cancel", orderNo: code });
      setError(""); setQR("");
      setOrder(confirmed?.status === "paid" ? confirmed : undefined);
      if (confirmed?.status === "paid") void refreshAccountState().catch(() => {});
    } catch { setError(tr("暂时无法取消订单，请等待状态刷新。", "Could not cancel. Wait for the order status to refresh.")); }
    finally { setBusy(false); }
  }

  return <dialog ref={dialog} className="paywall" aria-labelledby="paywall-title" onCancel={(event) => { event.preventDefault(); if (!busy) onClose(); }}>
    <div className="paywall-scroll" key={order ? "order" : "plans"}>
      <header className="paywall-hero">
        <div className="paywall-glass" aria-hidden="true"><i /><i /><i>+</i></div>
        <button className="paywall-close" type="button" autoFocus disabled={busy} onClick={onClose} aria-label={tr("关闭", "Close")}><IconClose /></button>
        <div className="paywall-brand">AIRHAND <strong>PLUS</strong></div>
        <h1 id="paywall-title">{order ? tr("订单详情", "Order details") : tr("选择适合你的套餐", "Choose your plan")}</h1>
        {currentPlan && <div className="paywall-current">{tr("当前套餐", "Current plan")} · {currentPlan}</div>}
      </header>
      <main className="paywall-content">
        {order ? <section className="paywall-order" aria-live="polite">
          <h2>{order.status === "paid" ? tr("支付成功", "Payment complete") : order.status === "pending" ? tr("支付宝扫码付款", "Scan with Alipay") : tr("订单已结束", "Order ended")}</h2>
          <p>{order.planName} · {price(order.totalAmountCents)}</p>
          {code && qr && <img src={qr} width={208} height={208} alt={tr("支付宝付款二维码", "Alipay payment QR code")} />}
          {code && <p>{tr("付款后会自动确认并刷新套餐。", "Your plan refreshes when payment is confirmed.")}</p>}
          <button className="paywall-action" disabled={busy} onClick={() => code ? void cancel() : onClose()}>
            {code ? tr("取消订单", "Cancel order") : tr("完成", "Done")}
          </button>
        </section> : <>
          {plans === undefined && !error && <p role="status">{tr("正在加载套餐…", "Loading plans…")}</p>}
          {plans === undefined && error && <button className="paywall-action" onClick={() => { setError(""); reload(revision + 1); }}>{tr("重新加载", "Reload")}</button>}
          {plans?.length === 0 && <p>{tr("当前没有可购买的套餐。", "No plans are available to purchase.")}</p>}
          {plan && <div className="paywall-choice">
            {groups.size > 1 && <div className="paywall-tiers" role="group" aria-label={tr("套餐", "Plan")}>
              {Array.from(groups, ([name, options]) => <button type="button" key={name}
                aria-pressed={name === plan.name.trim()} onClick={() => choosePlan(options)} disabled={busy}>{name}</button>)}
            </div>}
            <section className="paywall-details">
              <h2>{plan.name}{plan.badge && <small>{plan.badge}</small>}</h2>
              {plan.description && <p>{plan.description}</p>}
              <div className="paywall-benefits">
                <span><IconMonitor />{tr("设备额度", "Devices")}<b>{limit(plan.maxOwnedDevices)}</b></span>
                <span><IconGrid />{tr("并发会话", "Concurrent sessions")}<b>{limit(plan.maxConcurrentSessions)}</b></span>
                {plan.maxRelayKbps != null && <span><IconBolt />{tr("中继带宽", "Relay bandwidth")}<b>{plan.maxRelayKbps >= 1024 ? `${Number((plan.maxRelayKbps / 1024).toFixed(1))} Mbps` : `${plan.maxRelayKbps} kbps`}</b></span>}
              </div>
              {plan.features.filter(f => f.included).some(f => f.label || f.value) && <div className="paywall-list">
                {plan.features.filter(f => f.included && (f.label || f.value)).map((f, i) =>
                  <span key={i}><IconCheck size={16} />{[f.label, f.value].filter(Boolean).join(" · ")}</span>)}
              </div>}
            </section>
            <h2>{tr("付款周期", "Billing period")}</h2>
            <div className="paywall-periods" role="group" aria-label={tr("付款周期", "Billing period")}>
              {variants.map(p => {
                const duration = p.durationDays ? tr(`${p.durationDays} 天`, `${p.durationDays} days`) : "";
                return <button type="button" key={p.id} aria-pressed={p.id === selected} disabled={busy}
                  onClick={() => setSelected(p.id)}>
                  <span>{period(p)}{p.id === selected && <IconCheck size={18}/>}</span>
                  <b>{price(p.priceCents, p.currency)}</b>
                  {duration && period(p) !== duration && <small>{duration}</small>}
                </button>;
              })}
            </div>
          </div>}
        </>}
        {error && <p className="paywall-error" role="alert">{error}</p>}
      </main>
    </div>
    {!order && plan && <footer className="paywall-footer"><div aria-live="polite"><small>{tr("本次应付", "Due now")} · {plan.name} · {period(plan)}</small><b>{price(plan.priceCents, plan.currency)}</b></div>
      <button className="paywall-action" disabled={busy} onClick={() => void buy()}>{busy ? tr("正在创建订单…", "Creating order…") : tr("支付宝扫码支付", "Pay with Alipay")} <IconArrowRight/></button>
    </footer>}
  </dialog>;
}
