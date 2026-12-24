export const MIN_VIEW_SHORT = 360;
export const SNAP = 1.04;

const MAX_LONG = 3840;
const MAX_SHORT = 2160;

/** AV1 解码器有时会把对齐填充区也暴露成显示尺寸。 */
export type VideoImage = VideoFrame | OffscreenCanvas;

export function imageSize(image: VideoImage): [number, number] {
  return "displayWidth" in image ? [image.displayWidth, image.displayHeight] : [image.width, image.height];
}

export function hasExposedPadding(frame: VideoFrame, width: number, height: number): boolean {
  const { displayWidth: w, displayHeight: h } = frame;
  if ((w === width && h === height) || width <= 0 || height <= 0 || w < width || h < height) return false;
  const r = frame.visibleRect;
  return frame.codedWidth === w && frame.codedHeight === h &&
    r?.x === 0 && r.y === 0 && r.width === w && r.height === h;
}

export function targetSize(w: number, h: number, maxShort: number): [number, number] {
  const short = Math.min(w, h);
  if (maxShort > 0 && short > maxShort) {
    const f = maxShort / short;
    w *= f;
    h *= f;
  }
  const [mw, mh] = w >= h ? [MAX_LONG, MAX_SHORT] : [MAX_SHORT, MAX_LONG];
  const f = Math.min(mw / w, mh / h, 1);
  const even = (v: number) => Math.max(64, Math.round(v * f) & ~1);
  return [even(w), even(h)];
}

export function viewMaxShort(w: number, h: number, vw: number, vh: number): number {
  if (!(w > 0 && h > 0 && vw > 0 && vh > 0)) return 0;
  const s = Math.min(vw / w, vh / h);
  if (s >= 1) return 0;
  return Math.max(MIN_VIEW_SHORT, Math.floor(Math.min(w, h) * s + 1e-6));
}

export function stricter(a: number, b: number): number {
  if (!a) return b;
  if (!b) return a;
  return Math.min(a, b);
}

export function fitSize(fw: number, fh: number, vw: number, vh: number): { w: number; h: number; exact: boolean } {
  const s = Math.min(vw / fw, vh / fh);
  if (s >= 1 && s < SNAP) return { w: fw, h: fh, exact: true };
  return {
    w: Math.min(vw, Math.max(1, Math.round(fw * s))),
    h: Math.min(vh, Math.max(1, Math.round(fh * s))),
    exact: false,
  };
}

// Physical pixels. Keep the canvas and input hit-test rectangle identical.
export function fullSize(fw: number, fh: number, vw: number, vh: number, mode: "cover" | "wide") {
  const scale = Math.max(vw / Math.max(1, fw), vh / Math.max(1, fh));
  return mode === "wide" ? { w: vw, h: vh } :
    { w: Math.max(vw, Math.round(fw * scale)), h: Math.max(vh, Math.round(fh * scale)) };
}
