import { useMemo, useState } from "react";
import {
  calcUtilizationPct,
  formatBitrateBps,
  formatBytes,
  formatControlCode,
  formatTimestamp,
} from "../lib/format";
import type { LocaleMessages } from "../locales/zh";
import type {
  ConnectionLogEntry,
  OverviewConnectionStats,
  OverviewNodeLoad,
  OverviewOsItem,
  OverviewSessionBreakdown,
  OverviewTrendBucket,
} from "../lib/types";

type OverviewText = LocaleMessages["overview"];

function formatBucketLabel(
  ts: number,
  range: "24h" | "7d",
  locale: string,
): string {
  try {
    const d = new Date(ts * 1000);
    if (range === "24h") {
      return new Intl.DateTimeFormat(locale, {
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      }).format(d);
    }
    return new Intl.DateTimeFormat(locale, {
      month: "2-digit",
      day: "2-digit",
    }).format(d);
  } catch {
    return String(ts);
  }
}

export function ConnectionTrendChart({
  stats,
  locale,
  t,
}: {
  stats?: OverviewConnectionStats;
  locale: string;
  t: OverviewText;
}) {
  const [range, setRange] = useState<"24h" | "7d">("24h");
  const [metric, setMetric] = useState<"connections" | "traffic">("connections");
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const buckets: OverviewTrendBucket[] = useMemo(() => {
    if (!stats) return [];
    return range === "24h" ? stats.hourly24h : stats.daily7d;
  }, [stats, range]);

  const { maxVal, totalVal, allZero } = useMemo(() => {
    let max = 0;
    let sum = 0;
    for (const b of buckets) {
      const val =
        metric === "connections" ? b.connections : b.relayBytes + b.fileBytes;
      if (val > max) max = val;
      sum += val;
    }
    const ceiling =
      metric === "connections" ? Math.max(4, max) : Math.max(1024, max * 1.1);
    return { maxVal: ceiling, totalVal: sum, allZero: sum === 0 };
  }, [buckets, metric]);

  const yTicks = useMemo(() => {
    if (metric === "connections") {
      return [
        String(Math.round(maxVal)),
        String(Math.round(maxVal / 2)),
        "0",
      ];
    }
    return [formatBytes(maxVal), formatBytes(maxVal / 2), "0 B"];
  }, [maxVal, metric]);

  const active = hoverIdx !== null && buckets[hoverIdx] ? buckets[hoverIdx] : null;
  const midIdx = buckets.length > 2 ? Math.floor(buckets.length / 2) : -1;

  const summaryText = useMemo(() => {
    const formatted =
      metric === "connections" ? String(totalVal) : formatBytes(totalVal);
    return (range === "24h" ? t.trendTotal24h : t.trendTotal7d).replace(
      "{n}",
      formatted,
    );
  }, [metric, range, t.trendTotal24h, t.trendTotal7d, totalVal]);

  return (
    <div className="card chart-card">
      <div className="card-header">
        <div>
          <h2 className="card-title">{t.trendTitle}</h2>
        </div>
        <div style={{ display: "flex", flexWrap: "wrap", gap: "8px" }}>
          <div className="mode-pills">
            <button
              type="button"
              className={`mode-pill${range === "24h" ? " active" : ""}`}
              onClick={() => {
                setRange("24h");
                setHoverIdx(null);
              }}
            >
              {t.trend24h}
            </button>
            <button
              type="button"
              className={`mode-pill${range === "7d" ? " active" : ""}`}
              onClick={() => {
                setRange("7d");
                setHoverIdx(null);
              }}
            >
              {t.trend7d}
            </button>
          </div>
          <div className="mode-pills">
            <button
              type="button"
              className={`mode-pill${metric === "connections" ? " active" : ""}`}
              onClick={() => setMetric("connections")}
            >
              {t.trendConnections}
            </button>
            <button
              type="button"
              className={`mode-pill${metric === "traffic" ? " active" : ""}`}
              onClick={() => setMetric("traffic")}
            >
              {t.trendTraffic}
            </button>
          </div>
        </div>
      </div>

      {buckets.length === 0 ? (
        <div className="empty-state">{t.trendNoData}</div>
      ) : (
        <>
          <div className="chart-plot-layout">
            <div className="chart-y-axis" aria-hidden="true">
              {yTicks.map((label, i) => (
                <span key={i}>{label}</span>
              ))}
            </div>

            <div className="chart-plot-main">
              <div
                className="trend-bars-area"
                onMouseLeave={() => setHoverIdx(null)}
              >
                {buckets.map((b, idx) => {
                  const bottomVal =
                    metric === "connections"
                      ? b.accountConnections
                      : b.relayBytes;
                  const topVal =
                    metric === "connections" ? b.guestConnections : b.fileBytes;
                  const total = bottomVal + topVal;
                  const heightPct =
                    total > 0 ? Math.max(4, Math.round((total / maxVal) * 100)) : 0;
                  const topPct =
                    total > 0 ? Math.round((topVal / total) * 100) : 0;
                  const bottomPct = 100 - topPct;

                  return (
                    <div
                      key={b.bucketTs}
                      className="trend-bar-col"
                      onMouseEnter={() => setHoverIdx(idx)}
                    >
                      {total > 0 ? (
                        <div
                          className="trend-bar-stack"
                          style={{ height: `${heightPct}%` }}
                        >
                          {topVal > 0 ? (
                            <div
                              className="trend-seg-top"
                              style={{ height: `${topPct}%` }}
                            />
                          ) : null}
                          {bottomVal > 0 ? (
                            <div
                              className="trend-seg-bottom"
                              style={{ height: `${bottomPct}%` }}
                            />
                          ) : null}
                        </div>
                      ) : (
                        <div className="trend-bar-empty" />
                      )}
                    </div>
                  );
                })}

                {allZero && hoverIdx === null ? (
                  <div
                    style={{
                      position: "absolute",
                      inset: 0,
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "center",
                      pointerEvents: "none",
                    }}
                  >
                    <span className="badge badge-neutral">{t.trendNoData}</span>
                  </div>
                ) : null}

                {active && hoverIdx !== null ? (
                  <div
                    className="chart-tooltip"
                    style={{
                      left: `${Math.min(
                        82,
                        Math.max(18, ((hoverIdx + 0.5) / buckets.length) * 100),
                      )}%`,
                    }}
                  >
                    <div className="num" style={{ fontWeight: 650 }}>
                      {metric === "connections"
                        ? `${active.connections}`
                        : formatBytes(active.relayBytes + active.fileBytes)}
                    </div>
                    <div className="subtle" style={{ fontSize: "11px" }}>
                      {metric === "connections"
                        ? `${t.trendAccount} ${active.accountConnections} · ${t.trendGuest} ${active.guestConnections}`
                        : `${t.trendRelayStream} ${formatBytes(active.relayBytes)} · ${t.trendFileTransfer} ${formatBytes(active.fileBytes)}`}
                    </div>
                    <div className="subtle" style={{ fontSize: "10.5px" }}>
                      {formatBucketLabel(active.bucketTs, range, locale)}
                    </div>
                  </div>
                ) : null}
              </div>

              <div className="chart-x-axis">
                <span>{formatBucketLabel(buckets[0].bucketTs, range, locale)}</span>
                {midIdx >= 0 ? (
                  <span>
                    {formatBucketLabel(buckets[midIdx].bucketTs, range, locale)}
                  </span>
                ) : null}
                <span>
                  {formatBucketLabel(
                    buckets[buckets.length - 1].bucketTs,
                    range,
                    locale,
                  )}
                </span>
              </div>
            </div>
          </div>

          <div className="chart-legend">
            <div className="chart-legend-items">
              <span className="legend-item">
                <span
                  className="legend-swatch"
                  style={{ background: "var(--accent)" }}
                />
                <span>
                  {metric === "connections" ? t.trendAccount : t.trendRelayStream}
                </span>
              </span>
              <span className="legend-item">
                <span
                  className="legend-swatch"
                  style={{ background: "var(--info)" }}
                />
                <span>
                  {metric === "connections" ? t.trendGuest : t.trendFileTransfer}
                </span>
              </span>
            </div>
            <span className="num muted">{summaryText}</span>
          </div>
        </>
      )}
    </div>
  );
}

export function CompositionDonutChart({
  relayTotalBytes,
  relayedFileBytes,
  activeSessionCount,
  sessionBreakdown,
  connectionStats,
  t,
}: {
  relayTotalBytes: number;
  relayedFileBytes: number;
  activeSessionCount: number;
  sessionBreakdown?: OverviewSessionBreakdown;
  connectionStats?: OverviewConnectionStats;
  t: OverviewText;
}) {
  const [tab, setTab] = useState<"traffic" | "sessions">("traffic");

  const { centerValue, centerSub, segments } = useMemo(() => {
    if (tab === "traffic") {
      const total = relayTotalBytes + relayedFileBytes;
      return {
        centerValue: formatBytes(total),
        centerSub: t.mixTotal,
        segments: [
          {
            label: t.mixStreamBytes,
            value: relayTotalBytes,
            display: formatBytes(relayTotalBytes),
            color: "var(--accent)",
          },
          {
            label: t.mixFileBytes,
            value: relayedFileBytes,
            display: formatBytes(relayedFileBytes),
            color: "var(--info)",
          },
        ],
      };
    }

    if (activeSessionCount > 0 && sessionBreakdown) {
      return {
        centerValue: String(activeSessionCount),
        centerSub: t.mixLiveSessions,
        segments: [
          {
            label: t.mixDirect,
            value: sessionBreakdown.direct,
            display: String(sessionBreakdown.direct),
            color: "var(--accent)",
          },
          {
            label: t.mixRelay,
            value: sessionBreakdown.relay,
            display: String(sessionBreakdown.relay),
            color: "var(--info)",
          },
        ],
      };
    }

    const acct = connectionStats?.accountConnections7d ?? 0;
    const guest = connectionStats?.guestConnections7d ?? 0;
    return {
      centerValue: String(acct + guest),
      centerSub: t.mix7dConnections,
      segments: [
        {
          label: t.trendAccount,
          value: acct,
          display: String(acct),
          color: "var(--accent)",
        },
        {
          label: t.trendGuest,
          value: guest,
          display: String(guest),
          color: "var(--warn)",
        },
      ],
    };
  }, [
    tab,
    relayTotalBytes,
    relayedFileBytes,
    activeSessionCount,
    sessionBreakdown,
    connectionStats,
    t,
  ]);

  const total = segments.reduce((acc, s) => acc + s.value, 0);
  const radius = 52;
  const circumference = 2 * Math.PI * radius;

  let accumulated = 0;
  const arcs = segments.map((seg) => {
    const fraction = total > 0 ? seg.value / total : 0;
    const dashLen = fraction * circumference;
    const dashOffset = -accumulated;
    accumulated += dashLen;
    return { ...seg, fraction, dashLen, dashOffset };
  });

  return (
    <div className="card chart-card">
      <div className="card-header">
        <h2 className="card-title">{t.mixTitle}</h2>
        <div className="mode-pills">
          <button
            type="button"
            className={`mode-pill${tab === "traffic" ? " active" : ""}`}
            onClick={() => setTab("traffic")}
          >
            {t.mixTraffic}
          </button>
          <button
            type="button"
            className={`mode-pill${tab === "sessions" ? " active" : ""}`}
            onClick={() => setTab("sessions")}
          >
            {t.mixSessions}
          </button>
        </div>
      </div>

      <div className="donut-layout">
        <div className="donut-ring-wrap">
          <svg
            width="138"
            height="138"
            viewBox="0 0 138 138"
            role="img"
            aria-label={t.mixTitle}
          >
            <circle
              cx="69"
              cy="69"
              r={radius}
              fill="none"
              stroke="var(--surface-3)"
              strokeWidth="14"
            />
            {total > 0
              ? arcs.map((arc) =>
                  arc.value > 0 ? (
                    <circle
                      key={arc.label}
                      cx="69"
                      cy="69"
                      r={radius}
                      fill="none"
                      stroke={arc.color}
                      strokeWidth="14"
                      strokeDasharray={`${arc.dashLen} ${circumference}`}
                      strokeDashoffset={arc.dashOffset}
                      transform="rotate(-90 69 69)"
                    />
                  ) : null,
                )
              : null}
          </svg>
          <div className="donut-center">
            <div className="donut-center-val">{centerValue}</div>
            <div className="donut-center-sub">{centerSub}</div>
          </div>
        </div>

        <div className="donut-legend">
          {arcs.map((seg) => {
            const pct = total > 0 ? Math.round((seg.value / total) * 100) : 0;
            return (
              <div key={seg.label} className="donut-legend-row">
                <span className="legend-item">
                  <span
                    className="legend-swatch"
                    style={{ background: seg.color }}
                  />
                  <span>{seg.label}</span>
                </span>
                <span className="donut-legend-val">
                  {seg.display} <span className="subtle">({pct}%)</span>
                </span>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}

export function OsDistributionChart({
  items,
  t,
}: {
  items?: OverviewOsItem[];
  t: OverviewText;
}) {
  const visible = useMemo(() => (items ?? []).slice(0, 6), [items]);
  const maxCount = useMemo(() => {
    let m = 1;
    for (const item of visible) {
      if (item.online > m) m = item.online;
      if (item.bound > m) m = item.bound;
    }
    return m;
  }, [visible]);

  return (
    <div className="card chart-card">
      <div className="card-header">
        <h2 className="card-title">{t.osTitle}</h2>
        <div className="chart-legend-items" style={{ fontSize: "12px" }}>
          <span className="legend-item">
            <span
              className="legend-swatch"
              style={{ background: "var(--accent)" }}
            />
            <span className="muted">{t.osOnline}</span>
          </span>
          <span className="legend-item">
            <span
              className="legend-swatch"
              style={{
                background: "var(--accent-soft)",
                border: "1px solid var(--border-strong)",
              }}
            />
            <span className="muted">{t.osBound}</span>
          </span>
        </div>
      </div>

      {visible.length === 0 ? (
        <div className="empty-state">{t.osEmpty}</div>
      ) : (
        <div className="dist-list">
          {visible.map((item) => {
            const boundPct = Math.round((item.bound / maxCount) * 100);
            const onlinePct = Math.round((item.online / maxCount) * 100);
            return (
              <div key={item.os} className="dist-row">
                <div className="dist-head">
                  <span className="dist-name">{item.os}</span>
                  <span className="dist-counts">
                    {t.osOnline} {item.online} · {t.osBound} {item.bound}
                  </span>
                </div>
                <div className="dist-track">
                  {boundPct > 0 ? (
                    <div
                      className="dist-bar-bound"
                      style={{ width: `${Math.max(4, boundPct)}%` }}
                    />
                  ) : null}
                  {onlinePct > 0 ? (
                    <div
                      className="dist-bar-online"
                      style={{ width: `${Math.max(4, onlinePct)}%` }}
                    />
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

export function NodeLoadChart({
  nodes,
  navigate,
  t,
  common,
}: {
  nodes?: OverviewNodeLoad[];
  navigate: (to: string) => void;
  t: OverviewText;
  common: Pick<LocaleMessages["common"], "online" | "offline">;
}) {
  const visible = useMemo(() => {
    const list = [...(nodes ?? [])];
    list.sort((a, b) => {
      if (a.id === "__center__" && b.id !== "__center__") return -1;
      if (b.id === "__center__" && a.id !== "__center__") return 1;
      if (b.activeSessions !== a.activeSessions) {
        return b.activeSessions - a.activeSessions;
      }
      return b.currentBps - a.currentBps;
    });
    return list.slice(0, 5);
  }, [nodes]);

  const maxBps = useMemo(() => {
    let m = 1;
    for (const n of visible) {
      if (n.currentBps > m) m = n.currentBps;
    }
    return m;
  }, [visible]);

  const statusBadge = (n: OverviewNodeLoad) => {
    if (n.draining) return { cls: "badge-warn", label: "draining" };
    if (n.connected || n.status === "online") {
      return { cls: "badge-good", label: common.online };
    }
    return { cls: "badge-neutral", label: common.offline };
  };

  return (
    <div className="card chart-card">
      <div className="card-header">
        <h2 className="card-title">{t.nodeLoadTitle}</h2>
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          onClick={() => navigate("/admin/nodes")}
        >
          {t.nodeManageLink}
        </button>
      </div>

      {visible.length === 0 ? (
        <div className="empty-state">{t.nodeEmpty}</div>
      ) : (
        <div className="node-load-list">
          {visible.map((n) => {
            const st = statusBadge(n);
            const sessPct = calcUtilizationPct(n.activeSessions, n.maxSessions);
            const bwPct =
              n.maxBandwidthMbps > 0
                ? calcUtilizationPct(
                    (n.currentBps * 8) / 1_000_000,
                    n.maxBandwidthMbps,
                  )
                : n.currentBps > 0
                  ? Math.max(8, Math.round((n.currentBps / maxBps) * 100))
                  : 0;
            const meterPct = sessPct ?? bwPct ?? 0;
            const fillClass =
              meterPct >= 90 ? " danger" : meterPct >= 70 ? " warn" : "";

            return (
              <div key={n.id} className="node-load-item">
                <div className="node-load-head">
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: "6px",
                      minWidth: 0,
                    }}
                  >
                    <strong className="ellipsis" style={{ fontSize: "13px" }}>
                      {n.id === "__center__" ? t.nodeCenterLabel : n.name}
                    </strong>
                    {n.region ? (
                      <span className="badge badge-neutral">{n.region}</span>
                    ) : null}
                  </div>
                  <span className={`badge ${st.cls}`}>
                    <span className="dot" />
                    {st.label}
                  </span>
                </div>

                <div className="node-load-metrics">
                  <span className="num">
                    {t.nodeBandwidthLabel}: {formatBitrateBps(n.currentBps)}
                    {n.maxBandwidthMbps > 0 ? ` / ${n.maxBandwidthMbps} Mbps` : ""}
                  </span>
                  <span className="num">
                    {t.nodeSessionsLabel}: {n.activeSessions}
                    {n.maxSessions > 0
                      ? ` / ${n.maxSessions}`
                      : ` (${t.nodeUnlimited})`}
                  </span>
                </div>

                <div className="meter-bar">
                  <div
                    className={`meter-fill${fillClass}`}
                    style={{ width: `${meterPct}%` }}
                  />
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

export function RecentConnectionsCard({
  logs,
  locale,
  navigate,
  t,
}: {
  logs?: ConnectionLogEntry[];
  locale: string;
  navigate: (to: string) => void;
  t: OverviewText;
}) {
  const rows = logs ?? [];

  return (
    <div className="card chart-card">
      <div className="card-header">
        <h2 className="card-title">{t.recentTitle}</h2>
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          onClick={() => navigate("/admin/logs")}
        >
          {t.recentViewAll}
        </button>
      </div>

      {rows.length === 0 ? (
        <div className="empty-state">{t.recentEmpty}</div>
      ) : (
        <div className="table-wrap">
          <table className="table mini-table">
            <thead>
              <tr>
                <th>{t.recentColHost}</th>
                <th>{t.recentColController}</th>
                <th>{t.recentColNode}</th>
                <th>{t.recentColTraffic}</th>
                <th>{t.recentColStatus}</th>
                <th>{t.recentColTime}</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((log) => {
                const isActive = log.endedAt == null;
                const nodeLabel =
                  log.relayNodeName ||
                  (log.relayNodeId === "__center__" ? t.nodeCenterLabel : "—");
                return (
                  <tr key={log.id}>
                    <td>
                      <div style={{ fontWeight: 550 }}>
                        {log.hostName || formatControlCode(log.hostCode)}
                      </div>
                      <div className="subtle mono small">
                        {formatControlCode(log.hostCode)}
                      </div>
                    </td>
                    <td>
                      <div>{log.controllerName || log.controllerIp || "—"}</div>
                      {log.controllerIp && log.controllerName ? (
                        <div className="subtle mono small">
                          {log.controllerIp}
                        </div>
                      ) : null}
                    </td>
                    <td className="muted">{nodeLabel}</td>
                    <td className="num">
                      {formatBytes(log.relayBytes + log.fileBytes)}
                    </td>
                    <td>
                      {isActive ? (
                        <span className="badge badge-good">
                          <span className="dot" />
                          {t.recentActive}
                        </span>
                      ) : (
                        <span className="badge badge-neutral">
                          {log.endReason?.trim() ? log.endReason : t.recentNormal}
                        </span>
                      )}
                    </td>
                    <td className="muted num">
                      {formatTimestamp(log.startedAt, locale)}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
