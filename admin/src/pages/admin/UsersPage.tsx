import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { BatchActionBar } from "../../components/BatchActionBar";
import { Drawer } from "../../components/Drawer";
import { FilterBar } from "../../components/FilterBar";
import { IconEdit, IconEye, IconPlan, IconPlus, IconPower, IconRefresh, IconTrash } from "../../components/Icons";
import { ConfirmModal, Modal } from "../../components/Modal";
import { Pagination } from "../../components/Pagination";
import { useToast } from "../../components/Toast";
import { KvGrid, OnlineBadge, PageHeader, SwitchRow, useSelection } from "../../components/Ui";
import { api, isAbortError } from "../../lib/api";
import { formatBytes, formatControlCode, formatKbps, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { AdminPlanView, AdminUserDetail, AdminUserView, BatchUsersAction, UserRecord } from "../../lib/types";

type DetailTab = "profile" | "subscription" | "devices" | "sessions" | "oauth" | "connections" | "audits";
interface UserFormState {
  editing: AdminUserView | null;
  username: string; password: string; displayName: string;
  email: string; emailVerified: boolean; role: "user" | "admin"; disabled: boolean;
}

function DetailTable({ len, emptyText, headers, children }: { len: number; emptyText: string; headers: string[]; children: ReactNode }) {
  if (len === 0) return <div className="empty-state">{emptyText}</div>;
  return (
    <div className="table-wrap">
      <table className="table">
        <thead><tr>{headers.map((h, i) => <th key={i}>{h}</th>)}</tr></thead>
        <tbody>{children}</tbody>
      </table>
    </div>
  );
}

export function UsersPage({ currentUser }: { currentUser: UserRecord }) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";
  const { selected: selectedIds, toggle: toggleSelect, toggleAll, clear: clearSel } = useSelection();

  const [users, setUsers] = useState<AdminUserView[]>([]);
  const [plans, setPlans] = useState<AdminPlanView[]>([]);
  const [total, setTotal] = useState(0);
  const [searchInput, setSearchInput] = useState("");
  const [appliedSearch, setAppliedSearch] = useState("");
  const [roleFilter, setRoleFilter] = useState("all");
  const [statusFilter, setStatusFilter] = useState("all");
  const [planFilter, setPlanFilter] = useState("all");
  const [limit, setLimit] = useState(25);
  const [offset, setOffset] = useState(0);
  const [batchConfirm, setBatchConfirm] = useState<{ action: BatchUsersAction; ids: string[] } | null>(null);
  const [batchAssignIds, setBatchAssignIds] = useState<string[] | null>(null);
  const [batchPlanId, setBatchPlanId] = useState("");
  const [batchDurationMode, setBatchDurationMode] = useState<"default" | "days" | "permanent">("default");
  const [batchDays, setBatchDays] = useState("30");
  const [batchNote, setBatchNote] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [userForm, setUserForm] = useState<UserFormState | null>(null);
  const [saving, setSaving] = useState(false);
  const [modalError, setModalError] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<AdminUserView | null>(null);
  const [detailUserId, setDetailUserId] = useState<string | null>(null);
  const [detailTab, setDetailTab] = useState<DetailTab>("profile");
  const [detailData, setDetailData] = useState<AdminUserDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [revokeAllOpen, setRevokeAllOpen] = useState(false);

  const [subPlanId, setSubPlanId] = useState("");
  const [subMode, setSubMode] = useState<"assign" | "renew">("assign");
  const [subDurationMode, setSubDurationMode] = useState<"default" | "days" | "permanent">("default");
  const [subDays, setSubDays] = useState("30");
  const [subNote, setSubNote] = useState("");
  const [subRevokeOpen, setSubRevokeOpen] = useState(false);

  const tRef = useRef(t);
  tRef.current = t;
  const listAbortRef = useRef<AbortController | null>(null);
  const listSeqRef = useRef(0);
  const detailAbortRef = useRef<AbortController | null>(null);
  const detailSeqRef = useRef(0);

  useEffect(() => () => {
    listAbortRef.current?.abort();
    detailAbortRef.current?.abort();
  }, []);

  const loadPlans = useCallback(async () => {
    try {
      const res = await api.adminListPlans();
      setPlans(res.plans);
    } catch {
      // Non-fatal: users list still works even if plans fail
    }
  }, []);

  useEffect(() => { void loadPlans(); }, [loadPlans]);

  const load = useCallback(async () => {
    const seq = ++listSeqRef.current;
    listAbortRef.current?.abort();
    const ac = new AbortController();
    listAbortRef.current = ac;
    setLoading(true);
    try {
      const res = await api.adminListUsers({
        q: appliedSearch || undefined,
        role: roleFilter === "all" ? undefined : roleFilter,
        status: statusFilter === "all" ? undefined : statusFilter,
        planId: planFilter === "all" ? undefined : planFilter,
        limit, offset,
      }, ac.signal);
      if (seq !== listSeqRef.current) return;
      if (res.users.length === 0 && offset > 0) {
        const maxOffset = res.total > 0 ? Math.floor((res.total - 1) / limit) * limit : 0;
        const nextOffset = maxOffset < offset ? maxOffset : Math.max(0, offset - limit);
        setOffset(nextOffset);
        return;
      }
      setUsers(res.users);
      setTotal(res.total);
      clearSel();
      setError(null);
    } catch (err) {
      if (isAbortError(err) || seq !== listSeqRef.current) return;
      setError(apiErrorMessage(err, tRef.current));
    } finally {
      if (seq === listSeqRef.current) setLoading(false);
    }
  }, [appliedSearch, roleFilter, statusFilter, planFilter, limit, offset]);

  useEffect(() => { void load(); }, [load]);

  const loadDetail = useCallback(async (userId: string) => {
    const seq = ++detailSeqRef.current;
    detailAbortRef.current?.abort();
    const ac = new AbortController();
    detailAbortRef.current = ac;
    setDetailLoading(true);
    try {
      const data = await api.adminUserDetail(userId, ac.signal);
      if (seq !== detailSeqRef.current) return;
      setDetailData(data);
      if (data.subscription) {
        setSubPlanId(data.subscription.effectivePlan.id);
        setSubMode(data.subscription.assignment ? "renew" : "assign");
        setSubDurationMode("default");
        setSubDays("30");
        setSubNote("");
      }
      setDetailError(null);
    } catch (err) {
      if (isAbortError(err) || seq !== detailSeqRef.current) return;
      setDetailError(apiErrorMessage(err, tRef.current));
    } finally {
      if (seq === detailSeqRef.current) setDetailLoading(false);
    }
  }, []);

  const openDetail = (userId: string) => {
    setDetailUserId(userId);
    setDetailTab("profile");
    setDetailData(null);
    setDetailError(null);
    void loadDetail(userId);
  };

  const runBusy = async (fn: () => Promise<void>, onModal = false) => {
    setSaving(true);
    try { await fn(); }
    catch (err) {
      const msg = apiErrorMessage(err, tRef.current);
      if (onModal) setModalError(msg); else toast(msg, "danger");
    } finally { setSaving(false); }
  };

  const handleBatchConfirm = () => { if (batchConfirm && batchConfirm.ids.length > 0) void runBusy(async () => {
    const target = batchConfirm;
    const res = await api.adminBatchUsers(target.ids, target.action);
    setBatchConfirm(null);
    toast(tRef.current.users.batchResultToast.replace("{affected}", String(res.affected)).replace("{skipped}", String(res.skipped)), "good");
    await load();
    if (detailUserId && target.ids.includes(detailUserId)) void loadDetail(detailUserId);
  }); };

  const handleBatchAssignSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!batchAssignIds || batchAssignIds.length === 0 || !batchPlanId) return;
    setModalError(null);
    void runBusy(async () => {
      const res = await api.adminBatchUsers(batchAssignIds, "assign_plan", {
        planId: batchPlanId,
        permanent: batchDurationMode === "permanent",
        durationDays: batchDurationMode === "days" ? Math.max(1, Number.parseInt(batchDays, 10) || 1) : undefined,
        note: batchNote.trim() || undefined,
      });
      const updatedIds = [...batchAssignIds];
      setBatchAssignIds(null);
      toast(tRef.current.users.batchResultToast.replace("{affected}", String(res.affected)).replace("{skipped}", String(res.skipped)), "good");
      await load();
      void loadPlans();
      if (detailUserId && updatedIds.includes(detailUserId)) void loadDetail(detailUserId);
    }, true);
  };

  const handleAssignSub = (e: FormEvent) => {
    e.preventDefault();
    if (!detailData || !subPlanId) return;
    void runBusy(async () => {
      const targetId = detailData.user.id;
      await api.adminAssignUserSubscription(targetId, {
        planId: subPlanId,
        mode: subMode,
        permanent: subDurationMode === "permanent",
        durationDays: subDurationMode === "days" ? Math.max(1, Number.parseInt(subDays, 10) || 1) : undefined,
        note: subNote.trim() || undefined,
      });
      toast(tRef.current.users.subAssignedToast, "good");
      await Promise.all([loadDetail(targetId), load(), loadPlans()]);
    });
  };

  const handleRevokeSub = () => {
    if (!detailData) return;
    void runBusy(async () => {
      const targetId = detailData.user.id;
      await api.adminRevokeUserSubscription(targetId, subNote.trim() || undefined);
      setSubRevokeOpen(false);
      toast(tRef.current.users.subRevokedToast, "good");
      await Promise.all([loadDetail(targetId), load(), loadPlans()]);
    });
  };

  const handleRevokeAll = () => { if (detailData) void runBusy(async () => {
    const res = await api.adminRevokeUserSessions(detailData.user.id);
    setRevokeAllOpen(false);
    toast(t.users.revokeAllToast.replace("{revoked}", String(res.revoked)).replace("{kicked}", String(res.kickedActive)), "good");
    await loadDetail(detailData.user.id);
  }); };

  const handleRevokeSingleSession = async (sessionId: string) => {
    if (!detailData) return;
    try {
      await api.adminRevokeSingleUserSession(detailData.user.id, sessionId);
      toast(t.users.revokeSessionToast, "good");
      await loadDetail(detailData.user.id);
    } catch (err) { toast(apiErrorMessage(err, t), "danger"); }
  };

  const openForm = (u: AdminUserView | null) => {
    setModalError(null);
    setUserForm(u ? {
      editing: u, username: u.username, password: "", displayName: u.displayName,
      email: u.email, emailVerified: Boolean(u.emailVerified),
      role: u.role === "admin" ? "admin" : "user", disabled: u.disabled,
    } : {
      editing: null, username: "", password: "", displayName: "",
      email: "", emailVerified: false, role: "user", disabled: false,
    });
  };

  const handleSubmitForm = (e: FormEvent) => {
    e.preventDefault();
    if (!userForm) return;
    setModalError(null);
    const email = userForm.email.trim();
    void runBusy(async () => {
      if (userForm.editing) {
        const editedId = userForm.editing.id;
        await api.adminUpdateUser(editedId, {
          role: userForm.role, displayName: userForm.displayName.trim(),
          email, emailVerified: email ? userForm.emailVerified : false,
          disabled: userForm.disabled, ...(userForm.password ? { password: userForm.password } : {}),
        });
        setUserForm(null);
        toast(t.users.updatedToast, "good");
        await load();
        if (detailUserId === editedId) void loadDetail(editedId);
      } else {
        await api.adminCreateUser({
          username: userForm.username.trim(), password: userForm.password,
          displayName: userForm.displayName.trim() || undefined,
          email: email || undefined, role: userForm.role,
          ...(email ? { emailVerified: userForm.emailVerified } : {}),
        });
        setUserForm(null);
        toast(t.users.createdToast, "good");
        await load();
      }
    }, true);
  };

  const handleDelete = () => { if (deleting) void runBusy(async () => {
    const id = deleting.id;
    await api.adminDeleteUser(id);
    setDeleting(null);
    if (detailUserId === id) { setDetailUserId(null); setDetailData(null); }
    toast(t.users.deletedToast, "good");
    await load();
  }); };

  const allSelected = users.length > 0 && users.every((u) => selectedIds.includes(u.id));
  const batchConfirmBody = (batchConfirm?.action === "disable" ? t.users.batchDisableBody
    : batchConfirm?.action === "enable" ? t.users.batchEnableBody : t.users.batchRevokeBody).replace("{n}", String(batchConfirm?.ids.length ?? 0));

  const emailBadge = (verified: boolean) => (
    <span className={`badge ${verified ? "badge-good" : "badge-warn"}`}>
      {verified ? t.users.emailVerifiedTrue : t.users.emailVerifiedFalse}
    </span>
  );

  return (
    <div>
      <PageHeader title={t.users.title} desc={t.users.desc}>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load()}><IconRefresh /><span>{t.common.refresh}</span></button>
        <button type="button" className="btn btn-primary btn-sm" onClick={() => openForm(null)}><IconPlus /><span>{t.users.createBtn}</span></button>
      </PageHeader>

      <div className="card">
        <FilterBar
          onSubmit={() => { setOffset(0); setAppliedSearch(searchInput.trim()); }}
          onReset={() => { setSearchInput(""); setAppliedSearch(""); setRoleFilter("all"); setStatusFilter("all"); setPlanFilter("all"); setOffset(0); }}
        >
          <div className="search-box">
            <input className="input input-sm" value={searchInput} onChange={(e) => setSearchInput(e.target.value)} placeholder={t.users.searchPlaceholder} aria-label={t.common.search} />
          </div>
          <select className="select select-sm" value={roleFilter} aria-label={t.users.colRole} onChange={(e) => { setRoleFilter(e.target.value); setOffset(0); }}>
            <option value="all">{t.users.roleAll}</option>
            <option value="admin">{t.common.adminRole}</option>
            <option value="user">{t.common.userRole}</option>
          </select>
          <select className="select select-sm" value={statusFilter} aria-label={t.users.colStatus} onChange={(e) => { setStatusFilter(e.target.value); setOffset(0); }}>
            <option value="all">{t.users.statusAll}</option>
            <option value="active">{t.users.statusActive}</option>
            <option value="disabled">{t.users.statusDisabled}</option>
          </select>
          <select className="select select-sm" value={planFilter} aria-label={t.users.colPlan} onChange={(e) => { setPlanFilter(e.target.value); setOffset(0); }}>
            <option value="all">{t.users.planAll}</option>
            {plans.map((p) => (
              <option key={p.id} value={p.id}>{p.name}</option>
            ))}
          </select>
        </FilterBar>

        <BatchActionBar count={selectedIds.length} onClear={clearSel}>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => {
              const enabledPlans = plans.filter((p) => p.enabled);
              setBatchPlanId(enabledPlans[0]?.id ?? plans[0]?.id ?? "");
              setBatchDurationMode("default");
              setBatchDays("30");
              setBatchNote("");
              setModalError(null);
              setBatchAssignIds([...selectedIds]);
            }}
          >
            <IconPlan /><span>{t.users.batchAssignPlan}</span>
          </button>
          <button type="button" className="btn btn-secondary btn-sm" onClick={() => setBatchConfirm({ action: "enable", ids: [...selectedIds] })}>{t.users.batchEnable}</button>
          <button type="button" className="btn btn-secondary btn-sm" onClick={() => setBatchConfirm({ action: "revoke_sessions", ids: [...selectedIds] })}><IconPower /><span>{t.users.batchRevoke}</span></button>
          <button type="button" className="btn btn-danger btn-sm" onClick={() => setBatchConfirm({ action: "disable", ids: [...selectedIds] })}>{t.users.batchDisable}</button>
        </BatchActionBar>

        {error ? <div className="alert alert-danger" style={{ marginBottom: "14px" }}>{error}</div> : null}

        {loading && users.length === 0 ? <div className="empty-state">{t.common.loading}</div>
          : users.length === 0 ? <div className="empty-state">{t.common.empty}</div>
          : (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th className="table-check-col">
                      <input type="checkbox" className="table-check" checked={allSelected} onChange={() => toggleAll(users.map((u) => u.id), allSelected)} aria-label={t.common.selectAll} />
                    </th>
                    <th>{t.users.colUser}</th><th>{t.users.colRole}</th><th>{t.users.colPlan}</th><th>{t.users.colOAuth}</th>
                    <th>{t.users.colDevices}</th><th>{t.users.colStatus}</th><th>{t.users.colLastLogin}</th><th>{t.common.actions}</th>
                  </tr>
                </thead>
                <tbody>
                  {users.map((u) => (
                    <tr key={u.id}>
                      <td className="table-check-col">
                        <input type="checkbox" className="table-check" checked={selectedIds.includes(u.id)} onChange={() => toggleSelect(u.id)} aria-label={u.username} />
                      </td>
                      <td>
                        <button type="button" className="link-btn" onClick={() => openDetail(u.id)}>{u.displayName || u.username}</button>
                        <div className="small muted mono" style={{ display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" }}>
                          <span>@{u.username}</span>
                          {u.email ? <><span>· {u.email}</span>{emailBadge(Boolean(u.emailVerified))}</> : null}
                        </div>
                      </td>
                      <td><span className={`badge ${u.role === "admin" ? "badge-accent" : "badge-neutral"}`}>{u.role === "admin" ? t.common.adminRole : t.common.userRole}</span></td>
                      <td>
                        {u.subscription ? (
                          <div style={{ display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" }}>
                            <span className="badge badge-neutral">{u.subscription.planName}</span>
                            {u.subscription.adminExempt ? (
                              <span className="badge badge-accent">{t.users.planAdminExempt}</span>
                            ) : u.subscription.status === "expired" ? (
                              <span className="badge badge-warn">{t.users.planExpired}</span>
                            ) : u.subscription.isDefault ? (
                              <span className="badge badge-neutral">{t.users.planDefault}</span>
                            ) : null}
                          </div>
                        ) : <span className="muted">—</span>}
                      </td>
                      <td>
                        {u.oauthProviders.length === 0 ? <span className="muted">—</span>
                          : <div style={{ display: "flex", gap: "4px", flexWrap: "wrap" }}>{u.oauthProviders.map((p) => <span key={p} className="badge badge-neutral mono">{p}</span>)}</div>}
                      </td>
                      <td className="num">{u.deviceCount}</td>
                      <td><span className={`badge ${u.disabled ? "badge-danger" : "badge-good"}`}>{u.disabled ? t.common.disabled : t.common.enabled}</span></td>
                      <td className="small muted num">{u.lastLoginAt ? formatTimestamp(u.lastLoginAt, locale) : t.common.none}</td>
                      <td>
                        <div className="row-actions">
                          <button type="button" className="btn btn-secondary btn-sm" onClick={() => openDetail(u.id)} aria-label={t.common.viewDetail} title={t.common.viewDetail}><IconEye /></button>
                          <button type="button" className="btn btn-secondary btn-sm" onClick={() => openForm(u)}><IconEdit /><span>{t.common.edit}</span></button>
                          <button type="button" className="btn btn-danger btn-sm" disabled={u.id === currentUser.id} onClick={() => setDeleting(u)}><IconTrash /><span>{t.common.delete}</span></button>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}

        <Pagination total={total} limit={limit} offset={offset} loading={loading} onChange={(nextOffset, nextLimit) => { setLimit(nextLimit); setOffset(nextOffset); }} />
      </div>

      <Drawer
        open={detailUserId !== null}
        title={detailData ? `${t.users.detailTitle}: ${detailData.user.displayName || detailData.user.username}` : t.users.detailTitle}
        subtitle={detailData ? `@${detailData.user.username} · ${detailData.user.id}` : detailUserId ?? undefined}
        onClose={() => { detailSeqRef.current += 1; detailAbortRef.current?.abort(); setDetailUserId(null); setDetailData(null); setDetailError(null); setDetailLoading(false); }}
        headerActions={detailUserId ? (
          <>
            {detailData ? <button type="button" className="btn btn-danger btn-sm" onClick={() => setRevokeAllOpen(true)}><IconPower /><span>{t.users.revokeAllSessions}</span></button> : null}
            <button type="button" className="btn btn-secondary btn-sm" disabled={detailLoading} onClick={() => void loadDetail(detailUserId)}><IconRefresh /></button>
          </>
        ) : null}
      >
        {detailError ? <div className="alert alert-danger">{detailError}</div> : null}
        {detailLoading && !detailData ? <div className="empty-state">{t.common.loading}</div>
          : detailData ? (
            <>
              <div className="tabs" style={{ flexWrap: "wrap" }}>
                {([
                  ["profile", t.users.tabProfile],
                  ["subscription", t.users.tabSubscription],
                  ["devices", `${t.users.tabDevices} (${detailData.boundDevices.length})`],
                  ["sessions", `${t.users.tabSessions} (${detailData.sessions.length})`],
                  ["oauth", `${t.users.tabOAuth} (${detailData.oauthIdentities.length})`],
                  ["connections", `${t.users.tabConnections} (${detailData.recentConnections.length})`],
                  ["audits", `${t.users.tabAudits} (${detailData.recentAudits.length})`],
                ] as Array<[DetailTab, string]>).map(([k, label]) => (
                  <button key={k} type="button" className={`tab-btn${detailTab === k ? " active" : ""}`} onClick={() => setDetailTab(k)}>{label}</button>
                ))}
              </div>

              {detailTab === "profile" ? (
                <KvGrid items={[
                  { label: t.auth.username, value: `@${detailData.user.username}`, cls: "mono" },
                  { label: t.auth.displayName, value: detailData.user.displayName || "—" },
                  {
                    label: t.users.email,
                    value: (
                      <div style={{ display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" }}>
                        <span>{detailData.user.email || "—"}</span>
                        {detailData.user.email ? emailBadge(Boolean(detailData.user.emailVerified)) : null}
                      </div>
                    ),
                  },
                  { label: t.users.role, value: detailData.user.role === "admin" ? t.common.adminRole : t.common.userRole },
                  { label: t.users.colStatus, value: detailData.user.disabled ? t.common.disabled : t.common.enabled },
                  { label: t.users.colDevices, value: detailData.user.deviceCount, cls: "num" },
                  { label: t.users.createdAt, value: formatTimestamp(detailData.user.createdAt, locale), cls: "num" },
                  { label: t.users.colLastLogin, value: detailData.user.lastLoginAt ? formatTimestamp(detailData.user.lastLoginAt, locale) : t.common.none, cls: "num" },
                ]} />
              ) : detailTab === "subscription" && detailData.subscription ? (
                <div className="form-stack" style={{ gap: "16px" }}>
                  <KvGrid items={[
                    { label: t.users.subEffectivePlan, value: detailData.subscription.effectivePlan.name },
                    {
                      label: t.users.subStatusLabel,
                      value: detailData.subscription.adminExempt
                        ? t.users.planAdminExempt
                        : detailData.subscription.status === "expired"
                          ? t.users.planExpired
                          : detailData.subscription.status === "default"
                            ? t.users.planDefault
                            : t.common.active,
                    },
                    {
                      label: t.users.subExpiresAt,
                      value: detailData.subscription.assignment && detailData.subscription.status === "active"
                        ? (detailData.subscription.assignment.expiresAt
                            ? formatTimestamp(detailData.subscription.assignment.expiresAt, locale)
                            : t.users.subPermanent)
                        : "—",
                      cls: "num",
                    },
                    {
                      label: t.plans.quotaDevices,
                      value: `${detailData.subscription.usage.boundDevices} / ${detailData.subscription.adminExempt || detailData.subscription.resolvedQuotas.maxOwnedDevices == null ? t.common.unlimited : detailData.subscription.resolvedQuotas.maxOwnedDevices}`,
                      cls: "num",
                    },
                    {
                      label: t.plans.quotaSessions,
                      value: `${detailData.subscription.usage.activeSessions} / ${detailData.subscription.adminExempt || detailData.subscription.resolvedQuotas.maxConcurrentSessions == null ? t.common.unlimited : detailData.subscription.resolvedQuotas.maxConcurrentSessions}`,
                      cls: "num",
                    },
                    {
                      label: t.plans.quotaBandwidth,
                      value: detailData.subscription.adminExempt
                        ? t.common.unlimited
                        : formatKbps(detailData.subscription.resolvedQuotas.maxRelayKbps, t.common.unlimited),
                      cls: "num",
                    },
                    {
                      label: t.plans.quotaFileLimit,
                      value: detailData.subscription.resolvedQuotas.fileLimitBytes == null
                        ? t.common.unlimited
                        : detailData.subscription.resolvedQuotas.fileLimitBytes === 0
                          ? t.common.disabled
                          : formatBytes(detailData.subscription.resolvedQuotas.fileLimitBytes),
                      cls: "num",
                    },
                  ]} />

                  <form className="card form-stack" style={{ padding: "14px" }} onSubmit={handleAssignSub}>
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "8px", flexWrap: "wrap" }}>
                      <strong style={{ fontSize: "14px" }}>{t.users.subAssignTitle}</strong>
                      {detailData.subscription.assignment ? (
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          disabled={saving}
                          onClick={() => setSubRevokeOpen(true)}
                        >
                          {t.users.subRevokeBtn}
                        </button>
                      ) : null}
                    </div>
                    <div className="form-row">
                      <div className="field">
                        <label className="field-label" htmlFor="sub-plan-id">{t.users.subPlanLabel}</label>
                        <select
                          id="sub-plan-id"
                          className="select"
                          value={subPlanId}
                          onChange={(e) => setSubPlanId(e.target.value)}
                          required
                        >
                          {plans.filter((p) => p.enabled).map((p) => (
                            <option key={p.id} value={p.id}>{p.name}</option>
                          ))}
                        </select>
                      </div>
                      <div className="field">
                        <label className="field-label" htmlFor="sub-mode">{t.users.subModeLabel}</label>
                        <select
                          id="sub-mode"
                          className="select"
                          value={subMode}
                          onChange={(e) => setSubMode(e.target.value === "renew" ? "renew" : "assign")}
                        >
                          <option value="assign">{t.users.subModeAssign}</option>
                          <option value="renew">{t.users.subModeRenew}</option>
                        </select>
                      </div>
                    </div>
                    <div className="form-row">
                      <div className="field">
                        <label className="field-label" htmlFor="sub-dur-mode">{t.users.subDurationPreset}</label>
                        <select
                          id="sub-dur-mode"
                          className="select"
                          value={subDurationMode}
                          onChange={(e) => setSubDurationMode(e.target.value as "default" | "days" | "permanent")}
                        >
                          <option value="default">{t.users.subDurationPlanDefault}</option>
                          <option value="days">{t.users.subDurationCustomDays}</option>
                          <option value="permanent">{t.users.subDurationPermanent}</option>
                        </select>
                      </div>
                      {subDurationMode === "days" ? (
                        <div className="field">
                          <label className="field-label" htmlFor="sub-days">{t.users.subCustomDaysLabel}</label>
                          <input
                            id="sub-days"
                            type="number"
                            min={1}
                            max={36500}
                            className="input num"
                            value={subDays}
                            onChange={(e) => setSubDays(e.target.value)}
                          />
                        </div>
                      ) : <div />}
                    </div>
                    <div className="field">
                      <label className="field-label" htmlFor="sub-note">{t.users.subNoteLabel}</label>
                      <input id="sub-note" className="input" value={subNote} onChange={(e) => setSubNote(e.target.value)} maxLength={200} />
                    </div>
                    <div>
                      <button type="submit" className="btn btn-primary btn-sm" disabled={saving || !subPlanId}>
                        {saving ? t.common.saving : t.users.subAssignSubmit}
                      </button>
                    </div>
                  </form>

                  <div>
                    <div className="field-label" style={{ marginBottom: "8px" }}>{t.users.subHistoryTitle}</div>
                    <DetailTable
                      len={detailData.subscription.events.length}
                      emptyText={t.users.subHistoryEmpty}
                      headers={[t.mySubscription.colTime, t.mySubscription.colAction, t.mySubscription.colTransition, t.mySubscription.colExpiry, t.mySubscription.colActor, t.mySubscription.colNote]}
                    >
                      {detailData.subscription.events.map((ev) => (
                        <tr key={ev.id}>
                          <td className="small muted num">{formatTimestamp(ev.createdAt, locale)}</td>
                          <td className="mono small">{ev.action}</td>
                          <td>
                            {ev.previousPlanName ? <span className="muted">{ev.previousPlanName} → </span> : null}
                            <strong>{ev.planName || "—"}</strong>
                          </td>
                          <td className="small muted num">{ev.expiresAt ? formatTimestamp(ev.expiresAt, locale) : t.users.subPermanent}</td>
                          <td className="small muted">{ev.actorUsername ? `@${ev.actorUsername}` : "—"}</td>
                          <td className="small muted">{ev.note || "—"}</td>
                        </tr>
                      ))}
                    </DetailTable>
                  </div>
                </div>
              ) : detailTab === "devices" ? (
                <DetailTable len={detailData.boundDevices.length} emptyText={t.users.noDevices} headers={[t.adminDevices.colDevice, t.adminDevices.colCode, t.adminDevices.colOs, t.adminDevices.colStatus]}>
                  {detailData.boundDevices.map((d) => (
                    <tr key={d.id}>
                      <td><div style={{ fontWeight: 600 }}>{d.alias || d.hostname}</div><div className="small muted num">{formatTimestamp(d.lastSeenAt, locale)}</div></td>
                      <td className="mono num">{formatControlCode(d.code)}</td>
                      <td className="small">{d.os || "—"}</td>
                      <td><OnlineBadge online={d.online} onlineText={t.common.online} offlineText={t.common.offline} /></td>
                    </tr>
                  ))}
                </DetailTable>
              ) : detailTab === "sessions" ? (
                <DetailTable len={detailData.sessions.length} emptyText={t.users.noSessions} headers={[t.sessions.colController, t.logs.colTime, t.common.actions]}>
                  {detailData.sessions.map((s) => (
                    <tr key={s.id}>
                      <td>
                        <div style={{ fontWeight: 600 }}>
                          {s.clientName || s.clientType}
                          {s.isCurrent ? <span className="badge badge-teal" style={{ marginLeft: "6px" }}>{t.security.currentSessionBadge}</span> : null}
                        </div>
                        <div className="small mono muted">{s.clientType} · {s.ip || "—"}</div>
                      </td>
                      <td className="small muted num">{formatTimestamp(s.lastUsedAt, locale)}</td>
                      <td><button type="button" className="btn btn-danger btn-sm" onClick={() => void handleRevokeSingleSession(s.id)}>{t.security.revokeBtn}</button></td>
                    </tr>
                  ))}
                </DetailTable>
              ) : detailTab === "oauth" ? (
                <DetailTable len={detailData.oauthIdentities.length} emptyText={t.users.noOAuth} headers={["Provider", t.auth.username, t.users.email]}>
                  {detailData.oauthIdentities.map((o) => (
                    <tr key={o.id}><td className="mono">{o.provider}</td><td className="mono small">{o.providerUsername || o.providerUid}</td><td className="small muted">{o.providerEmail || "—"}</td></tr>
                  ))}
                </DetailTable>
              ) : detailTab === "connections" ? (
                <DetailTable len={detailData.recentConnections.length} emptyText={t.users.noConnections} headers={[t.logs.colTime, t.logs.colHost, t.logs.colController, t.logs.colEndReason]}>
                  {detailData.recentConnections.map((c) => (
                    <tr key={c.id}>
                      <td className="small muted num">{formatTimestamp(c.startedAt, locale)}</td>
                      <td><div>{c.hostName || "—"}</div><div className="mono small muted num">{formatControlCode(c.hostCode)}</div></td>
                      <td className="small"><div>{c.controllerName}</div><div className="mono muted">{c.controllerIp}</div></td>
                      <td className="mono small muted">{c.endedAt === null ? t.logs.ongoing : c.endReason || "—"}</td>
                    </tr>
                  ))}
                </DetailTable>
              ) : (
                <DetailTable len={detailData.recentAudits.length} emptyText={t.users.noAudits} headers={[t.logs.colTime, t.logs.colAction, t.logs.colDetail]}>
                  {detailData.recentAudits.map((a) => (
                    <tr key={a.id}><td className="small muted num">{formatTimestamp(a.createdAt, locale)}</td><td className="mono small">{a.action}</td><td className="small muted">{a.detail || a.target || "—"}</td></tr>
                  ))}
                </DetailTable>
              )}
            </>
          ) : null}
      </Drawer>

      <Modal
        open={batchAssignIds !== null}
        title={t.users.batchAssignPlanTitle}
        onClose={() => { if (!saving) setBatchAssignIds(null); }}
        footer={
          <>
            <button type="button" className="btn btn-secondary" disabled={saving} onClick={() => setBatchAssignIds(null)}>{t.common.cancel}</button>
            <button type="submit" form="batch-assign-plan-form" className="btn btn-primary" disabled={saving || !batchPlanId}>
              {saving ? t.common.saving : t.users.batchAssignPlanSubmit}
            </button>
          </>
        }
      >
        <form id="batch-assign-plan-form" className="form-stack" onSubmit={handleBatchAssignSubmit}>
          {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
          <div className="small muted">{t.users.batchAssignPlanBody.replace("{n}", String(batchAssignIds?.length ?? 0))}</div>
          <div className="field">
            <label className="field-label" htmlFor="batch-plan-id">{t.users.subPlanLabel}</label>
            <select id="batch-plan-id" className="select" value={batchPlanId} onChange={(e) => setBatchPlanId(e.target.value)} required>
              {plans.filter((p) => p.enabled).map((p) => (
                <option key={p.id} value={p.id}>{p.name}</option>
              ))}
            </select>
          </div>
          <div className="form-row">
            <div className="field">
              <label className="field-label" htmlFor="batch-dur-mode">{t.users.subDurationPreset}</label>
              <select id="batch-dur-mode" className="select" value={batchDurationMode} onChange={(e) => setBatchDurationMode(e.target.value as "default" | "days" | "permanent")}>
                <option value="default">{t.users.subDurationPlanDefault}</option>
                <option value="days">{t.users.subDurationCustomDays}</option>
                <option value="permanent">{t.users.subDurationPermanent}</option>
              </select>
            </div>
            {batchDurationMode === "days" ? (
              <div className="field">
                <label className="field-label" htmlFor="batch-days">{t.users.subCustomDaysLabel}</label>
                <input id="batch-days" type="number" min={1} max={36500} className="input num" value={batchDays} onChange={(e) => setBatchDays(e.target.value)} />
              </div>
            ) : <div />}
          </div>
          <div className="field">
            <label className="field-label" htmlFor="batch-note">{t.users.subNoteLabel}</label>
            <input id="batch-note" className="input" value={batchNote} onChange={(e) => setBatchNote(e.target.value)} maxLength={200} />
          </div>
        </form>
      </Modal>

      <ConfirmModal
        open={subRevokeOpen}
        title={t.users.subRevokeTitle}
        body={t.users.subRevokeBody.replace("{name}", detailData ? detailData.user.displayName || detailData.user.username : "")}
        confirmLabel={t.users.subRevokeBtn}
        busy={saving}
        onConfirm={handleRevokeSub}
        onClose={() => setSubRevokeOpen(false)}
      />

      <ConfirmModal
        open={batchConfirm !== null} title={t.users.batchConfirmTitle} body={batchConfirmBody}
        confirmLabel={t.common.confirm} danger={batchConfirm?.action === "disable"} busy={saving}
        onConfirm={handleBatchConfirm} onClose={() => setBatchConfirm(null)}
      />

      <ConfirmModal
        open={revokeAllOpen} title={t.users.revokeAllConfirmTitle}
        body={t.users.revokeAllConfirmBody.replace("{name}", detailData ? detailData.user.displayName || detailData.user.username : "")}
        confirmLabel={t.users.revokeAllSessions} busy={saving}
        onConfirm={handleRevokeAll} onClose={() => setRevokeAllOpen(false)}
      />

      <Modal
        open={userForm !== null}
        title={userForm?.editing ? `${t.users.editTitle} (@${userForm.editing.username})` : t.users.createTitle}
        onClose={() => setUserForm(null)}
        footer={
          <>
            <button type="button" className="btn btn-secondary" disabled={saving} onClick={() => setUserForm(null)}>{t.common.cancel}</button>
            <button type="submit" form="user-modal-form" className="btn btn-primary" disabled={saving}>
              {userForm?.editing ? (saving ? t.common.saving : t.common.save) : (saving ? t.common.creating : t.common.create)}
            </button>
          </>
        }
      >
        {userForm ? (
          <form id="user-modal-form" className="form-stack" onSubmit={handleSubmitForm}>
            {modalError ? <div className="alert alert-danger">{modalError}</div> : null}
            {!userForm.editing ? (
              <>
                <div className="field">
                  <label className="field-label" htmlFor="uf-username">{t.auth.username}</label>
                  <input id="uf-username" className="input" value={userForm.username} onChange={(e) => setUserForm({ ...userForm, username: e.target.value })} required minLength={3} maxLength={32} />
                </div>
                <div className="field">
                  <label className="field-label" htmlFor="uf-password">{t.auth.password}</label>
                  <input id="uf-password" type="password" className="input" value={userForm.password} onChange={(e) => setUserForm({ ...userForm, password: e.target.value })} required minLength={8} maxLength={128} />
                </div>
              </>
            ) : null}
            <div className="form-row">
              <div className="field">
                <label className="field-label" htmlFor="uf-display">{t.auth.displayName}</label>
                <input id="uf-display" className="input" value={userForm.displayName} onChange={(e) => setUserForm({ ...userForm, displayName: e.target.value })} maxLength={64} />
              </div>
              <div className="field">
                <label className="field-label" htmlFor="uf-role">{t.users.role}</label>
                <select id="uf-role" className="select" value={userForm.role} onChange={(e) => setUserForm({ ...userForm, role: e.target.value === "admin" ? "admin" : "user" })}>
                  <option value="user">{t.common.userRole}</option>
                  <option value="admin">{t.common.adminRole}</option>
                </select>
              </div>
            </div>
            <div className="field">
              <label className="field-label" htmlFor="uf-email">{t.users.email}</label>
              <input id="uf-email" type="email" className="input" value={userForm.email} onChange={(e) => setUserForm({ ...userForm, email: e.target.value })} />
            </div>
            {userForm.email.trim() ? (
              <SwitchRow checked={userForm.emailVerified} label={t.users.markEmailVerified} onChange={(emailVerified) => setUserForm({ ...userForm, emailVerified })} />
            ) : null}
            {userForm.editing ? (
              <>
                <div className="field">
                  <label className="field-label" htmlFor="uf-new-pass">{t.users.newPasswordOptional}</label>
                  <input id="uf-new-pass" type="password" className="input" value={userForm.password} onChange={(e) => setUserForm({ ...userForm, password: e.target.value })} minLength={8} maxLength={128} />
                </div>
                <SwitchRow checked={userForm.disabled} label={t.users.disabledSwitch} onChange={(disabled) => setUserForm({ ...userForm, disabled })} />
              </>
            ) : null}
          </form>
        ) : null}
      </Modal>

      <ConfirmModal
        open={deleting !== null} title={t.users.deleteConfirmTitle}
        body={t.users.deleteConfirmBody.replace("{name}", deleting ? deleting.displayName || deleting.username : "")}
        confirmLabel={t.common.delete} busy={saving}
        onConfirm={handleDelete} onClose={() => setDeleting(null)}
      />
    </div>
  );
}
