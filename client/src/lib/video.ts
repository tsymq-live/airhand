import { RivDecoder } from "./riv.ts";
import type { Codec } from "./api";
import type { AvSync } from "./avsync";
import {
  annexBToAvc,
  annexBToHevc,
  avcC,
  codecString,
  decoderFormat,
  decoderHardwareAcceleration,
  decoderOptimizeForLatency,
  h264NeedsAvc,
  h265NeedsHvcc,
  hvcC,
  markDecoderNoHwPref,
  markH264NeedsAvc,
  markH265NeedsHvcc,
  markH265NoLatency,
  matchedDecoderProfiles,
} from "./codec.ts";
import { renderPlan, StreamEnhancer, type Area, type EnhanceLevel } from "./enhance.ts";
import { hasExposedPadding, imageSize, type VideoImage } from "./fit.ts";
import { RAW_PIX_NV12, type RawVideoHeader, type VideoHeader } from "./media.ts";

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
  presented?(): void;
  canvas: OffscreenCanvas;
  ctx: OffscreenCanvasRenderingContext2D;
  sync: AvSync;
  requestKeyframe(): void;
  unsupported(codec: Codec, video?: Codec): void;
  recovered(codec: Codec): void;
  resized(w: number, h: number): void;
  enhance?: (frame: VideoImage, w: number, h: number, level: EnhanceLevel) => OffscreenCanvas | null;
  firstFrameTimeoutMs?: number;
}
export interface VideoDebugStats {
  decodeAvgMs: number;
  decodeMaxMs: number;
  decodeQueueSize: number;
  renderMs: number;
  enhanceLevel: EnhanceLevel;
  decoderCodec: string | null;
}

const MAX_DECODING = 8;
const RIV_FIRST_PICTURE_MS = 250;
const MAX_QUEUED = 120;
const MAX_LATE_MS = 100;
const MAX_BYTES = 32 * 1024 * 1024;
const FIRST_FRAME_TIMEOUT_MS = 2500;
const HEVC_FALLBACK_TIMEOUT_MS = 1200;
const DECODE_WINDOW_MS = 5000;
export class VideoPlayer {
  decodeAvg = 0;
  private options: VideoOptions;
  private decoder: VideoDecoder | null = null;
  private configKey = "";
  private codec: Codec = "h264";
  private format: "annexb" | "avc" | "hvcc" = "annexb";
  private decoderCodecStr: string | null = null;
  private lastKey: PendingVideo | null = null;
  private hevcTrialFormat: "annexb" | "hvcc" | null = null;
  private hevcTriedHvccWithLl = false;
  private hevcTriedAnnexbStd = false;
  private hevcTrialNoLatency = false;
  private hevcTrialNoHwPref = false;
  private hevcAltPrefixTried = false;
  private hevcPreferProbed = false;
  private lastHevcCodec = "";
  private waitKey = true;
  private chunks = 0;
  private decoded = 0;
  private configuredAt = 0;
  private outputTimer: ReturnType<typeof setTimeout> | undefined;
  private pending = new Map<number, number>();
  private queue: PendingVideo[] = [];
  private queuedBytes = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private riv: RivDecoder | null = null;
  /** RIV 的视频解码是异步的，出图之前不要让下一条记录覆盖这一帧的无损底图。 */
  private rivPending: number | null = null;
  private rivSoftware = false;
  private rivStartupTimer: ReturnType<typeof setTimeout> | undefined;
  private last: VideoImage | null = null;
  private lastCrop: OffscreenCanvas | null = null;
  private presented = false;
  private frameW = 0;
  private frameH = 0;
  private area: Area | null = null;
  private level: EnhanceLevel = "off";
  private enhanceBroken = false;
  private enhancer: StreamEnhancer | null = null;
  private decodeSamples: { at: number; ms: number }[] = [];
  private renderAvg = 0;
  private pendingRaw: VideoFrame | null = null;
  private rawTimer: ReturnType<typeof setTimeout> | undefined;
  private rawDecoded = 0;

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
      decoderCodec: this.decoderCodecStr,
    };
  }

  private clearRaw() {
    clearTimeout(this.rawTimer);
    this.rawTimer = undefined;
    this.pendingRaw?.close();
    this.pendingRaw = null;
    this.rawDecoded = 0;
  }

  /** 借用到下一帧为止，不要 close。 */
  get latest(): VideoImage | null { return this.presented ? this.lastCrop ?? this.last : null; }

  private closeDecoder() {
    clearTimeout(this.rivStartupTimer);
    this.rivStartupTimer = undefined;
    const decoder = this.decoder;
    this.decoder = null; // reject any late callback from the old decoder
    if (decoder && decoder.state !== "closed") decoder.close();
    clearTimeout(this.outputTimer);
    this.outputTimer = undefined;
    this.pending.clear();
    this.decoded = 0;
  }

  reset(releaseFrames = false) {
    this.closeRiv();
    this.rivSoftware = false;
    clearTimeout(this.rivStartupTimer);
    this.rivStartupTimer = undefined;
    // 旧帧只允许在原画布上重画；重新绑定后的 USB 输出必须等本次连接自己的首帧。
    this.presented = false;
    const decoder = this.decoder;
    this.decoder = null;
    if (decoder && decoder.state !== "closed") decoder.close();
    this.configKey = "";
    this.format = "annexb";
    this.waitKey = true;
    this.pending.clear();
    clearTimeout(this.timer);
    this.timer = undefined;
    clearTimeout(this.outputTimer);
    this.outputTimer = undefined;
    this.queue = [];
    this.queuedBytes = 0;
    this.clearRaw();
    if (!releaseFrames) return;
    this.lastKey = null;
    this.resetHevcTrials();
    if (this.last && "close" in this.last) this.last.close();
    this.last = null;
    this.lastCrop = null;
    this.enhancer?.dispose();
    this.enhancer = null;
  }

  dispose() {
    this.reset(true);
  }

  private resetHevcTrials() {
    this.hevcTrialFormat = null;
    this.hevcTriedHvccWithLl = false;
    this.hevcTriedAnnexbStd = false;
    this.hevcTrialNoLatency = false;
    this.hevcTrialNoHwPref = false;
    this.hevcAltPrefixTried = false;
    this.hevcPreferProbed = false;
    this.lastHevcCodec = "";
  }

  private effectiveHevcFormat(): "annexb" | "hvcc" {
    return this.hevcTrialFormat ?? decoderFormat("h265");
  }

  private effectiveLatency(codec: Codec): boolean {
    if (codec === "h265" && this.hevcTrialNoLatency) return false;
    return decoderOptimizeForLatency(codec);
  }

  private effectiveHwAccel(codec: Codec): HardwareAcceleration {
    if (codec === "h265" && this.hevcTrialNoHwPref) return "no-preference";
    return decoderHardwareAcceleration(codec);
  }

  private altHevcPrefix(): "hvc1" | "hev1" {
    return matchedDecoderProfiles().h265?.codec.startsWith("hev1.") ? "hvc1" : "hev1";
  }

  private hasHevcParamSets(data: Uint8Array): boolean {
    const conv = annexBToHevc(data);
    return Boolean(conv.vps && conv.sps && conv.pps);
  }

  private nextHevcFallback():
    | "hvccKeepLl"
    | "noLatency"
    | "hvcc"
    | "annexbStd"
    | "noHwPref"
    | "preferProbed"
    | "altPrefix"
    | null {
    const fmt = this.effectiveHevcFormat();
    const ll = this.effectiveLatency("h265");
    const keyData = this.lastKey?.codec === "h265" ? this.lastKey : null;
    if (
      fmt === "annexb" &&
      ll &&
      !this.hevcTriedHvccWithLl &&
      keyData &&
      this.hasHevcParamSets(keyData.data)
    ) {
      return "hvccKeepLl";
    }
    if (ll) return "noLatency";
    if (
      fmt !== "hvcc" &&
      !this.hevcTriedHvccWithLl &&
      keyData &&
      this.hasHevcParamSets(keyData.data)
    ) {
      return "hvcc";
    }
    if (
      this.hevcTriedHvccWithLl &&
      !this.hevcTriedAnnexbStd &&
      decoderFormat("h265") === "annexb"
    ) {
      return "annexbStd";
    }
    if (this.effectiveHwAccel("h265") === "prefer-hardware") {
      return "noHwPref";
    }
    if (
      !this.hevcPreferProbed &&
      keyData &&
      codecString("h265", keyData.data, { preferProbed: true }) !== this.lastHevcCodec
    ) {
      return "preferProbed";
    }
    if (
      !this.hevcAltPrefixTried &&
      fmt !== "hvcc" &&
      keyData &&
      codecString("h265", keyData.data, {
        prefix: this.altHevcPrefix(),
        preferProbed: this.hevcPreferProbed,
      }) !== this.lastHevcCodec
    ) {
      return "altPrefix";
    }
    return null;
  }

  setLayout(area: Area | null, level: EnhanceLevel) {
    if (this.level === level && this.area?.w === area?.w && this.area?.h === area?.h && this.area?.fixed === area?.fixed) return;
    this.area = area ? { ...area } : null;
    this.level = level;
    if (level === "off" && !this.last && this.enhancer) {
      this.enhancer.dispose();
      this.enhancer = null;
    }
    if (this.last) this.render(this.last, this.lastCrop);
  }

  push(h: VideoHeader, data: Uint8Array) {
    const hostUs = h.captureUs;
    const v: PendingVideo = {
      key: h.key, codec: h.codec, seq: h.seq, width: h.width, height: h.height, hostUs, data, due: 0,
    };
    if (v.key && this.rivPending !== null) this.reset();
    if (v.key) this.waitKey = false;
    else if (this.waitKey) { this.options.requestKeyframe(); return; }
    const now = performance.now();
    const rawDue = this.options.sync.onVideo(hostUs, now, this.decodeAvg);
    v.due = Number.isFinite(rawDue) ? rawDue : now;
    this.pump();
    if (this.rivPending === null && this.queue.length === 0 && v.due <= now + 1) { this.decode(v); return; }
    this.queue.push(v);
    this.queuedBytes += v.data.byteLength;
    const behind = this.rivPending !== null && this.queue.length > MAX_DECODING &&
      this.queue[this.queue.length - MAX_DECODING - 1].due <= now + 1;
    const stale = this.decoded > 0 && this.queue.length > 2 && now - this.queue[0].due > MAX_LATE_MS;
    if (stale || behind || this.queue.length > MAX_QUEUED || this.queuedBytes > MAX_BYTES) {
      // Do not burst 120 stale frames into the decoder after a stalled UI.
      // 高帧率下可能在首图超时前就排满。下一次刷新直接用软件解；两条路径都
      // 不出图时只撤回此视频格式，避免「等首图 → 排满 → 重新要关键帧」循环。
      const stalled = this.rivPending !== null && !this.decoded;
      if (stalled && (this.codec !== "h264" || this.rivSoftware)) { this.unsupported(this.codec); return; }
      const software = stalled || this.rivSoftware;
      this.reset();
      this.rivSoftware = software;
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
    while (this.rivPending === null && this.queue.length && this.queue[0].due <= now + 1) {
      const v = this.queue.shift()!;
      this.queuedBytes -= v.data.byteLength;
      this.decode(v);
    }
    this.schedule();
  };
  private schedule() {
    if (this.rivPending !== null || this.timer !== undefined || !this.queue.length) return;
    this.timer = setTimeout(this.pump, Math.max(0, this.queue[0].due - performance.now()));
  }
  pushRaw(h: RawVideoHeader, nv12: Uint8Array) {
    if (h.pixFmt !== RAW_PIX_NV12 || h.codedWidth === 0 || h.codedHeight === 0) return;
    const expected = Math.floor((h.codedWidth * h.codedHeight * 3) / 2);
    if (nv12.byteLength < expected) return;

    if (this.decoder) {
      const d = this.decoder;
      this.decoder = null;
      if (d.state !== "closed") d.close();
      clearTimeout(this.outputTimer);
      this.outputTimer = undefined;
      this.pending.clear();
      clearTimeout(this.timer);
      this.timer = undefined;
      this.queue = [];
      this.queuedBytes = 0;
      this.configKey = "";
      this.waitKey = false;
    }

    let frame: VideoFrame;
    try {
      const displayW =
        h.displayWidth > 0 && h.displayWidth <= h.codedWidth ? h.displayWidth : h.codedWidth;
      const displayH =
        h.displayHeight > 0 && h.displayHeight <= h.codedHeight ? h.displayHeight : h.codedHeight;
      const payload = nv12.subarray(0, expected);
      const baseInit: VideoFrameBufferInit = {
        format: "NV12",
        codedWidth: h.codedWidth,
        codedHeight: h.codedHeight,
        visibleRect: { x: 0, y: 0, width: displayW, height: displayH },
        timestamp: h.tsUs,
      };
      try {
        frame = new VideoFrame(payload, {
          ...baseInit,
          colorSpace: {
            primaries: "bt709",
            transfer: "bt709",
            matrix: "bt709",
            fullRange: false,
          },
        });
      } catch {
        frame = new VideoFrame(payload, baseInit);
      }
    } catch {
      this.options.unsupported("h265");
      return;
    }

    this.codec = "h265";
    this.decoderCodecStr = "native/d3d11va/nv12";
    if (this.rawDecoded++ === 0) {
      this.options.recovered("h265");
    }

    const now = performance.now();
    const rawDue = this.options.sync.onVideo(h.tsUs, now, 0);
    const due = Number.isFinite(rawDue) ? rawDue : now;
    if (due <= now + 1) {
      clearTimeout(this.rawTimer);
      this.rawTimer = undefined;
      this.pendingRaw?.close();
      this.pendingRaw = null;
      this.draw(frame);
      return;
    }

    this.pendingRaw?.close();
    this.pendingRaw = frame;
    if (this.rawTimer === undefined) {
      this.rawTimer = setTimeout(() => {
        this.rawTimer = undefined;
        const f = this.pendingRaw;
        this.pendingRaw = null;
        if (f) this.draw(f);
      }, Math.max(0, due - now));
    }
  }

  flush() {
    clearTimeout(this.timer);
    this.timer = undefined;
    if (this.pendingRaw) {
      clearTimeout(this.rawTimer);
      this.rawTimer = undefined;
      const f = this.pendingRaw;
      this.pendingRaw = null;
      this.draw(f);
    }
    if (this.riv || this.queue.some(v => v.codec === "riv")) {
      for (const v of this.queue) v.due = 0;
      this.pump();
      return;
    }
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
    if (this.riv || codec === "riv") {
      this.reset();
      this.options.unsupported("riv", codec === "riv" ? undefined : codec);
      return;
    }
    this.reset();
    if (codec !== "h265") {
      if (this.effectiveHwAccel(codec) === "prefer-hardware") {
        markDecoderNoHwPref(codec);
        const keyframe = this.lastKey?.codec === codec ? this.lastKey : null;
        if (keyframe) this.decode(keyframe);
        else this.options.requestKeyframe();
        return;
      }
      if (codec === "h264" && !h264NeedsAvc()) {
        markH264NeedsAvc();
        const keyframe = this.lastKey?.codec === "h264" ? this.lastKey : null;
        if (keyframe) this.decode(keyframe);
        else this.options.requestKeyframe();
        return;
      }
    }
    if (codec === "h265") {
      const step = this.nextHevcFallback();
      if (step !== null) {
        if (step === "hvccKeepLl") {
          this.hevcTrialFormat = "hvcc";
          this.hevcTriedHvccWithLl = true;
        } else if (step === "noLatency") {
          this.hevcTrialNoLatency = true;
        } else if (step === "hvcc") {
          this.hevcTrialFormat = "hvcc";
        } else if (step === "annexbStd") {
          this.hevcTrialFormat = "annexb";
          this.hevcTriedAnnexbStd = true;
          this.hevcTrialNoLatency = true;
        } else if (step === "noHwPref") {
          this.hevcTrialNoHwPref = true;
          const keyData = this.lastKey?.codec === "h265" ? this.lastKey : null;
          if (decoderFormat("h265") === "hvcc" && keyData && this.hasHevcParamSets(keyData.data)) {
            this.hevcTrialFormat = "hvcc";
          }
        } else if (step === "preferProbed") {
          this.hevcPreferProbed = true;
        } else {
          this.hevcAltPrefixTried = true;
        }

        const keyframe = this.lastKey?.codec === "h265" ? this.lastKey : null;
        if (keyframe) this.decode(keyframe);
        else this.options.requestKeyframe();
        return;
      }
    }
    this.options.unsupported(codec);
    this.options.requestKeyframe();
  }

  private armOutputTimer(decoder: VideoDecoder) {
    // 解码器已饱和时，首帧可能还未写入 pending，仍须检测无输出超时。
    const waiting = () => this.pending.size > 0 || (this.decoded === 0 && decoder.decodeQueueSize > 8);
    if (!waiting() || this.outputTimer !== undefined) return;
    const codec = this.codec;
    const base = this.options.firstFrameTimeoutMs ?? FIRST_FRAME_TIMEOUT_MS;
    const timeout =
      codec === "h265" && this.nextHevcFallback() !== null
        ? Math.min(base, HEVC_FALLBACK_TIMEOUT_MS)
        : base;
    this.outputTimer = setTimeout(() => {
      this.outputTimer = undefined;
      if (this.decoder !== decoder || !waiting()) return;
      if (this.riv || this.decoded === 0) this.unsupported(codec);
      else {
        this.reset();
        this.options.requestKeyframe();
      }
    }, this.decoded === 0 ? timeout : 2000);
  }

  private closeRiv() {
    this.riv?.close();
    this.riv = null;
    this.rivPending = null;
  }

  private decode(v: PendingVideo) {
    const started = performance.now();
    if (v.codec === "riv") {
      try {
        if (v.key) {
          this.closeDecoder();
          this.closeRiv();
          this.riv = new RivDecoder();
        }
        if (!this.riv) throw new Error("missing RIV session");
        const unit = this.riv.apply(v.key, v.width, v.height, v.data);
        const timestamp = v.seq * 1000;
        if (!unit) {
          const image = this.riv.present();
          this.pending.set(timestamp, started);
          if (this.decoded++ === 0) this.options.recovered("riv");
          this.draw(image, null, timestamp);
          return;
        }
        if (unit.key) this.closeDecoder();
        this.rivPending = timestamp;
        const video: PendingVideo = { ...v, ...unit };
        if (video.codec !== "h264") this.rivSoftware = false;
        this.decodeVideo(video, started);
        if (unit.key && !this.rivSoftware && this.rivPending === timestamp) {
          this.rivStartupTimer = setTimeout(() => {
            if (this.rivPending !== timestamp) return;
            if (video.codec !== "h264") { this.unsupported(video.codec); return; }
            this.closeDecoder();
            this.rivSoftware = true;
            // 只重放视频单元，不重复提交 RIV 记录或移动无损参考图。
            this.decodeVideo(video, performance.now());
          }, RIV_FIRST_PICTURE_MS);
        }
      } catch (e) {
        console.warn("can't decode RIV", e);
        if (v.key) this.unsupported("riv");
        else { this.reset(); this.options.requestKeyframe(); }
      }
      return;
    }
    if (this.riv) {
      this.closeDecoder();
      this.closeRiv();
    }
    this.rivSoftware = false;
    this.decodeVideo(v, started);
  }

  private decodeVideo(v: PendingVideo, started: number) {
    let data = v.data;
    if (v.key) {
      if (v.codec !== this.codec) {
        this.resetHevcTrials();
      }
      this.lastKey = v;
      let fmt: "annexb" | "avc" | "hvcc" = "annexb";
      let description: Uint8Array | undefined;
      let codec: string;
      if (v.codec === "h264") {
        codec = codecString("h264", v.data);
        if (h264NeedsAvc()) {
          const conv = annexBToAvc(v.data);
          if (!conv.sps || !conv.pps) { if (this.riv) return this.unsupported(v.codec); this.waitKey = true; this.options.requestKeyframe(); return; }
          description = avcC(conv.sps, conv.pps);
          data = conv.data;
          fmt = "avc";
        }
      } else if (v.codec === "h265") {
        const useHvcc = this.effectiveHevcFormat() === "hvcc";
        if (useHvcc) {
          const conv = annexBToHevc(v.data);
          if (!conv.vps || !conv.sps || !conv.pps) { if (this.riv) return this.unsupported(v.codec); this.waitKey = true; this.options.requestKeyframe(); return; }
          description = hvcC(conv.vps, conv.sps, conv.pps);
          data = conv.data;
          fmt = "hvcc";
        }
        const prefix = useHvcc ? "hvc1" : this.hevcAltPrefixTried ? this.altHevcPrefix() : undefined;
        codec = codecString("h265", v.data, {
          ...(prefix ? { prefix } : {}),
          ...(this.hevcPreferProbed ? { preferProbed: true } : {}),
        });
        this.lastHevcCodec = codec;
      } else {
        codec = codecString(v.codec, v.data);
      }
      const optLatency = this.effectiveLatency(v.codec);
      const hwAccel = this.rivSoftware ? "prefer-software" : this.effectiveHwAccel(v.codec);
      this.decoderCodecStr = `${codec}/${fmt}/${optLatency ? "ll" : "std"}`;
      const key = `${codec}/${v.width}x${v.height}/${optLatency ? "ll" : "std"}/${hwAccel}/${fmt}/${description?.join(",") ?? "annexb"}`;
      if (!this.decoder || this.decoder.state === "closed" || key !== this.configKey) {
        if (!this.configure(v.codec, codec, v.width, v.height, key, fmt, optLatency, hwAccel, description)) return;
      }
    } else if (this.waitKey || !this.decoder || this.decoder.state === "closed" || v.codec !== this.codec) {
      if (this.riv) this.reset();
      this.waitKey = true;
      this.options.requestKeyframe();
      return;
    }
    const decoder = this.decoder!;
    if (this.decoded === 0 && this.chunks >= 10 && performance.now() - this.configuredAt > 2000) {
      this.unsupported(this.codec);
      return;
    }
    const oldest = this.pending.values().next().value;
    const delayed = this.decoded > 0 && decoder.decodeQueueSize > 3 &&
      oldest !== undefined && performance.now() - oldest > MAX_LATE_MS;
    if (delayed || decoder.decodeQueueSize > MAX_DECODING) {
      if (this.decoded === 0) {
        if (performance.now() - this.configuredAt > 2000) this.unsupported(this.codec);
        else this.armOutputTimer(decoder);
        return;
      }
      this.reset();
      this.options.requestKeyframe();
      return;
    }
    if (!v.key) {
      if (this.format === "avc") data = annexBToAvc(data).data;
      else if (this.format === "hvcc") data = annexBToHevc(data).data;
    }
    this.chunks++;
    const timestamp = v.seq * 1000;
    this.pending.set(timestamp, started);
    try {
      decoder.decode(new EncodedVideoChunk({ type: v.key ? "key" : "delta", timestamp, data }));
      this.armOutputTimer(decoder);
    } catch {
      if (this.riv) { this.unsupported(v.codec); return; }
      this.reset();
      this.options.requestKeyframe();
    }
  }

  private configure(
    kind: Codec,
    codec: string,
    width: number,
    height: number,
    key: string,
    fmt: "annexb" | "avc" | "hvcc",
    optLatency: boolean,
    hwAccel: HardwareAcceleration,
    description?: Uint8Array,
  ): boolean {
    const old = this.decoder;
    this.decoder = null;
    if (old && old.state !== "closed") old.close();
    clearTimeout(this.outputTimer);
    this.outputTimer = undefined;
    this.pending.clear();
    this.codec = kind;
    this.format = fmt;
    this.chunks = this.decoded = 0;
    this.configuredAt = performance.now();
    let cropCanvas: OffscreenCanvas | null = null;
    let decoder: VideoDecoder | null = null;
    try {
      decoder = new VideoDecoder({
        output: (frame) => {
          if (this.decoder !== decoder) { frame.close(); return; }
          clearTimeout(this.outputTimer);
          this.outputTimer = undefined;
          if (this.decoded++ === 0) {
            if (kind === "h265") {
              if (this.format === "hvcc" && !h265NeedsHvcc()) markH265NeedsHvcc();
              if (this.hevcTrialNoLatency) markH265NoLatency();
              if (this.hevcTrialNoHwPref) markDecoderNoHwPref("h265");
            }
            this.options.recovered(this.riv ? "riv" : kind);
          }
          let crop: OffscreenCanvas | null = null;
          if (kind === "av1High" && (frame.format === "NV12" || frame.format?.startsWith("I42"))) {
            frame.close();
            this.unsupported(kind);
            return;
          }
          if (kind === "av1" && hasExposedPadding(frame, width, height)) {
            try {
              crop = cropCanvas ??= new OffscreenCanvas(width, height);
              const cropCtx = crop.getContext("2d", { alpha: false });
              if (!cropCtx) throw new Error("no 2D canvas");
              cropCtx.drawImage(frame, 0, 0);
            } catch (e) {
              console.warn("can't crop the decoded AV1 frame", e);
              crop = null;
            }
          }
          if (this.riv) {
            const timestamp = frame.timestamp;
            if (this.rivPending !== timestamp) { frame.close(); return; }
            clearTimeout(this.rivStartupTimer);
            this.rivStartupTimer = undefined;
            this.rivPending = null;
            if (crop) frame.close();
            try { this.draw(this.riv.present(crop ?? frame), null, timestamp); }
            catch { this.unsupported(kind); return; }
            if (this.queue.length) queueMicrotask(this.pump);
          } else this.draw(frame, crop);
          if (decoder && this.decoder === decoder) this.armOutputTimer(decoder);
        },
        error: (e) => {
          console.warn("video decoder error", e);
          if (this.decoder !== decoder) return;
          if (this.riv || this.decoded === 0) this.unsupported(kind);
          else { this.reset(); this.options.requestKeyframe(); }
        },
      });
      this.decoder = decoder;
      decoder.configure({
        codec,
        codedWidth: width,
        codedHeight: height,
        ...(optLatency ? { optimizeForLatency: true } : {}),
        hardwareAcceleration: hwAccel,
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

  private draw(frame: VideoImage, crop: OffscreenCanvas | null = null, timestamp = "timestamp" in frame ? frame.timestamp : 0) {
    let stored = false;
    try {
      const t0 = this.pending.get(timestamp);
      if (t0 !== undefined) {
        for (const pts of this.pending.keys()) {
          this.pending.delete(pts);
          if (pts === timestamp) break;
        }
        const now = performance.now();
        const ms = Math.max(0, now - t0);
        this.decodeAvg = this.decodeAvg === 0 ? ms : this.decodeAvg * 0.9 + ms * 0.1;
        this.decodeSamples.push({ at: now, ms });
        while (this.decodeSamples.length > 0 && now - this.decodeSamples[0].at > DECODE_WINDOW_MS) {
          this.decodeSamples.shift();
        }
      }

      const [w, h] = crop ? [crop.width, crop.height] : imageSize(frame);
      if (w !== this.frameW || h !== this.frameH) {
        this.frameW = w;
        this.frameH = h;
        this.options.resized(w, h);
      }
      if (this.last && "close" in this.last) this.last.close();
      this.last = frame;
      this.lastCrop = crop;
      stored = true;
      this.render(frame, crop);
      this.presented = true;
      this.options.presented?.();
    } finally {
      if (!stored && "close" in frame) frame.close();
    }
  }

  private render(frame: VideoImage, crop: OffscreenCanvas | null = null) {
    const r0 = performance.now();
    try {
      const { canvas, ctx } = this.options;
      const image: VideoImage = crop ?? frame;
      const [fw, fh] = imageSize(image);
      const plan = renderPlan(fw, fh, this.area, this.level);
      let enhanced: OffscreenCanvas | null = null;
      if (plan.enhance && !this.enhanceBroken) {
        if (this.options.enhance) {
          enhanced = this.options.enhance(image, plan.w, plan.h, this.level);
        } else {
          this.enhancer ??= new StreamEnhancer();
          enhanced = this.enhancer.render(image, plan.w, plan.h, this.level);
        }
      }
      // Downscaling also uses the GPU with sharpening off. Keep it until resampling stops.
      if (!plan.enhance && this.enhancer) {
        this.enhancer.dispose();
        this.enhancer = null;
      }
      if (canvas.width !== plan.w || canvas.height !== plan.h) {
        canvas.width = plan.w;
        canvas.height = plan.h;
      }
      if (enhanced && this.drawEnhanced(enhanced)) return;
      if (plan.w === fw && plan.h === fh) {
        ctx.drawImage(image, 0, 0);
      } else {
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = "high";
        ctx.drawImage(image, 0, 0, plan.w, plan.h);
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
