import { useId, useMemo, useState } from "react";
import { formatBitrateBps, formatTimestamp } from "../lib/format";
import type { BandwidthPoint } from "../lib/types";

interface BandwidthChartProps {
  points: BandwidthPoint[];
  currentBps: number;
  title: string;
  currentLabel: string;
  peakLabel: string;
  emptyLabel: string;
  locale: string;
}

const SVG_W = 680;
const SVG_H = 190;
const PAD_L = 58;
const PAD_R = 14;
const PAD_T = 14;
const PAD_B = 26;

export function BandwidthChart({
  points,
  currentBps,
  title,
  currentLabel,
  peakLabel,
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

  const peakBps = useMemo(() => {
    let peak = currentBps;
    for (const pt of series) {
      if (pt.bytesPerSec > peak) peak = pt.bytesPerSec;
    }
    return peak;
  }, [series, currentBps]);

  const maxY = useMemo(() => {
    const raw = Math.max(peakBps, 1024);
    return raw * 1.15;
  }, [peakBps]);

  const plotW = SVG_W - PAD_L - PAD_R;
  const plotH = SVG_H - PAD_T - PAD_B;

  const coords = useMemo(() => {
    if (series.length === 0) return [];
    return series.map((pt, idx) => {
      const x =
        PAD_L + (series.length === 1 ? plotW : (idx / (series.length - 1)) * plotW);
      const y = PAD_T + plotH - Math.min(1, pt.bytesPerSec / maxY) * plotH;
      return { x, y, pt };
    });
  }, [series, plotW, plotH, maxY]);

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

  const gridTicks = [0, 0.5, 1].map((frac) => ({
    y: PAD_T + plotH - frac * plotH,
    val: maxY * frac,
  }));

  const active = hoverIdx !== null && coords[hoverIdx] ? coords[hoverIdx] : null;

  return (
    <div className="card">
      <div className="card-header">
        <div>
          <h2 className="card-title">{title}</h2>
        </div>
        <div
          style={{
            display: "flex",
            flexWrap: "wrap",
            gap: "16px",
            fontSize: "13px",
          }}
        >
          <span>
            <span className="muted">{currentLabel}</span>
            <strong className="num">{formatBitrateBps(currentBps)}</strong>
          </span>
          <span>
            <span className="muted">{peakLabel}</span>
            <strong className="num">{formatBitrateBps(peakBps)}</strong>
          </span>
        </div>
      </div>

      {coords.length === 0 ? (
        <div className="empty-state">{emptyLabel}</div>
      ) : (
        <div
          className="chart-wrap"
          onMouseLeave={() => setHoverIdx(null)}
          onMouseMove={(e) => {
            const rect = e.currentTarget.getBoundingClientRect();
            const relX = ((e.clientX - rect.left) / rect.width) * SVG_W;
            const norm = Math.max(0, Math.min(1, (relX - PAD_L) / plotW));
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

            {gridTicks.map((tick, idx) => (
              <g key={idx}>
                <line
                  x1={PAD_L}
                  y1={tick.y}
                  x2={SVG_W - PAD_R}
                  y2={tick.y}
                  stroke="var(--border)"
                  strokeDasharray={idx === 0 ? undefined : "3 4"}
                  strokeWidth="1"
                />
                <text
                  x={PAD_L - 8}
                  y={tick.y + 4}
                  textAnchor="end"
                  fill="var(--muted)"
                  fontSize="10"
                  fontFamily="var(--font-mono)"
                >
                  {formatBitrateBps(tick.val).replace("/s", "")}
                </text>
              </g>
            ))}

            <path d={areaPath} fill={`url(#${gradId})`} />
            <path
              d={linePath}
              fill="none"
              stroke="var(--accent)"
              strokeWidth="2"
              strokeLinejoin="round"
              strokeLinecap="round"
            />

            {active ? (
              <g>
                <line
                  x1={active.x}
                  y1={PAD_T}
                  x2={active.x}
                  y2={PAD_T + plotH}
                  stroke="var(--border-strong)"
                  strokeDasharray="3 3"
                  strokeWidth="1"
                />
                <circle
                  cx={active.x}
                  cy={active.y}
                  r="4"
                  fill="var(--surface)"
                  stroke="var(--accent)"
                  strokeWidth="2.2"
                />
              </g>
            ) : null}

            <text
              x={PAD_L}
              y={SVG_H - 6}
              fill="var(--muted)"
              fontSize="10"
              fontFamily="var(--font-mono)"
            >
              {formatTimestamp(series[0].ts, locale).split(" ").pop()}
            </text>
            <text
              x={SVG_W - PAD_R}
              y={SVG_H - 6}
              textAnchor="end"
              fill="var(--muted)"
              fontSize="10"
              fontFamily="var(--font-mono)"
            >
              {formatTimestamp(series[series.length - 1].ts, locale).split(" ").pop()}
            </text>
          </svg>

          {active ? (
            <div
              className="chart-tooltip"
              style={{
                left: `${Math.min(78, Math.max(8, (active.x / SVG_W) * 100))}%`,
              }}
            >
              <div className="num" style={{ fontWeight: 600 }}>
                {formatBitrateBps(active.pt.bytesPerSec)}
              </div>
              <div className="muted" style={{ fontSize: "11px" }}>
                {formatTimestamp(active.pt.ts, locale)}
              </div>
            </div>
          ) : null}
        </div>
      )}
    </div>
  );
}
