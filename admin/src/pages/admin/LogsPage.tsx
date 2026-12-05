import { useCallback, useEffect, useState } from "react";
import { FilterBar, type TimeRangeKey } from "../../components/FilterBar";
import { IconDownload, IconMail, IconRefresh } from "../../components/Icons";
import { Pagination } from "../../components/Pagination";
import { useToast } from "../../components/Toast";
import { adminExportLogsUrl, api, downloadFile } from "../../lib/api";
import {
  formatBytes,
  formatControlCode,
  formatTimestamp,
} from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type {
  AdminAuditLogsQuery,
  AdminConnectionLogsQuery,
  AdminEmailLogsQuery,
  AdminRelayNode,
  AuditLogEntry,
  ConnectionLogEntry,
  EmailLogEntry,
  EmailLogSummary,
} from "../../lib/types";

function timeRangeFromTs(range: TimeRangeKey): number | undefined {
  const now = Math.floor(Date.now() / 1000);
  switch (range) {
    case "1h":
      return now - 3600;
    case "24h":
      return now - 86400;
    case "7d":
      return now - 7 * 86400;
    case "30d":
      return now - 30 * 86400;
    default:
      return undefined;
  }
}

export interface LogsPageProps {
  initialTab?: "audit" | "connections" | "email";
}

export function LogsPage({ initialTab }: LogsPageProps = {}) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [tab, setTab] = useState<"audit" | "connections" | "email">(
    initialTab ?? "audit"
  );
  const [nodes, setNodes] = useState<AdminRelayNode[]>([]);
  const [auditLogs, setAuditLogs] = useState<AuditLogEntry[]>([]);
  const [auditTotal, setAuditTotal] = useState(0);
  const [auditLimit, setAuditLimit] = useState(50);
  const [auditOffset, setAuditOffset] = useState(0);

  const [auditDraft, setAuditDraft] = useState({
    q: "",
    actor: "",
    action: "",
    ip: "",
  });
  const [auditApplied, setAuditApplied] = useState({
    q: "",
    actor: "",
    action: "",
    ip: "",
  });
  const [auditRange, setAuditRange] = useState<TimeRangeKey>("all");

  const [connLogs, setConnLogs] = useState<ConnectionLogEntry[]>([]);
  const [connTotal, setConnTotal] = useState(0);
  const [connLimit, setConnLimit] = useState(50);
  const [connOffset, setConnOffset] = useState(0);

  const [connDraft, setConnDraft] = useState({
    q: "",
    user: "",
    hostCode: "",
    ip: "",
  });
  const [connApplied, setConnApplied] = useState({
    q: "",
    user: "",
    hostCode: "",
    ip: "",
  });
  const [connNodeId, setConnNodeId] = useState("all");
  const [connEndReason, setConnEndReason] = useState("all");
  const [connRange, setConnRange] = useState<TimeRangeKey>("all");

  const [emailLogs, setEmailLogs] = useState<EmailLogEntry[]>([]);
  const [emailTotal, setEmailTotal] = useState(0);
  const [emailSummary, setEmailSummary] = useState<EmailLogSummary>({
    totalSent: 0,
    totalFailed: 0,
  });
  const [emailLimit, setEmailLimit] = useState(50);
  const [emailOffset, setEmailOffset] = useState(0);
  const [emailDraftQ, setEmailDraftQ] = useState("");
  const [emailAppliedQ, setEmailAppliedQ] = useState("");
  const [emailPurpose, setEmailPurpose] = useState("all");
  const [emailStatus, setEmailStatus] = useState("all");
  const [emailRange, setEmailRange] = useState<TimeRangeKey>("all");

  const [loading, setLoading] = useState(true);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (initialTab) {
      setTab(initialTab);
    }
  }, [initialTab]);

  useEffect(() => {
    void api.adminListNodes().then((r) => setNodes(r.nodes)).catch(() => {});
  }, []);

  const buildAuditQuery = useCallback(
    (withPagination: boolean): AdminAuditLogsQuery => ({
      q: auditApplied.q || undefined,
      actor: auditApplied.actor || undefined,
      action: auditApplied.action || undefined,
      ip: auditApplied.ip || undefined,
      fromTs: timeRangeFromTs(auditRange),
      ...(withPagination ? { limit: auditLimit, offset: auditOffset } : {}),
    }),
    [auditApplied, auditRange, auditLimit, auditOffset]
  );

  const buildConnQuery = useCallback(
    (withPagination: boolean): AdminConnectionLogsQuery => ({
      q: connApplied.q || undefined,
      user: connApplied.user || undefined,
      hostCode: connApplied.hostCode || undefined,
      ip: connApplied.ip || undefined,
      nodeId: connNodeId === "all" ? undefined : connNodeId,
      endReason: connEndReason === "all" ? undefined : connEndReason,
      fromTs: timeRangeFromTs(connRange),
      ...(withPagination ? { limit: connLimit, offset: connOffset } : {}),
    }),
    [connApplied, connNodeId, connEndReason, connRange, connLimit, connOffset]
  );

  const buildEmailQuery = useCallback(
    (withPagination: boolean): AdminEmailLogsQuery => ({
      q: emailAppliedQ || undefined,
      purpose: emailPurpose === "all" ? undefined : emailPurpose,
      status: emailStatus === "all" ? undefined : emailStatus,
      fromTs: timeRangeFromTs(emailRange),
      ...(withPagination ? { limit: emailLimit, offset: emailOffset } : {}),
    }),
    [emailAppliedQ, emailPurpose, emailStatus, emailRange, emailLimit, emailOffset]
  );

  const loadAudit = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.adminAuditLogs(buildAuditQuery(true));
      setAuditLogs(res.logs);
      setAuditTotal(res.total);
      setError(null);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [buildAuditQuery, t]);

  const loadConnections = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.adminConnectionLogs(buildConnQuery(true));
      setConnLogs(res.logs);
      setConnTotal(res.total);
      setError(null);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [buildConnQuery, t]);

  const loadEmail = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.adminEmailLogs(buildEmailQuery(true));
      setEmailLogs(res.logs);
      setEmailTotal(res.total);
      setEmailSummary(res.summary ?? { totalSent: 0, totalFailed: 0 });
      setError(null);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [buildEmailQuery, t]);

  useEffect(() => {
    if (tab === "audit") {
      void loadAudit();
    } else if (tab === "connections") {
      void loadConnections();
    } else {
      void loadEmail();
    }
  }, [tab, loadAudit, loadConnections, loadEmail]);

  const handleAuditSearch = () => {
    setAuditOffset(0);
    setAuditApplied({
      q: auditDraft.q.trim(),
      actor: auditDraft.actor.trim(),
      action: auditDraft.action.trim(),
      ip: auditDraft.ip.trim(),
    });
  };

  const handleAuditReset = () => {
    const empty = { q: "", actor: "", action: "", ip: "" };
    setAuditDraft(empty);
    setAuditApplied(empty);
    setAuditRange("all");
    setAuditOffset(0);
  };

  const handleConnSearch = () => {
    setConnOffset(0);
    setConnApplied({
      q: connDraft.q.trim(),
      user: connDraft.user.trim(),
      hostCode: connDraft.hostCode.trim(),
      ip: connDraft.ip.trim(),
    });
  };

  const handleConnReset = () => {
    const empty = { q: "", user: "", hostCode: "", ip: "" };
    setConnDraft(empty);
    setConnApplied(empty);
    setConnNodeId("all");
    setConnEndReason("all");
    setConnRange("all");
    setConnOffset(0);
  };

  const handleEmailSearch = () => {
    setEmailOffset(0);
    setEmailAppliedQ(emailDraftQ.trim());
  };

  const handleEmailReset = () => {
    setEmailDraftQ("");
    setEmailAppliedQ("");
    setEmailPurpose("all");
    setEmailStatus("all");
    setEmailRange("all");
    setEmailOffset(0);
  };

  const handleExport = async (format: "csv" | "json") => {
    setExporting(true);
    toast(t.logs.exportStartedToast, "info");
    try {
      const url =
        tab === "audit"
          ? adminExportLogsUrl("audit", buildAuditQuery(false), format)
          : tab === "connections"
            ? adminExportLogsUrl("connections", buildConnQuery(false), format)
            : adminExportLogsUrl("email", buildEmailQuery(false), format);
      await downloadFile(url, `airhand-plus-${tab}-logs.${format}`);
    } catch (err) {
      toast(
        t.logs.exportFailedToast.replace("{msg}", apiErrorMessage(err, t)),
        "danger"
      );
    } finally {
      setExporting(false);
    }
  };

  const purposeLabel = (purpose: string): string => {
    switch (purpose) {
      case "register":
        return t.logs.purposeRegister;
      case "login":
        return t.logs.purposeLogin;
      case "reset_password":
        return t.logs.purposeResetPassword;
      case "verify_email":
        return t.logs.purposeVerifyEmail;
      case "test":
        return t.logs.purposeTest;
      default:
        return purpose;
    }
  };

  const activeCount =
    tab === "audit"
      ? auditLogs.length
      : tab === "connections"
        ? connLogs.length
        : emailLogs.length;

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t.logs.title}</h1>
          <p className="page-desc">{t.logs.desc}</p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={exporting}
            onClick={() => void handleExport("csv")}
          >
            <IconDownload />
            <span>{t.common.exportCsv}</span>
          </button>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={exporting}
            onClick={() => void handleExport("json")}
          >
            <IconDownload />
            <span>{t.common.exportJson}</span>
          </button>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() =>
              tab === "audit"
                ? void loadAudit()
                : tab === "connections"
                  ? void loadConnections()
                  : void loadEmail()
            }
          >
            <IconRefresh />
            <span>{t.common.refresh}</span>
          </button>
        </div>
      </div>

      <div className="card">
        <div className="tabs" style={{ marginBottom: "14px" }}>
          <button
            type="button"
            className={`tab-btn${tab === "audit" ? " active" : ""}`}
            onClick={() => setTab("audit")}
          >
            {t.logs.tabAudit}
          </button>
          <button
            type="button"
            className={`tab-btn${tab === "connections" ? " active" : ""}`}
            onClick={() => setTab("connections")}
          >
            {t.logs.tabConnections}
          </button>
          <button
            type="button"
            className={`tab-btn${tab === "email" ? " active" : ""}`}
            onClick={() => setTab("email")}
          >
            <span style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}>
              <IconMail />
              <span>{t.logs.emailTab}</span>
            </span>
          </button>
        </div>

        {tab === "audit" ? (
          <FilterBar
            onSubmit={handleAuditSearch}
            onReset={handleAuditReset}
            timeRange={auditRange}
            onTimeRangeChange={(range) => {
              setAuditRange(range);
              setAuditOffset(0);
            }}
          >
            <div className="search-box">
              <input
                className="input input-sm"
                value={auditDraft.q}
                onChange={(e) =>
                  setAuditDraft((prev) => ({ ...prev, q: e.target.value }))
                }
                placeholder={t.logs.searchPlaceholder}
                aria-label={t.common.search}
              />
            </div>
            <input
              className="input input-sm filter-field"
              value={auditDraft.actor}
              onChange={(e) =>
                setAuditDraft((prev) => ({ ...prev, actor: e.target.value }))
              }
              placeholder={t.logs.actorPlaceholder}
            />
            <input
              className="input input-sm filter-field"
              value={auditDraft.action}
              onChange={(e) =>
                setAuditDraft((prev) => ({ ...prev, action: e.target.value }))
              }
              placeholder={t.logs.actionPlaceholder}
            />
            <input
              className="input input-sm filter-field"
              value={auditDraft.ip}
              onChange={(e) =>
                setAuditDraft((prev) => ({ ...prev, ip: e.target.value }))
              }
              placeholder={t.logs.ipPlaceholder}
            />
          </FilterBar>
        ) : tab === "connections" ? (
          <FilterBar
            onSubmit={handleConnSearch}
            onReset={handleConnReset}
            timeRange={connRange}
            onTimeRangeChange={(range) => {
              setConnRange(range);
              setConnOffset(0);
            }}
          >
            <div className="search-box">
              <input
                className="input input-sm"
                value={connDraft.q}
                onChange={(e) =>
                  setConnDraft((prev) => ({ ...prev, q: e.target.value }))
                }
                placeholder={t.logs.searchPlaceholder}
                aria-label={t.common.search}
              />
            </div>
            <input
              className="input input-sm filter-field"
              value={connDraft.user}
              onChange={(e) =>
                setConnDraft((prev) => ({ ...prev, user: e.target.value }))
              }
              placeholder={t.logs.userPlaceholder}
            />
            <input
              className="input input-sm filter-field mono"
              value={connDraft.hostCode}
              onChange={(e) =>
                setConnDraft((prev) => ({ ...prev, hostCode: e.target.value }))
              }
              placeholder={t.logs.hostCodePlaceholder}
            />
            <input
              className="input input-sm filter-field"
              value={connDraft.ip}
              onChange={(e) =>
                setConnDraft((prev) => ({ ...prev, ip: e.target.value }))
              }
              placeholder={t.logs.ipPlaceholder}
            />
            <select
              className="select select-sm"
              value={connNodeId}
              onChange={(e) => {
                setConnNodeId(e.target.value);
                setConnOffset(0);
              }}
            >
              <option value="all">{t.logs.nodeAll}</option>
              <option value="__center__">{t.nodes.centerNode}</option>
              {nodes.map((n) => (
                <option key={n.id} value={n.id}>
                  {n.name}
                </option>
              ))}
            </select>
            <select
              className="select select-sm"
              value={connEndReason}
              onChange={(e) => {
                setConnEndReason(e.target.value);
                setConnOffset(0);
              }}
            >
              <option value="all">{t.logs.endReasonAll}</option>
              <option value="active">{t.logs.endReasonActive}</option>
              <option value="normal">{t.logs.endReasonNormal}</option>
              <option value="admin_kick">{t.logs.endReasonAdminKick}</option>
            </select>
          </FilterBar>
        ) : (
          <>
            <FilterBar
              onSubmit={handleEmailSearch}
              onReset={handleEmailReset}
              timeRange={emailRange}
              onTimeRangeChange={(range) => {
                setEmailRange(range);
                setEmailOffset(0);
              }}
            >
              <div className="search-box">
                <input
                  className="input input-sm"
                  value={emailDraftQ}
                  onChange={(e) => setEmailDraftQ(e.target.value)}
                  placeholder={t.logs.emailSearchPlaceholder}
                  aria-label={t.common.search}
                />
              </div>
              <select
                className="select select-sm"
                value={emailPurpose}
                onChange={(e) => {
                  setEmailPurpose(e.target.value);
                  setEmailOffset(0);
                }}
              >
                <option value="all">{t.logs.purposeAll}</option>
                <option value="register">{t.logs.purposeRegister}</option>
                <option value="login">{t.logs.purposeLogin}</option>
                <option value="reset_password">{t.logs.purposeResetPassword}</option>
                <option value="verify_email">{t.logs.purposeVerifyEmail}</option>
                <option value="test">{t.logs.purposeTest}</option>
              </select>
              <select
                className="select select-sm"
                value={emailStatus}
                onChange={(e) => {
                  setEmailStatus(e.target.value);
                  setEmailOffset(0);
                }}
              >
                <option value="all">{t.logs.emailStatusAll}</option>
                <option value="sent">{t.logs.emailStatusSent}</option>
                <option value="failed">{t.logs.emailStatusFailed}</option>
              </select>
            </FilterBar>
            <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", marginBottom: "12px" }}>
              <span className="badge badge-good">
                {t.logs.emailTotalSent.replace("{n}", String(emailSummary.totalSent))}
              </span>
              <span
                className={`badge ${
                  emailSummary.totalFailed > 0 ? "badge-danger" : "badge-neutral"
                }`}
              >
                {t.logs.emailTotalFailed.replace("{n}", String(emailSummary.totalFailed))}
              </span>
            </div>
          </>
        )}

        {error ? (
          <div className="alert alert-danger" style={{ marginBottom: "14px" }}>
            {error}
          </div>
        ) : null}

        {loading && activeCount === 0 ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : tab === "audit" ? (
          auditLogs.length === 0 ? (
            <div className="empty-state">{t.common.empty}</div>
          ) : (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>{t.logs.colTime}</th>
                    <th>{t.logs.colActor}</th>
                    <th>{t.logs.colAction}</th>
                    <th>{t.logs.colTarget}</th>
                    <th>{t.logs.colIp}</th>
                    <th>{t.logs.colDetail}</th>
                  </tr>
                </thead>
                <tbody>
                  {auditLogs.map((row) => (
                    <tr key={row.id}>
                      <td className="small muted num">
                        {formatTimestamp(row.createdAt, locale)}
                      </td>
                      <td className="mono small">@{row.actorUsername}</td>
                      <td>
                        <code className="mono small">{row.action}</code>
                      </td>
                      <td className="mono small">{row.target || "—"}</td>
                      <td className="mono small muted">{row.ip || "—"}</td>
                      <td className="small muted">{row.detail || "—"}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )
        ) : tab === "connections" ? (
          connLogs.length === 0 ? (
            <div className="empty-state">{t.common.empty}</div>
          ) : (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>{t.logs.colTime}</th>
                    <th>{t.logs.colHost}</th>
                    <th>{t.logs.colController}</th>
                    <th>{t.logs.colNode}</th>
                    <th>{t.logs.colFlags}</th>
                    <th>{t.logs.colTraffic}</th>
                    <th>{t.logs.colEndReason}</th>
                  </tr>
                </thead>
                <tbody>
                  {connLogs.map((row) => (
                    <tr key={row.id}>
                      <td className="small muted num">
                        {formatTimestamp(row.startedAt, locale)}
                      </td>
                      <td>
                        <div style={{ fontWeight: 600 }}>{row.hostName || "—"}</div>
                        <div className="mono small muted num">
                          {formatControlCode(row.hostCode)}
                        </div>
                      </td>
                      <td>
                        <div>{row.controllerName || "—"}</div>
                        <div className="mono small muted">
                          {row.controllerIp || "—"}
                        </div>
                      </td>
                      <td>
                        <span className="badge badge-neutral">
                          {row.relayNodeName ||
                            (row.relayNodeId === "__center__" || !row.relayNodeId
                              ? t.nodes.centerNode
                              : row.relayNodeId)}
                        </span>
                      </td>
                      <td>
                        <div style={{ display: "flex", gap: "6px", flexWrap: "wrap" }}>
                          {row.sameAccount ? (
                            <span className="badge badge-teal">
                              {t.sessions.badgeSameAccount}
                            </span>
                          ) : null}
                          {row.guestThrottled ? (
                            <span className="badge badge-warn">
                              {t.sessions.badgeGuestThrottled}
                            </span>
                          ) : null}
                          {!row.sameAccount && !row.guestThrottled ? (
                            <span className="badge badge-neutral">
                              {t.sessions.badgeAuthenticated}
                            </span>
                          ) : null}
                        </div>
                      </td>
                      <td className="num small">
                        {formatBytes(row.relayBytes)} / {formatBytes(row.fileBytes)}
                      </td>
                      <td>
                        {row.endedAt === null ? (
                          <span className="badge badge-teal">{t.logs.ongoing}</span>
                        ) : (
                          <span className="mono small muted">
                            {row.endReason || "—"}
                          </span>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )
        ) : emailLogs.length === 0 ? (
          <div className="empty-state">{t.logs.noEmailLogs}</div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>{t.logs.colTime}</th>
                  <th>{t.logs.emailPurpose}</th>
                  <th>{t.logs.emailRecipient}</th>
                  <th>{t.logs.emailSubject}</th>
                  <th>{t.logs.emailStatus}</th>
                  <th>{t.logs.emailOperator}</th>
                  <th>{t.logs.emailSmtpDuration}</th>
                </tr>
              </thead>
              <tbody>
                {emailLogs.map((row) => (
                  <tr key={row.id}>
                    <td className="small muted num">
                      {formatTimestamp(row.createdAt, locale)}
                    </td>
                    <td>
                      <span className="badge badge-neutral">
                        {purposeLabel(row.purpose)}
                      </span>
                    </td>
                    <td>
                      <div className="mono small">{row.toEmail}</div>
                      {row.fromEmail ? (
                        <div className="mono small muted">{row.fromEmail}</div>
                      ) : null}
                    </td>
                    <td>
                      <div className="small">{row.subject || "—"}</div>
                    </td>
                    <td>
                      <span
                        className={`badge ${
                          row.status === "sent" ? "badge-good" : "badge-danger"
                        }`}
                      >
                        {row.status === "sent"
                          ? t.logs.emailStatusSent
                          : t.logs.emailStatusFailed}
                      </span>
                      {row.errorMessage ? (
                        <div
                          className="small muted"
                          style={{ marginTop: "4px", maxWidth: "280px", wordBreak: "break-word" }}
                        >
                          {row.errorMessage}
                        </div>
                      ) : null}
                    </td>
                    <td>
                      <div className="mono small">
                        {row.username ? `@${row.username}` : "—"}
                      </div>
                      <div className="mono small muted">{row.ip || "—"}</div>
                    </td>
                    <td className="small">
                      <div className="mono">{row.smtpHost || "—"}</div>
                      <div className="muted num">{row.durationMs} ms</div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        <Pagination
          total={tab === "audit" ? auditTotal : tab === "connections" ? connTotal : emailTotal}
          limit={tab === "audit" ? auditLimit : tab === "connections" ? connLimit : emailLimit}
          offset={tab === "audit" ? auditOffset : tab === "connections" ? connOffset : emailOffset}
          loading={loading}
          onChange={(nextOffset, nextLimit) => {
            if (tab === "audit") {
              setAuditLimit(nextLimit);
              setAuditOffset(nextOffset);
            } else if (tab === "connections") {
              setConnLimit(nextLimit);
              setConnOffset(nextOffset);
            } else {
              setEmailLimit(nextLimit);
              setEmailOffset(nextOffset);
            }
          }}
        />
      </div>
    </div>
  );
}
