export type ScrollStyle = "auto" | "bar" | "edge";
export const SCROLL_STYLES: ScrollStyle[] = ["auto", "bar", "edge"];

export const EDGE_PX = 64;
const EDGE_SPEED = 6;

export function followScroll(p: number, view: number, content: number): number {
  const max = content - view;
  if (max <= 0 || view <= 0) return 0;
  return max * Math.min(1, Math.max(0, p / view));
}

export function edgeDepth(p: number, view: number, edge = EDGE_PX): number {
  const e = Math.min(edge, view / 2);
  const q = Math.min(view, Math.max(0, p));
  if (q < e) return q - e;
  if (q > view - e) return q - (view - e);
  return 0;
}

type Point = { clientX: number; clientY: number };

export class ViewScroll {
  private host: HTMLElement | null = null;
  private abort: AbortController | null = null;
  private armed = false;
  private depth = { x: 0, y: 0 };
  private pos = { x: 0, y: 0 };
  private frame = 0;
  private lastTick = 0;
  private warp: ((x: number, y: number) => Promise<void>) | null;
  private warping = false;
  private readonly mode: () => ScrollStyle;
  private readonly moved: (at?: Point) => void;

  constructor(mode: () => ScrollStyle, moved: (at?: Point) => void, warp?: (x: number, y: number) => Promise<void>) {
    this.mode = mode;
    this.moved = moved;
    this.warp = warp ?? null;
  }

  attach(host: HTMLElement) {
    this.detach();
    this.host = host;
    this.abort = new AbortController();
    const opts = { signal: this.abort.signal, capture: true };
    host.addEventListener("pointermove", (e) => this.onMove(e), opts);
    host.addEventListener("wheel", (e) => this.onWheel(e), { ...opts, passive: false });
    host.addEventListener("pointerleave", (e) => { if (e.target === host) this.leave(); }, opts);
  }

  detach() {
    this.leave();
    this.abort?.abort();
    this.abort = null;
    this.host = null;
  }

  private onWheel(e: WheelEvent) {
    const host = this.host;
    if (!host || e.target !== host || e.ctrlKey || host.scrollWidth <= host.clientWidth) return;
    const r = host.getBoundingClientRect();
    if (e.clientY - r.top < host.clientHeight || e.clientX - r.left >= host.clientWidth) return;
    const delta = Math.abs(e.deltaY) >= Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
    if (!delta) return;
    const unit = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? host.clientWidth : 1;
    e.preventDefault();
    this.scrollTo(host.scrollLeft + delta * unit, host.scrollTop);
  }

  private onMove(e: PointerEvent) {
    const host = this.host;
    if (!host) return;
    const mode = this.mode();
    if (mode === "bar") return this.leave();
    const r = host.getBoundingClientRect();
    const x = e.clientX - r.left;
    const y = e.clientY - r.top;
    const w = host.clientWidth;
    const h = host.clientHeight;
    if (mode === "auto") {
      this.stop();
      this.scrollTo(followScroll(x, w, host.scrollWidth), followScroll(y, h, host.scrollHeight));
      return;
    }
    const depth = { x: edgeDepth(x, w), y: edgeDepth(y, h) };
    if (!this.armed) {
      if (depth.x || depth.y) return;
      this.armed = true;
    }
    if (this.warp && e.pointerType === "mouse") {
      this.stop();
      return this.push(e, depth);
    }
    this.depth = depth;
    if (depth.x || depth.y) this.start();
    else this.stop();
  }

  private push(e: PointerEvent, depth: { x: number; y: number }) {
    const host = this.host!;
    const warp = this.warp!;
    const hold = () => {
      if (!(e.button >= 0)) e.stopPropagation();
    };
    if (this.warping) return hold();
    const before = { x: host.scrollLeft, y: host.scrollTop };
    if (!this.scrollTo(before.x + depth.x, before.y + depth.y)) return;
    hold();
    const dx = host.scrollLeft - before.x;
    const dy = host.scrollTop - before.y;
    const at = { clientX: e.clientX, clientY: e.clientY };
    const to = { clientX: at.clientX - dx - Math.sign(dx), clientY: at.clientY - dy - Math.sign(dy) };
    this.warping = true;
    warp(to.clientX, to.clientY).then(
      () => {
        this.warping = false;
        if (this.host === host) this.moved(to);
      },
      () => {
        this.warping = false;
        this.warp = null;
        if (this.host !== host) return;
        this.moved(at);
        if (this.armed && this.mode() === "edge") {
          this.depth = depth;
          this.start();
        }
      },
    );
  }

  private leave() {
    this.armed = false;
    this.stop();
  }

  private start() {
    const host = this.host;
    const view = host?.ownerDocument.defaultView;
    if (this.frame || !host || !view) return;
    this.pos = { x: host.scrollLeft, y: host.scrollTop };
    this.lastTick = performance.now();
    const tick = (now: number) => {
      this.frame = 0;
      if (this.host !== host || this.mode() !== "edge") return;
      const k = (EDGE_SPEED * Math.min(100, now - this.lastTick)) / 1000;
      this.lastTick = now;
      if (this.scrollTo(this.pos.x + this.depth.x * k, this.pos.y + this.depth.y * k)) this.moved();
      const maxX = host.scrollWidth - host.clientWidth;
      const maxY = host.scrollHeight - host.clientHeight;
      const stuck = (d: number, p: number, max: number) => d === 0 || (d < 0 ? p <= 0 : p >= max);
      if (stuck(this.depth.x, this.pos.x, maxX) && stuck(this.depth.y, this.pos.y, maxY)) return;
      this.frame = view.requestAnimationFrame(tick);
    };
    this.frame = view.requestAnimationFrame(tick);
  }

  private stop() {
    if (!this.frame) return;
    this.host?.ownerDocument.defaultView?.cancelAnimationFrame(this.frame);
    this.frame = 0;
  }

  private scrollTo(x: number, y: number): boolean {
    const host = this.host!;
    const dpr = host.ownerDocument.defaultView?.devicePixelRatio || 1;
    const maxX = Math.max(0, host.scrollWidth - host.clientWidth);
    const maxY = Math.max(0, host.scrollHeight - host.clientHeight);
    this.pos = { x: Math.min(maxX, Math.max(0, x)), y: Math.min(maxY, Math.max(0, y)) };
    const left = Math.round(this.pos.x * dpr) / dpr;
    const top = Math.round(this.pos.y * dpr) / dpr;
    if (Math.abs(left - host.scrollLeft) < 0.01 && Math.abs(top - host.scrollTop) < 0.01) return false;
    host.scrollLeft = left;
    host.scrollTop = top;
    return true;
  }
}
