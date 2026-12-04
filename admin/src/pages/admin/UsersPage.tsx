import { useCallback, useEffect, useState, type FormEvent } from "react";
import {
  IconEdit,
  IconPlus,
  IconRefresh,
  IconSearch,
  IconTrash,
} from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { AdminUserView, UserRecord } from "../../lib/types";

interface UsersPageProps {
  currentUser: UserRecord;
}

export function UsersPage({ currentUser }: UsersPageProps) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [users, setUsers] = useState<AdminUserView[]>([]);
  const [search, setSearch] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [createOpen, setCreateOpen] = useState(false);
  const [createUsername, setCreateUsername] = useState("");
  const [createPassword, setCreatePassword] = useState("");
  const [createDisplayName, setCreateDisplayName] = useState("");
  const [createEmail, setCreateEmail] = useState("");
  const [createRole, setCreateRole] = useState<"user" | "admin">("user");
  const [saving, setSaving] = useState(false);
  const [modalError, setModalError] = useState<string | null>(null);

  const [editing, setEditing] = useState<AdminUserView | null>(null);
  const [editRole, setEditRole] = useState<"user" | "admin">("user");
  const [editDisplayName, setEditDisplayName] = useState("");
  const [editEmail, setEditEmail] = useState("");
  const [editPassword, setEditPassword] = useState("");
  const [editDisabled, setEditDisabled] = useState(false);

  const [deleting, setDeleting] = useState<AdminUserView | null>(null);

  const load = useCallback(
    async (q?: string) => {
      setLoading(true);
      try {
        const res = await api.adminListUsers(q);
        setUsers(res.users);
        setError(null);
      } catch (err) {
        setError(apiErrorMessage(err, t));
      } finally {
        setLoading(false);
      }
    },
    [t]
  );

  useEffect(() => {
    void load("");
  }, [load]);

  const handleSearch = (e: FormEvent) => {
    e.preventDefault();
    void load(search);
  };

  const openCreate = () => {
    setCreateUsername("");
    setCreatePassword("");
    setCreateDisplayName("");
    setCreateEmail("");
    setCreateRole("user");
    setModalError(null);
    setCreateOpen(true);
  };

  const handleCreate = async (e: FormEvent) => {
    e.preventDefault();
    setModalError(null);
    setSaving(true);
    try {
      await api.adminCreateUser({
        username: createUsername.trim(),
        password: createPassword,
        displayName: createDisplayName.trim() || undefined,
        email: createEmail.trim() || undefined,
        role: createRole,
      });
      setCreateOpen(false);
      toast(t.users.createdToast, "good");
      await load(search);
    } catch (err) {
      setModalError(apiErrorMessage(err, t));
    } finally {
      setSaving(false);
    }
  };

  const openEdit = (user: AdminUserView) => {
    setEditing(user);
    setEditRole(user.role === "admin" ? "admin" : "user");
    setEditDisplayName(user.displayName);
    setEditEmail(user.email);
    setEditPassword("");
    setEditDisabled(user.disabled);
    setModalError(null);
  };

  const handleEdit = async (e: FormEvent) => {
    if (!editing) return;
    e.preventDefault();
    setModalError(null);
    setSaving(true);
    try {
      await api.adminUpdateUser(editing.id, {
        role: editRole,
        displayName: editDisplayName.trim(),
        email: editEmail.trim(),
        disabled: editDisabled,
        ...(editPassword ? { password: editPassword } : {}),
      });
      setEditing(null);
      toast(t.users.updatedToast, "good");
      await load(search);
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
      await api.adminDeleteUser(deleting.id);
      setDeleting(null);
      toast(t.users.deletedToast, "good");
      await load(search);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setSaving(false);
    }
  };

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t.users.title}</h1>
          <p className="page-desc">{t.users.desc}</p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void load(search)}
          >
            <IconRefresh />
            <span>{t.common.refresh}</span>
          </button>
          <button
            type="button"
            className="btn btn-primary btn-sm"
            onClick={openCreate}
          >
            <IconPlus />
            <span>{t.users.createBtn}</span>
          </button>
        </div>
      </div>

      <div className="card">
        <form className="toolbar" onSubmit={handleSearch}>
          <div className="search-box">
            <input
              className="input input-sm"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder={t.users.searchPlaceholder}
              aria-label={t.common.search}
            />
          </div>
          <button type="submit" className="btn btn-secondary btn-sm">
            <IconSearch />
            <span>{t.common.search}</span>
          </button>
        </form>

        {error ? (
          <div className="alert alert-danger" style={{ marginBottom: "14px" }}>
            {error}
          </div>
        ) : null}

        {loading && users.length === 0 ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : users.length === 0 ? (
          <div className="empty-state">{t.common.empty}</div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>{t.users.colUser}</th>
                  <th>{t.users.colRole}</th>
                  <th>{t.users.colOAuth}</th>
                  <th>{t.users.colDevices}</th>
                  <th>{t.users.colStatus}</th>
                  <th>{t.users.colLastLogin}</th>
                  <th>{t.common.actions}</th>
                </tr>
              </thead>
              <tbody>
                {users.map((u) => (
                  <tr key={u.id}>
                    <td>
                      <div style={{ fontWeight: 600 }}>
                        {u.displayName || u.username}
                      </div>
                      <div className="small muted mono">
                        @{u.username}
                        {u.email ? ` · ${u.email}` : ""}
                      </div>
                    </td>
                    <td>
                      <span
                        className={`badge ${
                          u.role === "admin" ? "badge-accent" : "badge-neutral"
                        }`}
                      >
                        {u.role === "admin"
                          ? t.common.adminRole
                          : t.common.userRole}
                      </span>
                    </td>
                    <td>
                      {u.oauthProviders.length === 0 ? (
                        <span className="muted">—</span>
                      ) : (
                        <div style={{ display: "flex", gap: "4px", flexWrap: "wrap" }}>
                          {u.oauthProviders.map((p) => (
                            <span key={p} className="badge badge-neutral mono">
                              {p}
                            </span>
                          ))}
                        </div>
                      )}
                    </td>
                    <td className="num">{u.deviceCount}</td>
                    <td>
                      <span
                        className={`badge ${
                          u.disabled ? "badge-danger" : "badge-good"
                        }`}
                      >
                        {u.disabled ? t.common.disabled : t.common.enabled}
                      </span>
                    </td>
                    <td className="small muted num">
                      {u.lastLoginAt
                        ? formatTimestamp(u.lastLoginAt, locale)
                        : t.common.none}
                    </td>
                    <td>
                      <div className="row-actions">
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() => openEdit(u)}
                        >
                          <IconEdit />
                          <span>{t.common.edit}</span>
                        </button>
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          disabled={u.id === currentUser.id}
                          onClick={() => setDeleting(u)}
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
        title={t.users.createTitle}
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
              form="create-user-form"
              className="btn btn-primary"
              disabled={saving}
            >
              {saving ? t.common.creating : t.common.create}
            </button>
          </>
        }
      >
        <form
          id="create-user-form"
          className="form-stack"
          onSubmit={(e) => void handleCreate(e)}
        >
          {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
          <div className="field">
            <label className="field-label" htmlFor="cu-username">
              {t.auth.username}
            </label>
            <input
              id="cu-username"
              className="input"
              value={createUsername}
              onChange={(e) => setCreateUsername(e.target.value)}
              required
              minLength={3}
              maxLength={32}
            />
          </div>
          <div className="field">
            <label className="field-label" htmlFor="cu-password">
              {t.auth.password}
            </label>
            <input
              id="cu-password"
              type="password"
              className="input"
              value={createPassword}
              onChange={(e) => setCreatePassword(e.target.value)}
              required
              minLength={8}
              maxLength={128}
            />
          </div>
          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="cu-display">
                {t.auth.displayName}
              </label>
              <input
                id="cu-display"
                className="input"
                value={createDisplayName}
                onChange={(e) => setCreateDisplayName(e.target.value)}
                maxLength={64}
              />
            </div>
            <div className="field">
              <label className="field-label" htmlFor="cu-role">
                {t.users.role}
              </label>
              <select
                id="cu-role"
                className="select"
                value={createRole}
                onChange={(e) =>
                  setCreateRole(e.target.value === "admin" ? "admin" : "user")
                }
              >
                <option value="user">{t.common.userRole}</option>
                <option value="admin">{t.common.adminRole}</option>
              </select>
            </div>
          </div>
          <div className="field">
            <label className="field-label" htmlFor="cu-email">
              {t.users.email}
            </label>
            <input
              id="cu-email"
              type="email"
              className="input"
              value={createEmail}
              onChange={(e) => setCreateEmail(e.target.value)}
            />
          </div>
        </form>
      </Modal>

      <Modal
        open={editing !== null}
        title={
          editing
            ? `${t.users.editTitle} (@${editing.username})`
            : t.users.editTitle
        }
        onClose={() => setEditing(null)}
        footer={
          <>
            <button
              type="button"
              className="btn btn-secondary"
              disabled={saving}
              onClick={() => setEditing(null)}
            >
              {t.common.cancel}
            </button>
            <button
              type="submit"
              form="edit-user-form"
              className="btn btn-primary"
              disabled={saving}
            >
              {saving ? t.common.saving : t.common.save}
            </button>
          </>
        }
      >
        <form
          id="edit-user-form"
          className="form-stack"
          onSubmit={(e) => void handleEdit(e)}
        >
          {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="eu-display">
                {t.auth.displayName}
              </label>
              <input
                id="eu-display"
                className="input"
                value={editDisplayName}
                onChange={(e) => setEditDisplayName(e.target.value)}
                maxLength={64}
              />
            </div>
            <div className="field">
              <label className="field-label" htmlFor="eu-role">
                {t.users.role}
              </label>
              <select
                id="eu-role"
                className="select"
                value={editRole}
                onChange={(e) =>
                  setEditRole(e.target.value === "admin" ? "admin" : "user")
                }
              >
                <option value="user">{t.common.userRole}</option>
                <option value="admin">{t.common.adminRole}</option>
              </select>
            </div>
          </div>
          <div className="field">
            <label className="field-label" htmlFor="eu-email">
              {t.users.email}
            </label>
            <input
              id="eu-email"
              type="email"
              className="input"
              value={editEmail}
              onChange={(e) => setEditEmail(e.target.value)}
            />
          </div>
          <div className="field">
            <label className="field-label" htmlFor="eu-pass">
              {t.users.newPasswordOptional}
            </label>
            <input
              id="eu-pass"
              type="password"
              className="input"
              value={editPassword}
              onChange={(e) => setEditPassword(e.target.value)}
              minLength={8}
              maxLength={128}
            />
          </div>
          <div className="switch-row">
            <button
              type="button"
              role="switch"
              aria-checked={editDisabled}
              className={`switch${editDisabled ? " on" : ""}`}
              onClick={() => setEditDisabled((v) => !v)}
              aria-label={t.users.disabledSwitch}
            />
            <span className="small">{t.users.disabledSwitch}</span>
          </div>
        </form>
      </Modal>

      <ConfirmModal
        open={deleting !== null}
        title={t.users.deleteConfirmTitle}
        body={t.users.deleteConfirmBody.replace(
          "{name}",
          deleting ? deleting.displayName || deleting.username : ""
        )}
        confirmLabel={t.common.delete}
        busy={saving}
        onConfirm={handleDelete}
        onClose={() => setDeleting(null)}
      />
    </div>
  );
}
