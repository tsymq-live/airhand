import { useCallback, useEffect, useState, type KeyboardEvent } from "react";
import { BandwidthChart } from "../../components/BandwidthChart";
import {
  IconCopy,
  IconDatabase,
  IconDevices,
  IconNodes,
  IconRefresh,
  IconSessions,
  IconUsers,
} from "../../components/Icons";
import {
  CompositionDonutChart,
  ConnectionTrendChart,
  NodeLoadChart,
  OsDistributionChart,
  RecentConnectionsCard,
} from "../../components/OverviewCharts";
import { useToast } from "../../components/Toast";
import { api } from "../../lib/api";
import { formatBytes, formatUptime } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { AdminOverview, HealthInfo } from "../../lib/types";

interface OverviewPageProps {
  health: HealthInfo;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
}

async function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // fall through
    }
  }
  try {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

export function OverviewPage({ health, navigate }: OverviewPageProps) {
  const { lang, t } = useI18n();
  const { toast } = useToast();
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  const [data, setData] = useState<AdminOverview | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);

  const load = useCallback(
    async (silent = false) => {
      if (!silent) setLoading(true);
      try {
        const overview = await api.adminOverview();
        setData(overview);
        setError(null);
      } catch (err) {
        setError(apiErrorMessage(err, t));
      } finally {
        setLoading(false);
      }
    },
    [t],
  );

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

  const formatFileLimit = (bytes: number | null) => {
    if (bytes === null) return t.common.unlimited;
    if (bytes === 0) return t.common.disabled;
    return formatBytes(bytes);
  };

  const registrationLabel = (mode: string) => {
    if (mode === "open") return t.settings.modeOpen;
    if (mode === "invite") return t.settings.modeInvite;
    return t.settings.modeAdminOnly;
  };

  const handleCopyFingerprint = async (fp: string) => {
    const ok = await copyText(fp);
    toast(ok ? t.common.copied : t.common.copyFailed, ok ? "good" : "danger");
  };

  const kpiKeyHandler = (to: string) => (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      navigate(to);
    }
  };

  const nodesSummary = data?.nodesSummary ?? {
    total: 0,
    online: 0,
    draining: 0,
    offline: 0,
    totalBps: 0,
    totalActiveSessions: 0,
  };
  const serverMode = data?.serverMode ?? health.serverMode ?? "full";

  return (
    <div>
      <div className="page-header" style={{ marginBottom: "18px" }}>
        <div>
          <h1 className="page-title">{t.overview.title}</h1>
          <p className="page-desc">{t.overview.desc}</p>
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

      {error ? (
        <div className="alert alert-danger" style={{ marginBottom: "16px" }}>
          {error}
        </div>
      ) : null}

      {loading && !data ? (
        <div className="card">
          <div className="empty-state">{t.common.loading}</div>
        </div>
      ) : data ? (
        <div className="form-stack" style={{ gap: "18px" }}>
          <div className="kpi-grid kpi-grid-5">
            <div
              className="kpi-card kpi-card-link"
              role="button"
              tabIndex={0}
              onClick={() => navigate("/admin/devices")}
              onKeyDown={kpiKeyHandler("/admin/devices")}
            >
              <div className="kpi-card-top">
                <div className="kpi-label">{t.overview.kpiOnlineHosts}</div>
                <span className="kpi-icon-pill" aria-hidden="true">
                  <IconDevices />
                </span>
              </div>
              <div className="kpi-value num">{data.onlineHostCount}</div>
              <div className="kpi-sub">
                {t.overview.fixedCodes}: {data.stats.fixed} / {data.stats.retired}
              </div>
            </div>

            <div
              className="kpi-card kpi-card-link"
              role="button"
              tabIndex={0}
              onClick={() => navigate("/admin/sessions")}
              onKeyDown={kpiKeyHandler("/admin/sessions")}
            >
              <div className="kpi-card-top">
                <div className="kpi-label">{t.overview.kpiActiveSessions}</div>
                <span className="kpi-icon-pill" aria-hidden="true">
                  <IconSessions />
                </span>
              </div>
              <div className="kpi-value num">{data.activeSessionCount}</div>
              <div className="kpi-sub">
                {t.overview.kpiStartingSuffix.replace(
                  "{n}",
                  String(data.stats.starting),
                )}
              </div>
            </div>

            <div
              className="kpi-card kpi-card-link"
              role="button"
              tabIndex={0}
              onClick={() => navigate("/admin/users")}
              onKeyDown={kpiKeyHandler("/admin/users")}
            >
              <div className="kpi-card-top">
                <div className="kpi-label">{t.overview.kpiRegisteredUsers}</div>
                <span className="kpi-icon-pill" aria-hidden="true">
                  <IconUsers />
                </span>
              </div>
              <div className="kpi-value num">{data.userCount}</div>
              <div className="kpi-sub">
                {t.overview.registrationMode}:{" "}
                <span className="badge badge-neutral">
                  {data.settings.registrationMode}
                </span>
              </div>
            </div>

            <div
              className="kpi-card kpi-card-link"
              role="button"
              tabIndex={0}
              onClick={() => navigate("/admin/devices")}
              onKeyDown={kpiKeyHandler("/admin/devices")}
            >
              <div className="kpi-card-top">
                <div className="kpi-label">{t.overview.kpiBoundDevices}</div>
                <span className="kpi-icon-pill" aria-hidden="true">
                  <IconDatabase />
                </span>
              </div>
              <div className="kpi-value num">{data.boundDeviceCount}</div>
              <div className="kpi-sub num">
                {t.overview.kpiRelayTraffic}
                {formatBytes(data.relayTotalBytes)} /{" "}
                {formatBytes(data.relayedFileBytes)}
              </div>
            </div>

            <div
              className="kpi-card kpi-card-link"
              role="button"
              tabIndex={0}
              onClick={() => navigate("/admin/nodes")}
              onKeyDown={kpiKeyHandler("/admin/nodes")}
            >
              <div className="kpi-card-top">
                <div className="kpi-label">{t.overview.kpiRelayNodes}</div>
                <span className="kpi-icon-pill" aria-hidden="true">
                  <IconNodes />
                </span>
              </div>
              <div className="kpi-value num">
                {nodesSummary.online} / {nodesSummary.total}
              </div>
              <div className="kpi-sub">
                {t.overview.kpiNodesSummary
                  .replace("{online}", String(nodesSummary.online))
                  .replace("{draining}", String(nodesSummary.draining))
                  .replace("{offline}", String(nodesSummary.offline))}
              </div>
            </div>
          </div>

          <div className="overview-grid-primary">
            <BandwidthChart
              points={data.bandwidthHistory}
              currentBps={data.bandwidthCurrentBps}
              title={t.overview.bandwidthTitle}
              currentLabel={t.overview.bandwidthCurrent}
              peakLabel={t.overview.bandwidthPeak}
              avgLabel={t.overview.bandwidthAvg}
              emptyLabel={t.common.empty}
              locale={locale}
            />

            <ConnectionTrendChart
              stats={data.connectionStats}
              locale={locale}
              t={t.overview}
            />
          </div>

          <div className="overview-grid-triple">
            <CompositionDonutChart
              relayTotalBytes={data.relayTotalBytes}
              relayedFileBytes={data.relayedFileBytes}
              activeSessionCount={data.activeSessionCount}
              sessionBreakdown={data.sessionBreakdown}
              connectionStats={data.connectionStats}
              t={t.overview}
            />

            <OsDistributionChart
              items={data.osDistribution}
              t={t.overview}
            />

            <NodeLoadChart
              nodes={data.nodeLoads}
              navigate={(to) => navigate(to)}
              t={t.overview}
              common={t.common}
            />
          </div>

          <div className="overview-grid-bottom">
            <RecentConnectionsCard
              logs={data.recentConnections}
              locale={locale}
              navigate={(to) => navigate(to)}
              t={t.overview}
            />

            <div className="card">
              <div className="card-header">
                <h2 className="card-title">{t.overview.serverInfoTitle}</h2>
                <div style={{ display: "flex", gap: "6px", alignItems: "center" }}>
                  <span className="badge badge-teal mono">{serverMode}</span>
                  <span className="badge badge-accent mono">v{health.version}</span>
                </div>
              </div>

              <div className="kv-list">
                <div className="kv-row">
                  <span className="kv-key">{t.overview.serverMode}</span>
                  <span className="kv-val mono">{serverMode}</span>
                </div>
                <div className="kv-row">
                  <span className="kv-key">{t.overview.uptime}</span>
                  <span className="kv-val num">{formatUptime(data.uptimeSecs)}</span>
                </div>
                <div className="kv-row">
                  <span className="kv-key">{t.overview.signalProtocol}</span>
                  <span className="kv-val mono">v{health.signalVersion}</span>
                </div>
                <div className="kv-row">
                  <span className="kv-key">{t.overview.fixedCodes}</span>
                  <span className="kv-val num">
                    {data.stats.fixed} / {data.stats.retired}
                  </span>
                </div>
                <div className="kv-row">
                  <span className="kv-key">{t.overview.registrationMode}</span>
                  <span className="kv-val">
                    {registrationLabel(data.settings.registrationMode)}
                  </span>
                </div>
                <div className="kv-row">
                  <span className="kv-key">{t.overview.guestRelayPolicy}</span>
                  <span className="kv-val">
                    {data.settings.guestRelayKbps === 0
                      ? t.overview.guestDisabledLabel
                      : t.overview.guestKbpsLabel.replace(
                          "{kbps}",
                          String(data.settings.guestRelayKbps),
                        )}
                  </span>
                </div>
                <div className="kv-row">
                  <span className="kv-key">{t.overview.guestFilePolicy}</span>
                  <span className="kv-val num">
                    {formatFileLimit(data.settings.guestFileLimitBytes)} /{" "}
                    {formatFileLimit(data.settings.fileLimitBytes)}
                  </span>
                </div>
                {data.storageStats ? (
                  <div className="kv-row">
                    <span className="kv-key">{t.overview.storageUsage}</span>
                    <span className="kv-val num">
                      {t.overview.storageLogsSummary
                        .replace(
                          "{size}",
                          formatBytes(
                            data.storageStats.dbBytes + data.storageStats.walBytes,
                          ),
                        )
                        .replace(
                          "{audit}",
                          String(data.storageStats.auditLogCount),
                        )
                        .replace(
                          "{conn}",
                          String(data.storageStats.connectionLogCount),
                        )}
                    </span>
                  </div>
                ) : null}
              </div>

              <div style={{ marginTop: "14px" }}>
                <div className="field-label" style={{ marginBottom: "6px" }}>
                  {t.overview.certFingerprint}
                </div>
                <div className="copy-box">
                  <code className="mono ellipsis">{data.certFingerprint}</code>
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={() => void handleCopyFingerprint(data.certFingerprint)}
                  >
                    <IconCopy />
                    <span>{t.common.copy}</span>
                  </button>
                </div>
              </div>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
