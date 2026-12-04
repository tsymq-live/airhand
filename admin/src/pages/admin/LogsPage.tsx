import { useCallback, useEffect, useState } from "react";
import { IconRefresh } from "../../components/Icons";
import { api } from "../../lib/api";
import {
  formatBytes,
  formatControlCode,
  formatTimestamp,
} from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { AuditLogEntry, ConnectionLogEntry } from "../../lib/types";

const PAGE_LIMIT = 50;

export function LogsPage() {
  const { lang, t } = useI18n();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [tab, setTab] = useState<"audit" | "connections">("audit");
  const [auditLogs, setAuditLogs] = useState<AuditLogEntry[]>([]);
  const [connLogs, setConnLogs] = useState<ConnectionLogEntry[]>([]);
  const [auditOffset, setAuditOffset] = useState(0);
  const [connOffset, setConnOffset] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const loadAudit = useCallback(
    async (offset: number) => {
      setLoading(true);
      try {
        const res = await api.adminAuditLogs(PAGE_LIMIT, offset);
        setAuditLogs(res.logs);
        setError(null);
      } catch (err) {
        setError(apiErrorMessage(err, t));
      } finally {
        setLoading(false);
      }
    },
    [t]
  );

  const loadConnections = useCallback(
    async (offset: number) => {
      setLoading(true);
      try {
        const res = await api.adminConnectionLogs(PAGE_LIMIT, offset);
        setConnLogs(res.logs);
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
    if (tab === "audit") {
      void loadAudit(auditOffset);
    } else {
      void loadConnections(connOffset);
    }
  }, [tab, auditOffset, connOffset, loadAudit, loadConnections]);

  const activeOffset = tab === "audit" ? auditOffset : connOffset;
  const activeCount = tab === "audit" ? auditLogs.length : connLogs.length;
  const currentPage = Math.floor(activeOffset / PAGE_LIMIT) + 1;

  const setActiveOffset = (next: number) => {
    if (tab === "audit") {
      setAuditOffset(Math.max(0, next));
    } else {
      setConnOffset(Math.max(0, next));
    }
  };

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
            onClick={() =>
              tab === "audit"
                ? void loadAudit(auditOffset)
                : void loadConnections(connOffset)
            }
          >
            <IconRefresh />
            <span>{t.common.refresh}</span>
          </button>
        </div>
      </div>

      <div className="card">
        <div className="tabs">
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

        <div className="pagination">
          <span className="small muted num">
            {t.common.pageLabel.replace("{page}", String(currentPage))}
          </span>
          <div style={{ display: "flex", gap: "8px" }}>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={activeOffset === 0 || loading}
              onClick={() => setActiveOffset(activeOffset - PAGE_LIMIT)}
            >
              {t.common.prev}
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={activeCount < PAGE_LIMIT || loading}
              onClick={() => setActiveOffset(activeOffset + PAGE_LIMIT)}
            >
              {t.common.next}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
