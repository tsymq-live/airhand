import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { FilterBar, type TimeRangeKey } from "../../components/FilterBar";
import { IconDownload, IconMail, IconRefresh } from "../../components/Icons";
import { Pagination } from "../../components/Pagination";
import { useToast } from "../../components/Toast";
import { PageHeader } from "../../components/Ui";
import { adminExportLogsUrl, api, downloadFile, isAbortError } from "../../lib/api";
import { formatBytes, formatControlCode, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { AdminRelayNode, AuditLogEntry, ConnectionLogEntry, EmailLogEntry, EmailLogSummary } from "../../lib/types";

type LogsTab = "audit" | "connections" | "email";
const RANGE_SEC: Record<TimeRangeKey, number | undefined> = { all: undefined, "1h": 3600, "24h": 86400, "7d": 7 * 86400, "30d": 30 * 86400 };
const timeRangeFromTs = (r: TimeRangeKey) => (RANGE_SEC[r] ? Math.floor(Date.now() / 1000) - RANGE_SEC[r]! : undefined);
const EMPTY_AUDIT = { q: "", actor: "", action: "", ip: "" };
const EMPTY_CONN = { q: "", user: "", hostCode: "", ip: "" };

function LogTable({ len, emptyText, headers, children }: { len: number; emptyText: string; headers: string[]; children: ReactNode }) {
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

export function LogsPage({ initialTab }: { initialTab?: LogsTab } = {}) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const tRef = useRef(t);
  tRef.current = t;
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [tab, setTab] = useState<LogsTab>(initialTab ?? "audit");
  const [nodes, setNodes] = useState<AdminRelayNode[]>([]);
  const [page, setPage] = useState<Record<LogsTab, { limit: number; offset: number }>>({
    audit: { limit: 50, offset: 0 }, connections: { limit: 50, offset: 0 }, email: { limit: 50, offset: 0 },
  });

  const [auditLogs, setAuditLogs] = useState<AuditLogEntry[]>([]);
  const [auditTotal, setAuditTotal] = useState(0);
  const [auditDraft, setAuditDraft] = useState(EMPTY_AUDIT);
  const [auditApplied, setAuditApplied] = useState(EMPTY_AUDIT);
  const [auditRange, setAuditRange] = useState<TimeRangeKey>("all");

  const [connLogs, setConnLogs] = useState<ConnectionLogEntry[]>([]);
  const [connTotal, setConnTotal] = useState(0);
  const [connDraft, setConnDraft] = useState(EMPTY_CONN);
  const [connApplied, setConnApplied] = useState(EMPTY_CONN);
  const [connNodeId, setConnNodeId] = useState("all");
  const [connEndReason, setConnEndReason] = useState("all");
  const [connRange, setConnRange] = useState<TimeRangeKey>("all");

  const [emailLogs, setEmailLogs] = useState<EmailLogEntry[]>([]);
  const [emailTotal, setEmailTotal] = useState(0);
  const [emailSummary, setEmailSummary] = useState<EmailLogSummary>({ totalSent: 0, totalFailed: 0 });
  const [emailDraftQ, setEmailDraftQ] = useState("");
  const [emailAppliedQ, setEmailAppliedQ] = useState("");
  const [emailPurpose, setEmailPurpose] = useState("all");
  const [emailStatus, setEmailStatus] = useState("all");
  const [emailRange, setEmailRange] = useState<TimeRangeKey>("all");

  const [loading, setLoading] = useState(true);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const reqSeqRef = useRef(0);

  useEffect(() => { if (initialTab) setTab(initialTab); }, [initialTab]);
  useEffect(() => {
    const ac = new AbortController();
    void api.adminListNodes(ac.signal).then((r) => setNodes(r.nodes)).catch(() => {});
    return () => {
      ac.abort();
    };
  }, []);

  const setTabOffset = (k: LogsTab, offset: number, limit?: number) =>
    setPage((p) => ({ ...p, [k]: { limit: limit ?? p[k].limit, offset } }));

  const auditQ = useCallback((withPage: boolean) => ({
    q: auditApplied.q || undefined, actor: auditApplied.actor || undefined,
    action: auditApplied.action || undefined, ip: auditApplied.ip || undefined,
    fromTs: timeRangeFromTs(auditRange), ...(withPage ? page.audit : {}),
  }), [auditApplied, auditRange, page.audit]);

  const connQ = useCallback((withPage: boolean) => ({
    q: connApplied.q || undefined, user: connApplied.user || undefined,
    hostCode: connApplied.hostCode || undefined, ip: connApplied.ip || undefined,
    nodeId: connNodeId === "all" ? undefined : connNodeId,
    endReason: connEndReason === "all" ? undefined : connEndReason,
    fromTs: timeRangeFromTs(connRange), ...(withPage ? page.connections : {}),
  }), [connApplied, connNodeId, connEndReason, connRange, page.connections]);

  const emailQ = useCallback((withPage: boolean) => ({
    q: emailAppliedQ || undefined,
    purpose: emailPurpose === "all" ? undefined : emailPurpose,
    status: emailStatus === "all" ? undefined : emailStatus,
    fromTs: timeRangeFromTs(emailRange), ...(withPage ? page.email : {}),
  }), [emailAppliedQ, emailPurpose, emailStatus, emailRange, page.email]);

  const reload = useCallback(async () => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    const seq = ++reqSeqRef.current;
    setLoading(true);
    try {
      if (tab === "audit") {
        const res = await api.adminAuditLogs(auditQ(true), ac.signal);
        if (reqSeqRef.current !== seq) return;
        if (res.logs.length === 0 && page.audit.offset > 0) {
          setTabOffset("audit", res.total === 0 ? 0 : Math.floor((res.total - 1) / page.audit.limit) * page.audit.limit);
          return;
        }
        setAuditLogs(res.logs); setAuditTotal(res.total);
      } else if (tab === "connections") {
        const res = await api.adminConnectionLogs(connQ(true), ac.signal);
        if (reqSeqRef.current !== seq) return;
        if (res.logs.length === 0 && page.connections.offset > 0) {
          setTabOffset("connections", res.total === 0 ? 0 : Math.floor((res.total - 1) / page.connections.limit) * page.connections.limit);
          return;
        }
        setConnLogs(res.logs); setConnTotal(res.total);
      } else {
        const res = await api.adminEmailLogs(emailQ(true), ac.signal);
        if (reqSeqRef.current !== seq) return;
        if (res.logs.length === 0 && page.email.offset > 0) {
          setTabOffset("email", res.total === 0 ? 0 : Math.floor((res.total - 1) / page.email.limit) * page.email.limit);
          return;
        }
        setEmailLogs(res.logs); setEmailTotal(res.total);
        setEmailSummary(res.summary ?? { totalSent: 0, totalFailed: 0 });
      }
      setError(null);
    } catch (err) {
      if (isAbortError(err) || reqSeqRef.current !== seq) return;
      setError(apiErrorMessage(err, tRef.current));
    } finally {
      if (reqSeqRef.current === seq) setLoading(false);
    }
  }, [tab, auditQ, connQ, emailQ, page]);

  useEffect(() => {
    void reload();
    return () => {
      reqSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
    };
  }, [reload]);

  const handleExport = async (format: "csv" | "json") => {
    setExporting(true);
    toast(t.logs.exportStartedToast, "info");
    try {
      const q = tab === "audit" ? auditQ(false) : tab === "connections" ? connQ(false) : emailQ(false);
      await downloadFile(adminExportLogsUrl(tab, q, format), `airhand-plus-${tab}-logs.${format}`);
    } catch (err) {
      toast(t.logs.exportFailedToast.replace("{msg}", apiErrorMessage(err, t)), "danger");
    } finally { setExporting(false); }
  };

  const purposeMap: Record<string, string> = {
    register: t.logs.purposeRegister, login: t.logs.purposeLogin,
    reset_password: t.logs.purposeResetPassword, verify_email: t.logs.purposeVerifyEmail,
    ticket_notify: t.logs.purposeTicketNotify, test: t.logs.purposeTest,
  };

  const activeCount = tab === "audit" ? auditLogs.length : tab === "connections" ? connLogs.length : emailLogs.length;

  return (
    <div>
      <PageHeader title={t.logs.title} desc={t.logs.desc}>
        {(["csv", "json"] as const).map((fmt) => (
          <button key={fmt} type="button" className="btn btn-secondary btn-sm" disabled={exporting} onClick={() => void handleExport(fmt)}>
            <IconDownload /><span>{fmt === "csv" ? t.common.exportCsv : t.common.exportJson}</span>
          </button>
        ))}
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void reload()}><IconRefresh /><span>{t.common.refresh}</span></button>
      </PageHeader>

      <div className="card">
        <div className="tabs" style={{ marginBottom: "14px" }}>
          <button type="button" className={`tab-btn${tab === "audit" ? " active" : ""}`} onClick={() => setTab("audit")}>{t.logs.tabAudit}</button>
          <button type="button" className={`tab-btn${tab === "connections" ? " active" : ""}`} onClick={() => setTab("connections")}>{t.logs.tabConnections}</button>
          <button type="button" className={`tab-btn${tab === "email" ? " active" : ""}`} onClick={() => setTab("email")}>
            <span style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}><IconMail /><span>{t.logs.emailTab}</span></span>
          </button>
        </div>

        {tab === "audit" ? (
          <FilterBar
            onSubmit={() => { setTabOffset("audit", 0); setAuditApplied({ q: auditDraft.q.trim(), actor: auditDraft.actor.trim(), action: auditDraft.action.trim(), ip: auditDraft.ip.trim() }); }}
            onReset={() => { setAuditDraft(EMPTY_AUDIT); setAuditApplied(EMPTY_AUDIT); setAuditRange("all"); setTabOffset("audit", 0); }}
            timeRange={auditRange}
            onTimeRangeChange={(r) => { setAuditRange(r); setTabOffset("audit", 0); }}
          >
            <div className="search-box">
              <input className="input input-sm" value={auditDraft.q} onChange={(e) => setAuditDraft((p) => ({ ...p, q: e.target.value }))} placeholder={t.logs.searchPlaceholder} aria-label={t.common.search} />
            </div>
            {([["actor", t.logs.actorPlaceholder], ["action", t.logs.actionPlaceholder], ["ip", t.logs.ipPlaceholder]] as const).map(([k, ph]) => (
              <input key={k} className="input input-sm filter-field" value={auditDraft[k]} onChange={(e) => setAuditDraft((p) => ({ ...p, [k]: e.target.value }))} placeholder={ph} />
            ))}
          </FilterBar>
        ) : tab === "connections" ? (
          <FilterBar
            onSubmit={() => { setTabOffset("connections", 0); setConnApplied({ q: connDraft.q.trim(), user: connDraft.user.trim(), hostCode: connDraft.hostCode.trim(), ip: connDraft.ip.trim() }); }}
            onReset={() => { setConnDraft(EMPTY_CONN); setConnApplied(EMPTY_CONN); setConnNodeId("all"); setConnEndReason("all"); setConnRange("all"); setTabOffset("connections", 0); }}
            timeRange={connRange}
            onTimeRangeChange={(r) => { setConnRange(r); setTabOffset("connections", 0); }}
          >
            <div className="search-box">
              <input className="input input-sm" value={connDraft.q} onChange={(e) => setConnDraft((p) => ({ ...p, q: e.target.value }))} placeholder={t.logs.searchPlaceholder} aria-label={t.common.search} />
            </div>
            {([
              ["user", t.logs.userPlaceholder, ""],
              ["hostCode", t.logs.hostCodePlaceholder, " mono"],
              ["ip", t.logs.ipPlaceholder, ""],
            ] as const).map(([k, ph, cls]) => (
              <input key={k} className={`input input-sm filter-field${cls}`} value={connDraft[k]} onChange={(e) => setConnDraft((p) => ({ ...p, [k]: e.target.value }))} placeholder={ph} />
            ))}
            <select className="select select-sm" value={connNodeId} onChange={(e) => { setConnNodeId(e.target.value); setTabOffset("connections", 0); }}>
              <option value="all">{t.logs.nodeAll}</option>
              <option value="__center__">{t.nodes.centerNode}</option>
              {nodes.map((n) => <option key={n.id} value={n.id}>{n.name}</option>)}
            </select>
            <select className="select select-sm" value={connEndReason} onChange={(e) => { setConnEndReason(e.target.value); setTabOffset("connections", 0); }}>
              <option value="all">{t.logs.endReasonAll}</option>
              <option value="active">{t.logs.endReasonActive}</option>
              <option value="normal">{t.logs.endReasonNormal}</option>
              <option value="admin_kick">{t.logs.endReasonAdminKick}</option>
            </select>
          </FilterBar>
        ) : (
          <>
            <FilterBar
              onSubmit={() => { setTabOffset("email", 0); setEmailAppliedQ(emailDraftQ.trim()); }}
              onReset={() => { setEmailDraftQ(""); setEmailAppliedQ(""); setEmailPurpose("all"); setEmailStatus("all"); setEmailRange("all"); setTabOffset("email", 0); }}
              timeRange={emailRange}
              onTimeRangeChange={(r) => { setEmailRange(r); setTabOffset("email", 0); }}
            >
              <div className="search-box">
                <input className="input input-sm" value={emailDraftQ} onChange={(e) => setEmailDraftQ(e.target.value)} placeholder={t.logs.emailSearchPlaceholder} aria-label={t.common.search} />
              </div>
              <select className="select select-sm" value={emailPurpose} onChange={(e) => { setEmailPurpose(e.target.value); setTabOffset("email", 0); }}>
                <option value="all">{t.logs.purposeAll}</option>
                {Object.entries(purposeMap).map(([k, label]) => <option key={k} value={k}>{label}</option>)}
              </select>
              <select className="select select-sm" value={emailStatus} onChange={(e) => { setEmailStatus(e.target.value); setTabOffset("email", 0); }}>
                <option value="all">{t.logs.emailStatusAll}</option>
                <option value="sent">{t.logs.emailStatusSent}</option>
                <option value="failed">{t.logs.emailStatusFailed}</option>
              </select>
            </FilterBar>
            <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", marginBottom: "12px" }}>
              <span className="badge badge-good">{t.logs.emailTotalSent.replace("{n}", String(emailSummary.totalSent))}</span>
              <span className={`badge ${emailSummary.totalFailed > 0 ? "badge-danger" : "badge-neutral"}`}>{t.logs.emailTotalFailed.replace("{n}", String(emailSummary.totalFailed))}</span>
            </div>
          </>
        )}

        {error ? <div className="alert alert-danger" style={{ marginBottom: "14px" }}>{error}</div> : null}

        {loading && activeCount === 0 ? <div className="empty-state">{t.common.loading}</div>
          : tab === "audit" ? (
            <LogTable len={auditLogs.length} emptyText={t.common.empty} headers={[t.logs.colTime, t.logs.colActor, t.logs.colAction, t.logs.colTarget, t.logs.colIp, t.logs.colDetail]}>
              {auditLogs.map((row) => (
                <tr key={row.id}>
                  <td className="small muted num">{formatTimestamp(row.createdAt, locale)}</td>
                  <td className="mono small">@{row.actorUsername}</td>
                  <td><code className="mono small">{row.action}</code></td>
                  <td className="mono small">{row.target || "—"}</td>
                  <td className="mono small muted">{row.ip || "—"}</td>
                  <td className="small muted">{row.detail || "—"}</td>
                </tr>
              ))}
            </LogTable>
          ) : tab === "connections" ? (
            <LogTable len={connLogs.length} emptyText={t.common.empty} headers={[t.logs.colTime, t.logs.colHost, t.logs.colController, t.logs.colNode, t.logs.colFlags, t.logs.colTraffic, t.logs.colEndReason]}>
              {connLogs.map((row) => (
                <tr key={row.id}>
                  <td className="small muted num">{formatTimestamp(row.startedAt, locale)}</td>
                  <td>
                    <div style={{ fontWeight: 600 }}>{row.hostName || "—"}</div>
                    <div className="mono small muted num">{formatControlCode(row.hostCode)}</div>
                  </td>
                  <td><div>{row.controllerName || "—"}</div><div className="mono small muted">{row.controllerIp || "—"}</div></td>
                  <td><span className="badge badge-neutral">{row.relayNodeName || (row.relayNodeId === "__center__" || !row.relayNodeId ? t.nodes.centerNode : row.relayNodeId)}</span></td>
                  <td>
                    <div style={{ display: "flex", gap: "6px", flexWrap: "wrap" }}>
                      {row.sameAccount ? <span className="badge badge-teal">{t.sessions.badgeSameAccount}</span> : null}
                      {row.guestThrottled ? <span className="badge badge-warn">{t.sessions.badgeGuestThrottled}</span> : null}
                      {!row.sameAccount && !row.guestThrottled ? <span className="badge badge-neutral">{t.sessions.badgeAuthenticated}</span> : null}
                    </div>
                  </td>
                  <td className="num small">{formatBytes(row.relayBytes)} / {formatBytes(row.fileBytes)}</td>
                  <td>{row.endedAt === null ? <span className="badge badge-teal">{t.logs.ongoing}</span> : <span className="mono small muted">{row.endReason || "—"}</span>}</td>
                </tr>
              ))}
            </LogTable>
          ) : (
            <LogTable len={emailLogs.length} emptyText={t.logs.noEmailLogs} headers={[t.logs.colTime, t.logs.emailPurpose, t.logs.emailRecipient, t.logs.emailSubject, t.logs.emailStatus, t.logs.emailOperator, t.logs.emailSmtpDuration]}>
              {emailLogs.map((row) => (
                <tr key={row.id}>
                  <td className="small muted num">{formatTimestamp(row.createdAt, locale)}</td>
                  <td><span className="badge badge-neutral">{purposeMap[row.purpose] ?? row.purpose}</span></td>
                  <td><div className="mono small">{row.toEmail}</div>{row.fromEmail ? <div className="mono small muted">{row.fromEmail}</div> : null}</td>
                  <td><div className="small">{row.subject || "—"}</div></td>
                  <td>
                    <span className={`badge ${row.status === "sent" ? "badge-good" : "badge-danger"}`}>{row.status === "sent" ? t.logs.emailStatusSent : t.logs.emailStatusFailed}</span>
                    {row.errorMessage ? <div className="small muted" style={{ marginTop: "4px", maxWidth: "280px", wordBreak: "break-word" }}>{row.errorMessage}</div> : null}
                  </td>
                  <td><div className="mono small">{row.username ? `@${row.username}` : "—"}</div><div className="mono small muted">{row.ip || "—"}</div></td>
                  <td className="small"><div className="mono">{row.smtpHost || "—"}</div><div className="muted num">{row.durationMs} ms</div></td>
                </tr>
              ))}
            </LogTable>
          )}

        <Pagination
          total={tab === "audit" ? auditTotal : tab === "connections" ? connTotal : emailTotal}
          limit={page[tab].limit} offset={page[tab].offset} loading={loading}
          onChange={(nextOffset, nextLimit) => setTabOffset(tab, nextOffset, nextLimit)}
        />
      </div>
    </div>
  );
}
