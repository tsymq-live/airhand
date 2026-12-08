import type { CSSProperties } from "react";

export function sliderPct(value: number, min: number, max: number): number {
  if (!Number.isFinite(value) || !Number.isFinite(min) || !Number.isFinite(max) || max <= min) {
    return 0;
  }
  return Math.max(0, Math.min(100, ((value - min) / (max - min)) * 100));
}

export function sliderStyle(value: number, min: number, max: number): CSSProperties {
  return { "--slider-pct": `${sliderPct(value, min, max)}%` } as CSSProperties;
}
