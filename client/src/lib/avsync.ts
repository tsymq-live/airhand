export const DISPLAY_MS = 8;
export const MAX_VIDEO_DELAY_MS = 500;
export const MAX_EXTRA_MS = 300;
const WINDOW_MS = 3_000;
const UPDATE_MS = 2_000;
const RAISE_MS = 15;
const LOWER_MS = 30;
const SNAP_MS = 40;

export interface AvSyncStats {
  skewMs: number | null;
  videoDelayMs: number;
  extraMs: number;
}

function percentile(values: number[], p: number): number {
  const s = [...values].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.floor(s.length * p))];
}

export class AvSync {
  enabled = false;
  extraMs = 0;

  private audio: number | null = null;
  private audioBase: number | null = null;
  private video: { at: number; off: number }[] = [];
  private lastUpdate = -Infinity;
  private delayAvg = 0;

  onAudioClock(hostUs: number, localMs: number, appliedMs: number) {
    if (!Number.isFinite(hostUs) || !Number.isFinite(localMs) || !Number.isFinite(appliedMs)) return;
    const off = localMs - hostUs / 1000;
    if (this.audio === null || Math.abs(off - this.audio) > SNAP_MS) this.audio = off;
    else this.audio += (off - this.audio) * 0.1;
    this.audioBase = this.audio - appliedMs;
  }

  onVideo(hostUs: number, arrivalMs: number, decodeMs: number): number {
    if (!Number.isFinite(arrivalMs)) return 0;
    if (!Number.isFinite(hostUs)) return arrivalMs;
    const dec = Number.isFinite(decodeMs) ? Math.max(0, decodeMs) : 0;
    const host = hostUs / 1000;
    const ready = arrivalMs + dec + DISPLAY_MS;
    this.video.push({ at: arrivalMs, off: ready - host });
    while (this.video.length > 0 && this.video[0].at < arrivalMs - WINDOW_MS) this.video.shift();
    if (this.video.length > 600) this.video.shift();

    let due = arrivalMs;
    if (this.enabled && this.audio !== null) {
      due = host + this.audio - dec - DISPLAY_MS;
      due = Math.min(Math.max(due, arrivalMs), arrivalMs + MAX_VIDEO_DELAY_MS);
    }
    if (!Number.isFinite(due)) due = arrivalMs;
    this.delayAvg += (due - arrivalMs - this.delayAvg) * 0.1;
    return due;
  }

  update(nowMs: number): number | null {
    let next = this.extraMs;
    if (!this.enabled || this.audioBase === null) {
      next = 0;
    } else if (nowMs - this.lastUpdate >= UPDATE_MS && this.video.length >= 10) {
      const v = percentile(
        this.video.map((s) => s.off),
        0.9,
      );
      const want = Math.min(MAX_EXTRA_MS, Math.max(0, v - this.audioBase));
      if (want > this.extraMs + RAISE_MS) next = Math.round(want + 5);
      else if (want < this.extraMs - LOWER_MS) next = Math.round(want > 0 ? want + 5 : 0);
    }
    if (next === this.extraMs) return null;
    this.lastUpdate = nowMs;
    this.extraMs = next;
    return next;
  }

  stats(): AvSyncStats {
    let skew: number | null = null;
    if (this.audioBase !== null && this.video.length > 0) {
      skew = this.audioBase - percentile(
        this.video.map((s) => s.off),
        0.5,
      );
    }
    return { skewMs: skew, videoDelayMs: Math.max(0, this.delayAvg), extraMs: this.extraMs };
  }

  reset() {
    this.audio = null;
    this.audioBase = null;
    this.video = [];
    this.delayAvg = 0;
    this.extraMs = 0;
    this.lastUpdate = -Infinity;
  }
}
