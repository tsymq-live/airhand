import { useCallback, useEffect, useState } from "react";
import { IconRefresh, IconUnlink } from "../../components/Icons";
import { ConfirmModal } from "../../components/Modal";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { formatControlCode, formatTimestamp } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { AdminBoundDeviceView, OnlineHostSnapshot } from "../../lib/types";

export function DevicesPage() {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [tab, setTab] = useState<"bound" | "online">("bound");
  const [boundDevices, setBoundDevices] = useState<AdminBoundDeviceView[]>([]);
  const [onlineHosts, setOnlineHosts] = useState<OnlineHostSnapshot[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [unbinding, setUnbinding] = useState<AdminBoundDeviceView | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.adminListDevices();
      setBoundDevices(res.boundDevices);
      setOnlineHosts(res.onlineHosts);
      setError(null);
    } catch (err) {
      setError(apiErrorMessage(err, t));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void load();
  }, [load]);

  const handleUnbind = async () => {
    if (!unbinding) return;
    setBusy(true);
    try {
      await api.adminUnbindDevice(unbinding.id);
      setUnbinding(null);
      toast(t.adminDevices.unboundToast, "good");
      await load();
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
          <h1 className="page-title">{t.adminDevices.title}</h1>
          <p className="page-desc">{t.adminDevices.desc}</p>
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
        </div>
      </div>

      <div className="card">
        <div className="tabs">
          <button
            type="button"
            className={`tab-btn${tab === "bound" ? " active" : ""}`}
            onClick={() => setTab("bound")}
          >
            {t.adminDevices.tabBound} ({boundDevices.length})
          </button>
          <button
            type="button"
            className={`tab-btn${tab === "online" ? " active" : ""}`}
            onClick={() => setTab("online")}
          >
            {t.adminDevices.tabOnlineHosts} ({onlineHosts.length})
          </button>
        </div>

        {error ? (
          <div className="alert alert-danger" style={{ marginBottom: "14px" }}>
            {error}
          </div>
        ) : null}

        {loading && boundDevices.length === 0 && onlineHosts.length === 0 ? (
          <div className="empty-state">{t.common.loading}</div>
        ) : tab === "bound" ? (
          boundDevices.length === 0 ? (
            <div className="empty-state">{t.common.empty}</div>
          ) : (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>{t.adminDevices.colOwner}</th>
                    <th>{t.adminDevices.colDevice}</th>
                    <th>{t.adminDevices.colCode}</th>
                    <th>{t.adminDevices.colOs}</th>
                    <th>{t.adminDevices.colStatus}</th>
                    <th>{t.adminDevices.colSessions}</th>
                    <th>{t.adminDevices.colLastSeen}</th>
                    <th>{t.common.actions}</th>
                  </tr>
                </thead>
                <tbody>
                  {boundDevices.map((d) => (
                    <tr key={d.id}>
                      <td className="mono small">@{d.ownerUsername}</td>
                      <td>
                        <div style={{ fontWeight: 600 }}>
                          {d.alias || d.hostname}
                        </div>
                        {d.alias && d.alias !== d.hostname ? (
                          <div className="small muted">{d.hostname}</div>
                        ) : null}
                      </td>
                      <td className="mono num">{formatControlCode(d.code)}</td>
                      <td className="small">{d.os || "—"}</td>
                      <td>
                        <span
                          className={`badge ${
                            d.online ? "badge-good" : "badge-neutral"
                          }`}
                        >
                          <span className="dot" />
                          <span>
                            {d.online ? t.common.online : t.common.offline}
                          </span>
                        </span>
                      </td>
                      <td className="num">{d.activeSessions}</td>
                      <td className="small muted num">
                        {formatTimestamp(d.lastSeenAt, locale)}
                      </td>
                      <td>
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => setUnbinding(d)}
                        >
                          <IconUnlink />
                          <span>{t.adminDevices.unbindBtn}</span>
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )
        ) : onlineHosts.length === 0 ? (
          <div className="empty-state">{t.common.empty}</div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th>{t.adminDevices.colCode}</th>
                  <th>{t.adminDevices.colDevice}</th>
                  <th>{t.adminDevices.colOs}</th>
                  <th>{t.adminDevices.colOwner}</th>
                  <th>{t.adminDevices.colSessions}</th>
                </tr>
              </thead>
              <tbody>
                {onlineHosts.map((h) => (
                  <tr key={h.code}>
                    <td className="mono num">{formatControlCode(h.code)}</td>
                    <td style={{ fontWeight: 600 }}>{h.name || "—"}</td>
                    <td className="small">{h.os || "—"}</td>
                    <td>
                      {h.username ? (
                        <span className="mono small">@{h.username}</span>
                      ) : (
                        <span className="badge badge-neutral">
                          {t.adminDevices.guestHost}
                        </span>
                      )}
                    </td>
                    <td className="num">{h.activeSessions}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>

      <ConfirmModal
        open={unbinding !== null}
        title={t.adminDevices.unbindTitle}
        body={t.adminDevices.unbindBody.replace(
          "{name}",
          unbinding ? unbinding.alias || unbinding.hostname : ""
        )}
        confirmLabel={t.adminDevices.unbindBtn}
        busy={busy}
        onConfirm={handleUnbind}
        onClose={() => setUnbinding(null)}
      />
    </div>
  );
}
