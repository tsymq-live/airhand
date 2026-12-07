import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, isAbortError } from "../lib/api";
import { copyText, formatBitrateBps, formatBytes, formatControlCode, formatUptime } from "../lib/format";
import { apiErrorMessage, useI18n } from "../lib/i18n";
import type {
  ActiveSessionSnapshot,
  LatencyStage,
  QuicLinkStats,
  SessionDebugResponse,
} from "../lib/types";
import { Drawer } from "./Drawer";
import { IconCopy, IconDownload, IconRefresh } from "./Icons";
import { useToast } from "./Toast";

const STAGE_COLORS = [
  "#0ea5e9", // host_capture - sky
  "#6366f1", // host_encode - indigo
  "#f59e0b", // host_pacing_queue - amber
  "#10b981", // network_one_way - emerald
  "#ec4899", // ctrl_reorder - pink
  "#8b5cf6", // ctrl_decode - violet
  "#ef4444", // ctrl_av_sync - red
  "#14b8a6", // ctrl_render - teal
];

function stageColor(index: number): string {
  return STAGE_COLORS[index % STAGE_COLORS.length];
}

function fmtMs(v: number | null | undefined, digits = 1): string {
  if (v == null || !Number.isFinite(v)) return "—";
  return `${v.toFixed(digits)} ms`;
}

function fmtPct(v: number | null | undefined, digits = 2): string {
  if (v == null || !Number.isFinite(v)) return "—";
  return `${v.toFixed(digits)}%`;
}

function fmtNum(v: number | null | undefined, digits = 1): string {
  if (v == null || !Number.isFinite(v)) return "—";
  return v.toFixed(digits);
}

function downloadBlob(filename: string, content: string, mime: string) {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  try {
    document.body.appendChild(a);
    a.click();
  } finally {
    document.body.removeChild(a);
    window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
  }
}

interface QuicLegRow {
  label: string;
  stats: QuicLinkStats;
}

export function SessionDebugDrawer({
  session,
  onClose,
}: {
  session: ActiveSessionSnapshot | null;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const { toast } = useToast();
  const tRef = useRef(t);
  tRef.current = t;
  const d = t.sessions.diag;

  const [data, setData] = useState<SessionDebugResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(false);
  const [copiedAi, setCopiedAi] = useState(false);

  const reqSeqRef = useRef(0);
  const inFlightRef = useRef(false);
  const abortRef = useRef<AbortController | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  const runProbe = useCallback(async (sessionId: string, silent = false) => {
    if (silent && inFlightRef.current) return;
    if (!silent) abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    const seq = ++reqSeqRef.current;
    inFlightRef.current = true;
    if (!silent) setLoading(true);
    try {
      const res = await api.adminSessionDebug(sessionId, ac.signal);
      if (reqSeqRef.current !== seq) return;
      setData(res);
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
    setCopiedAi(false);
    if (!session) {
      reqSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
      inFlightRef.current = false;
      setData(null);
      setError(null);
      setLoading(false);
      setAutoRefresh(false);
      return;
    }
    setData(null);
    setError(null);
    void runProbe(session.sessionId, false);
    return () => {
      reqSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
      inFlightRef.current = false;
    };
  }, [session?.sessionId, runProbe]);

  useEffect(() => {
    if (!session || !autoRefresh) return;
    const id = window.setInterval(() => {
      void runProbe(session.sessionId, true);
    }, 3000);
    return () => window.clearInterval(id);
  }, [session?.sessionId, autoRefresh, runProbe]);

  useEffect(() => {
    return () => {
      reqSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
      inFlightRef.current = false;
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const handleCopyAi = async () => {
    if (!data?.aiReport) return;
    const ok = await copyText(data.aiReport);
    toast(ok ? d.copiedAiToast : t.common.copyFailed, ok ? "good" : "danger");
    if (ok) {
      setCopiedAi(true);
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => setCopiedAi(false), 2000);
    }
  };

  const handleDownloadMd = () => {
    if (!data) return;
    downloadBlob(
      `airhand-latency-debug-${data.session.sessionId}-${data.collectedAt}.md`,
      data.aiReport,
      "text/markdown;charset=utf-8",
    );
  };

  const handleDownloadJson = () => {
    if (!data) return;
    downloadBlob(
      `airhand-latency-debug-${data.session.sessionId}-${data.collectedAt}.json`,
      JSON.stringify(data, null, 2),
      "application/json;charset=utf-8",
    );
  };

  const quicLegs = useMemo<QuicLegRow[]>(() => {
    if (!data) return [];
    const rows: QuicLegRow[] = [
      { label: d.legCenterHost, stats: data.centerSignaling.hostQuic },
      { label: d.legCenterCtrl, stats: data.centerSignaling.controllerQuic },
    ];
    if (data.relay?.isEdge) {
      if (data.relay.hostQuic) rows.push({ label: d.legRelayHost, stats: data.relay.hostQuic });
      if (data.relay.ctrlQuic) rows.push({ label: d.legRelayCtrl, stats: data.relay.ctrlQuic });
    }
    if (data.host?.relayQuic) rows.push({ label: d.legHostRelay, stats: data.host.relayQuic });
    if (data.host?.direct.directQuic) rows.push({ label: d.legHostDirect, stats: data.host.direct.directQuic });
    if (data.host?.direct.altDirectQuic) rows.push({ label: `${d.legHostDirect} (Alt)`, stats: data.host.direct.altDirectQuic });
    if (data.controller?.relayQuic) rows.push({ label: d.legCtrlRelay, stats: data.controller.relayQuic });
    if (data.controller?.directQuic) rows.push({ label: d.legCtrlDirect, stats: data.controller.directQuic });
    if (data.controller?.altDirectQuic) rows.push({ label: `${d.legCtrlDirect} (Alt)`, stats: data.controller.altDirectQuic });
    return rows;
  }, [data, d]);

  const networkHeadline = useMemo(() => {
    if (!data) return { rtt: "—", loss: "—", worstRtt: null as number | null, maxLoss: 0 };
    let worstRtt = 0;
    let maxLoss = 0;
    for (const row of quicLegs) {
      if (Number.isFinite(row.stats.rttMs) && row.stats.rttMs > worstRtt) worstRtt = row.stats.rttMs;
      if (Number.isFinite(row.stats.lossPct) && row.stats.lossPct > maxLoss) maxLoss = row.stats.lossPct;
    }
    if (data.controller?.appRttMs != null) {
      return {
        rtt: fmtMs(data.controller.appRttMs),
        loss: fmtPct(maxLoss),
        worstRtt,
        maxLoss,
      };
    }
    return {
      rtt: data.breakdown.networkOneWayMs != null ? fmtMs(data.breakdown.networkOneWayMs * 2) : fmtMs(worstRtt),
      loss: fmtPct(maxLoss),
      worstRtt,
      maxLoss,
    };
  }, [data, quicLegs]);

  const bottleneckInfo = useMemo(() => {
    if (!data) return { label: "—", detail: "" };
    const id = data.breakdown.bottleneckStage;
    if (!id) return { label: "—", detail: "" };
    const stage = data.breakdown.stages.find((s) => s.id === id);
    return {
      label: stage ? stage.label : id,
      detail: stage ? `${fmtMs(stage.avgMs)} (${stage.sharePct.toFixed(1)}%)` : "",
    };
  }, [data]);

  const activeStages = useMemo<Array<LatencyStage & { color: string }>>(() => {
    if (!data) return [];
    return data.breakdown.stages
      .filter((s) => (s.avgMs ?? 0) > 0 && s.sharePct > 0)
      .map((s) => {
        const idx = data.breakdown.stages.findIndex((all) => all.id === s.id);
        return { ...s, color: stageColor(idx >= 0 ? idx : 0) };
      });
  }, [data]);

  const maxStageAvg = useMemo(() => {
    if (!data) return 1;
    let max = 0;
    for (const s of data.breakdown.stages) {
      if (s.avgMs != null && s.avgMs > max) max = s.avgMs;
    }
    return max > 0 ? max : 1;
  }, [data]);

  const subtitle = session
    ? `${session.sessionId} · ${session.hostName || "Host"} (${formatControlCode(session.hostCode)}) → ${session.controllerName || "Controller"}`
    : undefined;

  const isDirectEffective = data?.endpoints.effectiveMediaPath === "direct";

  return (
    <Drawer
      open={session !== null}
      onClose={onClose}
      wide
      title={d.title}
      subtitle={subtitle}
      headerActions={
        session ? (
          <>
            <button
              type="button"
              className={`btn btn-sm ${autoRefresh ? "btn-primary" : "btn-secondary"}`}
              onClick={() => setAutoRefresh((v) => !v)}
              title={d.autoRefresh}
            >
              <span>{autoRefresh ? d.autoRefreshOn : d.autoRefresh}</span>
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={loading}
              onClick={() => void runProbe(session.sessionId, false)}
            >
              <IconRefresh />
              <span>{loading ? d.probing : d.refreshBtn}</span>
            </button>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={!data?.aiReport}
              onClick={() => void handleCopyAi()}
            >
              <IconCopy />
              <span>{copiedAi ? t.common.copied : d.copyAiBtn}</span>
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={!data}
              onClick={handleDownloadMd}
              title={d.downloadMd}
            >
              <IconDownload />
              <span>.md</span>
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={!data}
              onClick={handleDownloadJson}
              title={d.downloadJson}
            >
              <IconDownload />
              <span>.json</span>
            </button>
          </>
        ) : undefined
      }
    >
      {loading && !data ? (
        <div className="empty-state">
          <div style={{ fontWeight: 600 }}>{d.probingHint}</div>
          <div className="small muted">{d.probingSub}</div>
        </div>
      ) : null}

      {error ? (
        <div className="alert alert-danger" style={{ justifyContent: "space-between", alignItems: "center" }}>
          <span>{error}</span>
          {session ? (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => void runProbe(session.sessionId, false)}
            >
              {d.refreshBtn}
            </button>
          ) : null}
        </div>
      ) : null}

      {data ? (
        <>
          {/* Source Probe Status & Collection Meta */}
          <div className="diag-status-bar">
            <span className="badge badge-good">{d.sourceCenter}: OK ({data.collectionMs} ms)</span>
            {data.relay ? (
              <span className="badge badge-good">
                {d.sourceRelay} ({data.relay.nodeName || data.relay.nodeId}): OK
              </span>
            ) : data.relayError ? (
              <span className="badge badge-danger">
                {d.sourceRelay}: {data.relayError}
              </span>
            ) : (
              <span className="badge badge-neutral">
                {d.sourceRelay}: {data.session.routedToEdge ? d.unavailable : d.centerRelayMode}
              </span>
            )}
            {data.host ? (
              <span className="badge badge-good">
                {d.sourceHost}: OK {data.hostProbeMs != null ? `(${data.hostProbeMs} ms)` : ""}
              </span>
            ) : (
              <span className="badge badge-warn">
                {d.sourceHost}: {data.hostError ?? d.unavailable}
              </span>
            )}
            {data.controller ? (
              <span className="badge badge-good">
                {d.sourceController}: OK {data.controllerProbeMs != null ? `(${data.controllerProbeMs} ms)` : ""}
              </span>
            ) : (
              <span className="badge badge-warn">
                {d.sourceController}: {data.controllerError ?? d.unavailable}
              </span>
            )}
            {data.session.guestThrottled ? (
              <span className="badge badge-warn">
                {t.sessions.badgeGuestThrottled}
                {data.session.throttleKbps ? ` (${data.session.throttleKbps} kbps)` : ""}
              </span>
            ) : null}
            <span className="small muted mono" style={{ marginLeft: "auto" }}>
              {data.collectedAtIso} · {formatUptime(data.session.durationSecs)} · {formatBitrateBps(data.session.currentBps)}
            </span>
          </div>

          {/* 4-Up KPI Summary */}
          <div className="diag-kpi-grid">
            <div className="diag-kpi-card">
              <div className="diag-kpi-label">{d.kpiE2e}</div>
              <div className="diag-kpi-val num">{fmtMs(data.breakdown.estimatedTotalMs)}</div>
              <div className="diag-kpi-sub mono">
                {data.controller?.appRttMs != null
                  ? `App RTT ${fmtMs(data.controller.appRttMs)} / Jitter ${fmtMs(data.controller.appJitterMs)}`
                  : `${d.networkOneWay}: ${fmtMs(data.breakdown.networkOneWayMs)}`}
              </div>
            </div>

            <div className="diag-kpi-card">
              <div className="diag-kpi-label">{d.kpiPath}</div>
              <div className="diag-kpi-val">
                <span className={`badge ${isDirectEffective ? "badge-teal" : "badge-accent"}`}>
                  {data.endpoints.effectiveMediaPath}
                </span>
                <span className="small muted" style={{ marginLeft: "8px", fontWeight: 500 }}>
                  ({data.session.pathMode})
                </span>
              </div>
              <div className="diag-kpi-sub">
                {data.endpoints.relayNodeName || t.nodes.centerNode}
                {data.endpoints.relayRegion ? ` · ${data.endpoints.relayRegion}` : ""}
                {data.breakdown.directVsRelayDiffMs != null
                  ? ` · ${d.directVsRelay}: ${data.breakdown.directVsRelayDiffMs > 0 ? "+" : ""}${data.breakdown.directVsRelayDiffMs.toFixed(1)} ms`
                  : ""}
              </div>
            </div>

            <div className="diag-kpi-card">
              <div className="diag-kpi-label">{d.kpiNet}</div>
              <div className="diag-kpi-val num">{networkHeadline.rtt}</div>
              <div className="diag-kpi-sub mono">
                {d.maxLoss}: {networkHeadline.loss} · {d.networkOneWay}: {fmtMs(data.breakdown.networkOneWayMs)}
              </div>
            </div>

            <div className="diag-kpi-card">
              <div className="diag-kpi-label">{d.kpiBottleneck}</div>
              <div className="diag-kpi-val" style={{ fontSize: "15px" }}>{bottleneckInfo.label}</div>
              <div className="diag-kpi-sub mono">{bottleneckInfo.detail || d.noBottleneck}</div>
            </div>
          </div>

          {/* Automated Findings */}
          {data.findings.length > 0 ? (
            <div className="diag-section">
              <div className="diag-section-head">
                <h3 className="diag-section-title">{d.findingsTitle}</h3>
                <span className="small muted">{data.findings.length}</span>
              </div>
              <div className="diag-findings">
                {data.findings.map((f, idx) => (
                  <div key={`${f.code}-${idx}`} className={`diag-finding diag-finding-${f.severity}`}>
                    <div className="diag-finding-head">
                      <span
                        className={`badge ${
                          f.severity === "critical"
                            ? "badge-danger"
                            : f.severity === "warning"
                              ? "badge-warn"
                              : "badge-info"
                        }`}
                      >
                        {f.severity.toUpperCase()}
                      </span>
                      <span className="mono small muted">[{f.code}]</span>
                      <span style={{ fontWeight: 650 }}>{f.title}</span>
                    </div>
                    <div className="diag-finding-detail">{f.detail}</div>
                    {f.suggestion ? (
                      <div className="diag-finding-sug">
                        <strong>{d.suggestion}:</strong> {f.suggestion}
                      </div>
                    ) : null}
                  </div>
                ))}
              </div>
            </div>
          ) : null}

          {/* Visual Network Topology & Full IP Path */}
          <div className="diag-section">
            <div className="diag-section-head">
              <h3 className="diag-section-title">{d.topologyTitle}</h3>
              <span className="small muted">{d.topologySub}</span>
            </div>
            <div className="diag-topology">
              {/* Host Card */}
              <div className="diag-node-card">
                <div className="diag-node-head">
                  <span className="badge badge-info">{d.hostSide}</span>
                  <span className="mono small muted">{formatControlCode(data.session.hostCode)}</span>
                </div>
                <div className="diag-node-title">
                  {data.session.hostName || "—"}
                  {data.host?.os || data.session.hostOs ? (
                    <span className="small muted"> ({data.host?.os || data.session.hostOs})</span>
                  ) : null}
                </div>
                <dl className="diag-ip-list">
                  <div>
                    <dt>{d.publicIp}</dt>
                    <dd className="mono">{data.endpoints.hostPublicIp || "—"}</dd>
                  </div>
                  <div>
                    <dt>{d.signalingAddr}</dt>
                    <dd className="mono">
                      {data.endpoints.hostSignalingRemote || "—"}
                      {data.endpoints.hostSignalingLocal ? ` -> ${data.endpoints.hostSignalingLocal}` : ""}
                    </dd>
                  </div>
                  <div>
                    <dt>{d.observedNatAddr}</dt>
                    <dd className="mono">{data.endpoints.hostObservedAddr || "—"}</dd>
                  </div>
                  <div>
                    <dt>{d.natAndMethod}</dt>
                    <dd className="mono">
                      {data.endpoints.hostNatType || data.host?.direct.natType || "—"}
                      {(data.endpoints.hostDirectMethod || data.host?.direct.directMethod)
                        ? ` · ${data.endpoints.hostDirectMethod || data.host?.direct.directMethod}`
                        : ""}
                      {(data.endpoints.hostPortMappedAddr || data.host?.direct.portMappedAddr)
                        ? ` · ${d.portMapped}=${data.endpoints.hostPortMappedAddr || data.host?.direct.portMappedAddr}`
                        : ""}
                    </dd>
                  </div>
                  <div>
                    <dt>{d.directPeerAddr}</dt>
                    <dd className="mono">{data.endpoints.hostDirectPeerAddr || "—"}</dd>
                  </div>
                  <div>
                    <dt>{d.localCandidates}</dt>
                    <dd className="mono diag-wrap-list">
                      {data.endpoints.hostLocalCandidates.length
                        ? data.endpoints.hostLocalCandidates.join(", ")
                        : "—"}
                    </dd>
                  </div>
                  <div>
                    <dt>SOCKS5 / AWDL</dt>
                    <dd className="mono">
                      {data.endpoints.hostSocks5Proxy == null
                        ? "—"
                        : data.endpoints.hostSocks5Proxy
                          ? d.proxyYes
                          : d.proxyNo}
                      {data.host?.awdlActive != null ? ` · AWDL=${data.host.awdlActive ? "ON" : "off"}` : ""}
                      {data.host?.signalingPathKind ? ` · sig=${data.host.signalingPathKind}` : ""}
                      {data.host?.tunDetected
                        ? ` · TUN=${data.host.tunIface || "yes"} (${data.host.tunBypassStatus || "active"}${data.host.physicalUplink ? ` -> ${data.host.physicalUplink}` : ""})`
                        : ""}
                    </dd>
                  </div>
                </dl>
              </div>

              {/* Center Paths Column */}
              <div className="diag-lanes-col">
                {/* Direct P2P Lane */}
                <div className={`diag-lane-card ${isDirectEffective ? "diag-lane-active" : ""}`}>
                  <div className="diag-lane-head">
                    <span className="diag-lane-title">{d.directLane}</span>
                    {isDirectEffective ? (
                      <span className="badge badge-teal">{d.activeBadge}</span>
                    ) : (
                      <span className="badge badge-neutral">
                        {data.host?.direct.enabled ? data.host.direct.state : d.inactiveBadge}
                      </span>
                    )}
                  </div>
                  <div className="diag-lane-metrics mono">
                    <span>
                      Direct RTT:{" "}
                      <strong>
                        {fmtMs(
                          data.host?.direct.directQuic?.rttMs ??
                            data.controller?.directQuic?.rttMs ??
                            data.host?.direct.selectorDirectRttMs,
                        )}
                      </strong>
                    </span>
                    <span>
                      Loss:{" "}
                      <strong>
                        {fmtPct(
                          data.host?.direct.directQuic?.lossPct ??
                            data.controller?.directQuic?.lossPct,
                        )}
                      </strong>
                    </span>
                  </div>
                  <div className="diag-lane-addrs mono small muted">
                    <div>
                      {d.hostSide} → {data.endpoints.hostDirectPeerAddr || "—"}
                      {data.host?.direct.activeDirectKind ? ` [${data.host.direct.activeDirectKind}]` : ""}
                    </div>
                    <div>
                      {d.ctrlSide} → {data.endpoints.controllerDirectPeerAddr || "—"}
                      {data.controller?.activeDirectKind ? ` [${data.controller.activeDirectKind}]` : ""}
                    </div>
                    {(data.host?.direct.altDirectPeerAddr || data.controller?.altDirectPeerAddr) ? (
                      <div>
                        Alt Standby: {data.host?.direct.altDirectPeerAddr || data.controller?.altDirectPeerAddr}
                        {` [${data.host?.direct.altDirectKind || data.controller?.altDirectKind || "standby"}]`}
                        {data.host?.direct.altDirectQuic ? ` · ${fmtMs(data.host.direct.altDirectQuic.rttMs)}` : ""}
                      </div>
                    ) : null}
                    {data.host ? (
                      <div>
                        round={data.host.direct.round}, fail={data.host.direct.failures}, selDirect=
                        {fmtMs(data.host.direct.selectorDirectRttMs)}, selRelay=
                        {fmtMs(data.host.direct.selectorRelayRttMs)}
                        {data.host.direct.directMethod ? `, method=${data.host.direct.directMethod}` : ""}
                        {data.host.direct.prflxDiscovered ? `, prflx=${data.host.direct.prflxDiscovered}` : ""}
                      </div>
                    ) : null}
                  </div>
                </div>

                {/* Relay Lane */}
                <div className={`diag-lane-card ${!isDirectEffective ? "diag-lane-active" : ""}`}>
                  <div className="diag-lane-head">
                    <span className="diag-lane-title">
                      {d.relayLane}: {data.endpoints.relayNodeName || t.nodes.centerNode}
                    </span>
                    {!isDirectEffective ? (
                      <span className="badge badge-accent">{d.activeBadge}</span>
                    ) : (
                      <span className="badge badge-neutral">{d.standbyBadge}</span>
                    )}
                  </div>
                  <div className="diag-lane-addrs mono small">
                    <div>
                      {d.relayPublicIp}: <strong>{data.endpoints.relayPublicAddr || "—"}</strong>
                      {data.endpoints.relayRegion ? ` (${data.endpoints.relayRegion})` : ""}
                    </div>
                    <div className="muted">
                      {d.hostLegAddr}: {data.endpoints.relayHostAddr || "—"}
                    </div>
                    <div className="muted">
                      {d.ctrlLegAddr}: {data.endpoints.relayCtrlAddr || "—"}
                    </div>
                  </div>
                  <div className="diag-lane-metrics mono">
                    <span>
                      H↔R:{" "}
                      <strong>
                        {fmtMs(data.relay?.hostQuic?.rttMs ?? data.host?.relayQuic?.rttMs)}
                      </strong>{" "}
                      ({fmtPct(data.relay?.hostQuic?.lossPct ?? data.host?.relayQuic?.lossPct)})
                    </span>
                    <span>
                      C↔R:{" "}
                      <strong>
                        {fmtMs(data.relay?.ctrlQuic?.rttMs ?? data.controller?.relayQuic?.rttMs)}
                      </strong>{" "}
                      ({fmtPct(data.relay?.ctrlQuic?.lossPct ?? data.controller?.relayQuic?.lossPct)})
                    </span>
                  </div>
                </div>
              </div>

              {/* Controller Card */}
              <div className="diag-node-card">
                <div className="diag-node-head">
                  <span className="badge badge-accent">{d.ctrlSide}</span>
                  <span className="mono small muted">{data.controller?.frontend?.frontendKind || data.controller?.os || "—"}</span>
                </div>
                <div className="diag-node-title">
                  {data.session.controllerName || "—"}
                  {data.session.controllerUsername ? (
                    <span className="mono small muted"> (@{data.session.controllerUsername})</span>
                  ) : null}
                </div>
                <dl className="diag-ip-list">
                  <div>
                    <dt>{d.publicIp}</dt>
                    <dd className="mono">{data.endpoints.controllerPublicIp || "—"}</dd>
                  </div>
                  <div>
                    <dt>{d.signalingAddr}</dt>
                    <dd className="mono">
                      {data.endpoints.controllerSignalingRemote || "—"}
                      {data.endpoints.controllerSignalingLocal
                        ? ` -> ${data.endpoints.controllerSignalingLocal}`
                        : ""}
                    </dd>
                  </div>
                  <div>
                    <dt>{d.observedNatAddr}</dt>
                    <dd className="mono">{data.endpoints.controllerObservedAddr || "—"}</dd>
                  </div>
                  <div>
                    <dt>{d.natAndMethod}</dt>
                    <dd className="mono">
                      {data.endpoints.controllerNatType || data.controller?.natType || "—"}
                      {(data.endpoints.controllerDirectMethod || data.controller?.directMethod)
                        ? ` · ${data.endpoints.controllerDirectMethod || data.controller?.directMethod}`
                        : ""}
                      {(data.endpoints.controllerPortMappedAddr || data.controller?.portMappedAddr)
                        ? ` · ${d.portMapped}=${data.endpoints.controllerPortMappedAddr || data.controller?.portMappedAddr}`
                        : ""}
                    </dd>
                  </div>
                  <div>
                    <dt>{d.directPeerAddr}</dt>
                    <dd className="mono">{data.endpoints.controllerDirectPeerAddr || "—"}</dd>
                  </div>
                  <div>
                    <dt>{d.localCandidates}</dt>
                    <dd className="mono diag-wrap-list">
                      {data.endpoints.controllerLocalCandidates.length
                        ? data.endpoints.controllerLocalCandidates.join(", ")
                        : "—"}
                    </dd>
                  </div>
                  <div>
                    <dt>SOCKS5 / App</dt>
                    <dd className="mono">
                      {data.endpoints.controllerSocks5Proxy == null
                        ? "—"
                        : data.endpoints.controllerSocks5Proxy
                          ? d.proxyYes
                          : d.proxyNo}
                      {data.controller
                        ? ` · ${fmtNum(data.controller.fps, 1)} fps / ${Math.round(data.controller.kbps)} kbps`
                        : ""}
                      {data.controller?.signalingPathKind ? ` · sig=${data.controller.signalingPathKind}` : ""}
                      {data.controller?.tunDetected
                        ? ` · TUN=${data.controller.tunIface || "yes"} (${data.controller.tunBypassStatus || "active"}${data.controller.physicalUplink ? ` -> ${data.controller.physicalUplink}` : ""})`
                        : ""}
                    </dd>
                  </div>
                </dl>
              </div>
            </div>
          </div>

          {/* E2E Latency Waterfall */}
          <div className="diag-section">
            <div className="diag-section-head">
              <h3 className="diag-section-title">{d.waterfallTitle}</h3>
              <span className="small muted mono">
                {d.kpiE2e}: {fmtMs(data.breakdown.estimatedTotalMs)} · {d.networkOneWay}:{" "}
                {fmtMs(data.breakdown.networkOneWayMs)}
              </span>
            </div>

            {activeStages.length > 0 ? (
              <div className="diag-stacked-wrap">
                <div className="diag-stacked-bar" role="img" aria-label={d.waterfallTitle}>
                  {activeStages.map((s) => (
                    <div
                      key={s.id}
                      className="diag-stacked-seg"
                      style={{
                        width: `${Math.max(s.sharePct, 1.5)}%`,
                        backgroundColor: s.color,
                      }}
                      title={`${s.label}: ${fmtMs(s.avgMs)} (${s.sharePct.toFixed(1)}%)`}
                    />
                  ))}
                </div>
                <div className="diag-legend">
                  {activeStages.map((s) => (
                    <div key={s.id} className="diag-legend-item">
                      <span className="diag-legend-dot" style={{ backgroundColor: s.color }} />
                      <span>{s.label}</span>
                      <span className="mono muted">
                        {fmtMs(s.avgMs)} ({s.sharePct.toFixed(0)}%)
                      </span>
                    </div>
                  ))}
                </div>
              </div>
            ) : null}

            <div className="diag-stage-rows">
              {data.breakdown.stages.map((stage, idx) => {
                const color = stageColor(idx);
                const widthPct =
                  stage.avgMs != null && stage.avgMs > 0
                    ? Math.max(2, Math.min(100, (stage.avgMs / maxStageAvg) * 100))
                    : 0;
                const isBottleneck = data.breakdown.bottleneckStage === stage.id;
                return (
                  <div key={stage.id} className={`diag-stage-row ${isBottleneck ? "diag-stage-hot" : ""}`}>
                    <div className="diag-stage-meta">
                      <div className="diag-stage-name">
                        <span className="diag-legend-dot" style={{ backgroundColor: color }} />
                        <span>{stage.label}</span>
                        {isBottleneck ? (
                          <span className="badge badge-warn">{d.bottleneckBadge}</span>
                        ) : null}
                      </div>
                      <div className="diag-stage-detail small muted">{stage.detail}</div>
                    </div>
                    <div className="diag-stage-bar-wrap">
                      <div className="diag-stage-track">
                        <div
                          className="diag-stage-fill"
                          style={{ width: `${widthPct}%`, backgroundColor: color }}
                        />
                      </div>
                    </div>
                    <div className="diag-stage-nums mono num">
                      <div style={{ fontWeight: 650 }}>{fmtMs(stage.avgMs)}</div>
                      <div className="small muted">
                        {stage.maxMs != null ? `max ${fmtMs(stage.maxMs)} · ` : ""}
                        {stage.sharePct.toFixed(1)}%
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          </div>

          {/* All QUIC Transport Legs */}
          <div className="diag-section">
            <div className="diag-section-head">
              <h3 className="diag-section-title">{d.quicTableTitle}</h3>
              <span className="small muted mono">
                Center Streams (H/C frame={data.centerSignaling.hostOpenFrameStreams}/
                {data.centerSignaling.ctrlOpenFrameStreams}, file=
                {data.centerSignaling.hostOpenFileStreams}/{data.centerSignaling.ctrlOpenFileStreams})
              </span>
            </div>
            <div className="table-wrap">
              <table>
                <thead>
                  <tr>
                    <th>{d.colLeg}</th>
                    <th>{d.colLocalRemote}</th>
                    <th>RTT / MinRTT</th>
                    <th>{d.colLoss}</th>
                    <th>CWND / MTU</th>
                    <th>{d.colCongBlocked}</th>
                    <th>UDP TX / RX</th>
                  </tr>
                </thead>
                <tbody>
                  {quicLegs.map((row) => (
                    <tr key={row.label}>
                      <td style={{ fontWeight: 600 }}>{row.label}</td>
                      <td className="mono small">
                        <div>{row.stats.localAddr ?? "—"}</div>
                        <div className="muted">→ {row.stats.remoteAddr ?? "—"}</div>
                      </td>
                      <td className="mono num">
                        <div>{fmtMs(row.stats.rttMs)}</div>
                        <div className="small muted">min {fmtMs(row.stats.minRttMs)}</div>
                      </td>
                      <td className="mono num">
                        <span
                          className={
                            row.stats.lossPct >= 3
                              ? "badge badge-danger"
                              : row.stats.lossPct >= 0.5
                                ? "badge badge-warn"
                                : ""
                          }
                        >
                          {fmtPct(row.stats.lossPct)}
                        </span>
                        <div className="small muted">
                          {row.stats.lostPackets}/{row.stats.sentPackets}
                        </div>
                      </td>
                      <td className="mono num small">
                        <div>{formatBytes(row.stats.cwndBytes)}</div>
                        <div className="muted">MTU {row.stats.currentMtu}</div>
                      </td>
                      <td className="mono num small">
                        <div>
                          cong={row.stats.congestionEvents}, bh={row.stats.blackHolesDetected}
                        </div>
                        <div className="muted">
                          blk={row.stats.dataBlocked}/{row.stats.streamDataBlocked}/
                          {row.stats.streamsBlockedUni}
                        </div>
                      </td>
                      <td className="mono num small">
                        <div>TX {formatBytes(row.stats.udpTxBytes)}</div>
                        <div className="muted">RX {formatBytes(row.stats.udpRxBytes)}</div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>

          {/* Host Video Streams */}
          {data.host && data.host.streams.length > 0 ? (
            <div className="diag-section">
              <div className="diag-section-head">
                <h3 className="diag-section-title">{d.hostStreamsTitle}</h3>
                <span className="small muted mono">
                  {data.host.platform} · v{data.host.version} · up {formatUptime(data.host.uptimeSecs)}
                </span>
              </div>
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>Stream / Codec</th>
                      <th>Res & FPS</th>
                      <th>Bitrate / Cap</th>
                      <th>SRTT / Queue</th>
                      <th>Cap / Enc / Flow / Send</th>
                      <th>Inflight / State</th>
                    </tr>
                  </thead>
                  <tbody>
                    {data.host.streams.map((s) => (
                      <tr key={s.stream}>
                        <td className="mono small">
                          <div style={{ fontWeight: 650 }}>
                            #{s.stream} (disp {s.display})
                          </div>
                          <div className="muted">
                            {s.encoderName || s.codec || "—"}{" "}
                            {s.hardware === true ? "[HW]" : s.hardware === false ? "[SW]" : ""}
                          </div>
                        </td>
                        <td className="mono num small">
                          <div>{s.width}×{s.height}</div>
                          <div className="muted">{fmtNum(s.encodedFps, 1)}/{s.targetFps} fps</div>
                        </td>
                        <td className="mono num small">
                          <div>{s.appliedBitrateKbps} / {s.targetBitrateKbps} kbps</div>
                          <div className="muted">
                            cap {s.estimatedCapacityKbps != null ? `${Math.round(s.estimatedCapacityKbps)} kbps` : "—"}
                          </div>
                        </td>
                        <td className="mono num small">
                          <div>{fmtMs(s.srttMs)} (min {fmtMs(s.minRttMs)})</div>
                          <div className="muted">q {fmtMs(s.queueDelayMs)}</div>
                        </td>
                        <td className="mono num small">
                          <div>
                            cap={fmtMs(s.captureWaitMs)} · enc={fmtMs(s.encodeMs)}
                          </div>
                          <div className="muted">
                            flow={fmtMs(s.flowWaitMs)} · send={fmtMs(s.sendQueueMs)}
                          </div>
                        </td>
                        <td className="mono num small">
                          <div>
                            {s.inflightFrames}f / {formatBytes(s.inflightBytes)} (win {formatBytes(s.windowBytes)})
                          </div>
                          <div className="muted">
                            loss={fmtPct(s.lossEstimatePct)}
                            {s.ackStalled ? " · ACK_STALL" : ""}
                            {s.recovering ? " · RECOVERING" : ""}
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          ) : null}

          {/* Controller Streams & Frontend Telemetry */}
          {data.controller ? (
            <div className="diag-section">
              <div className="diag-section-head">
                <h3 className="diag-section-title">{d.ctrlPipelineTitle}</h3>
                <span className="small muted mono">
                  v{data.controller.version} · {data.controller.width}×{data.controller.height} ·{" "}
                  {fmtNum(data.controller.fps, 1)} fps · {Math.round(data.controller.kbps)} kbps · stall{" "}
                  {fmtPct(data.controller.stallPct)}
                </span>
              </div>

              {data.controller.streams.length > 0 ? (
                <div className="table-wrap" style={{ marginBottom: "12px" }}>
                  <table>
                    <thead>
                      <tr>
                        <th>Stream</th>
                        <th>Delivered / Held</th>
                        <th>Reorder Wait (Avg / Max)</th>
                        <th>Lost / KF Req / Skip / Stall</th>
                      </tr>
                    </thead>
                    <tbody>
                      {data.controller.streams.map((s) => (
                        <tr key={s.stream}>
                          <td className="mono">#{s.stream}</td>
                          <td className="mono num small">
                            {s.deliveredFrames} delivered · {s.heldFrames} held ({formatBytes(s.heldBytes)})
                          </td>
                          <td className="mono num small">
                            {fmtMs(s.reorderWaitAvgMs)} / max {fmtMs(s.reorderWaitMaxMs)}
                          </td>
                          <td className="mono num small">
                            lost={s.lostReports}, kf={s.keyframeRequests}, skip={s.skippedFrames}, stall={s.stalledFrames}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              ) : null}

              {data.controller.frontend ? (
                <div className="drawer-kv-grid">
                  <div className="drawer-kv-item">
                    <div className="drawer-kv-label">{d.feKind}</div>
                    <div className="drawer-kv-value mono">{data.controller.frontend.frontendKind ?? "—"}</div>
                  </div>
                  <div className="drawer-kv-item">
                    <div className="drawer-kv-label">{d.feDecode}</div>
                    <div className="drawer-kv-value mono">
                      {fmtMs(data.controller.frontend.decodeMs)} (max {fmtMs(data.controller.frontend.decodeMaxMs)}, q=
                      {data.controller.frontend.decodeQueueSize ?? "—"})
                    </div>
                  </div>
                  <div className="drawer-kv-item">
                    <div className="drawer-kv-label">{d.feRender}</div>
                    <div className="drawer-kv-value mono">
                      {fmtMs(data.controller.frontend.renderMs)}
                      {data.controller.frontend.enhanceLevel ? ` (${data.controller.frontend.enhanceLevel})` : ""}
                    </div>
                  </div>
                  <div className="drawer-kv-item">
                    <div className="drawer-kv-label">{d.feAvSync}</div>
                    <div className="drawer-kv-value mono">
                      {data.controller.frontend.avSyncEnabled == null
                        ? "—"
                        : data.controller.frontend.avSyncEnabled
                          ? `ON (delay ${fmtMs(data.controller.frontend.avSyncVideoDelayMs)}, skew ${fmtMs(data.controller.frontend.avSyncSkewMs)})`
                          : "OFF"}
                    </div>
                  </div>
                  <div className="drawer-kv-item">
                    <div className="drawer-kv-label">{d.feAudio}</div>
                    <div className="drawer-kv-value mono">
                      {data.controller.frontend.audioEnabled
                        ? `buf ${fmtMs(data.controller.frontend.audioBufferedMs)} / target ${fmtMs(data.controller.frontend.audioTargetMs)} (underrun ${data.controller.frontend.audioUnderruns ?? 0})`
                        : "OFF / —"}
                    </div>
                  </div>
                  <div className="drawer-kv-item">
                    <div className="drawer-kv-label">{d.feWsAge}</div>
                    <div className="drawer-kv-value mono">
                      WS {fmtMs(data.controller.frontend.wsRttMs)} · age{" "}
                      {data.controller.frontend.reportedAgeMs != null
                        ? `${data.controller.frontend.reportedAgeMs} ms`
                        : "—"}
                    </div>
                  </div>
                </div>
              ) : null}
            </div>
          ) : null}

          {/* Multi-Node Latency Matrix */}
          {data.latencyMatrix.length > 0 ? (
            <div className="diag-section">
              <div className="diag-section-head">
                <h3 className="diag-section-title">{d.matrixTitle}</h3>
                <span className="small muted">{d.matrixSub}</span>
              </div>
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>Node</th>
                      <th>Region</th>
                      <th>Public Addr</th>
                      <th>Host RTT</th>
                      <th>Controller RTT</th>
                      <th>Combined RTT</th>
                      <th>Status</th>
                    </tr>
                  </thead>
                  <tbody>
                    {data.latencyMatrix.map((n) => (
                      <tr key={n.nodeId} className={n.selected ? "diag-row-selected" : ""}>
                        <td>
                          <div style={{ fontWeight: 600 }}>{n.nodeName || n.nodeId}</div>
                          <div className="mono small muted">{n.nodeId}</div>
                        </td>
                        <td>{n.region || "—"}</td>
                        <td className="mono small">{n.publicAddr || "—"}</td>
                        <td className="mono num">{n.hostRttMs != null ? `${n.hostRttMs} ms` : "—"}</td>
                        <td className="mono num">{n.ctrlRttMs != null ? `${n.ctrlRttMs} ms` : "—"}</td>
                        <td className="mono num" style={{ fontWeight: 650 }}>
                          {n.combinedRttMs != null ? `${n.combinedRttMs} ms` : "—"}
                        </td>
                        <td>
                          {n.selected ? <span className="badge badge-teal">{d.selectedNode}</span> : <span className="muted">—</span>}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          ) : null}

          {/* AI Diagnostic Report Markdown */}
          <div className="diag-ai-panel">
            <div className="diag-section-head">
              <div>
                <h3 className="diag-section-title">{d.aiReportTitle}</h3>
                <div className="small muted">{d.aiReportDesc}</div>
              </div>
              <div style={{ display: "flex", gap: "8px", flexWrap: "wrap" }}>
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  onClick={() => void handleCopyAi()}
                >
                  <IconCopy />
                  <span>{copiedAi ? t.common.copied : d.copyAiBtn}</span>
                </button>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={handleDownloadMd}
                >
                  <IconDownload />
                  <span>{d.downloadMd}</span>
                </button>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={handleDownloadJson}
                >
                  <IconDownload />
                  <span>{d.downloadJson}</span>
                </button>
              </div>
            </div>
            <pre className="diag-ai-pre">{data.aiReport}</pre>
          </div>
        </>
      ) : null}
    </Drawer>
  );
}
