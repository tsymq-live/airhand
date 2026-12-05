import { useCallback, useEffect, useState, type FormEvent } from "react";
import { BatchActionBar } from "../../components/BatchActionBar";
import { Drawer } from "../../components/Drawer";
import { FilterBar } from "../../components/FilterBar";
import {
  IconEdit,
  IconEye,
  IconPlus,
  IconPower,
  IconRefresh,
  IconTrash,
} from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { Pagination } from "../../components/Pagination";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { formatControlCode, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type {
  AdminUserDetail,
  AdminUserView,
  BatchUsersAction,
  UserRecord,
} from "../../lib/types";

interface UsersPageProps {
  currentUser: UserRecord;
}

type DetailTab = "profile" | "devices" | "sessions" | "oauth" | "connections" | "audits";

export function UsersPage({ currentUser }: UsersPageProps) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [users, setUsers] = useState<AdminUserView[]>([]);
  const [total, setTotal] = useState(0);
  const [searchInput, setSearchInput] = useState("");
  const [appliedSearch, setAppliedSearch] = useState("");
  const [roleFilter, setRoleFilter] = useState("all");
  const [statusFilter, setStatusFilter] = useState("all");
  const [limit, setLimit] = useState(25);
  const [offset, setOffset] = useState(0);

  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [batchConfirm, setBatchConfirm] = useState<BatchUsersAction | null>(null);

  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [createOpen, setCreateOpen] = useState(false);
  const [createUsername, setCreateUsername] = useState("");
  const [createPassword, setCreatePassword] = useState("");
  const [createDisplayName, setCreateDisplayName] = useState("");
  const [createEmail, setCreateEmail] = useState("");
  const [createEmailVerified, setCreateEmailVerified] = useState(false);
  const [createRole, setCreateRole] = useState<"user" | "admin">("user");
  const [saving, setSaving] = useState(false);
  const [modalError, setModalError] = useState<string | null>(null);

  const [editing, setEditing] = useState<AdminUserView | null>(null);
  const [editRole, setEditRole] = useState<"user" | "admin">("user");
  const [editDisplayName, setEditDisplayName] = useState("");
  const [editEmail, setEditEmail] = useState("");
  const [editEmailVerified, setEditEmailVerified] = useState(false);
  const [editPassword, setEditPassword] = useState("");
  const [editDisabled, setEditDisabled] = useState(false);

  const [deleting, setDeleting] = useState<AdminUserView | null>(null);

  const [detailUserId, setDetailUserId] = useState<string | null>(null);
  const [detailTab, setDetailTab] = useState<DetailTab>("profile");
  const [detailData, setDetailData] = useState<AdminUserDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [revokeAllOpen, setRevokeAllOpen] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.adminListUsers({
        q: appliedSearch || undefined,
        role: roleFilter === "all" ? undefined : roleFilter,
        status: statusFilter === "all" ? undefined : statusFilter,
        limit,
        offset,
      });
      setUsers(res.users);
      setTotal(res.total);
      setSelectedIds([]);
      setError(null);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [appliedSearch, roleFilter, statusFilter, limit, offset, t]);

  useEffect(() => {
    void load();
  }, [load]);

  const loadDetail = useCallback(
    async (userId: string) => {
      setDetailLoading(true);
      try {
        const data = await api.adminUserDetail(userId);
        setDetailData(data);
        setDetailError(null);
      } catch (err) {
        setDetailError(apiErrorMessage(err, t));
      } finally {
        setDetailLoading(false);
      }
    },
    [t]
  );

  const openDetail = (userId: string) => {
    setDetailUserId(userId);
    setDetailTab("profile");
    setDetailData(null);
    setDetailError(null);
    void loadDetail(userId);
  };

  const handleSearch = () => {
    setOffset(0);
    setAppliedSearch(searchInput.trim());
  };

  const handleReset = () => {
    setSearchInput("");
    setAppliedSearch("");
    setRoleFilter("all");
    setStatusFilter("all");
    setOffset(0);
  };

  const toggleSelect = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id]
    );
  };

  const allOnPageSelected =
    users.length > 0 && users.every((u) => selectedIds.includes(u.id));

  const toggleSelectAll = () => {
    if (allOnPageSelected) {
      setSelectedIds([]);
    } else {
      setSelectedIds(users.map((u) => u.id));
    }
  };

  const handleBatchConfirm = async () => {
    if (!batchConfirm || selectedIds.length === 0) return;
    setSaving(true);
    try {
      const res = await api.adminBatchUsers(selectedIds, batchConfirm);
      setBatchConfirm(null);
      toast(
        t.users.batchResultToast
          .replace("{affected}", String(res.affected))
          .replace("{skipped}", String(res.skipped)),
        "good"
      );
      await load();
      if (detailUserId && selectedIds.includes(detailUserId)) {
        void loadDetail(detailUserId);
      }
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setSaving(false);
    }
  };

  const handleRevokeAll = async () => {
    if (!detailData) return;
    setSaving(true);
    try {
      const res = await api.adminRevokeUserSessions(detailData.user.id);
      setRevokeAllOpen(false);
      toast(
        t.users.revokeAllToast
          .replace("{revoked}", String(res.revoked))
          .replace("{kicked}", String(res.kickedActive)),
        "good"
      );
      await loadDetail(detailData.user.id);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setSaving(false);
    }
  };

  const handleRevokeSingleSession = async (sessionId: string) => {
    if (!detailData) return;
    try {
      await api.adminRevokeSingleUserSession(detailData.user.id, sessionId);
      toast(t.users.revokeSessionToast, "good");
      await loadDetail(detailData.user.id);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    }
  };

  const openCreate = () => {
    setCreateUsername("");
    setCreatePassword("");
    setCreateDisplayName("");
    setCreateEmail("");
    setCreateEmailVerified(false);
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
        ...(createEmail.trim() ? { emailVerified: createEmailVerified } : {}),
      });
      setCreateOpen(false);
      toast(t.users.createdToast, "good");
      await load();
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
    setEditEmailVerified(Boolean(user.emailVerified));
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
        emailVerified: editEmail.trim() ? editEmailVerified : false,
        disabled: editDisabled,
        ...(editPassword ? { password: editPassword } : {}),
      });
      const editedId = editing.id;
      setEditing(null);
      toast(t.users.updatedToast, "good");
      await load();
      if (detailUserId === editedId) {
        void loadDetail(editedId);
      }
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
      const deletedId = deleting.id;
      await api.adminDeleteUser(deletedId);
      setDeleting(null);
      if (detailUserId === deletedId) {
        setDetailUserId(null);
        setDetailData(null);
      }
      toast(t.users.deletedToast, "good");
      await load();
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setSaving(false);
    }
  };

  const batchConfirmBody =
    batchConfirm === "disable"
      ? t.users.batchDisableBody.replace("{n}", String(selectedIds.length))
      : batchConfirm === "enable"
      ? t.users.batchEnableBody.replace("{n}", String(selectedIds.length))
      : t.users.batchRevokeBody.replace("{n}", String(selectedIds.length));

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
            onClick={() => void load()}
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
        <FilterBar onSubmit={handleSearch} onReset={handleReset}>
          <div className="search-box">
            <input
              className="input input-sm"
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
              placeholder={t.users.searchPlaceholder}
              aria-label={t.common.search}
            />
          </div>
          <select
            className="select select-sm"
            value={roleFilter}
            aria-label={t.users.colRole}
            onChange={(e) => {
              setRoleFilter(e.target.value);
              setOffset(0);
            }}
          >
            <option value="all">{t.users.roleAll}</option>
            <option value="admin">{t.common.adminRole}</option>
            <option value="user">{t.common.userRole}</option>
          </select>
          <select
            className="select select-sm"
            value={statusFilter}
            aria-label={t.users.colStatus}
            onChange={(e) => {
              setStatusFilter(e.target.value);
              setOffset(0);
            }}
          >
            <option value="all">{t.users.statusAll}</option>
            <option value="active">{t.users.statusActive}</option>
            <option value="disabled">{t.users.statusDisabled}</option>
          </select>
        </FilterBar>

        <BatchActionBar
          count={selectedIds.length}
          onClear={() => setSelectedIds([])}
        >
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => setBatchConfirm("enable")}
          >
            {t.users.batchEnable}
          </button>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => setBatchConfirm("revoke_sessions")}
          >
            <IconPower />
            <span>{t.users.batchRevoke}</span>
          </button>
          <button
            type="button"
            className="btn btn-danger btn-sm"
            onClick={() => setBatchConfirm("disable")}
          >
            {t.users.batchDisable}
          </button>
        </BatchActionBar>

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
                  <th className="table-check-col">
                    <input
                      type="checkbox"
                      className="table-check"
                      checked={allOnPageSelected}
                      onChange={toggleSelectAll}
                      aria-label={t.common.selectAll}
                    />
                  </th>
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
                    <td className="table-check-col">
                      <input
                        type="checkbox"
                        className="table-check"
                        checked={selectedIds.includes(u.id)}
                        onChange={() => toggleSelect(u.id)}
                        aria-label={u.username}
                      />
                    </td>
                    <td>
                      <button
                        type="button"
                        className="link-btn"
                        onClick={() => openDetail(u.id)}
                      >
                        {u.displayName || u.username}
                      </button>
                      <div className="small muted mono" style={{ display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" }}>
                        <span>@{u.username}</span>
                        {u.email ? (
                          <>
                            <span>· {u.email}</span>
                            <span
                              className={`badge ${
                                u.emailVerified ? "badge-good" : "badge-warn"
                              }`}
                            >
                              {u.emailVerified
                                ? t.users.emailVerifiedTrue
                                : t.users.emailVerifiedFalse}
                            </span>
                          </>
                        ) : null}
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
                          onClick={() => openDetail(u.id)}
                          aria-label={t.common.viewDetail}
                          title={t.common.viewDetail}
                        >
                          <IconEye />
                        </button>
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

        <Pagination
          total={total}
          limit={limit}
          offset={offset}
          loading={loading}
          onChange={(nextOffset, nextLimit) => {
            setLimit(nextLimit);
            setOffset(nextOffset);
          }}
        />
      </div>

      <Drawer
        open={detailUserId !== null}
        title={
          detailData
            ? `${t.users.detailTitle}: ${detailData.user.displayName || detailData.user.username}`
            : t.users.detailTitle
        }
        subtitle={detailData ? `@${detailData.user.username} · ${detailData.user.id}` : detailUserId ?? undefined}
        onClose={() => setDetailUserId(null)}
        headerActions={
          detailUserId ? (
            <>
              {detailData ? (
                <button
                  type="button"
                  className="btn btn-danger btn-sm"
                  onClick={() => setRevokeAllOpen(true)}
                >
                  <IconPower />
                  <span>{t.users.revokeAllSessions}</span>
                </button>
              ) : null}
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                disabled={detailLoading}
                onClick={() => void loadDetail(detailUserId)}
              >
                <IconRefresh />
              </button>
            </>
          ) : null
        }
      >
        {detailError ? <div className="alert alert-danger">{detailError}</div> : null}
        {detailLoading && !detailData ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : detailData ? (
          <>
            <div className="tabs" style={{ flexWrap: "wrap" }}>
              {(
                [
                  ["profile", t.users.tabProfile],
                  ["devices", `${t.users.tabDevices} (${detailData.boundDevices.length})`],
                  ["sessions", `${t.users.tabSessions} (${detailData.sessions.length})`],
                  ["oauth", `${t.users.tabOAuth} (${detailData.oauthIdentities.length})`],
                  ["connections", `${t.users.tabConnections} (${detailData.recentConnections.length})`],
                  ["audits", `${t.users.tabAudits} (${detailData.recentAudits.length})`],
                ] as Array<[DetailTab, string]>
              ).map(([tabKey, label]) => (
                <button
                  key={tabKey}
                  type="button"
                  className={`tab-btn${detailTab === tabKey ? " active" : ""}`}
                  onClick={() => setDetailTab(tabKey)}
                >
                  {label}
                </button>
              ))}
            </div>

            {detailTab === "profile" ? (
              <div className="drawer-kv-grid">
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.auth.username}</div>
                  <div className="drawer-kv-value mono">@{detailData.user.username}</div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.auth.displayName}</div>
                  <div className="drawer-kv-value">{detailData.user.displayName || "—"}</div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.users.email}</div>
                  <div className="drawer-kv-value" style={{ display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" }}>
                    <span>{detailData.user.email || "—"}</span>
                    {detailData.user.email ? (
                      <span
                        className={`badge ${
                          detailData.user.emailVerified ? "badge-good" : "badge-warn"
                        }`}
                      >
                        {detailData.user.emailVerified
                          ? t.users.emailVerifiedTrue
                          : t.users.emailVerifiedFalse}
                      </span>
                    ) : null}
                  </div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.users.role}</div>
                  <div className="drawer-kv-value">
                    {detailData.user.role === "admin" ? t.common.adminRole : t.common.userRole}
                  </div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.users.colStatus}</div>
                  <div className="drawer-kv-value">
                    {detailData.user.disabled ? t.common.disabled : t.common.enabled}
                  </div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.users.colDevices}</div>
                  <div className="drawer-kv-value num">{detailData.user.deviceCount}</div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.users.createdAt}</div>
                  <div className="drawer-kv-value num">
                    {formatTimestamp(detailData.user.createdAt, locale)}
                  </div>
                </div>
                <div className="drawer-kv-item">
                  <div className="drawer-kv-label">{t.users.colLastLogin}</div>
                  <div className="drawer-kv-value num">
                    {detailData.user.lastLoginAt
                      ? formatTimestamp(detailData.user.lastLoginAt, locale)
                      : t.common.none}
                  </div>
                </div>
              </div>
            ) : detailTab === "devices" ? (
              detailData.boundDevices.length === 0 ? (
                <div className="empty-state">{t.users.noDevices}</div>
              ) : (
                <div className="table-wrap">
                  <table className="table">
                    <thead>
                      <tr>
                        <th>{t.adminDevices.colDevice}</th>
                        <th>{t.adminDevices.colCode}</th>
                        <th>{t.adminDevices.colOs}</th>
                        <th>{t.adminDevices.colStatus}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {detailData.boundDevices.map((d) => (
                        <tr key={d.id}>
                          <td>
                            <div style={{ fontWeight: 600 }}>{d.alias || d.hostname}</div>
                            <div className="small muted num">
                              {formatTimestamp(d.lastSeenAt, locale)}
                            </div>
                          </td>
                          <td className="mono num">{formatControlCode(d.code)}</td>
                          <td className="small">{d.os || "—"}</td>
                          <td>
                            <span className={`badge ${d.online ? "badge-good" : "badge-neutral"}`}>
                              <span className="dot" />
                              <span>{d.online ? t.common.online : t.common.offline}</span>
                            </span>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )
            ) : detailTab === "sessions" ? (
              detailData.sessions.length === 0 ? (
                <div className="empty-state">{t.users.noSessions}</div>
              ) : (
                <div className="table-wrap">
                  <table className="table">
                    <thead>
                      <tr>
                        <th>{t.sessions.colController}</th>
                        <th>{t.logs.colTime}</th>
                        <th>{t.common.actions}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {detailData.sessions.map((s) => (
                        <tr key={s.id}>
                          <td>
                            <div style={{ fontWeight: 600 }}>
                              {s.clientName || s.clientType}
                              {s.isCurrent ? (
                                <span className="badge badge-teal" style={{ marginLeft: "6px" }}>
                                  {t.security.currentSessionBadge}
                                </span>
                              ) : null}
                            </div>
                            <div className="small mono muted">
                              {s.clientType} · {s.ip || "—"}
                            </div>
                          </td>
                          <td className="small muted num">
                            {formatTimestamp(s.lastUsedAt, locale)}
                          </td>
                          <td>
                            <button
                              type="button"
                              className="btn btn-danger btn-sm"
                              onClick={() => void handleRevokeSingleSession(s.id)}
                            >
                              {t.security.revokeBtn}
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )
            ) : detailTab === "oauth" ? (
              detailData.oauthIdentities.length === 0 ? (
                <div className="empty-state">{t.users.noOAuth}</div>
              ) : (
                <div className="table-wrap">
                  <table className="table">
                    <thead>
                      <tr>
                        <th>Provider</th>
                        <th>{t.auth.username}</th>
                        <th>{t.users.email}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {detailData.oauthIdentities.map((o) => (
                        <tr key={o.id}>
                          <td className="mono">{o.provider}</td>
                          <td className="mono small">{o.providerUsername || o.providerUid}</td>
                          <td className="small muted">{o.providerEmail || "—"}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )
            ) : detailTab === "connections" ? (
              detailData.recentConnections.length === 0 ? (
                <div className="empty-state">{t.users.noConnections}</div>
              ) : (
                <div className="table-wrap">
                  <table className="table">
                    <thead>
                      <tr>
                        <th>{t.logs.colTime}</th>
                        <th>{t.logs.colHost}</th>
                        <th>{t.logs.colController}</th>
                        <th>{t.logs.colEndReason}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {detailData.recentConnections.map((c) => (
                        <tr key={c.id}>
                          <td className="small muted num">
                            {formatTimestamp(c.startedAt, locale)}
                          </td>
                          <td>
                            <div>{c.hostName || "—"}</div>
                            <div className="mono small muted num">
                              {formatControlCode(c.hostCode)}
                            </div>
                          </td>
                          <td className="small">
                            <div>{c.controllerName}</div>
                            <div className="mono muted">{c.controllerIp}</div>
                          </td>
                          <td className="mono small muted">
                            {c.endedAt === null ? t.logs.ongoing : c.endReason || "—"}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )
            ) : detailData.recentAudits.length === 0 ? (
              <div className="empty-state">{t.users.noAudits}</div>
            ) : (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>{t.logs.colTime}</th>
                      <th>{t.logs.colAction}</th>
                      <th>{t.logs.colDetail}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {detailData.recentAudits.map((a) => (
                      <tr key={a.id}>
                        <td className="small muted num">
                          {formatTimestamp(a.createdAt, locale)}
                        </td>
                        <td className="mono small">{a.action}</td>
                        <td className="small muted">{a.detail || a.target || "—"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </>
        ) : null}
      </Drawer>

      <ConfirmModal
        open={batchConfirm !== null}
        title={t.users.batchConfirmTitle}
        body={batchConfirmBody}
        confirmLabel={t.common.confirm}
        danger={batchConfirm === "disable"}
        busy={saving}
        onConfirm={handleBatchConfirm}
        onClose={() => setBatchConfirm(null)}
      />

      <ConfirmModal
        open={revokeAllOpen}
        title={t.users.revokeAllConfirmTitle}
        body={t.users.revokeAllConfirmBody.replace(
          "{name}",
          detailData ? detailData.user.displayName || detailData.user.username : ""
        )}
        confirmLabel={t.users.revokeAllSessions}
        busy={saving}
        onConfirm={handleRevokeAll}
        onClose={() => setRevokeAllOpen(false)}
      />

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
          {createEmail.trim() ? (
            <div className="switch-row">
              <button
                type="button"
                role="switch"
                aria-checked={createEmailVerified}
                className={`switch${createEmailVerified ? " on" : ""}`}
                onClick={() => setCreateEmailVerified((v) => !v)}
                aria-label={t.users.markEmailVerified}
              />
              <span className="small">{t.users.markEmailVerified}</span>
            </div>
          ) : null}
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
          {editEmail.trim() ? (
            <div className="switch-row">
              <button
                type="button"
                role="switch"
                aria-checked={editEmailVerified}
                className={`switch${editEmailVerified ? " on" : ""}`}
                onClick={() => setEditEmailVerified((v) => !v)}
                aria-label={t.users.markEmailVerified}
              />
              <span className="small">{t.users.markEmailVerified}</span>
            </div>
          ) : null}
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
