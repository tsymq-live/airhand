import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { IconCopy, IconPlus, IconRefresh, IconTrash } from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { PageHeader, useCopyToast } from "../../components/Ui";
import { api, isAbortError } from "../../lib/api";
import { buildInviteUrl, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { AdminPlanView, InviteCodeView } from "../../lib/types";

type ExpiryPreset = "never" | "1d" | "7d" | "30d";
const EXPIRY_SECS: Record<ExpiryPreset, number | undefined> = { never: undefined, "1d": 86400, "7d": 7 * 86400, "30d": 30 * 86400 };

export function InvitesPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const tRef = useRef(t);
  tRef.current = t;
  const handleCopy = useCopyToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";
  const [invites, setInvites] = useState<InviteCodeView[]>([]);
  const [plans, setPlans] = useState<AdminPlanView[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const [maxUses, setMaxUses] = useState("1");
  const [expiry, setExpiry] = useState<ExpiryPreset>("7d");
  const [planId, setPlanId] = useState("");
  const [planDurationDays, setPlanDurationDays] = useState("");
  const [note, setNote] = useState("");
  const [saving, setSaving] = useState(false);
  const [modalError, setModalError] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<InviteCodeView | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const reqSeqRef = useRef(0);

  const load = useCallback(async () => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    const seq = ++reqSeqRef.current;
    setLoading(true);
    try {
      const [res, plansRes] = await Promise.all([
        api.adminListInvites(ac.signal),
        api.adminListPlans(ac.signal).catch(() => ({ plans: [] as AdminPlanView[] })),
      ]);
      if (reqSeqRef.current !== seq) return;
      setInvites(res.invites);
      setPlans(plansRes.plans);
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

  const handleCreate = async (e: FormEvent) => {
    e.preventDefault();
    setModalError(null);
    setSaving(true);
    try {
      const parsedDays = planId && planDurationDays.trim()
        ? Math.max(1, Number.parseInt(planDurationDays.trim(), 10) || 1)
        : undefined;
      await api.adminCreateInvite({
        maxUses: Math.max(1, Number.parseInt(maxUses, 10) || 1),
        expiresInSecs: EXPIRY_SECS[expiry],
        note: note.trim() || undefined,
        planId: planId || undefined,
        planDurationDays: parsedDays,
      });
      setCreateOpen(false);
      toast(t.invites.createdToast, "good");
      await load();
    } catch (err) {
      setModalError(apiErrorMessage(err, t));
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async () => {
    if (!deleting) return;
    setSaving(true);
    try {
      await api.adminDeleteInvite(deleting.code);
      setDeleting(null);
      toast(t.invites.deletedToast, "good");
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setSaving(false);
    }
  };

  const statusBadge = (inv: InviteCodeView) =>
    inv.usedCount >= inv.maxUses ? <span className="badge badge-warn">{t.common.exhausted}</span>
    : inv.expiresAt !== null && inv.expiresAt * 1000 <= Date.now() ? <span className="badge badge-danger">{t.common.expired}</span>
    : <span className="badge badge-good">{t.common.active}</span>;

  return (
    <div>
      <PageHeader title={t.invites.title} desc={t.invites.desc}>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load()}><IconRefresh /><span>{t.common.refresh}</span></button>
        <button
          type="button"
          className="btn btn-primary btn-sm"
          onClick={() => {
            setMaxUses("1");
            setExpiry("7d");
            setPlanId("");
            setPlanDurationDays("");
            setNote("");
            setModalError(null);
            setCreateOpen(true);
          }}
        >
          <IconPlus /><span>{t.invites.createBtn}</span>
        </button>
      </PageHeader>
      <div className="card">
        {error ? <div className="alert alert-danger" style={{ marginBottom: "14px" }}>{error}</div> : null}
        {loading && invites.length === 0 ? <div className="empty-state">{t.common.loading}</div>
        : invites.length === 0 ? <div className="empty-state">{t.common.empty}</div>
        : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr><th>{t.invites.colCode}</th><th>{t.invites.colCreator}</th><th>{t.invites.colPlan}</th><th>{t.invites.colUsage}</th><th>{t.invites.colExpiry}</th><th>{t.invites.colStatus}</th><th>{t.invites.colNote}</th><th>{t.common.actions}</th></tr>
              </thead>
              <tbody>
                {invites.map((inv) => (
                  <tr key={inv.code}>
                    <td>
                      <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                        <code className="mono">{inv.code}</code>
                        <button type="button" className="icon-btn" title={t.common.copy} aria-label={t.common.copy} onClick={() => void handleCopy(inv.code)}><IconCopy /></button>
                      </div>
                    </td>
                    <td className="small muted">{inv.createdByUsername ? `@${inv.createdByUsername}` : t.common.none}</td>
                    <td>
                      {inv.planName ? (
                        <span className="badge badge-teal">
                          {inv.planName}
                          {inv.planDurationDays ? ` (${inv.planDurationDays}d)` : ""}
                        </span>
                      ) : (
                        <span className="small muted">—</span>
                      )}
                    </td>
                    <td className="num">{inv.usedCount} / {inv.maxUses}</td>
                    <td className="small muted num">{inv.expiresAt ? formatTimestamp(inv.expiresAt, locale) : t.invites.expiryNever}</td>
                    <td>{statusBadge(inv)}</td>
                    <td className="small muted">{inv.note || "—"}</td>
                    <td>
                      <div className="row-actions">
                        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void handleCopy(buildInviteUrl(window.location.origin, inv.code))}>
                          <IconCopy /><span>{t.invites.copyLink}</span>
                        </button>
                        <button type="button" className="btn btn-danger btn-sm" onClick={() => setDeleting(inv)}>
                          <IconTrash /><span>{t.common.delete}</span>
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
      <Modal
        open={createOpen}
        title={t.invites.createTitle}
        onClose={() => setCreateOpen(false)}
        footer={<>
          <button type="button" className="btn btn-secondary" disabled={saving} onClick={() => setCreateOpen(false)}>{t.common.cancel}</button>
          <button type="submit" form="create-invite-form" className="btn btn-primary" disabled={saving}>{saving ? t.common.creating : t.common.create}</button>
        </>}
      >
        <form id="create-invite-form" className="form-stack" onSubmit={(e) => void handleCreate(e)}>
          {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="inv-uses">{t.invites.maxUses}</label>
              <input id="inv-uses" type="number" min={1} max={10000} className="input num" value={maxUses} onChange={(e) => setMaxUses(e.target.value)} required />
            </div>
            <div className="field">
              <label className="field-label" htmlFor="inv-expiry">{t.invites.expiresIn}</label>
              <select id="inv-expiry" className="select" value={expiry} onChange={(e) => setExpiry(e.target.value as ExpiryPreset)}>
                <option value="never">{t.invites.expiryNever}</option>
                <option value="1d">{t.invites.expiry1d}</option>
                <option value="7d">{t.invites.expiry7d}</option>
                <option value="30d">{t.invites.expiry30d}</option>
              </select>
            </div>
          </div>
          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="inv-plan">{t.invites.grantPlan}</label>
              <select
                id="inv-plan"
                className="select"
                value={planId}
                onChange={(e) => {
                  const next = e.target.value;
                  setPlanId(next);
                  if (!next) setPlanDurationDays("");
                }}
              >
                <option value="">{t.invites.grantPlanNone}</option>
                {plans.filter((p) => p.enabled).map((p) => (
                  <option key={p.id} value={p.id}>{p.name}</option>
                ))}
              </select>
            </div>
            {planId ? (
              <div className="field">
                <label className="field-label" htmlFor="inv-plan-days">{t.invites.grantDurationDays}</label>
                <input
                  id="inv-plan-days"
                  type="number"
                  min={1}
                  max={36500}
                  className="input num"
                  value={planDurationDays}
                  onChange={(e) => setPlanDurationDays(e.target.value)}
                />
                <span className="field-hint">{t.invites.grantDurationHint}</span>
              </div>
            ) : <div />}
          </div>
          <div className="field">
            <label className="field-label" htmlFor="inv-note">{t.invites.note}</label>
            <input id="inv-note" className="input" value={note} onChange={(e) => setNote(e.target.value)} maxLength={200} />
          </div>
        </form>
      </Modal>
      <ConfirmModal open={deleting !== null} title={t.invites.deleteConfirmTitle} body={t.invites.deleteConfirmBody.replace("{code}", deleting?.code ?? "")} confirmLabel={t.common.delete} busy={saving} onConfirm={handleDelete} onClose={() => setDeleting(null)} />
    </div>
  );
}
