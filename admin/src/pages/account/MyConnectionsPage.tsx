import { useCallback, useEffect, useState } from "react";
import { IconRefresh } from "../../components/Icons";
import { api } from "../../lib/api";
import {
  formatBytes,
  formatControlCode,
  formatTimestamp,
} from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { ConnectionLogEntry } from "../../lib/types";

const PAGE_LIMIT = 50;

export function MyConnectionsPage() {
  const { lang, t } = useI18n();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [logs, setLogs] = useState<ConnectionLogEntry[]>([]);
  const [offset, setOffset] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(
    async (nextOffset: number) => {
      setLoading(true);
      try {
        const res = await api.listUserConnections(PAGE_LIMIT, nextOffset);
        setLogs(res.logs);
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
    void load(offset);
  }, [offset, load]);

  const currentPage = Math.floor(offset / PAGE_LIMIT) + 1;

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t.myConnections.title}</h1>
          <p className="page-desc">{t.myConnections.desc}</p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void load(offset)}
          >
            <IconRefresh />
            <span>{t.common.refresh}</span>
          </button>
        </div>
      </div>

      <div className="card">
        {error ? (
          <div className="alert alert-danger" style={{ marginBottom: "14px" }}>
            {error}
          </div>
        ) : null}

        {loading && logs.length === 0 ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : logs.length === 0 ? (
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
                {logs.map((row) => (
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
                      {row.sameAccount ? (
                        <span className="badge badge-teal">
                          {t.sessions.badgeSameAccount}
                        </span>
                      ) : (
                        <span className="badge badge-neutral">
                          {t.sessions.badgeAuthenticated}
                        </span>
                      )}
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
              disabled={offset === 0 || loading}
              onClick={() => setOffset((o) => Math.max(0, o - PAGE_LIMIT))}
            >
              {t.common.prev}
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={logs.length < PAGE_LIMIT || loading}
              onClick={() => setOffset((o) => o + PAGE_LIMIT)}
            >
              {t.common.next}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
