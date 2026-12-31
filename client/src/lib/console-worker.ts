import { AckCoalescer, ackMessage } from "./ack";
import type { CameraState, Codec } from "./api";
import { ScreenOutput, WebcamEncoder } from "./usb-video";
import { AudioStream } from "./audio-decoder";
import { AvSync, type AvSyncStats } from "./avsync";
import { applyDecoderProfiles, type DecoderProfiles } from "./codec";
import type { Area, EnhanceLevel } from "./enhance";
import * as media from "./media";
import { MicEncoder } from "./mic-encoder";
import { installRiv } from "./riv";
import type { RivBackend } from "./riv-module";
import { VideoPlayer, type VideoDebugStats } from "./video";

declare const self: DedicatedWorkerGlobalScope;

import type { VideoRect } from "./console";

export type ToWorker =
  | { t: "riv"; backend: RivBackend }
  | { t: "nativeVideo"; id: number; generation: number; rect: VideoRect | null }
  | { t: "nativePrepared"; id: number; ch: number; generation: number }
  | { t: "camera"; id: number; generation: number; port: MessagePort | null }
  | { t: "screenOutput"; id: number; generation: number }
  | { t: "open"; url: string }
  | { t: "suspend" }
  | { t: "close"; reason: string }
  | { t: "send"; text: string }
  | { t: "binary"; data: ArrayBuffer }
  | { t: "view"; id: number; canvas: OffscreenCanvas }
  | { t: "canvas"; id: number; stream: number; canvas: OffscreenCanvas; firstSeq?: number }
  | { t: "dropCanvas"; id: number; stream: number }
  | { t: "drop"; id: number }
  | { t: "layout"; id: number; stream: number; area: Area | null; enhance: EnhanceLevel }
  | { t: "bind"; ch: number; id: number }
  | { t: "sid"; ch: number; sid: number }
  | { t: "unbind"; ch: number }
  | { t: "sync"; id: number; on: boolean }
  | { t: "audio"; id: number; port: MessagePort | null }
  | { t: "mic"; id: number; port: MessagePort | null }
  | { t: "clock"; id: number; hostUs: number; at: number; appliedMs: number }
  | { t: "keyframe"; id: number }
  | { t: "decoderProfiles"; profiles: DecoderProfiles };

export type FromWorker =
  | { t: "screenOutput"; id: number; generation: number; state: CameraState }
  | { t: "open" }
  | { t: "closed" }
  | { t: "text"; text: string }
  | { t: "cursor"; id: number; pkt: Uint8Array }
  | { t: "size"; id: number; stream: number; w: number; h: number; firstSeq?: number }
  | { t: "undecodable"; id: number; codec: Codec; video?: Codec }
  | { t: "recovered"; id: number; codec: Codec }
  | {
      t: "stats";
      id: number;
      decodeMs: number;
      decodeMaxMs: number;
      decodeQueueSize: number;
      renderMs: number;
      enhanceLevel: EnhanceLevel;
      decoderCodec: string | null;
      sync: AvSyncStats;
    }
  | { t: "fileData"; req: number; err: number; data: Uint8Array };

const FILE_CHANNEL = 0xffffffff;

const MAX_BUFFERED = 2 * 1024 * 1024;
const MAX_BUFFERED_FILES = 512 * 1024;
const KEYFRAME_GAP_MS = 500;
const STATS_MS = 1000;

interface Chan {
  native: boolean;
  surface?: number;
  ch: number;
  view: View;
  sid: number | null;
  unacked: Map<number, number>;
  acks: Map<number, AckCoalescer>;
}

function acksOf(chan: Chan, stream: number): AckCoalescer {
  let a = chan.acks.get(stream);
  if (!a) {
    a = new AckCoalescer((seq) => ack(chan, stream, seq));
    chan.acks.set(stream, a);
  }
  return a;
}

interface Screen {
  firstSeq?: number;
  video: VideoPlayer;
  keyAt: number;
  seen: boolean;
}

class View {
  readonly id: number;
  readonly sync = new AvSync();
  readonly audio = new AudioStream();
  readonly mic = new MicEncoder((pkt) => {
    const sid = this.chan?.sid;
    if (sid != null) send(media.micMessage(sid, pkt));
  });
  readonly screens = new Map<number, Screen>();
  chan: Chan | null = null;
  camera: WebcamEncoder | null = null;
  output: ScreenOutput | null = null;

  constructor(id: number, canvas: OffscreenCanvas) {
    this.id = id;
    this.addCanvas(0, canvas);
  }

  addCanvas(stream: number, canvas: OffscreenCanvas, firstSeq?: number) {
    this.screens.get(stream)?.video.dispose();
    const id = this.id;
    const video = new VideoPlayer({
      canvas,
      ctx: canvas.getContext("2d", { alpha: false, desynchronized: true })!,
      sync: this.sync,
      requestKeyframe: () => this.requestKeyframe(stream),
      unsupported: (codec, video) => post({ t: "undecodable", id, codec, video }),
      recovered: (codec) => post({ t: "recovered", id, codec }),
      resized: (w, h) => post({ t: "size", id, stream, w, h, firstSeq }),
      presented: () => {
        if (stream === 0) this.output?.schedule();
      },
    });
    this.screens.set(stream, { video, keyAt: -Infinity, seen: false, firstSeq });
  }

  reset() {
    for (const s of this.screens.values()) {
      // Channel boundaries never reuse the previous frame, keyframe or GPU textures.
      s.video.reset(true);
      s.seen = false;
    }
    this.audio.reset();
    this.sync.reset();
    this.audio.setExtraDelay(0);
  }

  updateSync() {
    const extra = this.sync.update(performance.now());
    if (extra !== null) this.audio.setExtraDelay(extra);
  }

  requestKeyframe(stream: number) {
    const sid = this.chan?.sid;
    const screen = this.screens.get(stream);
    const now = performance.now();
    if (sid == null || !screen || now - screen.keyAt < KEYFRAME_GAP_MS) return;
    screen.keyAt = now;
    send(JSON.stringify(stream === 0 ? { cmd: "keyframe", sid } : { cmd: "keyframe", sid, stream }));
  }

  get decodeMs(): number {
    let ms = 0;
    for (const s of this.screens.values()) ms = Math.max(ms, s.video.decodeAvg);
    return ms;
  }

  debugStats(): VideoDebugStats {
    const best: VideoDebugStats = {
      decodeAvgMs: 0,
      decodeMaxMs: 0,
      decodeQueueSize: 0,
      renderMs: 0,
      enhanceLevel: "off",
      decoderCodec: null,
    };
    for (const s of this.screens.values()) {
      const st = s.video.debugStats();
      best.decodeAvgMs = Math.max(best.decodeAvgMs, st.decodeAvgMs);
      best.decodeMaxMs = Math.max(best.decodeMaxMs, st.decodeMaxMs);
      best.decodeQueueSize = Math.max(best.decodeQueueSize, st.decodeQueueSize);
      best.renderMs = Math.max(best.renderMs, st.renderMs);
      if (st.enhanceLevel !== "off") best.enhanceLevel = st.enhanceLevel;
      if (!best.decoderCodec && st.decoderCodec) best.decoderCodec = st.decoderCodec;
    }
    return best;
  }
}

let ws: WebSocket | null = null;
const views = new Map<number, View>();
const chans = new Map<number, Chan>();

if (import.meta.env.DEV) Object.assign(self, { __airhand: { views } });

function post(m: FromWorker, transfer: Transferable[] = []) {
  self.postMessage(m, { transfer });
}

const fileQueue: ArrayBuffer[] = [];
let fileTimer: ReturnType<typeof setTimeout> | null = null;

function clearFileQueue() {
  fileQueue.length = 0;
  if (fileTimer !== null) {
    clearTimeout(fileTimer);
    fileTimer = null;
  }
}

function pumpFiles() {
  if (fileTimer !== null) return;
  while (fileQueue.length > 0) {
    if (ws?.readyState !== WebSocket.OPEN) {
      clearFileQueue();
      return;
    }
    if (ws.bufferedAmount > MAX_BUFFERED_FILES) {
      fileTimer = setTimeout(() => {
        fileTimer = null;
        pumpFiles();
      }, 20);
      return;
    }
    ws.send(fileQueue.shift()!);
  }
}

function send(data: string | ArrayBuffer) {
  if (ws?.readyState !== WebSocket.OPEN) return;
  if (ws.bufferedAmount > MAX_BUFFERED) {
    ws.close(1013, "outgoing queue overflow");
    return;
  }
  ws.send(data);
}

function closeSocket(code: number, reason: string, detach: boolean) {
  const prev = ws;
  if (detach) {
    ws = null;
    clearFileQueue();
    for (const ch of [...chans.keys()]) unbind(ch);
  }
  if (!prev) return;
  if (detach) {
    prev.onopen = null;
    prev.onmessage = null;
    prev.onclose = null;
  }
  try {
    prev.close(code, reason);
  } catch {
  }
}

function open(url: string) {
  closeSocket(1000, "reopening", true);
  const s = new WebSocket(url);
  s.binaryType = "arraybuffer";
  ws = s;
  s.onopen = () => {
    if (ws !== s) return;
    post({ t: "open" });
  };
  s.onmessage = (e: MessageEvent<string | ArrayBuffer>) => {
    if (ws !== s) return;
    if (typeof e.data === "string") post({ t: "text", text: e.data });
    else onBinary(e.data);
  };
  s.onclose = () => {
    if (ws !== s) return;
    ws = null;
    clearFileQueue();
    for (const ch of [...chans.keys()]) unbind(ch);
    post({ t: "closed" });
  };
}

function onBinary(buf: ArrayBuffer) {
  if (buf.byteLength < 4) return;
  const ch = new DataView(buf).getUint32(0, true);
  if (ch === FILE_CHANNEL) {
    if (buf.byteLength < 12) return;
    const dv = new DataView(buf);
    post({ t: "fileData", req: dv.getUint32(4, true), err: dv.getUint32(8, true), data: new Uint8Array(buf, 12) }, [buf]);
    return;
  }
  const chan = chans.get(ch);
  if (!chan) return;
  const pkt = new Uint8Array(buf, 4);
  const dv = new DataView(buf, 4);
  const view = chan.view;
  switch (media.kind(dv)) {
    case media.VIDEO: {
      const stream = media.videoStream(dv);
      acksOf(chan, stream).push(dv.getUint32(4, true));
      const h = media.videoHeader(dv);
      const screen = view.screens.get(stream);
      if (stream === 0 && chan.native) break;
      if (h && screen) {
        // 换应用时仍确认上一窗口的在途帧，但绝不交给新窗口的解码器。
        if (screen.firstSeq !== undefined && ((h.seq - screen.firstSeq) | 0) < 0) break;
        screen.seen = true;
        screen.video.push(h, media.payload(pkt, dv));
      }
      break;
    }
    case media.AUDIO: {
      const a = media.audioHeader(dv);
      view.audio.push(a.start, a.captureUs, media.payload(pkt, dv));
      break;
    }
    case media.RAW_VIDEO: {
      const h = media.rawVideoHeader(dv);
      if (h) {
        acksOf(chan, h.stream).push(h.seq);
        if (h.stream === 0 && chan.native) break;
        const screen = view.screens.get(h.stream);
        if (screen) {
          if (screen.firstSeq !== undefined && ((h.seq - screen.firstSeq) | 0) < 0) break;
          screen.seen = true;
          screen.video.pushRaw(h, media.payload(pkt, dv));
        }
      }
      break;
    }
    case media.CURSOR:
      post({ t: "cursor", id: view.id, pkt }, [buf]);
      break;
  }
}

function ack(chan: Chan, stream: number, seq: number) {
  if (chan.sid === null) chan.unacked.set(stream, seq);
  else send(ackMessage(chan.sid, seq, stream));
}

function bind(ch: number, id: number) {
  const view = views.get(id);
  if (!view) return;
  if (view.chan) unbind(view.chan.ch);
  view.reset();
  const chan: Chan = { ch, view, sid: null, native: false, unacked: new Map(), acks: new Map() };
  chans.set(ch, chan);
  view.chan = chan;
}

function unbind(ch: number) {
  const chan = chans.get(ch);
  if (!chan) return;
  if (chan.surface !== undefined) send(JSON.stringify({ cmd: "videoLayout", ch, generation: chan.surface, rect: null }));
  chans.delete(ch);
  for (const a of chan.acks.values()) a.dispose();
  if (chan.view.chan === chan) {
    chan.view.camera?.close();
    chan.view.camera = null;
    chan.view.output?.close();
    chan.view.output = null;
    chan.view.chan = null;
    chan.view.reset();
  }
}

self.onmessage = (e: MessageEvent<ToWorker>) => {
  const m = e.data;
  switch (m.t) {
    case "riv": installRiv(m.backend); return;
    case "open":
      open(m.url);
      return;
    case "suspend":
      closeSocket(1000, "suspended", true);
      return;
    case "close":
      closeSocket(1013, m.reason, false);
      return;
    case "send":
      send(m.text);
      return;
    case "binary":
      fileQueue.push(m.data);
      pumpFiles();
      return;
    case "view":
      views.set(m.id, new View(m.id, m.canvas));
      return;
    case "bind":
      bind(m.ch, m.id);
      return;
    case "unbind":
      unbind(m.ch);
      return;
    case "sid": {
      const chan = chans.get(m.ch);
      if (!chan) return;
      chan.sid = m.sid;
      for (const [stream, seq] of chan.unacked) ack(chan, stream, seq);
      chan.unacked.clear();
      return;
    }
    case "decoderProfiles":
      applyDecoderProfiles(m.profiles);
      return;
  }
  const view = views.get(m.id);
  if (!view) {
    if (m.t === "audio" || m.t === "mic" || m.t === "camera") m.port?.close();
    return;
  }
  switch (m.t) {
    case "nativePrepared":
    case "nativeVideo": {
      const chan = view.chan;
      if (!chan || chan.sid === null) return;
      const screen = view.screens.get(0)!;
      if (m.t === "nativeVideo") {
        if (!m.rect && chan.surface !== m.generation) return;
        send(JSON.stringify({ cmd: "videoLayout", ch: chan.ch, generation: m.generation, rect: m.rect }));
        chan.surface = m.rect ? m.generation : undefined;
        if (m.rect) return; // 准备好前照常解码；位置变化也不用重建解码器
        // 即使 prepared 通知和取消交错，Rust 也可能已经接走几帧，必须从新关键帧恢复。
        if (chan.native) screen.video.dispose();
        chan.native = false;
      } else {
        if (chan.ch !== m.ch || chan.surface !== m.generation || chan.native) return;
        screen.video.dispose();
        chan.native = true;
      }
      // 必须排在切换命令之后；上一个解码器刚要过的关键帧可能在切换前就已经交给了它。
      screen.keyAt = -Infinity;
      view.requestKeyframe(0);
      return;
    }
    case "canvas":
      view.addCanvas(m.stream, m.canvas, m.firstSeq);
      view.requestKeyframe(m.stream);
      return;
    case "dropCanvas":
      view.screens.get(m.stream)?.video.dispose();
      view.screens.delete(m.stream);
      return;
    case "drop":
      if (view.chan) unbind(view.chan.ch);
      for (const s of view.screens.values()) s.video.dispose();
      view.audio.setPort(null);
      view.mic.setPort(null);
      views.delete(m.id);
      return;
    case "sync":
      view.sync.enabled = m.on;
      if (!m.on) for (const s of view.screens.values()) s.video.flush();
      view.updateSync();
      return;
    case "audio":
      view.audio.setPort(m.port);
      return;
    case "mic":
      view.mic.setPort(m.port);
      return;
    case "camera":
      view.camera?.close();
      view.camera = null;
      if (m.port && ws && view.chan?.sid != null) {
        view.camera = new WebcamEncoder(m.port, view.chan.sid, m.generation, ws);
      } else m.port?.close();
      return;
    case "screenOutput":
      view.output?.close();
      view.output = null;
      if (m.generation && ws && view.chan?.sid != null) {
        view.output = new ScreenOutput(ws.url, () => view.screens.get(0)?.video.latest ?? null,
          (state) => post({ t: "screenOutput", id: m.id, generation: m.generation, state }));
      }
      return;
    case "clock":
      view.sync.onAudioClock(m.hostUs, m.at - performance.timeOrigin, m.appliedMs);
      view.updateSync();
      return;
    case "keyframe":
      for (const [stream, s] of view.screens) if (stream === 0 || s.seen) view.requestKeyframe(stream);
      return;
    case "layout":
      view.screens.get(m.stream)?.video.setLayout(m.area, m.enhance);
      return;
  }
};

setInterval(() => {
  for (const v of views.values()) {
    if (v.chan) {
      const ds = v.debugStats();
      post({
        t: "stats",
        id: v.id,
        decodeMs: v.decodeMs,
        decodeMaxMs: ds.decodeMaxMs,
        decodeQueueSize: ds.decodeQueueSize,
        renderMs: ds.renderMs,
        enhanceLevel: ds.enhanceLevel,
        decoderCodec: ds.decoderCodec,
        sync: v.sync.stats(),
      });
    }
  }
}, STATS_MS);
