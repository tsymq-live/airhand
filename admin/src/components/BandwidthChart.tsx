import { useId, useMemo, useState } from "react";
import { formatBitrateBps, formatTimestamp } from "../lib/format";
import type { BandwidthPoint } from "../lib/types";

interface BandwidthChartProps {
  points: BandwidthPoint[];
  currentBps: number;
  title: string;
  currentLabel: string;
  peakLabel: string;
  avgLabel?: string;
  emptyLabel: string;
  locale: string;
}

const SVG_W = 640;
const SVG_H = 204;
const PAD_T = 8;
const PAD_B = 4;

export function BandwidthChart({
  points,
  currentBps,
  title,
  currentLabel,
  peakLabel,
  avgLabel,
  emptyLabel,
  locale,
}: BandwidthChartProps) {
  const gradId = useId();
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const series = useMemo(() => {
    if (points.length === 0) return [];
    if (points.length === 1) {
      return [
        { ts: points[0].ts - 1, bytesPerSec: points[0].bytesPerSec },
        points[0],
      ];
    }
    return points;
  }, [points]);

  const { peakBps, avgBps } = useMemo(() => {
    let peak = currentBps;
    let sum = 0;
    for (const pt of series) {
      if (pt.bytesPerSec > peak) peak = pt.bytesPerSec;
      sum += pt.bytesPerSec;
    }
    return {
      peakBps: peak,
      avgBps: series.length > 0 ? sum / series.length : 0,
    };
  }, [series, currentBps]);

  const maxY = useMemo(() => {
    const raw = Math.max(peakBps, 1024);
    return raw * 1.15;
  }, [peakBps]);

  const plotH = SVG_H - PAD_T - PAD_B;

  const coords = useMemo(() => {
    if (series.length === 0) return [];
    return series.map((pt, idx) => {
      const x = series.length === 1 ? SVG_W : (idx / (series.length - 1)) * SVG_W;
      const y = PAD_T + plotH - Math.min(1, pt.bytesPerSec / maxY) * plotH;
      return { x, y, pt };
    });
  }, [series, plotH, maxY]);

  const linePath = useMemo(() => {
    if (coords.length === 0) return "";
    return coords
      .map((c, i) => `${i === 0 ? "M" : "L"} ${c.x.toFixed(1)} ${c.y.toFixed(1)}`)
      .join(" ");
  }, [coords]);

  const areaPath = useMemo(() => {
    if (coords.length === 0) return "";
    const first = coords[0];
    const last = coords[coords.length - 1];
    const baseY = (PAD_T + plotH).toFixed(1);
    return `${linePath} L ${last.x.toFixed(1)} ${baseY} L ${first.x.toFixed(1)} ${baseY} Z`;
  }, [coords, linePath, plotH]);

  const gridLines = [0, 0.5, 1].map((frac) => ({
    y: PAD_T + plotH - frac * plotH,
    isBase: frac === 0,
  }));

  const yTicks = [maxY, maxY * 0.5, 0].map((val) =>
    formatBitrateBps(val).replace("/s", ""),
  );

  const active = hoverIdx !== null && coords[hoverIdx] ? coords[hoverIdx] : null;
  const midPt = series.length > 2 ? series[Math.floor(series.length / 2)] : null;

  return (
    <div className="card chart-card">
      <div className="card-header">
        <div>
          <h2 className="card-title">{title}</h2>
        </div>
        <div className="chart-meta-row">
          <span>
            <span className="muted">{currentLabel}</span>
            <strong className="num">{formatBitrateBps(currentBps)}</strong>
          </span>
          <span>
            <span className="muted">{peakLabel}</span>
            <strong className="num">{formatBitrateBps(peakBps)}</strong>
          </span>
          {avgLabel ? (
            <span>
              <span className="muted">{avgLabel}</span>
              <strong className="num">{formatBitrateBps(avgBps)}</strong>
            </span>
          ) : null}
        </div>
      </div>

      {coords.length === 0 ? (
        <div className="empty-state">{emptyLabel}</div>
      ) : (
        <div className="chart-plot-layout">
          <div className="chart-y-axis" aria-hidden="true">
            {yTicks.map((label, i) => (
              <span key={i}>{label}</span>
            ))}
          </div>

          <div className="chart-plot-main">
            <div
              className="chart-wrap"
              onMouseLeave={() => setHoverIdx(null)}
              onMouseMove={(e) => {
                const rect = e.currentTarget.getBoundingClientRect();
                const norm = Math.max(
                  0,
                  Math.min(1, (e.clientX - rect.left) / Math.max(1, rect.width)),
                );
                const idx = Math.round(norm * (coords.length - 1));
                setHoverIdx(idx);
              }}
            >
              <svg
                className="chart-svg"
                viewBox={`0 0 ${SVG_W} ${SVG_H}`}
                preserveAspectRatio="none"
                role="img"
                aria-label={title}
              >
                <defs>
                  <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
                    <stop offset="0%" stopColor="var(--accent)" stopOpacity="0.24" />
                    <stop offset="100%" stopColor="var(--accent)" stopOpacity="0.01" />
                  </linearGradient>
                </defs>

                {gridLines.map((line, idx) => (
                  <line
                    key={idx}
                    x1={0}
                    y1={line.y}
                    x2={SVG_W}
                    y2={line.y}
                    stroke="var(--border)"
                    strokeDasharray={line.isBase ? undefined : "3 4"}
                    strokeWidth="1"
                    vectorEffect="non-scaling-stroke"
                  />
                ))}

                <path d={areaPath} fill={`url(#${gradId})`} />
                <path
                  d={linePath}
                  fill="none"
                  stroke="var(--accent)"
                  strokeWidth="2.2"
                  strokeLinejoin="round"
                  strokeLinecap="round"
                  vectorEffect="non-scaling-stroke"
                />

                {active ? (
                  <line
                    x1={active.x}
                    y1={PAD_T}
                    x2={active.x}
                    y2={PAD_T + plotH}
                    stroke="var(--border-strong)"
                    strokeDasharray="3 3"
                    strokeWidth="1"
                    vectorEffect="non-scaling-stroke"
                  />
                ) : null}
              </svg>

              {active ? (
                <>
                  <div
                    aria-hidden="true"
                    style={{
                      position: "absolute",
                      left: `${(active.x / SVG_W) * 100}%`,
                      top: `${(active.y / SVG_H) * 100}%`,
                      width: "9px",
                      height: "9px",
                      borderRadius: "50%",
                      background: "var(--surface)",
                      border: "2.2px solid var(--accent)",
                      transform: "translate(-50%, -50%)",
                      pointerEvents: "none",
                    }}
                  />
                  <div
                    className="chart-tooltip"
                    style={{
                      left: `${Math.min(82, Math.max(18, (active.x / SVG_W) * 100))}%`,
                    }}
                  >
                    <div className="num" style={{ fontWeight: 650 }}>
                      {formatBitrateBps(active.pt.bytesPerSec)}
                    </div>
                    <div className="subtle" style={{ fontSize: "11px" }}>
                      {formatTimestamp(active.pt.ts, locale)}
                    </div>
                  </div>
                </>
              ) : null}
            </div>

            <div className="chart-x-axis">
              <span>{formatTimestamp(series[0].ts, locale).split(" ").pop()}</span>
              {midPt ? (
                <span>{formatTimestamp(midPt.ts, locale).split(" ").pop()}</span>
              ) : null}
              <span>
                {formatTimestamp(series[series.length - 1].ts, locale).split(" ").pop()}
              </span>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
