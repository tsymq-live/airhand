import type { DisplayInfo } from "./api";

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

type Placed = Pick<DisplayInfo, "x" | "y" | "width" | "height">;

function overlaps(a: Rect, b: Rect): boolean {
  return a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
}

export function placeDisplays(ds: Placed[]): Rect[] {
  const rects = ds.map((d) => ({ x: d.x, y: d.y, w: Math.max(1, d.width), h: Math.max(1, d.height) }));
  const clash = rects.some((a, i) => rects.some((b, j) => j > i && overlaps(a, b)));
  if (clash) {
    let x = 0;
    return rects.map((r) => {
      const placed = { x, y: 0, w: r.w, h: r.h };
      x += r.w;
      return placed;
    });
  }
  const left = Math.min(...rects.map((r) => r.x));
  const top = Math.min(...rects.map((r) => r.y));
  return rects.map((r) => ({ x: r.x - left, y: r.y - top, w: r.w, h: r.h }));
}

export function layoutTiles(placed: Rect[], area: { w: number; h: number } | null, zoom = 1): { tiles: Rect[]; w: number; h: number; scale: number } {
  if (placed.length === 0) return { tiles: [], w: 0, h: 0, scale: 1 };
  const bw = Math.max(...placed.map((r) => r.x + r.w));
  const bh = Math.max(...placed.map((r) => r.y + r.h));
  const scale = area && area.w > 0 && area.h > 0 ? Math.min(area.w / bw, area.h / bh) : zoom;
  const at = (v: number) => Math.round(v * scale);
  const tiles = placed.map((r) => {
    const x = at(r.x);
    const y = at(r.y);
    return { x, y, w: Math.max(1, at(r.x + r.w) - x), h: Math.max(1, at(r.y + r.h) - y) };
  });
  return { tiles, w: Math.max(1, at(bw)), h: Math.max(1, at(bh)), scale };
}

export function hitTest(
  rects: { left: number; top: number; width: number; height: number }[],
  x: number,
  y: number,
): { index: number; x: number; y: number } | null {
  let best = -1;
  let bestDist = Infinity;
  for (let i = 0; i < rects.length; i++) {
    const r = rects[i];
    const dx = Math.max(r.left - x, 0, x - (r.left + r.width));
    const dy = Math.max(r.top - y, 0, y - (r.top + r.height));
    const d = dx * dx + dy * dy;
    if (d < bestDist) {
      bestDist = d;
      best = i;
    }
  }
  if (best < 0) return null;
  const r = rects[best];
  const clamp = (v: number) => Math.min(1, Math.max(0, v));
  return {
    index: best,
    x: clamp((x - r.left) / Math.max(1, r.width)),
    y: clamp((y - r.top) / Math.max(1, r.height)),
  };
}
