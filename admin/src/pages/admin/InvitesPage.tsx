import { useCallback, useEffect, useState, type FormEvent } from "react";
import { IconCopy, IconPlus, IconRefresh, IconTrash } from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { buildInviteUrl, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { InviteCodeView } from "../../lib/types";

type ExpiryPreset = "never" | "1d" | "7d" | "30d";

async function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // fall through
    }
  }
  try {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

export function InvitesPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [invites, setInvites] = useState<InviteCodeView[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [createOpen, setCreateOpen] = useState(false);
  const [maxUses, setMaxUses] = useState("1");
  const [expiry, setExpiry] = useState<ExpiryPreset>("7d");
  const [note, setNote] = useState("");
  const [saving, setSaving] = useState(false);
  const [modalError, setModalError] = useState<string | null>(null);

  const [deleting, setDeleting] = useState<InviteCodeView | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.adminListInvites();
      setInvites(res.invites);
      setError(null);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void load();
  }, [load]);

  const expirySecsMap: Record<ExpiryPreset, number | undefined> = {
    never: undefined,
    "1d": 86400,
    "7d": 7 * 86400,
    "30d": 30 * 86400,
  };

  const handleCreate = async (e: FormEvent) => {
    e.preventDefault();
    setModalError(null);
    const parsedUses = Math.max(1, Number.parseInt(maxUses, 10) || 1);
    setSaving(true);
    try {
      await api.adminCreateInvite({
        maxUses: parsedUses,
        expiresInSecs: expirySecsMap[expiry],
        note: note.trim() || undefined,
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

  const handleCopy = async (val: string) => {
    const ok = await copyText(val);
    toast(ok ? t.common.copied : t.common.copyFailed, ok ? "good" : "danger");
  };

  const getStatusBadge = (inv: InviteCodeView) => {
    if (inv.usedCount >= inv.maxUses) {
      return <span className="badge badge-warn">{t.common.exhausted}</span>;
    }
    if (inv.expiresAt !== null && inv.expiresAt * 1000 <= Date.now()) {
      return <span className="badge badge-danger">{t.common.expired}</span>;
    }
    return <span className="badge badge-good">{t.common.active}</span>;
  };

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t.invites.title}</h1>
          <p className="page-desc">{t.invites.desc}</p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void load()}
          >
            <IconRefresh />
            <span>{t.common.refresh}</span>
          </button>
          <button
            type="button"
            className="btn btn-primary btn-sm"
            onClick={() => {
              setMaxUses("1");
              setExpiry("7d");
              setNote("");
              setModalError(null);
              setCreateOpen(true);
            }}
          >
            <IconPlus />
            <span>{t.invites.createBtn}</span>
          </button>
        </div>
      </div>

      <div className="card">
        {error ? (
          <div className="alert alert-danger" style={{ marginBottom: "14px" }}>
            {error}
          </div>
        ) : null}

        {loading && invites.length === 0 ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : invites.length === 0 ? (
          <div className="empty-state">{t.common.empty}</div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>{t.invites.colCode}</th>
                  <th>{t.invites.colCreator}</th>
                  <th>{t.invites.colUsage}</th>
                  <th>{t.invites.colExpiry}</th>
                  <th>{t.invites.colStatus}</th>
                  <th>{t.invites.colNote}</th>
                  <th>{t.common.actions}</th>
                </tr>
              </thead>
              <tbody>
                {invites.map((inv) => (
                  <tr key={inv.code}>
                    <td>
                      <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                        <code className="mono">{inv.code}</code>
                        <button
                          type="button"
                          className="icon-btn"
                          title={t.common.copy}
                          aria-label={t.common.copy}
                          onClick={() => void handleCopy(inv.code)}
                        >
                          <IconCopy />
                        </button>
                      </div>
                    </td>
                    <td className="small muted">
                      {inv.createdByUsername ? `@${inv.createdByUsername}` : t.common.none}
                    </td>
                    <td className="num">
                      {inv.usedCount} / {inv.maxUses}
                    </td>
                    <td className="small muted num">
                      {inv.expiresAt
                        ? formatTimestamp(inv.expiresAt, locale)
                        : t.invites.expiryNever}
                    </td>
                    <td>{getStatusBadge(inv)}</td>
                    <td className="small muted">{inv.note || "—"}</td>
                    <td>
                      <div className="row-actions">
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() =>
                            void handleCopy(
                              buildInviteUrl(window.location.origin, inv.code)
                            )
                          }
                        >
                          <IconCopy />
                          <span>{t.invites.copyLink}</span>
                        </button>
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => setDeleting(inv)}
                        >
                          <IconTrash />
                          <span>{t.common.delete}</span>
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
        footer={
          <>
            <button
              type="button"
              className="btn btn-secondary"
              disabled={saving}
              onClick={() => setCreateOpen(false)}
            >
              {t.common.cancel}
            </button>
            <button
              type="submit"
              form="create-invite-form"
              className="btn btn-primary"
              disabled={saving}
            >
              {saving ? t.common.creating : t.common.create}
            </button>
          </>
        }
      >
        <form
          id="create-invite-form"
          className="form-stack"
          onSubmit={(e) => void handleCreate(e)}
        >
          {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="inv-uses">
                {t.invites.maxUses}
              </label>
              <input
                id="inv-uses"
                type="number"
                min={1}
                max={10000}
                className="input num"
                value={maxUses}
                onChange={(e) => setMaxUses(e.target.value)}
                required
              />
            </div>
            <div className="field">
              <label className="field-label" htmlFor="inv-expiry">
                {t.invites.expiresIn}
              </label>
              <select
                id="inv-expiry"
                className="select"
                value={expiry}
                onChange={(e) => setExpiry(e.target.value as ExpiryPreset)}
              >
                <option value="never">{t.invites.expiryNever}</option>
                <option value="1d">{t.invites.expiry1d}</option>
                <option value="7d">{t.invites.expiry7d}</option>
                <option value="30d">{t.invites.expiry30d}</option>
              </select>
            </div>
          </div>
          <div className="field">
            <label className="field-label" htmlFor="inv-note">
              {t.invites.note}
            </label>
            <input
              id="inv-note"
              className="input"
              value={note}
              onChange={(e) => setNote(e.target.value)}
              maxLength={200}
            />
          </div>
        </form>
      </Modal>

      <ConfirmModal
        open={deleting !== null}
        title={t.invites.deleteConfirmTitle}
        body={t.invites.deleteConfirmBody.replace("{code}", deleting?.code ?? "")}
        confirmLabel={t.common.delete}
        busy={saving}
        onConfirm={handleDelete}
        onClose={() => setDeleting(null)}
      />
    </div>
  );
}
