import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import {
  IconArrowDown,
  IconArrowUp,
  IconEdit,
  IconPlan,
  IconPlus,
  IconRefresh,
  IconTrash,
} from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { PageHeader, SwitchRow } from "../../components/Ui";
import { api, isAbortError } from "../../lib/api";
import {
  bytesToMiBString,
  formatBytes,
  formatFileQuota,
  formatKbps,
  formatPrice,
  parseMiBInput,
} from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type {
  AdminPlanView,
  BillingPeriod,
  FileLimitMode,
  PlanFeatureItem,
} from "../../lib/types";

interface PlanFormState {
  name: string;
  slug: string;
  badge: string;
  description: string;
  sortOrder: string;
  enabled: boolean;
  isDefault: boolean;
  currency: string;
  priceInput: string;
  billingPeriod: BillingPeriod;
  durationDaysInput: string;
  devicesUnlimited: boolean;
  maxOwnedDevicesInput: string;
  kbpsUnlimited: boolean;
  maxRelayKbpsInput: string;
  fileLimitMode: FileLimitMode;
  fileLimitMibInput: string;
  sessionsUnlimited: boolean;
  maxConcurrentSessionsInput: string;
  features: PlanFeatureItem[];
}

function emptyFormState(nextSortOrder = 10): PlanFormState {
  return {
    name: "",
    slug: "",
    badge: "",
    description: "",
    sortOrder: String(nextSortOrder),
    enabled: true,
    isDefault: false,
    currency: "CNY",
    priceInput: "0",
    billingPeriod: "monthly",
    durationDaysInput: "30",
    devicesUnlimited: false,
    maxOwnedDevicesInput: "100",
    kbpsUnlimited: true,
    maxRelayKbpsInput: "10240",
    fileLimitMode: "inherit",
    fileLimitMibInput: "50",
    sessionsUnlimited: true,
    maxConcurrentSessionsInput: "5",
    features: [],
  };
}

function formStateFromPlan(p: AdminPlanView): PlanFormState {
  const amount = p.priceCents / 100;
  return {
    name: p.name,
    slug: p.slug,
    badge: p.badge,
    description: p.description,
    sortOrder: String(p.sortOrder),
    enabled: p.enabled,
    isDefault: p.isDefault,
    currency: p.currency || "CNY",
    priceInput: Number.isInteger(amount) ? String(amount) : amount.toFixed(2).replace(/0$/, "").replace(/\.$/, ""),
    billingPeriod: p.billingPeriod,
    durationDaysInput: p.durationDays != null ? String(p.durationDays) : "30",
    devicesUnlimited: p.maxOwnedDevices == null,
    maxOwnedDevicesInput: p.maxOwnedDevices != null ? String(p.maxOwnedDevices) : "100",
    kbpsUnlimited: p.maxRelayKbps == null,
    maxRelayKbpsInput: p.maxRelayKbps != null ? String(p.maxRelayKbps) : "10240",
    fileLimitMode: p.fileLimitMode,
    fileLimitMibInput: p.fileLimitBytes != null ? bytesToMiBString(p.fileLimitBytes) : "50",
    sessionsUnlimited: p.maxConcurrentSessions == null,
    maxConcurrentSessionsInput: p.maxConcurrentSessions != null ? String(p.maxConcurrentSessions) : "5",
    features: p.features.map((f) => ({ ...f })),
  };
}

export function PlansPage() {
  const { t } = useI18n();
  const { toast } = useToast();
  const tRef = useRef(t);
  tRef.current = t;

  const [plans, setPlans] = useState<AdminPlanView[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [modalOpen, setModalOpen] = useState(false);
  const [editing, setEditing] = useState<AdminPlanView | null>(null);
  const [form, setForm] = useState<PlanFormState>(() => emptyFormState());
  const [formError, setFormError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const [deleting, setDeleting] = useState<AdminPlanView | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);

  const abortRef = useRef<AbortController | null>(null);
  const reqSeqRef = useRef(0);

  const load = useCallback(async () => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    const seq = ++reqSeqRef.current;
    setLoading(true);
    try {
      const res = await api.adminListPlans(ac.signal);
      if (reqSeqRef.current !== seq) return;
      setPlans(res.plans);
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

  const billingPeriodLabel = (period: BillingPeriod, durationDays: number | null) => {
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

  const openCreate = () => {
    setEditing(null);
    const maxSort = plans.reduce((m, p) => Math.max(m, p.sortOrder), 0);
    setForm(emptyFormState(maxSort + 10));
    setFormError(null);
    setModalOpen(true);
  };

  const openEdit = (p: AdminPlanView) => {
    setEditing(p);
    setForm(formStateFromPlan(p));
    setFormError(null);
    setModalOpen(true);
  };

  const fillSuggestedFeatures = () => {
    const devVal = form.devicesUnlimited
      ? t.common.unlimited
      : String(Math.max(1, Number.parseInt(form.maxOwnedDevicesInput, 10) || 1));
    const bwParsed = Number.parseInt(form.maxRelayKbpsInput, 10);
    const bwVal = form.kbpsUnlimited
      ? t.plans.quotaBandwidthUnlimited
      : formatKbps(Number.isFinite(bwParsed) ? bwParsed : 10240, t.plans.quotaBandwidthUnlimited);
    const customBytes = form.fileLimitMode === "custom" ? parseMiBInput(form.fileLimitMibInput) : null;
    const fileVal = formatFileQuota(form.fileLimitMode, customBytes, {
      inherit: t.plans.fileModeInherit,
      unlimited: t.plans.fileModeUnlimited,
      disabled: t.plans.fileModeDisabled,
    });
    const sessVal = form.sessionsUnlimited
      ? t.common.unlimited
      : String(Math.max(1, Number.parseInt(form.maxConcurrentSessionsInput, 10) || 1));

    setForm((prev) => ({
      ...prev,
      features: [
        { label: t.plans.defaultDeviceLabel, value: devVal, included: true },
        { label: t.plans.defaultBandwidthLabel, value: bwVal, included: true },
        { label: t.plans.defaultFileLabel, value: fileVal, included: prev.fileLimitMode !== "disabled" },
        { label: t.plans.defaultSessionLabel, value: sessVal, included: true },
      ],
    }));
  };

  const updateFeature = (idx: number, patch: Partial<PlanFeatureItem>) => {
    setForm((prev) => ({
      ...prev,
      features: prev.features.map((f, i) => (i === idx ? { ...f, ...patch } : f)),
    }));
  };

  const moveFeature = (idx: number, dir: -1 | 1) => {
    setForm((prev) => {
      const target = idx + dir;
      if (target < 0 || target >= prev.features.length) return prev;
      const copy = [...prev.features];
      [copy[idx], copy[target]] = [copy[target], copy[idx]];
      return { ...prev, features: copy };
    });
  };

  const removeFeature = (idx: number) => {
    setForm((prev) => ({
      ...prev,
      features: prev.features.filter((_, i) => i !== idx),
    }));
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setFormError(null);

    const name = form.name.trim();
    if (!name) return setFormError(t.plans.validationNameRequired);

    const priceNum = Number(form.priceInput.trim() || "0");
    if (!Number.isFinite(priceNum) || priceNum < 0) {
      return setFormError(t.errors.invalid_plan);
    }
    const priceCents = Math.round(priceNum * 100);

    let durationDays: number | null = null;
    if (form.billingPeriod === "custom_days") {
      const parsedDays = Number.parseInt(form.durationDaysInput, 10);
      if (!Number.isFinite(parsedDays) || parsedDays <= 0) {
        return setFormError(t.plans.validationDurationRequired);
      }
      durationDays = parsedDays;
    } else if (form.billingPeriod === "monthly") {
      durationDays = 30;
    } else if (form.billingPeriod === "quarterly") {
      durationDays = 90;
    } else if (form.billingPeriod === "yearly") {
      durationDays = 365;
    }

    const maxOwnedDevices = form.devicesUnlimited
      ? null
      : Math.max(1, Number.parseInt(form.maxOwnedDevicesInput, 10) || 1);

    let maxRelayKbps: number | null = null;
    if (!form.kbpsUnlimited) {
      const kbps = Number.parseInt(form.maxRelayKbpsInput, 10);
      if (!Number.isFinite(kbps) || kbps < 64) {
        return setFormError(t.plans.validationKbpsMin);
      }
      maxRelayKbps = kbps;
    }

    let fileLimitBytes: number | null = null;
    if (form.fileLimitMode === "custom") {
      const parsedBytes = parseMiBInput(form.fileLimitMibInput);
      if (parsedBytes == null || parsedBytes <= 0) {
        return setFormError(t.plans.validationFileMib);
      }
      fileLimitBytes = parsedBytes;
    }

    const maxConcurrentSessions = form.sessionsUnlimited
      ? null
      : Math.max(1, Number.parseInt(form.maxConcurrentSessionsInput, 10) || 1);

    const cleanedFeatures = form.features
      .map((f) => ({ label: f.label.trim(), value: f.value.trim(), included: f.included }))
      .filter((f) => f.label.length > 0);

    const sortOrder = Number.parseInt(form.sortOrder, 10);
    const payload = {
      name,
      slug: form.slug.trim() || undefined,
      badge: form.badge.trim(),
      description: form.description.trim(),
      sortOrder: Number.isFinite(sortOrder) ? sortOrder : 0,
      enabled: editing?.isDefault ? true : form.enabled,
      isDefault: editing?.isDefault ? true : form.isDefault,
      currency: form.currency.trim() || "CNY",
      priceCents,
      billingPeriod: form.billingPeriod,
      durationDays,
      maxOwnedDevices,
      maxRelayKbps,
      fileLimitMode: form.fileLimitMode,
      fileLimitBytes,
      maxConcurrentSessions,
      features: cleanedFeatures,
    };

    setSaving(true);
    try {
      if (editing) {
        await api.adminUpdatePlan(editing.id, payload);
        toast(t.plans.updatedToast, "good");
      } else {
        await api.adminCreatePlan(payload);
        toast(t.plans.createdToast, "good");
      }
      setModalOpen(false);
      await load();
    } catch (err) {
      setFormError(apiErrorMessage(err, t));
    } finally {
      setSaving(false);
    }
  };

  const handleSetDefault = async (p: AdminPlanView) => {
    setBusyId(p.id);
    try {
      await api.adminSetDefaultPlan(p.id);
      toast(t.plans.setDefaultToast, "good");
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusyId(null);
    }
  };

  const handleToggleEnabled = async (p: AdminPlanView) => {
    setBusyId(p.id);
    try {
      await api.adminUpdatePlan(p.id, { enabled: !p.enabled });
      toast(t.plans.updatedToast, "good");
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async () => {
    if (!deleting) return;
    setSaving(true);
    try {
      await api.adminDeletePlan(deleting.id);
      setDeleting(null);
      toast(t.plans.deletedToast, "good");
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setSaving(false);
    }
  };

  const kbpsPresets = [
    { val: 2048, label: t.plans.preset2M },
    { val: 5120, label: t.plans.preset5M },
    { val: 10240, label: t.plans.preset10M },
    { val: 20480, label: t.plans.preset20M },
    { val: 51200, label: t.plans.preset50M },
  ];

  return (
    <div>
      <PageHeader title={t.plans.title} desc={t.plans.desc}>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load()}>
          <IconRefresh /><span>{t.common.refresh}</span>
        </button>
        <button type="button" className="btn btn-primary btn-sm" onClick={openCreate}>
          <IconPlus /><span>{t.plans.createBtn}</span>
        </button>
      </PageHeader>

      {error ? <div className="alert alert-danger" style={{ marginBottom: "16px" }}>{error}</div> : null}

      {loading && plans.length === 0 ? (
        <div className="card"><div className="empty-state">{t.common.loading}</div></div>
      ) : plans.length === 0 ? (
        <div className="card"><div className="empty-state">{t.common.empty}</div></div>
      ) : (
        <div className="plan-cards-grid">
          {plans.map((p) => (
            <div
              key={p.id}
              className={`plan-card${p.isDefault ? " plan-card-default" : ""}${!p.enabled ? " plan-card-disabled" : ""}`}
            >
              <div className="plan-card-head">
                <div>
                  <div className="plan-card-title">
                    <IconPlan />
                    <span>{p.name}</span>
                    {p.badge ? <span className="badge badge-teal">{p.badge}</span> : null}
                    {p.isDefault ? <span className="badge badge-accent">{t.plans.badgeDefault}</span> : null}
                    {!p.enabled ? <span className="badge badge-warn">{t.common.disabled}</span> : null}
                  </div>
                  <div className="subtle mono small" style={{ marginTop: "4px" }}>
                    {p.slug} · #{p.sortOrder}
                  </div>
                </div>
              </div>

              <div className="plan-price-row">
                <span className="plan-price-main num">
                  {formatPrice(p.priceCents, p.currency, t.plans.badgeFree)}
                </span>
                <span className="muted small">
                  / {billingPeriodLabel(p.billingPeriod, p.durationDays)}
                </span>
              </div>

              {p.description ? <div className="small muted">{p.description}</div> : null}

              <div className="plan-quota-pills">
                <div className="plan-quota-pill">
                  <span className="plan-quota-pill-label">{t.plans.quotaDevices}</span>
                  <span className="plan-quota-pill-val num">
                    {p.maxOwnedDevices == null ? t.common.unlimited : p.maxOwnedDevices}
                  </span>
                </div>
                <div className="plan-quota-pill">
                  <span className="plan-quota-pill-label">{t.plans.quotaBandwidth}</span>
                  <span className="plan-quota-pill-val num">
                    {formatKbps(p.maxRelayKbps, t.plans.quotaBandwidthUnlimited)}
                  </span>
                </div>
                <div className="plan-quota-pill">
                  <span className="plan-quota-pill-label">{t.plans.quotaFileLimit}</span>
                  <span className="plan-quota-pill-val num">
                    {p.fileLimitMode === "custom"
                      ? formatBytes(p.fileLimitBytes)
                      : formatFileQuota(p.fileLimitMode, p.fileLimitBytes, {
                          inherit: t.plans.fileModeInherit,
                          unlimited: t.plans.fileModeUnlimited,
                          disabled: t.plans.fileModeDisabled,
                        })}
                  </span>
                </div>
                <div className="plan-quota-pill">
                  <span className="plan-quota-pill-label">{t.plans.quotaSessions}</span>
                  <span className="plan-quota-pill-val num">
                    {p.maxConcurrentSessions == null ? t.common.unlimited : p.maxConcurrentSessions}
                  </span>
                </div>
              </div>

              {p.features.length > 0 ? (
                <ul className="plan-feature-list">
                  {p.features.map((f, idx) => (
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
              ) : null}

              <div
                style={{
                  marginTop: "auto",
                  paddingTop: "10px",
                  borderTop: "1px solid var(--border)",
                  display: "flex",
                  flexDirection: "column",
                  gap: "10px",
                }}
              >
                <div className="small muted num" style={{ display: "flex", gap: "12px", flexWrap: "wrap" }}>
                  <span>{t.plans.subscribersCount.replace("{n}", String(p.activeSubscriberCount))}</span>
                  <span>{t.plans.effectiveCount.replace("{n}", String(p.effectiveUserCount))}</span>
                </div>
                <div className="row-actions" style={{ flexWrap: "wrap" }}>
                  <button type="button" className="btn btn-secondary btn-sm" onClick={() => openEdit(p)}>
                    <IconEdit /><span>{t.common.edit}</span>
                  </button>
                  {!p.isDefault && p.enabled ? (
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      disabled={busyId === p.id}
                      onClick={() => void handleSetDefault(p)}
                    >
                      <span>{t.plans.setDefaultBtn}</span>
                    </button>
                  ) : null}
                  {!p.isDefault ? (
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      disabled={busyId === p.id}
                      onClick={() => void handleToggleEnabled(p)}
                    >
                      <span>{p.enabled ? t.plans.disableBtn : t.plans.enableBtn}</span>
                    </button>
                  ) : null}
                  {!p.isDefault ? (
                    <button
                      type="button"
                      className="btn btn-danger btn-sm"
                      disabled={busyId === p.id}
                      onClick={() => setDeleting(p)}
                    >
                      <IconTrash /><span>{t.common.delete}</span>
                    </button>
                  ) : null}
                </div>
              </div>
            </div>
          ))}
        </div>
      )}

      <Modal
        open={modalOpen}
        title={editing ? t.plans.editTitle : t.plans.createTitle}
        maxWidth={720}
        onClose={() => { if (!saving) setModalOpen(false); }}
        footer={
          <>
            <button type="button" className="btn btn-secondary" disabled={saving} onClick={() => setModalOpen(false)}>
              {t.common.cancel}
            </button>
            <button type="submit" form="plan-form" className="btn btn-primary" disabled={saving}>
              {saving ? t.common.saving : editing ? t.common.save : t.common.create}
            </button>
          </>
        }
      >
        <form id="plan-form" className="form-stack" onSubmit={(e) => void handleSubmit(e)}>
          {formError ? <div className="alert alert-danger">{formError}</div> : null}

          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="plan-name">{t.plans.fieldName}</label>
              <input
                id="plan-name"
                className="input"
                value={form.name}
                onChange={(e) => setForm((f) => ({ ...f, name: e.target.value }))}
                maxLength={64}
                required
              />
            </div>
            <div className="field">
              <label className="field-label" htmlFor="plan-badge">{t.plans.fieldBadge}</label>
              <input
                id="plan-badge"
                className="input"
                value={form.badge}
                onChange={(e) => setForm((f) => ({ ...f, badge: e.target.value }))}
                maxLength={32}
              />
            </div>
          </div>

          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="plan-slug">{t.plans.fieldSlug}</label>
              <input
                id="plan-slug"
                className="input mono"
                value={form.slug}
                onChange={(e) => setForm((f) => ({ ...f, slug: e.target.value }))}
                maxLength={64}
              />
              <span className="field-hint">{t.plans.fieldSlugHint}</span>
            </div>
            <div className="field">
              <label className="field-label" htmlFor="plan-sort">{t.plans.fieldSortOrder}</label>
              <input
                id="plan-sort"
                type="number"
                className="input num"
                value={form.sortOrder}
                onChange={(e) => setForm((f) => ({ ...f, sortOrder: e.target.value }))}
              />
            </div>
          </div>

          <div className="field">
            <label className="field-label" htmlFor="plan-desc">{t.plans.fieldDesc}</label>
            <input
              id="plan-desc"
              className="input"
              value={form.description}
              onChange={(e) => setForm((f) => ({ ...f, description: e.target.value }))}
              maxLength={256}
            />
          </div>

          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="plan-currency">{t.plans.fieldCurrency}</label>
              <input
                id="plan-currency"
                className="input mono"
                value={form.currency}
                onChange={(e) => setForm((f) => ({ ...f, currency: e.target.value }))}
                maxLength={8}
              />
            </div>
            <div className="field">
              <label className="field-label" htmlFor="plan-price">{t.plans.fieldPrice}</label>
              <input
                id="plan-price"
                type="number"
                min={0}
                step="0.01"
                className="input num"
                value={form.priceInput}
                onChange={(e) => setForm((f) => ({ ...f, priceInput: e.target.value }))}
              />
              <span className="field-hint">{t.plans.fieldPriceHint}</span>
            </div>
          </div>

          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="plan-period">{t.plans.fieldBillingPeriod}</label>
              <select
                id="plan-period"
                className="select"
                value={form.billingPeriod}
                onChange={(e) => setForm((f) => ({ ...f, billingPeriod: e.target.value as BillingPeriod }))}
              >
                <option value="free">{t.plans.periodFree}</option>
                <option value="monthly">{t.plans.periodMonthly}</option>
                <option value="quarterly">{t.plans.periodQuarterly}</option>
                <option value="yearly">{t.plans.periodYearly}</option>
                <option value="lifetime">{t.plans.periodLifetime}</option>
                <option value="custom_days">{t.plans.periodCustomDays}</option>
              </select>
            </div>
            {form.billingPeriod === "custom_days" ? (
              <div className="field">
                <label className="field-label" htmlFor="plan-days">{t.plans.fieldDurationDays}</label>
                <input
                  id="plan-days"
                  type="number"
                  min={1}
                  max={36500}
                  className="input num"
                  value={form.durationDaysInput}
                  onChange={(e) => setForm((f) => ({ ...f, durationDaysInput: e.target.value }))}
                />
              </div>
            ) : <div />}
          </div>

          <div style={{ borderTop: "1px solid var(--border)", paddingTop: "12px" }}>
            <div className="field-label" style={{ marginBottom: "10px" }}>{t.plans.sectionQuotas}</div>
            <div className="form-stack">
              <div className="form-row">
                <div className="field">
                  <label className="field-label" htmlFor="plan-dev">{t.plans.quotaDevices}</label>
                  <input
                    id="plan-dev"
                    type="number"
                    min={1}
                    max={1000000}
                    className="input num"
                    disabled={form.devicesUnlimited}
                    value={form.maxOwnedDevicesInput}
                    onChange={(e) => setForm((f) => ({ ...f, maxOwnedDevicesInput: e.target.value }))}
                  />
                  <SwitchRow
                    checked={form.devicesUnlimited}
                    onChange={(next) => setForm((f) => ({ ...f, devicesUnlimited: next }))}
                    label={t.plans.quotaDevicesUnlimited}
                    muted
                  />
                </div>
                <div className="field">
                  <label className="field-label" htmlFor="plan-sess">{t.plans.quotaSessions}</label>
                  <input
                    id="plan-sess"
                    type="number"
                    min={1}
                    max={100000}
                    className="input num"
                    disabled={form.sessionsUnlimited}
                    value={form.maxConcurrentSessionsInput}
                    onChange={(e) => setForm((f) => ({ ...f, maxConcurrentSessionsInput: e.target.value }))}
                  />
                  <SwitchRow
                    checked={form.sessionsUnlimited}
                    onChange={(next) => setForm((f) => ({ ...f, sessionsUnlimited: next }))}
                    label={t.plans.quotaSessionsUnlimited}
                    muted
                  />
                </div>
              </div>

              <div className="field">
                <label className="field-label" htmlFor="plan-kbps">{t.plans.quotaBandwidth}</label>
                <div className="form-row" style={{ alignItems: "center" }}>
                  <input
                    id="plan-kbps"
                    type="number"
                    min={64}
                    className="input num"
                    disabled={form.kbpsUnlimited}
                    value={form.maxRelayKbpsInput}
                    onChange={(e) => setForm((f) => ({ ...f, maxRelayKbpsInput: e.target.value }))}
                  />
                  <SwitchRow
                    checked={form.kbpsUnlimited}
                    onChange={(next) => setForm((f) => ({ ...f, kbpsUnlimited: next }))}
                    label={t.plans.quotaBandwidthUnlimited}
                    muted
                  />
                </div>
                {!form.kbpsUnlimited ? (
                  <div className="preset-chips">
                    {kbpsPresets.map((pr) => (
                      <button
                        key={pr.val}
                        type="button"
                        className="btn btn-secondary btn-sm"
                        onClick={() => setForm((f) => ({ ...f, maxRelayKbpsInput: String(pr.val) }))}
                      >
                        {pr.label}
                      </button>
                    ))}
                  </div>
                ) : null}
                <span className="field-hint">{t.plans.quotaBandwidthHint}</span>
              </div>

              <div className="form-row">
                <div className="field">
                  <label className="field-label" htmlFor="plan-file-mode">{t.plans.quotaFileLimit}</label>
                  <select
                    id="plan-file-mode"
                    className="select"
                    value={form.fileLimitMode}
                    onChange={(e) => setForm((f) => ({ ...f, fileLimitMode: e.target.value as FileLimitMode }))}
                  >
                    <option value="inherit">{t.plans.fileModeInherit}</option>
                    <option value="unlimited">{t.plans.fileModeUnlimited}</option>
                    <option value="disabled">{t.plans.fileModeDisabled}</option>
                    <option value="custom">{t.plans.fileModeCustom}</option>
                  </select>
                </div>
                {form.fileLimitMode === "custom" ? (
                  <div className="field">
                    <label className="field-label" htmlFor="plan-file-mib">{t.plans.quotaFileMib}</label>
                    <input
                      id="plan-file-mib"
                      type="number"
                      min={1}
                      step="any"
                      className="input num"
                      value={form.fileLimitMibInput}
                      onChange={(e) => setForm((f) => ({ ...f, fileLimitMibInput: e.target.value }))}
                    />
                  </div>
                ) : <div />}
              </div>
            </div>
          </div>

          <div style={{ borderTop: "1px solid var(--border)", paddingTop: "12px" }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "8px", marginBottom: "10px", flexWrap: "wrap" }}>
              <span className="field-label">{t.plans.sectionFeatures}</span>
              <div style={{ display: "flex", gap: "8px", flexWrap: "wrap" }}>
                <button type="button" className="btn btn-secondary btn-sm" onClick={fillSuggestedFeatures}>
                  {t.plans.featuresFillBtn}
                </button>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={() => setForm((f) => ({ ...f, features: [...f.features, { label: "", value: "", included: true }] }))}
                >
                  <IconPlus /><span>{t.plans.featuresAddBtn}</span>
                </button>
              </div>
            </div>

            {form.features.length === 0 ? (
              <div className="small muted">{t.plans.featuresEmpty}</div>
            ) : (
              <div className="form-stack" style={{ gap: "8px" }}>
                {form.features.map((feat, idx) => (
                  <div key={idx} className="plan-feature-editor-row">
                    <input
                      type="checkbox"
                      checked={feat.included}
                      title={t.plans.featureIncluded}
                      aria-label={t.plans.featureIncluded}
                      onChange={(e) => updateFeature(idx, { included: e.target.checked })}
                    />
                    <input
                      className="input"
                      placeholder={t.plans.featureLabelPlaceholder}
                      value={feat.label}
                      maxLength={120}
                      onChange={(e) => updateFeature(idx, { label: e.target.value })}
                    />
                    <input
                      className="input plan-feature-val-input"
                      placeholder={t.plans.featureValuePlaceholder}
                      value={feat.value}
                      maxLength={120}
                      onChange={(e) => updateFeature(idx, { value: e.target.value })}
                    />
                    <div className="row-actions">
                      <button
                        type="button"
                        className="icon-btn"
                        disabled={idx === 0}
                        title={t.plans.featureMoveUp}
                        aria-label={t.plans.featureMoveUp}
                        onClick={() => moveFeature(idx, -1)}
                      >
                        <IconArrowUp />
                      </button>
                      <button
                        type="button"
                        className="icon-btn"
                        disabled={idx === form.features.length - 1}
                        title={t.plans.featureMoveDown}
                        aria-label={t.plans.featureMoveDown}
                        onClick={() => moveFeature(idx, 1)}
                      >
                        <IconArrowDown />
                      </button>
                      <button
                        type="button"
                        className="icon-btn"
                        title={t.plans.featureRemove}
                        aria-label={t.plans.featureRemove}
                        onClick={() => removeFeature(idx)}
                      >
                        <IconTrash />
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>

          <div style={{ borderTop: "1px solid var(--border)", paddingTop: "10px", display: "flex", gap: "18px", flexWrap: "wrap" }}>
            <SwitchRow
              checked={editing?.isDefault ? true : form.enabled}
              disabled={Boolean(editing?.isDefault)}
              onChange={(next) => setForm((f) => ({ ...f, enabled: next }))}
              label={t.plans.fieldEnabled}
            />
            {!editing?.isDefault ? (
              <SwitchRow
                checked={form.isDefault}
                onChange={(next) => setForm((f) => ({ ...f, isDefault: next, enabled: next ? true : f.enabled }))}
                label={t.plans.fieldDefault}
              />
            ) : null}
          </div>
        </form>
      </Modal>

      <ConfirmModal
        open={deleting !== null}
        title={t.plans.deleteTitle}
        body={t.plans.deleteBody.replace("{name}", deleting?.name ?? "")}
        confirmLabel={t.common.delete}
        busy={saving}
        onConfirm={handleDelete}
        onClose={() => setDeleting(null)}
      />
    </div>
  );
}
