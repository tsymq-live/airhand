const INITIAL_TARGET_MS = 60;
const MIN_TARGET_MS = 40;
const MAX_TARGET_MS = 400;
const UNDERRUN_STEP_MS = 20;
const DECREASE_STEP_MS = 5;
const LATE_MARGIN_MS = 30;
const MAX_LATE_MS = 250;
const BASE_LEAK_MS_PER_S = 10;
const LATE_WINDOWS = 30;
const CALM_MS = 20_000;
const WINDOW_MS = 2_000;
const SLACK_MS = 25;
const SKIP_EXCESS_MS = 150;
const DEADBAND_MS = 10;
const REBUFFER_MS = 60;
const FADE_MS = 3;
const CAPACITY_MS = 2_000;
const MAX_ANCHORS = 256;

export interface JitterStats {
  bufferedMs: number;
  targetMs: number;
  extraMs: number;
  underruns: number;
  skips: number;
}

export interface JitterClock {
  hostUs: number;
  appliedMs: number;
}

export class JitterBuffer {
  private readonly ring: Float32Array[];
  private readonly cap: number;
  private readonly perMs: number;
  private readonly baseStep: number;
  private readonly windowFrames: number;
  private readonly fadeLen: number;

  private w = 0;
  private r = 0;
  private playing = false;
  private starved = false;
  private target: number;
  private extra = 0;
  private rebuffer = false;
  private avg = 0;
  private low = Infinity;
  private windowLeft: number;
  private calm = 0;
  private fade = 0;
  private anchors: { pos: number; hostUs: number }[] = [];
  private lateBase: number | null = null;
  private lateAt = 0;
  private lateNow = 0;
  private readonly lateWindows = new Float64Array(LATE_WINDOWS);
  private lateIndex = 0;

  underruns = 0;
  skips = 0;

  constructor(inRate: number, outRate: number, channels = 2) {
    this.perMs = inRate / 1000;
    this.baseStep = inRate / outRate;
    this.cap = Math.round(CAPACITY_MS * this.perMs);
    this.ring = Array.from({ length: channels }, () => new Float32Array(this.cap));
    this.target = INITIAL_TARGET_MS * this.perMs;
    this.windowFrames = Math.round((WINDOW_MS * outRate) / 1000);
    this.windowLeft = this.windowFrames;
    this.fadeLen = Math.max(1, Math.round((FADE_MS * outRate) / 1000));
  }

  get buffered(): number {
    return this.w - this.r;
  }

  private get goal(): number {
    return this.target + this.extra;
  }

  stats(): JitterStats {
    return {
      bufferedMs: Math.max(0, this.buffered) / this.perMs,
      targetMs: this.target / this.perMs,
      extraMs: this.extra / this.perMs,
      underruns: this.underruns,
      skips: this.skips,
    };
  }

  setExtraMs(ms: number) {
    const next = Math.max(0, Math.round(ms * this.perMs));
    if (this.playing && next - this.extra > REBUFFER_MS * this.perMs) this.rebuffer = true;
    this.extra = next;
  }

  clock(): JitterClock | null {
    if (!this.playing || this.rebuffer) return null;
    const pos = this.r;
    let a: { pos: number; hostUs: number } | undefined;
    for (let i = this.anchors.length - 1; i >= 0; i--) {
      if (this.anchors[i].pos <= pos) {
        a = this.anchors[i];
        break;
      }
    }
    if (!a) return null;
    const applied = Math.min(this.extra, Math.max(0, this.avg - this.target)) / this.perMs;
    return { hostUs: a.hostUs + ((pos - a.pos) / this.perMs) * 1000, appliedMs: applied };
  }

  reset() {
    this.w = 0;
    this.r = 0;
    this.playing = false;
    this.starved = false;
    this.rebuffer = false;
    this.avg = 0;
    this.low = Infinity;
    this.windowLeft = this.windowFrames;
    this.calm = 0;
    this.target = INITIAL_TARGET_MS * this.perMs;
    this.anchors = [];
    this.lateBase = null;
    this.lateNow = 0;
    this.lateWindows.fill(0);
  }

  private get recentLate(): number {
    let max = this.lateNow;
    for (const v of this.lateWindows) max = Math.max(max, v);
    return max;
  }

  private measure(nowMs: number, hostMs: number) {
    const delay = nowMs - hostMs;
    if (this.lateBase !== null) this.lateBase += (Math.max(0, nowMs - this.lateAt) * BASE_LEAK_MS_PER_S) / 1000;
    this.lateAt = nowMs;
    if (this.lateBase === null || delay < this.lateBase) {
      this.lateBase = delay;
      return;
    }
    const late = delay - this.lateBase;
    if (late > MAX_LATE_MS) {
      this.lateBase = delay;
      return;
    }
    this.lateNow = Math.max(this.lateNow, late);
    this.target = Math.max(this.target, Math.min(MAX_TARGET_MS, late + LATE_MARGIN_MS) * this.perMs);
  }

  push(planes: Float32Array[], start: boolean, hostUs?: number, nowMs?: number) {
    if (planes.length === 0) return;
    let n = planes[0].length;
    if (n === 0) return;
    if (this.starved) {
      this.starved = false;
      if (!start) {
        this.target = Math.min(MAX_TARGET_MS * this.perMs, this.target + UNDERRUN_STEP_MS * this.perMs);
        this.underruns++;
        this.calm = 0;
      }
    }
    if (hostUs !== undefined && nowMs !== undefined) this.measure(nowMs, hostUs / 1000);
    let offset = 0;
    if (n > this.cap - 2) {
      offset = n - (this.cap - 2);
      n = this.cap - 2;
    }
    const over = this.w + n - this.r - (this.cap - 2);
    if (over > 0) this.r += over;
    if (hostUs !== undefined) {
      this.anchors.push({ pos: this.w, hostUs: hostUs + (offset / this.perMs) * 1000 });
      while (this.anchors.length > 1 && (this.anchors[1].pos <= this.r || this.anchors.length > MAX_ANCHORS)) {
        this.anchors.shift();
      }
    }
    const pos = this.w % this.cap;
    const first = Math.min(n, this.cap - pos);
    for (let c = 0; c < this.ring.length; c++) {
      const src = planes[Math.min(c, planes.length - 1)].subarray(offset, offset + n);
      const ring = this.ring[c];
      ring.set(src.subarray(0, first), pos);
      if (first < n) ring.set(src.subarray(first), 0);
    }
    this.w += n;
  }

  pull(out: Float32Array[], frames: number) {
    if (!this.playing) {
      if (this.buffered < this.goal) {
        for (const ch of out) ch.fill(0, 0, frames);
        return;
      }
      this.playing = true;
      this.fade = 0;
      this.avg = this.buffered;
    }
    if (this.buffered > this.goal + SKIP_EXCESS_MS * this.perMs) {
      this.r = this.w - this.goal;
      this.avg = this.goal;
      this.fade = 0;
      this.skips++;
    }
    this.low = Math.min(this.low, this.buffered);
    this.avg += (this.buffered - this.avg) * 0.02;

    const errMs = (this.avg - this.goal) / this.perMs;
    let adj = 0;
    if (errMs > DEADBAND_MS) adj = Math.min(0.02, (errMs - DEADBAND_MS) / 2000);
    else if (errMs < -DEADBAND_MS) adj = -Math.min(0.01, (-errMs - DEADBAND_MS) / 2000);
    const step = this.baseStep * (1 + adj);
    const fadeOut = this.rebuffer;

    const cap = this.cap;
    const chs = Math.min(out.length, this.ring.length);
    let i = 0;
    for (; i < frames; i++) {
      const idx = Math.floor(this.r);
      if (idx + 1 >= this.w) break;
      const f = this.r - idx;
      const a = idx % cap;
      const b = a + 1 === cap ? 0 : a + 1;
      let g = 1;
      if (this.fade < this.fadeLen) g = this.fade++ / this.fadeLen;
      if (fadeOut) g *= 1 - i / frames;
      for (let c = 0; c < chs; c++) {
        const ring = this.ring[c];
        out[c][i] = (ring[a] + (ring[b] - ring[a]) * f) * g;
      }
      this.r += step;
    }
    for (let c = chs; c < out.length; c++) out[c].set(out[chs - 1].subarray(0, i));
    if (i < frames) {
      for (const ch of out) ch.fill(0, i, frames);
      this.playing = false;
      this.starved = !fadeOut;
    }
    if (fadeOut) {
      this.rebuffer = false;
      this.playing = false;
    }
    this.calm += i * step;
    this.adapt(frames);
  }

  private adapt(frames: number) {
    this.windowLeft -= frames;
    if (this.windowLeft > 0) return;
    this.windowLeft = this.windowFrames;
    const low = this.low;
    this.low = Infinity;
    const floor = Math.max(MIN_TARGET_MS, Math.min(MAX_TARGET_MS, this.recentLate + LATE_MARGIN_MS)) * this.perMs;
    this.lateWindows[this.lateIndex] = this.lateNow;
    this.lateIndex = (this.lateIndex + 1) % LATE_WINDOWS;
    this.lateNow = 0;
    if (!this.playing || low === Infinity) return;
    if (this.calm >= CALM_MS * this.perMs && low > (SLACK_MS * this.perMs) + this.extra && this.target > floor) {
      this.target = Math.max(floor, this.target - DECREASE_STEP_MS * this.perMs);
    }
  }
}
