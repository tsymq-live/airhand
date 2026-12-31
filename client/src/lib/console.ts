import type {
  AppInfo,
  Codec,
  Command,
  ConnectOptions,
  DeviceStatusUpdate,
  FileEntry,
  FileError,
  Problem,
  ServerMeta,
  ServerState,
  SessionEvent,
  SessionInfo,
} from "./api";
import { FILE_ERRORS, type LocalFiles } from "./files";

function fileError(e: unknown): FileError {
  return typeof e === "string" && (FILE_ERRORS as string[]).includes(e) ? (e as FileError) : "io";
}
import type { AvSyncStats } from "./avsync";
import type { DecoderProfiles } from "./codec";
import type { FromWorker, ToWorker } from "./console-worker";
import type { Area, EnhanceLevel } from "./enhance";
import ConsoleWorker from "./console-worker?worker";

export interface ViewDebugStats {
  decodeMaxMs?: number;
  decodeQueueSize?: number;
  renderMs?: number;
  enhanceLevel?: string;
  decoderCodec?: string | null;
  wsRttMs?: number | null;
}

export interface VideoRect { x: number; y: number; w: number; h: number }
export type NativeVideoStatus =
  | { state: "prepared" }
  | { state: "ready"; width: number; height: number }
  | { state: "stats"; decodeMs: number; presentedFps: number }
  | { state: "failed" };

export interface ViewOutput {
  nativeVideo(generation: number, status: NativeVideoStatus): void;
  screenOutput(generation: number, state: import("./api").CameraState): void;
  size(stream: number, w: number, h: number, firstSeq?: number): void;
  cursor(pkt: Uint8Array): void;
  undecodable(codec: Codec, video?: Codec): void;
  recovered(codec: Codec): void;
  stats(decodeMs: number, sync: AvSyncStats, debug?: ViewDebugStats): void;
}

export interface MediaView {
  setNativeVideo(generation: number, rect: VideoRect | null): void;
  readonly id: number;
  setSync(on: boolean): void;
  setAudio(port: MessagePort | null): void;
  setCamera(generation: number, port: MessagePort | null): void;
  setScreenOutput(generation: number): void;
  setMic(port: MessagePort | null): void;
  audioClock(hostUs: number, localMs: number, appliedMs: number): void;
  requestKeyframe(): void;
  addCanvas(stream: number, canvas: HTMLCanvasElement, firstSeq?: number): void;
  removeCanvas?(stream: number): void;
  setLayout(stream: number, area: Area | null, enhance: EnhanceLevel): void;
  dispose(): void;
}

type Incoming =
  | { type: "nativeVideo"; ch: number; generation: number; status: NativeVideoStatus }
  | { type: "reply"; id: number; ok?: unknown; err?: Problem }
  | { type: "server"; state: ServerState }
  | { type: "event"; ch: number; event: SessionEvent }
  | { type: "hostOnline"; code: number }
  | ({ type: "deviceStatus" } & DeviceStatusUpdate)
  | ({ type: "serverMeta" } & ServerMeta)
  | { type: "fileList"; req: number; path: string[] }
  | { type: "fileRead"; req: number; path: string[]; offset: number; len: number };

const BINARY_FILE = 3;
const NO_ERROR = 0xffffffff;
const KEEP_LOCAL = 2;
const MAX_LOCAL_TOTAL = 16;
const READ_TIMEOUT_MS = 120_000;

interface Pending {
  resolve: (v: unknown) => void;
  reject: (e: Problem) => void;
  timer: ReturnType<typeof setTimeout>;
}

interface Chan {
  view: MediaView | null;
  sid: number | null;
  onEvent: (ev: SessionEvent) => void;
}

interface OfferedFiles {
  sid: number;
  files: LocalFiles;
  activeReads: number;
  expired: boolean;
}

export const LOST: Problem = { kind: "consoleLost" };
const RECONNECT_MAX_MS = 5000;
const PING_MS = 2000;
const CALL_TIMEOUT_MS = 30_000;
const MAX_PENDING = 128;

export class ConsoleLink {
  private readonly url: () => Promise<string>;
  private readonly worker: Worker;
  private connected = false;
  private suspended = false;
  private openGen = 0;
  private retries = 0;
  private reopenTimer: ReturnType<typeof setTimeout> | null = null;
  private pingTimer: ReturnType<typeof setInterval> | null = null;
  private pinging = false;
  private nextId = 1;
  private nextCh = 1;
  private nextView = 1;
  private pending = new Map<number, Pending>();
  private openWaiters: (() => void)[] = [];
  private chans = new Map<number, Chan>();
  private views = new Map<number, ViewOutput>();
  private status: ServerState = { state: "connecting" };
  private statusListeners = new Set<(s: ServerState) => void>();
  private onlineListeners = new Set<(code: number) => void>();
  private deviceStatusListeners = new Set<(u: DeviceStatusUpdate) => void>();
  private serverMetaListeners = new Set<(m: ServerMeta) => void>();
  private rtt: number | null = null;
  private local: OfferedFiles[] = [];
  private reads = new Map<number, { resolve: (d: Uint8Array) => void; reject: (e: FileError) => void; timer: ReturnType<typeof setTimeout> }>();
  private nextRead = 1;

  constructor(url: () => Promise<string>) {
    this.url = url;
    this.worker = new ConsoleWorker();
    if (typeof document !== "undefined") void import("./riv-module").then(async ({ rivBackend }) => {
      const backend = await rivBackend;
      if (backend) this.post({ t: "riv", backend });
    });
    this.worker.onmessage = (e: MessageEvent<FromWorker>) => this.onWorker(e.data);
    this.worker.onerror = (e) => {
      console.warn("console worker error", e);
      this.onClose();
    };
    void this.open();
    this.startPing();
  }

  private startPing() {
    if (this.pingTimer !== null) return;
    this.pingTimer = setInterval(() => void this.ping(), PING_MS);
  }

  private stopPing() {
    if (this.pingTimer === null) return;
    if (typeof clearInterval === "function") clearInterval(this.pingTimer);
    this.pingTimer = null;
  }

  setSuspended(suspended: boolean): void {
    if (suspended) {
      if (this.suspended) return;
      this.suspended = true;
      this.openGen++;
      this.stopPing();
      if (this.reopenTimer !== null) {
        clearTimeout(this.reopenTimer);
        this.reopenTimer = null;
      }
      this.retries = 0;
      this.resetConnectionState(false);
      this.post({ t: "suspend" });
      return;
    }
    const wasSuspended = this.suspended;
    this.suspended = false;
    this.startPing();
    if (wasSuspended || !this.connected) {
      this.retries = 0;
      if (wasSuspended) this.setStatus({ state: "connecting" });
      void this.open();
    }
  }

  private async open() {
    if (this.suspended) return;
    if (this.reopenTimer !== null) {
      clearTimeout(this.reopenTimer);
      this.reopenTimer = null;
    }
    const gen = ++this.openGen;
    try {
      const url = await this.url();
      if (this.suspended || gen !== this.openGen) return;
      this.post({ t: "open", url });
    } catch (e) {
      if (this.suspended || gen !== this.openGen) return;
      console.warn("can't get the console's address", e);
      this.reopen();
    }
  }

  private reopen() {
    if (this.suspended || this.reopenTimer !== null) return;
    const delay = Math.min(500 * 2 ** this.retries, RECONNECT_MAX_MS);
    this.retries++;
    this.reopenTimer = setTimeout(() => {
      this.reopenTimer = null;
      void this.open();
    }, delay);
  }

  private resetConnectionState(emitClosed: boolean) {
    this.connected = false;
    this.pinging = false;
    this.rtt = null;
    for (const e of this.local) e.expired = true;
    this.local = [];
    for (const r of this.reads.values()) {
      clearTimeout(r.timer);
      r.reject("closed");
    }
    this.reads.clear();
    for (const p of this.pending.values()) {
      clearTimeout(p.timer);
      p.reject(LOST);
    }
    this.pending.clear();
    const chans = [...this.chans.values()];
    this.chans.clear();
    if (emitClosed) {
      for (const c of chans) if (c.sid !== null) c.onEvent({ type: "closed", reason: LOST, retry: true });
    }
  }

  private onClose() {
    if (this.suspended) return;
    if (!this.connected && this.reopenTimer !== null) return;
    this.resetConnectionState(true);
    this.setStatus({ state: "disconnected", reason: LOST });
    this.reopen();
  }

  private whenOpen(): Promise<void> {
    if (this.connected) return Promise.resolve();
    return new Promise((resolve) => this.openWaiters.push(resolve));
  }

  private post(m: ToWorker, transfer: Transferable[] = []) {
    this.worker.postMessage(m, transfer);
  }

  private call<T>(cmd: string, args: object = {}, closeOnTimeout = false): Promise<T> {
    if (!this.connected) return Promise.reject(LOST);
    if (this.pending.size >= MAX_PENDING) {
      return Promise.reject(LOST);
    }
    const id = this.nextId++;
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(LOST);
        if (closeOnTimeout) this.post({ t: "close", reason: "command timeout" });
      }, CALL_TIMEOUT_MS);
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject, timer });
      this.post({ t: "send", text: JSON.stringify({ id, cmd, ...args }) });
    });
  }

  private notify(c: Command): Promise<void> {
    if (!this.connected) return Promise.reject(LOST);
    this.post({ t: "send", text: JSON.stringify(c) });
    return Promise.resolve();
  }

  private setStatus(s: ServerState) {
    this.status = s;
    for (const l of this.statusListeners) l(s);
  }

  private async ping() {
    if (this.suspended || !this.connected || this.pinging) return;
    this.pinging = true;
    const t0 = performance.now();
    try {
      await this.call("ping", {}, true);
      const ms = performance.now() - t0;
      this.rtt = this.rtt === null ? ms : this.rtt * 0.7 + ms * 0.3;
    } catch {
      return;
    } finally {
      this.pinging = false;
    }
  }

  private onWorker(m: FromWorker) {
    switch (m.t) {
      case "open": {
        if (this.suspended) return;
        if (this.reopenTimer !== null) {
          clearTimeout(this.reopenTimer);
          this.reopenTimer = null;
        }
        this.connected = true;
        this.retries = 0;
        const waiters = this.openWaiters;
        this.openWaiters = [];
        for (const w of waiters) w();
        return;
      }
      case "closed":
        this.onClose();
        return;
      case "text":
        this.onText(m.text);
        return;
      case "cursor":
        this.views.get(m.id)?.cursor(m.pkt);
        return;
      case "size":
        this.views.get(m.id)?.size(m.stream, m.w, m.h, m.firstSeq);
        return;
      case "undecodable":
        this.views.get(m.id)?.undecodable(m.codec, m.video);
        return;
      case "recovered":
        this.views.get(m.id)?.recovered(m.codec);
        return;
      case "screenOutput":
        this.views.get(m.id)?.screenOutput(m.generation, m.state);
        return;
      case "stats":
        this.views.get(m.id)?.stats(m.decodeMs, m.sync, {
          decodeMaxMs: m.decodeMaxMs,
          decodeQueueSize: m.decodeQueueSize,
          renderMs: m.renderMs,
          enhanceLevel: m.enhanceLevel,
          decoderCodec: m.decoderCodec ?? null,
          wsRttMs: this.rtt,
        });
        return;
      case "fileData": {
        const r = this.reads.get(m.req);
        if (!r) return;
        this.reads.delete(m.req);
        clearTimeout(r.timer);
        if (m.err === NO_ERROR) r.resolve(m.data);
        else r.reject(FILE_ERRORS[m.err] ?? "io");
        return;
      }
    }
  }

  private onText(text: string) {
    let msg: Incoming;
    try {
      msg = JSON.parse(text) as Incoming;
    } catch {
      return;
    }
    switch (msg.type) {
      case "reply": {
        const p = this.pending.get(msg.id);
        if (!p) return;
        this.pending.delete(msg.id);
        clearTimeout(p.timer);
        if (msg.err !== undefined) p.reject(msg.err);
        else p.resolve(msg.ok);
        return;
      }
      case "server":
        this.setStatus(msg.state);
        return;
      case "nativeVideo": {
        const view = this.chans.get(msg.ch)?.view;
        if (!view) return;
        this.views.get(view.id)?.nativeVideo(msg.generation, msg.status);
        if (msg.status.state === "prepared") {
          this.post({ t: "nativePrepared", id: view.id, ch: msg.ch, generation: msg.generation });
        }
        return;
      }
      case "event":
        this.onEvent(msg.ch, msg.event);
        return;
      case "hostOnline":
        for (const l of this.onlineListeners) l(msg.code);
        return;
      case "deviceStatus":
        for (const l of this.deviceStatusListeners)
          l({ deviceId: msg.deviceId, code: msg.code, online: msg.online, name: msg.name, os: msg.os });
        return;
      case "serverMeta":
        for (const l of this.serverMetaListeners) l({ apiUrl: msg.apiUrl, account: msg.account });
        return;
      case "fileList":
        void this.answerList(msg.req, msg.path);
        return;
      case "fileRead":
        void this.answerRead(msg.req, msg.path, msg.offset, msg.len);
        return;
    }
  }

  private localFor(path: string[]): OfferedFiles | null {
    for (let i = this.local.length - 1; i >= 0; i--) {
      const entry = this.local[i];
      if (!entry.expired && entry.files.has(path[0] ?? "")) return entry;
    }
    return null;
  }

  private pruneLocal() {
    const perSid = new Map<number, number>();
    let liveTotal = 0;
    for (let i = this.local.length - 1; i >= 0; i--) {
      const entry = this.local[i];
      if (entry.expired) continue;
      const count = perSid.get(entry.sid) ?? 0;
      if (count >= KEEP_LOCAL || liveTotal >= MAX_LOCAL_TOTAL) {
        entry.expired = true;
      } else {
        perSid.set(entry.sid, count + 1);
        liveTotal++;
      }
    }
    this.local = this.local.filter((e) => !e.expired || e.activeReads > 0);
  }

  private async answerList(req: number, path: string[]) {
    let reply: object;
    try {
      const entry = this.localFor(path);
      if (!entry) throw "expired";
      entry.activeReads++;
      try {
        reply = { cmd: "fileListed", req, entries: await entry.files.list(path) };
      } finally {
        entry.activeReads--;
        this.local = this.local.filter((e) => !e.expired || e.activeReads > 0);
      }
    } catch (e) {
      reply = { cmd: "fileListed", req, error: fileError(e) };
    }
    this.post({ t: "send", text: JSON.stringify(reply) });
  }

  private async answerRead(req: number, path: string[], offset: number, len: number) {
    let data: Uint8Array = new Uint8Array(0);
    let err = NO_ERROR;
    try {
      const entry = this.localFor(path);
      if (!entry) throw "expired";
      entry.activeReads++;
      try {
        data = await entry.files.read(path, offset, len);
      } finally {
        entry.activeReads--;
        this.local = this.local.filter((e) => !e.expired || e.activeReads > 0);
      }
    } catch (e) {
      err = FILE_ERRORS.indexOf(fileError(e));
    }
    const buf = new ArrayBuffer(9 + data.length);
    const dv = new DataView(buf);
    dv.setUint8(0, BINARY_FILE);
    dv.setUint32(1, req, true);
    dv.setUint32(5, err, true);
    new Uint8Array(buf, 9).set(data);
    this.post({ t: "binary", data: buf }, [buf]);
  }

  private onEvent(ch: number, ev: SessionEvent) {
    const chan = this.chans.get(ch);
    if (!chan) return;
    if (ev.type === "stats" && ev.rttMs !== null && this.rtt !== null) ev = { ...ev, rttMs: ev.rttMs + this.rtt };
    if (ev.type === "closed") this.unbind(ch);
    chan.onEvent(ev);
  }

  private unbind(ch: number) {
    const chan = this.chans.get(ch);
    if (chan && this.chans.delete(ch)) {
      this.post({ t: "unbind", ch });
      if (chan.sid !== null) {
        for (const e of this.local) {
          if (e.sid === chan.sid) e.expired = true;
        }
        this.local = this.local.filter((e) => !e.expired || e.activeReads > 0);
      }
    }
  }

  async appInfo(): Promise<AppInfo> {
    for (;;) {
      await this.whenOpen();
      try {
        return await this.call<AppInfo>("appInfo");
      } catch (e) {
        if (e !== LOST) throw e;
      }
    }
  }

  async serverStatus(): Promise<ServerState> {
    return this.status;
  }

  onServerStatus(cb: (s: ServerState) => void): () => void {
    this.statusListeners.add(cb);
    return () => void this.statusListeners.delete(cb);
  }

  onHostOnline(cb: (code: number) => void): () => void {
    this.onlineListeners.add(cb);
    return () => void this.onlineListeners.delete(cb);
  }

  onDeviceStatus(cb: (u: DeviceStatusUpdate) => void): () => void {
    this.deviceStatusListeners.add(cb);
    return () => void this.deviceStatusListeners.delete(cb);
  }

  onServerMeta(cb: (m: ServerMeta) => void): () => void {
    this.serverMetaListeners.add(cb);
    return () => void this.serverMetaListeners.delete(cb);
  }

  setDecoderProfiles(profiles: DecoderProfiles): void {
    this.post({ t: "decoderProfiles", profiles });
  }

  view(canvas: HTMLCanvasElement, out: ViewOutput): MediaView {
    const id = this.nextView++;
    const offscreen = canvas.transferControlToOffscreen();
    this.views.set(id, out);
    this.post({ t: "view", id, canvas: offscreen }, [offscreen]);
    return {
      id,
      setSync: (on) => this.post({ t: "sync", id, on }),
      setAudio: (port) => this.post({ t: "audio", id, port }, port ? [port] : []),
      setCamera: (generation, port) => this.post({ t: "camera", id, generation, port }, port ? [port] : []),
      setScreenOutput: (generation) => this.post({ t: "screenOutput", id, generation }),
      setMic: (port) => this.post({ t: "mic", id, port }, port ? [port] : []),
      audioClock: (hostUs, localMs, appliedMs) =>
        this.post({ t: "clock", id, hostUs, at: performance.timeOrigin + localMs, appliedMs }),
      requestKeyframe: () => this.post({ t: "keyframe", id }),
      addCanvas: (stream, canvas, firstSeq) => {
        const offscreen = canvas.transferControlToOffscreen();
        this.post({ t: "canvas", id, stream, canvas: offscreen, firstSeq }, [offscreen]);
      },
      removeCanvas: (stream) => this.post({ t: "dropCanvas", id, stream }),
      setNativeVideo: (generation, rect) => this.post({ t: "nativeVideo", id, generation, rect }),
      setLayout: (stream, area, enhance) => this.post({ t: "layout", id, stream, area, enhance }),
      dispose: () => {
        this.views.delete(id);
        this.post({ t: "drop", id });
      },
    };
  }

  async connect(
    code: string,
    opts: ConnectOptions,
    view: MediaView | null,
    onEvent: (ev: SessionEvent) => void,
    clipboard: boolean,
  ): Promise<SessionInfo> {
    const ch = this.nextCh++;
    const chan: Chan = { sid: null, view, onEvent };
    this.chans.set(ch, chan);
    if (view) this.post({ t: "bind", ch, id: view.id });
    try {
      const info = await this.call<SessionInfo>("connect", { ...opts, code, ch, clipboard });
      chan.sid = info.sid;
      if (this.chans.get(ch) === chan) this.post({ t: "sid", ch, sid: info.sid });
      return info;
    } catch (e) {
      this.unbind(ch);
      throw e;
    }
  }

  async disk(sid:number, remote:boolean, action:import("./api").DiskOp) {
    const reply = await this.call<import("./api").DiskReply>("disk", {sid,remote,action});
    if (reply.error) throw reply.error;
    return reply;
  }

  forwardClipboard(source:number,sid:number,clip:number) {
    return this.call<void>("forwardClipboard", {source,sid,clip});
  }

  prepareForward(sid:number, source:number, clip:number, entry:FileEntry) {
    return this.call<number>("prepareForward", {sid,source,clip,entry});
  }

  async preparePicked(sid:number, files:LocalFiles) {
    const entry = {sid, files, activeReads:0, expired:false};
    this.local.push(entry);
    this.pruneLocal();
    try {
      return await this.call<number>("preparePicked", {sid,entry:files.items()[0]});
    } catch (error) {
      this.local = this.local.filter(x=>x!==entry);
      throw error;
    }
  }

  async offerFiles(sid: number, files: LocalFiles): Promise<void> {
    const entry: OfferedFiles = { sid, files, activeReads: 0, expired: false };
    this.local.push(entry);
    this.pruneLocal();
    try {
      await this.call<void>("offerFiles", { sid, items: files.items() });
    } catch (e) {
      entry.expired = true;
      this.local = this.local.filter((x) => !x.expired || x.activeReads > 0);
      throw e;
    }
  }

  async remoteList(sid: number, clip: number, path: string[], recursive: boolean): Promise<FileEntry[]> {
    const r = await this.call<{ entries: FileEntry[]; error: FileError | null }>("remoteList", {
      sid,
      clip,
      path,
      recursive,
    });
    if (r.error) throw r.error;
    return r.entries;
  }

  remoteRead(
    sid: number,
    clip: number,
    file: number,
    path: string[],
    size: number,
    mtime: number | null,
    offset: number,
    len: number,
  ): Promise<Uint8Array> {
    if (!this.connected) return Promise.reject("closed" satisfies FileError);
    const req = this.nextRead++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.reads.delete(req);
        reject("closed" satisfies FileError);
      }, READ_TIMEOUT_MS);
      this.reads.set(req, { resolve, reject, timer });
      this.post({
        t: "send",
        text: JSON.stringify({ cmd: "remoteRead", sid, clip, file, req, path, size, mtime, offset, len }),
      });
    });
  }

  remoteClose(sid: number, file: number) {
    if (this.connected) this.post({ t: "send", text: JSON.stringify({ cmd: "remoteClose", sid, file }) });
  }

  command(c: Command): Promise<void> {
    switch (c.cmd) {
      case "input":
      case "ack":
      case "terminalInput":
      case "terminalAck":
      case "terminalResize":
      case "telemetry":
        return this.notify(c);
      case "disconnect":
        for (const [ch, chan] of this.chans) if (chan.sid === c.sid) this.unbind(ch);
        return this.notify(c);
      default:
        return this.call<void>(c.cmd, c);
    }
  }
}
