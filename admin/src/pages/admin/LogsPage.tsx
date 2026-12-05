import { useCallback, useEffect, useState } from "react";
import { FilterBar, type TimeRangeKey } from "../../components/FilterBar";
import { IconDownload, IconRefresh } from "../../components/Icons";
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
  AdminRelayNode,
  AuditLogEntry,
  ConnectionLogEntry,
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

export function LogsPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [tab, setTab] = useState<"audit" | "connections">("audit");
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

  const [loading, setLoading] = useState(true);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState<string | null>(null);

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

  useEffect(() => {
    if (tab === "audit") {
      void loadAudit();
    } else {
      void loadConnections();
    }
  }, [tab, loadAudit, loadConnections]);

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

  const handleExport = async (format: "csv" | "json") => {
    setExporting(true);
    toast(t.logs.exportStartedToast, "info");
    try {
      const url =
        tab === "audit"
          ? adminExportLogsUrl("audit", buildAuditQuery(false), format)
          : adminExportLogsUrl("connections", buildConnQuery(false), format);
      await downloadFile(url, `airhand-${tab}-logs.${format}`);
    } catch (err) {
      toast(
        t.logs.exportFailedToast.replace("{msg}", apiErrorMessage(err, t)),
        "danger"
      );
    } finally {
      setExporting(false);
    }
  };

  const activeCount = tab === "audit" ? auditLogs.length : connLogs.length;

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
              tab === "audit" ? void loadAudit() : void loadConnections()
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
        ) : (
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
        ) : connLogs.length === 0 ? (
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
        )}

        <Pagination
          total={tab === "audit" ? auditTotal : connTotal}
          limit={tab === "audit" ? auditLimit : connLimit}
          offset={tab === "audit" ? auditOffset : connOffset}
          loading={loading}
          onChange={(nextOffset, nextLimit) => {
            if (tab === "audit") {
              setAuditLimit(nextLimit);
              setAuditOffset(nextOffset);
            } else {
              setConnLimit(nextLimit);
              setConnOffset(nextOffset);
            }
          }}
        />
      </div>
    </div>
  );
}
