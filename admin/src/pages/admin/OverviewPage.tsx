import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { BandwidthChart } from "../../components/BandwidthChart";
import { IconDatabase, IconDevices, IconMessageSquare, IconNodes, IconRefresh, IconSessions, IconUsers } from "../../components/Icons";
import { CompositionDonutChart, ConnectionTrendChart, NodeLoadChart, OsDistributionChart, PlanDistributionChart, RecentConnectionsCard } from "../../components/OverviewCharts";
import { CopyBox, PageHeader, SwitchRow } from "../../components/Ui";
import { api, isAbortError } from "../../lib/api";
import { formatBytes, formatUptime } from "../../lib/format";
import { apiErrorMessage, useI18n } from "../../lib/i18n";
import type { AdminOverview, HealthInfo } from "../../lib/types";

interface OverviewPageProps {
  health: HealthInfo;
  navigate: (to: string, opts?: { replace?: boolean }) => void;
}

export function OverviewPage({ health, navigate }: OverviewPageProps) {
  const { lang, t } = useI18n();
  const tRef = useRef(t);
  tRef.current = t;
  const locale = lang === "zh" ? "zh-CN" : "en-US";
  const [data, setData] = useState<AdminOverview | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const abortRef = useRef<AbortController | null>(null);
  const reqSeqRef = useRef(0);
  const inFlightRef = useRef(false);

  const load = useCallback(async (silent = false) => {
    if (silent && inFlightRef.current) return;
    if (!silent) abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    const seq = ++reqSeqRef.current;
    inFlightRef.current = true;
    if (!silent) setLoading(true);
    try {
      const next = await api.adminOverview(ac.signal);
      if (reqSeqRef.current !== seq) return;
      setData(next);
      setError(null);
    } catch (err) {
      if (isAbortError(err) || reqSeqRef.current !== seq) return;
      setError(apiErrorMessage(err, tRef.current));
    } finally {
      if (reqSeqRef.current === seq) {
        inFlightRef.current = false;
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    void load(false);
    return () => {
      reqSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
      inFlightRef.current = false;
    };
  }, [load]);
  useEffect(() => {
    if (!autoRefresh) return;
    const id = window.setInterval(() => void load(true), 5000);
    return () => window.clearInterval(id);
  }, [autoRefresh, load]);

  const formatFileLimit = (bytes: number | null) =>
    bytes === null ? t.common.unlimited : bytes === 0 ? t.common.disabled : formatBytes(bytes);

  const registrationLabel = (mode: string) =>
    mode === "open" ? t.settings.modeOpen : mode === "invite" ? t.settings.modeInvite : t.settings.modeAdminOnly;

  const kpiKeyHandler = (to: string) => (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Enter" || e.key === " ") { e.preventDefault(); navigate(to); }
  };

  const nodesSummary = data?.nodesSummary ?? { total: 0, online: 0, draining: 0, offline: 0, totalBps: 0, totalActiveSessions: 0 };
  const ticketStats = data?.ticketStats ?? { open: 0, inProgress: 0, waitingUser: 0, resolved: 0, closed: 0, unread: 0, active: 0 };
  const serverMode = data?.serverMode ?? health.serverMode ?? "full";

  const kpis = data ? [
    { to: "/manage/admin/devices", label: t.overview.kpiOnlineHosts, icon: <IconDevices />, val: data.onlineHostCount, sub: `${t.overview.fixedCodes}: ${data.stats.fixed} / ${data.stats.retired}` },
    { to: "/manage/admin/sessions", label: t.overview.kpiActiveSessions, icon: <IconSessions />, val: data.activeSessionCount, sub: t.overview.kpiStartingSuffix.replace("{n}", String(data.stats.starting)) },
    { to: "/manage/admin/users", label: t.overview.kpiRegisteredUsers, icon: <IconUsers />, val: data.userCount, sub: <>{t.overview.registrationMode}: <span className="badge badge-neutral">{data.settings.registrationMode}</span></> },
    { to: "/manage/admin/devices", label: t.overview.kpiBoundDevices, icon: <IconDatabase />, val: data.boundDeviceCount, sub: `${t.overview.kpiRelayTraffic}${formatBytes(data.relayTotalBytes)} / ${formatBytes(data.relayedFileBytes)}`, subNum: true },
    { to: "/manage/admin/nodes", label: t.overview.kpiRelayNodes, icon: <IconNodes />, val: `${nodesSummary.online} / ${nodesSummary.total}`, sub: t.overview.kpiNodesSummary.replace("{online}", String(nodesSummary.online)).replace("{draining}", String(nodesSummary.draining)).replace("{offline}", String(nodesSummary.offline)) },
    { to: "/manage/admin/tickets", label: t.overview.kpiOpenTickets, icon: <IconMessageSquare />, val: ticketStats.active, sub: t.overview.kpiTicketsSummary.replace("{unread}", String(ticketStats.unread)).replace("{open}", String(ticketStats.open)).replace("{waiting}", String(ticketStats.waitingUser)) },
  ] : [];

  const serverRows: Array<[string, string, string?]> = data ? [
    [t.overview.serverMode, serverMode, "mono"],
    [t.overview.uptime, formatUptime(data.uptimeSecs), "num"],
    [t.overview.signalProtocol, `v${health.signalVersion}`, "mono"],
    [t.overview.fixedCodes, `${data.stats.fixed} / ${data.stats.retired}`, "num"],
    [t.overview.registrationMode, registrationLabel(data.settings.registrationMode)],
    [t.overview.guestRelayPolicy, data.settings.guestRelayKbps === 0 ? t.overview.guestDisabledLabel : t.overview.guestKbpsLabel.replace("{kbps}", String(data.settings.guestRelayKbps))],
    [t.overview.guestFilePolicy, `${formatFileLimit(data.settings.guestFileLimitBytes)} / ${formatFileLimit(data.settings.fileLimitBytes)}`, "num"],
    ...(data.storageStats ? [[
      t.overview.storageUsage,
      t.overview.storageLogsSummary
        .replace("{size}", formatBytes(data.storageStats.dbBytes + data.storageStats.walBytes))
        .replace("{audit}", String(data.storageStats.auditLogCount))
        .replace("{conn}", String(data.storageStats.connectionLogCount)),
      "num",
    ] as [string, string, string]] : []),
  ] : [];

  return (
    <div>
      <PageHeader title={t.overview.title} desc={t.overview.desc} style={{ marginBottom: "18px" }}>
        <SwitchRow checked={autoRefresh} onChange={setAutoRefresh} label={t.common.autoRefresh5s} muted />
        <button type="button" className="btn btn-secondary btn-sm" onClick={() => void load(false)}>
          <IconRefresh />
          <span>{t.common.refresh}</span>
        </button>
      </PageHeader>

      {error ? <div className="alert alert-danger" style={{ marginBottom: "16px" }}>{error}</div> : null}

      {loading && !data ? (
        <div className="card"><div className="empty-state">{t.common.loading}</div></div>
      ) : data ? (
        <div className="form-stack" style={{ gap: "18px" }}>
          <div className="kpi-grid kpi-grid-6">
            {kpis.map((k, idx) => (
              <div key={idx} className="kpi-card kpi-card-link" role="button" tabIndex={0} onClick={() => navigate(k.to)} onKeyDown={kpiKeyHandler(k.to)}>
                <div className="kpi-card-top">
                  <div className="kpi-label">{k.label}</div>
                  <span className="kpi-icon-pill" aria-hidden="true">{k.icon}</span>
                </div>
                <div className="kpi-value num">{k.val}</div>
                <div className={k.subNum ? "kpi-sub num" : "kpi-sub"}>{k.sub}</div>
              </div>
            ))}
          </div>

          <div className="overview-grid-primary">
            <BandwidthChart points={data.bandwidthHistory} currentBps={data.bandwidthCurrentBps} title={t.overview.bandwidthTitle} currentLabel={t.overview.bandwidthCurrent} peakLabel={t.overview.bandwidthPeak} avgLabel={t.overview.bandwidthAvg} emptyLabel={t.common.empty} locale={locale} />
            <ConnectionTrendChart stats={data.connectionStats} locale={locale} t={t.overview} />
          </div>

          <div className="overview-grid-triple">
            <CompositionDonutChart relayTotalBytes={data.relayTotalBytes} relayedFileBytes={data.relayedFileBytes} activeSessionCount={data.activeSessionCount} sessionBreakdown={data.sessionBreakdown} connectionStats={data.connectionStats} t={t.overview} />
            <OsDistributionChart items={data.osDistribution} t={t.overview} />
            <NodeLoadChart nodes={data.nodeLoads} navigate={(to) => navigate(to)} t={t.overview} common={t.common} />
          </div>

          <PlanDistributionChart items={data.planDistribution} navigate={(to) => navigate(to)} t={t.overview} />

          <div className="overview-grid-bottom">
            <RecentConnectionsCard logs={data.recentConnections} locale={locale} navigate={(to) => navigate(to)} t={t.overview} />
            <div className="card">
              <div className="card-header">
                <h2 className="card-title">{t.overview.serverInfoTitle}</h2>
                <div style={{ display: "flex", gap: "6px", alignItems: "center" }}>
                  <span className="badge badge-teal mono">{serverMode}</span>
                  <span className="badge badge-accent mono">v{health.version}</span>
                </div>
              </div>
              <div className="kv-list">
                {serverRows.map(([k, v, cls]) => (
                  <div key={k} className="kv-row">
                    <span className="kv-key">{k}</span>
                    <span className={cls ? `kv-val ${cls}` : "kv-val"}>{v}</span>
                  </div>
                ))}
              </div>
              <div style={{ marginTop: "14px" }}>
                <div className="field-label" style={{ marginBottom: "6px" }}>{t.overview.certFingerprint}</div>
                <CopyBox text={data.certFingerprint} label={t.common.copy} />
              </div>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
