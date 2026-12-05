import { useId, useMemo, useState } from "react";
import { formatBitrateBps, formatTimestamp } from "../lib/format";
import type { BandwidthPoint } from "../lib/types";

const SVG_W = 640, SVG_H = 204, PAD_T = 8, PAD_B = 4, PLOT_H = SVG_H - PAD_T - PAD_B;

export function BandwidthChart({ points, currentBps, title, currentLabel, peakLabel, avgLabel, emptyLabel, locale }: {
  points: BandwidthPoint[]; currentBps: number; title: string;
  currentLabel: string; peakLabel: string; avgLabel?: string; emptyLabel: string; locale: string;
}) {
  const gradId = useId();
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const series = useMemo(
    () => points.length === 1 ? [{ ts: points[0].ts - 1, bytesPerSec: points[0].bytesPerSec }, points[0]] : points,
    [points],
  );
  const { peakBps, avgBps } = useMemo(() => {
    let peak = currentBps, sum = 0;
    for (const pt of series) { if (pt.bytesPerSec > peak) peak = pt.bytesPerSec; sum += pt.bytesPerSec; }
    return { peakBps: peak, avgBps: series.length > 0 ? sum / series.length : 0 };
  }, [series, currentBps]);

  const maxY = Math.max(peakBps, 1024) * 1.15;
  const coords = useMemo(() => series.map((pt, idx) => ({
    x: series.length === 1 ? SVG_W : (idx / (series.length - 1)) * SVG_W,
    y: PAD_T + PLOT_H - Math.min(1, pt.bytesPerSec / maxY) * PLOT_H,
    pt,
  })), [series, maxY]);

  const linePath = useMemo(() => coords.map((c, i) => `${i === 0 ? "M" : "L"} ${c.x.toFixed(1)} ${c.y.toFixed(1)}`).join(" "), [coords]);
  const areaPath = useMemo(() => {
    if (coords.length === 0) return "";
    const baseY = (PAD_T + PLOT_H).toFixed(1);
    return `${linePath} L ${coords[coords.length - 1].x.toFixed(1)} ${baseY} L ${coords[0].x.toFixed(1)} ${baseY} Z`;
  }, [coords, linePath]);

  const active = hoverIdx !== null ? coords[hoverIdx] ?? null : null;
  const midPt = series.length > 2 ? series[Math.floor(series.length / 2)] : null;
  const metaItems = [
    [currentLabel, currentBps],
    [peakLabel, peakBps],
    ...(avgLabel ? [[avgLabel, avgBps] as const] : []),
  ] as const;

  return (
    <div className="card chart-card">
      <div className="card-header">
        <div><h2 className="card-title">{title}</h2></div>
        <div className="chart-meta-row">
          {metaItems.map(([label, val]) => (
            <span key={label}><span className="muted">{label}</span><strong className="num">{formatBitrateBps(val)}</strong></span>
          ))}
        </div>
      </div>

      {coords.length === 0 ? <div className="empty-state">{emptyLabel}</div> : (
        <div className="chart-plot-layout">
          <div className="chart-y-axis" aria-hidden="true">
            {[maxY, maxY * 0.5, 0].map((v, i) => <span key={i}>{formatBitrateBps(v).replace("/s", "")}</span>)}
          </div>
          <div className="chart-plot-main">
            <div
              className="chart-wrap"
              onMouseLeave={() => setHoverIdx(null)}
              onMouseMove={(e) => {
                const r = e.currentTarget.getBoundingClientRect();
                const norm = Math.max(0, Math.min(1, (e.clientX - r.left) / Math.max(1, r.width)));
                setHoverIdx(Math.round(norm * (coords.length - 1)));
              }}
            >
              <svg className="chart-svg" viewBox={`0 0 ${SVG_W} ${SVG_H}`} preserveAspectRatio="none" role="img" aria-label={title}>
                <defs>
                  <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
                    <stop offset="0%" stopColor="var(--accent)" stopOpacity="0.24" />
                    <stop offset="100%" stopColor="var(--accent)" stopOpacity="0.01" />
                  </linearGradient>
                </defs>
                {[0, 0.5, 1].map((frac, idx) => (
                  <line
                    key={idx} x1={0} y1={PAD_T + PLOT_H - frac * PLOT_H} x2={SVG_W} y2={PAD_T + PLOT_H - frac * PLOT_H}
                    stroke="var(--border)" strokeDasharray={frac === 0 ? undefined : "3 4"} strokeWidth="1" vectorEffect="non-scaling-stroke"
                  />
                ))}
                <path d={areaPath} fill={`url(#${gradId})`} />
                <path d={linePath} fill="none" stroke="var(--accent)" strokeWidth="2.2" strokeLinejoin="round" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
                {active ? <line x1={active.x} y1={PAD_T} x2={active.x} y2={PAD_T + PLOT_H} stroke="var(--border-strong)" strokeDasharray="3 3" strokeWidth="1" vectorEffect="non-scaling-stroke" /> : null}
              </svg>
              {active ? (
                <>
                  <div
                    aria-hidden="true"
                    style={{
                      position: "absolute", left: `${(active.x / SVG_W) * 100}%`, top: `${(active.y / SVG_H) * 100}%`,
                      width: "9px", height: "9px", borderRadius: "50%", background: "var(--surface)",
                      border: "2.2px solid var(--accent)", transform: "translate(-50%, -50%)", pointerEvents: "none",
                    }}
                  />
                  <div className="chart-tooltip" style={{ left: `${Math.min(82, Math.max(18, (active.x / SVG_W) * 100))}%` }}>
                    <div className="num" style={{ fontWeight: 650 }}>{formatBitrateBps(active.pt.bytesPerSec)}</div>
                    <div className="subtle" style={{ fontSize: "11px" }}>{formatTimestamp(active.pt.ts, locale)}</div>
                  </div>
                </>
              ) : null}
            </div>
            <div className="chart-x-axis">
              <span>{formatTimestamp(series[0].ts, locale).split(" ").pop()}</span>
              {midPt ? <span>{formatTimestamp(midPt.ts, locale).split(" ").pop()}</span> : null}
              <span>{formatTimestamp(series[series.length - 1].ts, locale).split(" ").pop()}</span>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
