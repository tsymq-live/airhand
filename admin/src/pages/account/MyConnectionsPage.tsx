import { useCallback, useEffect, useRef, useState } from "react";
import { IconRefresh } from "../../components/Icons";
import { PageHeader } from "../../components/Ui";
import { api, isAbortError } from "../../lib/api";
import { formatBytes, formatControlCode, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { ConnectionLogEntry } from "../../lib/types";

const PAGE_LIMIT = 50;

export function MyConnectionsPage() {
  const { lang, t } = useI18n();
  const tRef = useRef(t);
  tRef.current = t;
  const locale = lang === "zh" ? "zh-CN" : "en-US";
  const [logs, setLogs] = useState<ConnectionLogEntry[]>([]);
  const [offset, setOffset] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const reqSeqRef = useRef(0);

  const load = useCallback(async (nextOffset: number) => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    const seq = ++reqSeqRef.current;
    setLoading(true);
    try {
      const res = await api.listUserConnections(PAGE_LIMIT, nextOffset, ac.signal);
      if (reqSeqRef.current !== seq) return;
      if (res.logs.length === 0 && nextOffset > 0) {
        setOffset(Math.max(0, nextOffset - PAGE_LIMIT));
        return;
      }
      setLogs(res.logs);
      setError(null);
    } catch (err) {
      if (isAbortError(err) || reqSeqRef.current !== seq) return;
      setError(apiErrorMessage(err, tRef.current));
    } finally {
      if (reqSeqRef.current === seq) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load(offset);
    return () => {
      reqSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
    };
  }, [offset, load]);

  return (
    <div>
      <PageHeader title={t.myConnections.title} desc={t.myConnections.desc}>
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load(offset)}><IconRefresh /><span>{t.common.refresh}</span></button>
      </PageHeader>
      <div className="card">
        {error ? <div className="alert alert-danger" style={{ marginBottom: "14px" }}>{error}</div> : null}
        {loading && logs.length === 0 ? <div className="empty-state">{t.common.loading}</div>
        : logs.length === 0 ? <div className="empty-state">{t.common.empty}</div>
        : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr><th>{t.logs.colTime}</th><th>{t.logs.colHost}</th><th>{t.logs.colController}</th><th>{t.logs.colFlags}</th><th>{t.logs.colTraffic}</th><th>{t.logs.colEndReason}</th></tr>
              </thead>
              <tbody>
                {logs.map((row) => (
                  <tr key={row.id}>
                    <td className="small muted num">{formatTimestamp(row.startedAt, locale)}</td>
                    <td><div style={{ fontWeight: 600 }}>{row.hostName || "—"}</div><div className="mono small muted num">{formatControlCode(row.hostCode)}</div></td>
                    <td><div>{row.controllerName || "—"}</div><div className="mono small muted">{row.controllerIp || "—"}</div></td>
                    <td><span className={`badge ${row.sameAccount ? "badge-teal" : "badge-neutral"}`}>{row.sameAccount ? t.sessions.badgeSameAccount : t.sessions.badgeAuthenticated}</span></td>
                    <td className="num small">{formatBytes(row.relayBytes)} / {formatBytes(row.fileBytes)}</td>
                    <td>{row.endedAt === null ? <span className="badge badge-teal">{t.logs.ongoing}</span> : <span className="mono small muted">{row.endReason || "—"}</span>}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        <div className="pagination">
          <span className="small muted num">{t.common.pageLabel.replace("{page}", String(Math.floor(offset / PAGE_LIMIT) + 1))}</span>
          <div style={{ display: "flex", gap: "8px" }}>
            <button type="button" className="btn btn-secondary btn-sm" disabled={offset === 0 || loading} onClick={() => setOffset((o) => Math.max(0, o - PAGE_LIMIT))}>{t.common.prev}</button>
            <button type="button" className="btn btn-secondary btn-sm" disabled={logs.length < PAGE_LIMIT || loading} onClick={() => setOffset((o) => o + PAGE_LIMIT)}>{t.common.next}</button>
          </div>
        </div>
      </div>
    </div>
  );
}
