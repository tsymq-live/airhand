import { useCallback, useEffect, useState } from "react";
import { IconRefresh, IconTrash } from "../../components/Icons";
import { ConfirmModal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import {
  formatBytes,
  formatControlCode,
  formatUptime,
} from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { ActiveSessionSnapshot } from "../../lib/types";

export function SessionsPage() {
  const { t } = useI18n();
  const { toast } = useToast();

  const [sessions, setSessions] = useState<ActiveSessionSnapshot[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [kicking, setKicking] = useState<ActiveSessionSnapshot | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async (silent = false) => {
    if (!silent) setLoading(true);
    try {
      const res = await api.adminListSessions();
      setSessions(res.sessions);
      setError(null);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void load(false);
  }, [load]);

  useEffect(() => {
    if (!autoRefresh) return;
    const timer = window.setInterval(() => {
      void load(true);
    }, 5000);
    return () => window.clearInterval(timer);
  }, [autoRefresh, load]);

  const handleKick = async () => {
    if (!kicking) return;
    setBusy(true);
    try {
      await api.adminKickSession(kicking.sessionId);
      setKicking(null);
      toast(t.sessions.kickedToast, "good");
      await load(false);
    } catch (err) {
      toast(apiErrorMessage(err, t), "danger");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div>
      <div className="page-header">
        <div>
          <h1 className="page-title">{t.sessions.title}</h1>
          <p className="page-desc">{t.sessions.desc}</p>
        </div>
        <div className="page-actions">
          <div className="switch-row">
            <button
              type="button"
              role="switch"
              aria-checked={autoRefresh}
              className={`switch${autoRefresh ? " on" : ""}`}
              onClick={() => setAutoRefresh((v) => !v)}
              aria-label={t.common.autoRefresh5s}
            />
            <span className="small muted">{t.common.autoRefresh5s}</span>
          </div>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void load(false)}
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

        {loading && sessions.length === 0 ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : sessions.length === 0 ? (
          <div className="empty-state">{t.common.empty}</div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>{t.sessions.colSession}</th>
                  <th>{t.sessions.colHost}</th>
                  <th>{t.sessions.colController}</th>
                  <th>{t.sessions.colAttributes}</th>
                  <th>{t.sessions.colDuration}</th>
                  <th>{t.sessions.colTraffic}</th>
                  <th>{t.common.actions}</th>
                </tr>
              </thead>
              <tbody>
                {sessions.map((s) => (
                  <tr key={s.sessionId}>
                    <td>
                      <div className="mono small">{s.sessionId}</div>
                      <span
                        className={`badge ${
                          s.pathMode === "direct" ? "badge-teal" : "badge-neutral"
                        }`}
                        style={{ marginTop: "4px" }}
                      >
                        {s.pathMode}
                      </span>
                    </td>
                    <td>
                      <div style={{ fontWeight: 600 }}>{s.hostName || "—"}</div>
                      <div className="mono small muted num">
                        {formatControlCode(s.hostCode)}
                      </div>
                    </td>
                    <td>
                      <div>
                        {s.controllerName || "—"}
                        {s.controllerUsername ? (
                          <span className="mono small muted">
                            {" "}
                            (@{s.controllerUsername})
                          </span>
                        ) : null}
                      </div>
                      <div className="mono small muted">{s.controllerIp}</div>
                    </td>
                    <td>
                      <div style={{ display: "flex", gap: "6px", flexWrap: "wrap" }}>
                        {s.sameAccount ? (
                          <span className="badge badge-teal">
                            {t.sessions.badgeSameAccount}
                          </span>
                        ) : null}
                        {s.guestThrottled ? (
                          <span className="badge badge-warn">
                            {t.sessions.badgeGuestThrottled}
                          </span>
                        ) : null}
                        {!s.sameAccount && !s.guestThrottled ? (
                          <span className="badge badge-accent">
                            {t.sessions.badgeAuthenticated}
                          </span>
                        ) : null}
                      </div>
                    </td>
                    <td className="num">{formatUptime(s.durationSecs)}</td>
                    <td className="num small">
                      {formatBytes(s.relayBytes)} / {formatBytes(s.fileBytes)}
                    </td>
                    <td>
                      <button
                        type="button"
                        className="btn btn-danger btn-sm"
                        onClick={() => setKicking(s)}
                      >
                        <IconTrash />
                        <span>{t.sessions.kickBtn}</span>
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>

      <ConfirmModal
        open={kicking !== null}
        title={t.sessions.kickTitle}
        body={t.sessions.kickBody.replace("{id}", kicking?.sessionId ?? "")}
        confirmLabel={t.sessions.kickBtn}
        busy={busy}
        onConfirm={handleKick}
        onClose={() => setKicking(null)}
      />
    </div>
  );
}
