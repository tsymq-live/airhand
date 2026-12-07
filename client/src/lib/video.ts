import type { Codec } from "./api";
import type { AvSync } from "./avsync";
import { annexBToAvc, avcC, codecString, decoderOptimizeForLatency, h264NeedsAvc, markH264NeedsAvc } from "./codec.ts";
import { renderPlan, StreamEnhancer, type Area, type EnhanceLevel } from "./enhance.ts";
import type { VideoHeader } from "./media.ts";

interface PendingVideo {
  key: boolean;
  codec: Codec;
  seq: number;
  width: number;
  height: number;
  hostUs: number;
  data: Uint8Array;
  due: number;
}
interface VideoOptions {
  canvas: OffscreenCanvas;
  ctx: OffscreenCanvasRenderingContext2D;
  sync: AvSync;
  requestKeyframe(): void;
  unsupported(codec: Codec): void;
  recovered(codec: Codec): void;
  resized(w: number, h: number): void;
  enhance?: (frame: VideoFrame, w: number, h: number, level: EnhanceLevel) => OffscreenCanvas | null;
  firstFrameTimeoutMs?: number;
}
export interface VideoDebugStats {
  decodeAvgMs: number;
  decodeMaxMs: number;
  decodeQueueSize: number;
  renderMs: number;
  enhanceLevel: EnhanceLevel;
}

const MAX_QUEUED = 120;
const MAX_BYTES = 32 * 1024 * 1024;
const FIRST_FRAME_TIMEOUT_MS = 2500;
const DECODE_WINDOW_MS = 5000;
export class VideoPlayer {
  decodeAvg = 0;
  private options: VideoOptions;
  private decoder: VideoDecoder | null = null;
  private configKey = "";
  private codec: Codec = "h264";
  private avc = false;
  private waitKey = true;
  private chunks = 0;
  private decoded = 0;
  private configuredAt = 0;
  private firstFrameTimer: ReturnType<typeof setTimeout> | undefined;
  private pending = new Map<number, number>();
  private queue: PendingVideo[] = [];
  private queuedBytes = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private last: VideoFrame | null = null;
  private frameW = 0;
  private frameH = 0;
  private area: Area | null = null;
  private level: EnhanceLevel = "off";
  private enhanceBroken = false;
  private enhancer: StreamEnhancer | null = null;
  private decodeSamples: { at: number; ms: number }[] = [];
  private renderAvg = 0;

  constructor(options: VideoOptions) { this.options = options; }

  debugStats(): VideoDebugStats {
    const now = performance.now();
    while (this.decodeSamples.length > 0 && now - this.decodeSamples[0].at > DECODE_WINDOW_MS) {
      this.decodeSamples.shift();
    }
    let decodeMaxMs = this.decodeSamples.length === 0 ? this.decodeAvg : 0;
    for (const s of this.decodeSamples) {
      if (s.ms > decodeMaxMs) decodeMaxMs = s.ms;
    }
    return {
      decodeAvgMs: this.decodeAvg,
      decodeMaxMs,
      decodeQueueSize: this.decoder?.decodeQueueSize ?? 0,
      renderMs: this.renderAvg,
      enhanceLevel: this.level,
    };
  }

  reset() {
    const decoder = this.decoder;
    this.decoder = null;
    if (decoder && decoder.state !== "closed") decoder.close();
    this.configKey = "";
    this.waitKey = true;
    this.pending.clear();
    clearTimeout(this.timer);
    this.timer = undefined;
    clearTimeout(this.firstFrameTimer);
    this.firstFrameTimer = undefined;
    this.queue = [];
    this.queuedBytes = 0;
  }

  dispose() {
    this.reset();
    this.last?.close();
    this.last = null;
    this.enhancer?.dispose();
    this.enhancer = null;
  }

  setLayout(area: Area | null, level: EnhanceLevel) {
    if (this.level === level && this.area?.w === area?.w && this.area?.h === area?.h) return;
    this.area = area ? { w: area.w, h: area.h } : null;
    this.level = level;
    if (this.last) this.render(this.last);
  }

  push(h: VideoHeader, data: Uint8Array) {
    const hostUs = h.captureUs;
    const v: PendingVideo = {
      key: h.key, codec: h.codec, seq: h.seq, width: h.width, height: h.height, hostUs, data, due: 0,
    };
    if (v.key) this.waitKey = false;
    else if (this.waitKey) { this.options.requestKeyframe(); return; }
    const now = performance.now();
    const rawDue = this.options.sync.onVideo(hostUs, now, this.decodeAvg);
    v.due = Number.isFinite(rawDue) ? rawDue : now;
    this.pump();
    if (this.queue.length === 0 && v.due <= now + 1) { this.decode(v); return; }
    this.queue.push(v);
    this.queuedBytes += v.data.byteLength;
    if (this.queue.length > MAX_QUEUED || this.queuedBytes > MAX_BYTES) {
      this.reset();
      if (v.key) {
        this.waitKey = false;
        this.decode(v);
      } else {
        this.options.requestKeyframe();
      }
    } else this.schedule();
  }

  private pump = () => {
    clearTimeout(this.timer);
    this.timer = undefined;
    const now = performance.now();
    while (this.queue.length && this.queue[0].due <= now + 1) {
      const v = this.queue.shift()!;
      this.queuedBytes -= v.data.byteLength;
      this.decode(v);
    }
    this.schedule();
  };
  private schedule() {
    if (this.timer !== undefined || !this.queue.length) return;
    this.timer = setTimeout(this.pump, Math.max(0, this.queue[0].due - performance.now()));
  }
  flush() {
    clearTimeout(this.timer);
    this.timer = undefined;
    const q = this.queue;
    this.queue = [];
    this.queuedBytes = 0;
    if (q.length > 8) {
      let lastKey = -1;
      for (let i = q.length - 1; i >= 0; i--) {
        if (q[i].key) { lastKey = i; break; }
      }
      if (lastKey > 0) {
        for (let i = lastKey; i < q.length; i++) this.decode(q[i]);
        return;
      }
    }
    for (const v of q) this.decode(v);
  }

  private unsupported(codec: Codec) {
    this.reset();
    if (codec === "h264" && !h264NeedsAvc()) markH264NeedsAvc();
    else this.options.unsupported(codec);
    this.options.requestKeyframe();
  }

  private armFirstFrameTimer(decoder: VideoDecoder) {
    if (this.decoded !== 0 || this.firstFrameTimer !== undefined) return;
    const timeout = this.options.firstFrameTimeoutMs ?? FIRST_FRAME_TIMEOUT_MS;
    const codec = this.codec;
    this.firstFrameTimer = setTimeout(() => {
      this.firstFrameTimer = undefined;
      if (this.decoder === decoder && this.decoded === 0) this.unsupported(codec);
    }, timeout);
  }

  private decode(v: PendingVideo) {
    let data = v.data;
    if (v.key) {
      const codec = codecString(v.codec, v.data);
      let description: Uint8Array | undefined;
      if (v.codec === "h264" && h264NeedsAvc()) {
        const conv = annexBToAvc(v.data);
        if (!conv.sps || !conv.pps) { this.waitKey = true; this.options.requestKeyframe(); return; }
        description = avcC(conv.sps, conv.pps);
        data = conv.data;
      }
      const key = `${codec}/${v.width}x${v.height}/${decoderOptimizeForLatency(v.codec) ? "ll" : "std"}/${description?.join(",") ?? "annexb"}`;
      if (!this.decoder || this.decoder.state === "closed" || key !== this.configKey) {
        if (!this.configure(v.codec, codec, v.width, v.height, key, description)) return;
      }
    } else if (this.waitKey || !this.decoder || this.decoder.state === "closed" || v.codec !== this.codec) {
      this.waitKey = true;
      this.options.requestKeyframe();
      return;
    }
    const decoder = this.decoder!;
    if (this.decoded === 0 && this.chunks >= 10 && performance.now() - this.configuredAt > 2000) {
      this.unsupported(this.codec);
      return;
    }
    if (decoder.decodeQueueSize > 8) {
      if (this.decoded === 0) {
        if (performance.now() - this.configuredAt > 2000) this.unsupported(this.codec);
        else this.armFirstFrameTimer(decoder);
        return;
      }
      this.reset();
      this.options.requestKeyframe();
      return;
    }
    if (this.avc && !v.key) data = annexBToAvc(data).data;
    this.chunks++;
    const timestamp = v.seq * 1000;
    this.pending.set(timestamp, performance.now());
    try {
      decoder.decode(new EncodedVideoChunk({ type: v.key ? "key" : "delta", timestamp, data }));
      this.armFirstFrameTimer(decoder);
    } catch {
      this.reset();
      this.options.requestKeyframe();
    }
  }

  private configure(kind: Codec, codec: string, width: number, height: number, key: string, description?: Uint8Array): boolean {
    const old = this.decoder;
    this.decoder = null;
    if (old && old.state !== "closed") old.close();
    clearTimeout(this.firstFrameTimer);
    this.firstFrameTimer = undefined;
    this.pending.clear();
    this.codec = kind;
    this.avc = description !== undefined;
    this.chunks = this.decoded = 0;
    this.configuredAt = performance.now();
    let decoder: VideoDecoder | null = null;
    try {
      decoder = new VideoDecoder({
        output: (frame) => {
          if (this.decoder !== decoder) { frame.close(); return; }
          clearTimeout(this.firstFrameTimer);
          this.firstFrameTimer = undefined;
          if (this.decoded++ === 0) this.options.recovered(kind);
          this.draw(frame);
        },
        error: (e) => {
          console.warn("video decoder error", e);
          if (this.decoder !== decoder) return;
          if (this.decoded === 0) this.unsupported(kind);
          else { this.reset(); this.options.requestKeyframe(); }
        },
      });
      this.decoder = decoder;
      decoder.configure({
        codec,
        codedWidth: width,
        codedHeight: height,
        ...(decoderOptimizeForLatency(kind) ? { optimizeForLatency: true } : {}),
        hardwareAcceleration: "no-preference",
        ...(description ? { description } : {}),
      });
      this.configKey = key;
      this.waitKey = false;
      return true;
    } catch (e) {
      console.warn("can't configure video decoder", e);
      this.unsupported(kind);
      return false;
    }
  }

  private draw(frame: VideoFrame) {
    let stored = false;
    try {
      const t0 = this.pending.get(frame.timestamp);
      if (t0 !== undefined) {
        this.pending.delete(frame.timestamp);
        const now = performance.now();
        const ms = Math.max(0, now - t0);
        this.decodeAvg = this.decodeAvg === 0 ? ms : this.decodeAvg * 0.9 + ms * 0.1;
        this.decodeSamples.push({ at: now, ms });
        while (this.decodeSamples.length > 0 && now - this.decodeSamples[0].at > DECODE_WINDOW_MS) {
          this.decodeSamples.shift();
        }
      }
      if (this.pending.size > 32) this.pending.clear();
      const w = frame.displayWidth;
      const h = frame.displayHeight;
      if (w !== this.frameW || h !== this.frameH) {
        this.frameW = w;
        this.frameH = h;
        this.options.resized(w, h);
      }
      this.last?.close();
      this.last = frame;
      stored = true;
      this.render(frame);
    } finally {
      if (!stored) frame.close();
    }
  }

  private render(frame: VideoFrame) {
    const r0 = performance.now();
    try {
      const { canvas, ctx } = this.options;
      const fw = frame.displayWidth;
      const fh = frame.displayHeight;
      const plan = renderPlan(fw, fh, this.area, this.level);
      let enhanced: OffscreenCanvas | null = null;
      if (plan.enhance && !this.enhanceBroken) {
        if (this.options.enhance) {
          enhanced = this.options.enhance(frame, plan.w, plan.h, this.level);
        } else {
          this.enhancer ??= new StreamEnhancer();
          enhanced = this.enhancer.render(frame, plan.w, plan.h, this.level);
        }
      }
      if (canvas.width !== plan.w || canvas.height !== plan.h) {
        canvas.width = plan.w;
        canvas.height = plan.h;
      }
      if (enhanced && this.drawEnhanced(enhanced)) return;
      if (plan.w === fw && plan.h === fh) {
        ctx.drawImage(frame, 0, 0);
      } else {
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = "high";
        ctx.drawImage(frame, 0, 0, plan.w, plan.h);
      }
    } finally {
      const rms = Math.max(0, performance.now() - r0);
      this.renderAvg = this.renderAvg === 0 ? rms : this.renderAvg * 0.9 + rms * 0.1;
    }
  }

  private drawEnhanced(enhanced: OffscreenCanvas): boolean {
    try {
      this.options.ctx.drawImage(enhanced, 0, 0);
      return true;
    } catch (e) {
      console.warn("can't draw the enhanced picture, using the browser's scaling", e);
      this.enhanceBroken = true;
      return false;
    }
  }
}
