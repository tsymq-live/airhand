import assert from "node:assert/strict";
import { test } from "node:test";
import fs from "node:fs";
import vm from "node:vm";
import { stripTypeScriptTypes } from "node:module";
import { ACK_INTERVAL_MS, AckCoalescer, ackMessage } from "../src/lib/ack.ts";
import { AvSync } from "../src/lib/avsync.ts";
import * as media from "../src/lib/media.ts";

function load(file: string, sandbox: object, exports: string[]) {
  const source = fs.readFileSync(new URL(`../src/lib/${file}`, import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const js = stripTypeScriptTypes(source).replace(/\bexport\s+/g, "").replace(/import\.meta\.env\.DEV/g, "false")
    + exports.map((e) => `\nglobalThis.${e} = ${e};`).join("");
  vm.runInNewContext(js, sandbox);
}

const plain = (v: unknown) => JSON.parse(JSON.stringify(v));
const tick = () => new Promise((r) => setTimeout(r, 0));

function linkHarness(opts: {
  setTimeout?: typeof setTimeout;
  clearTimeout?: typeof clearTimeout;
  setInterval?: typeof setInterval;
  clearInterval?: typeof clearInterval;
  url?: () => Promise<string>;
} = {}) {
  const posted: any[] = [];
  let worker: any;
  let intervalFn: (() => void) | null = null;
  let nextIntervalId = 1;
  const sandbox: any = {
    console, JSON, performance,
    FILE_ERRORS: ["notFound", "denied", "changed", "io", "tooLarge", "expired", "invalid", "busy", "tooMany", "closed"],
    setTimeout: opts.setTimeout ?? setTimeout,
    clearTimeout: opts.clearTimeout ?? clearTimeout,
    setInterval: opts.setInterval ?? ((fn: () => void) => { intervalFn = fn; return nextIntervalId++; }),
    clearInterval: opts.clearInterval ?? (() => {}),
    ConsoleWorker: class {
      onmessage: ((e: { data: unknown }) => void) | null = null;
      onerror: ((e: unknown) => void) | null = null;
      constructor() { worker = this; }
      postMessage(m: any) { posted.push(m); }
    },
  };
  load("console.ts", sandbox, ["ConsoleLink", "LOST"]);
  const link = new sandbox.ConsoleLink(opts.url ?? (async () => "ws://127.0.0.1:1/token"));
  const fromWorker = (m: unknown) => worker.onmessage({ data: m });
  const text = (m: unknown) => fromWorker({ t: "text", text: JSON.stringify(m) });
  const sent = () => posted.filter((m) => m.t === "send").map((m) => JSON.parse(m.text));
  return { link, posted, fromWorker, text, sent, worker, triggerPing: () => intervalFn?.(), LOST: sandbox.LOST };
}

const settings = { fps: 30, bitrateKbps: 4000, maxShort: 1080, adaptive: true, codec: "h264" };
const opts = { resume: null, hostKey: "ab".repeat(32), pairing: "482913", settings, audio: true };

test("连接：先把 ch 绑到画面上再发 connect，回复之后告诉 Worker sid；事件按 ch 交给会话，结束时解绑", async () => {
  const h = linkHarness();
  await tick();
  assert.deepEqual(plain(h.posted), [{ t: "open", url: "ws://127.0.0.1:1/token" }]);
  h.fromWorker({ t: "open" });

  const out: any[] = [];
  const canvas = { transferControlToOffscreen: () => ({ offscreen: true }) };
  const view = h.link.view(canvas, {
    size: (stream: number, w: number, hh: number) => out.push(["size", stream, w, hh]),
    cursor: () => {}, undecodable: () => {}, recovered: () => {}, stats: () => {},
  });
  assert.deepEqual(plain(h.posted.at(-1)), { t: "view", id: view.id, canvas: { offscreen: true } });
  h.fromWorker({ t: "size", id: view.id, stream: 0, w: 1920, h: 1080 });
  assert.deepEqual(out, [["size", 0, 1920, 1080]]);
  view.setLayout(0, { w: 1600, h: 900 }, "low");
  assert.deepEqual(plain(h.posted.at(-1)), { t: "layout", id: view.id, stream: 0, area: { w: 1600, h: 900 }, enhance: "low" });
  view.addCanvas(1, { transferControlToOffscreen: () => ({ second: true }) });
  assert.deepEqual(plain(h.posted.at(-1)), { t: "canvas", id: view.id, stream: 1, canvas: { second: true } });
  view.setLayout(1, null, "off");
  assert.deepEqual(plain(h.posted.at(-1)), { t: "layout", id: view.id, stream: 1, area: null, enhance: "off" });

  const events: any[] = [];
  const connected = h.link.connect("123456", opts, view, (ev: any) => events.push(ev), true);
  const bind = h.posted.findIndex((m) => m.t === "bind");
  const send = h.posted.findIndex((m) => m.t === "send");
  assert.ok(bind >= 0 && bind < send, "先绑定，会话的第一批数据可能比回复先到");
  const call = h.sent()[0];
  assert.deepEqual(call, { id: call.id, cmd: "connect", ...opts, code: "123456", ch: h.posted[bind].ch, clipboard: true });
  const ch = call.ch;

  h.text({ type: "event", ch, event: { type: "clipboard", text: "hi" } });
  h.text({ type: "reply", id: call.id, ok: { sid: 5 } });
  assert.equal((await connected).sid, 5);
  assert.deepEqual(plain(h.posted.at(-1)), { t: "sid", ch, sid: 5 });
  h.text({ type: "event", ch: ch + 1, event: { type: "clipboard", text: "hi" } });
  assert.deepEqual(events.map((e) => e.type), ["clipboard"]);

  void h.link.command({ cmd: "input", sid: 5, events: [{ type: "releaseAll" }] });
  assert.deepEqual(h.sent().at(-1), { cmd: "input", sid: 5, events: [{ type: "releaseAll" }] });
  const keyframe = h.link.command({ cmd: "keyframe", sid: 5 });
  const k = h.sent().at(-1);
  assert.equal(k.cmd, "keyframe");
  h.text({ type: "reply", id: k.id, err: { kind: "noSession" } });
  await assert.rejects(keyframe, (e: any) => e.kind === "noSession");

  h.text({ type: "event", ch, event: { type: "closed", reason: { kind: "hostEnded" }, retry: false } });
  assert.equal(events.at(-1).type, "closed");
  assert.deepEqual(plain(h.posted.at(-1)), { t: "unbind", ch });
  h.text({ type: "event", ch, event: { type: "clipboard", text: "hi" } });
  assert.equal(events.length, 2);
});

test("断开会话时解绑；与控制端服务的连接断了：等着的命令失败，会话收到可以重试的 closed，然后重连", async () => {
  const h = linkHarness();
  await tick();
  h.fromWorker({ t: "open" });
  const statuses: any[] = [];
  h.link.onServerStatus((s: any) => statuses.push(s));
  h.text({ type: "server", state: { state: "connected" } });
  const view = h.link.view({ transferControlToOffscreen: () => ({}) }, {});

  const a: any[] = [];
  const first = h.link.connect("111111", opts, view, (ev: any) => a.push(ev), false);
  h.text({ type: "reply", id: h.sent()[0].id, ok: { sid: 1 } });
  await first;
  void h.link.command({ cmd: "disconnect", sid: 1 });
  assert.deepEqual(plain(h.posted.at(-2)), { t: "unbind", ch: h.sent()[0].ch });

  const b: any[] = [];
  const live = h.link.connect("222222", opts, view, (ev: any) => b.push(ev), false);
  h.text({ type: "reply", id: h.sent().at(-1).id, ok: { sid: 2 } });
  await live;
  const pending = h.link.connect("333333", opts, view, () => assert.fail("还没连上的会话由 connect 失败告诉它"), false);

  const opened = h.posted.filter((m) => m.t === "open").length;
  h.fromWorker({ t: "closed" });
  await assert.rejects(pending, (e: any) => e === h.LOST);
  assert.deepEqual(plain(b), [{ type: "closed", reason: { kind: "consoleLost" }, retry: true }]);
  assert.deepEqual(plain(statuses.at(-1)), { state: "disconnected", reason: { kind: "consoleLost" } });
  await assert.rejects(h.link.command({ cmd: "input", sid: 2, events: [] }), (e: any) => e === h.LOST);
  await new Promise((r) => setTimeout(r, 600));
  assert.equal(h.posted.filter((m) => m.t === "open").length, opened + 1, "过一会儿重连");
});

function workerHarness() {
  const posted: { m: any; transfer: unknown[] }[] = [];
  const sockets: any[] = [];
  const players: any[] = [];
  const mics: any[] = [];
  const appliedProfiles: any[] = [];
  const audioExtraDelays: number[] = [];
  const self: any = { postMessage: (m: any, o: { transfer: unknown[] }) => posted.push({ m, transfer: o.transfer }) };
  class FakeSocket {
    static OPEN = 1;
    readyState = 0;
    bufferedAmount = 0;
    sent: unknown[] = [];
    closed: unknown[] | null = null;
    binaryType = "";
    url: string;
    onopen: (() => void) | null = () => {};
    onmessage: ((e: { data: unknown }) => void) | null = () => {};
    onclose: (() => void) | null = () => {};
    constructor(url: string) { this.url = url; sockets.push(this); }
    send(d: unknown) { this.sent.push(d); }
    close(...args: unknown[]) { this.closed = args; }
  }
  const sandbox: any = {
    self, console, JSON, performance, setTimeout, clearTimeout,
    setInterval: () => 0,
    WebSocket: FakeSocket,
    AckCoalescer, ackMessage, AvSync, media,
    applyDecoderProfiles: (p: any) => appliedProfiles.push(p),
    supportedDecoders: async () => [],
    AudioStream: class {
      push() {}
      reset() {}
      setPort() {}
      setExtraDelay(ms: number) { audioExtraDelays.push(ms); }
    },
    MicEncoder: class {
      out: (pkt: Uint8Array) => void;
      ports: unknown[] = [];
      constructor(out: (pkt: Uint8Array) => void) { this.out = out; mics.push(this); }
      setPort(p: unknown) { this.ports.push(p); }
    },
    VideoPlayer: class {
      decodeAvg = 0;
      pushed: number[] = [];
      raw: unknown[] = [];
      resets = 0;
      options: any;
      constructor(options: any) { this.options = options; players.push(this); }
      layouts: unknown[] = [];
      disposed = 0;
      push(h: { seq: number }) { this.pushed.push(h.seq); }
      pushRaw(h: unknown, data: Uint8Array) { this.raw.push([h, [...data]]); }
      reset() { this.resets++; }
      dispose() { this.disposed++; }
      setLayout(area: unknown, level: unknown) { this.layouts.push([area, level]); }
      flush() {}
    },
  };
  load("console-worker.ts", sandbox, []);
  const toWorker = (m: unknown) => self.onmessage({ data: m });
  return { posted, sockets, players, mics, appliedProfiles, audioExtraDelays, toWorker };
}

function packet(ch: number, kind: number, seq: number, payload = [7]) {
  const hlen = kind === media.VIDEO ? media.VIDEO_HEADER_LEN : media.HEADER_LEN;
  const b = new Uint8Array(4 + hlen + payload.length);
  const dv = new DataView(b.buffer);
  dv.setUint32(0, ch, true);
  b[4] = kind;
  b[5] = 1;
  b[7] = hlen;
  dv.setUint32(8, seq, true);
  b.set(payload, 4 + hlen);
  return b.buffer;
}

const acks = (ws: any) => ws.sent.filter((d: unknown) => d instanceof ArrayBuffer).map((d: ArrayBuffer) => [...new Uint8Array(d)]);

test("Worker：媒体包按 ch 交给画面，画面一到就确认（sid 还不知道时等知道了再补），光标交给主线程", async () => {
  const w = workerHarness();
  w.toWorker({ t: "open", url: "ws://127.0.0.1:1/token" });
  const ws = w.sockets[0];
  assert.equal(ws.binaryType, "arraybuffer");
  ws.readyState = 1;
  ws.onopen();
  assert.deepEqual(plain(w.posted.map((p) => p.m)), [{ t: "open" }]);

  const canvas = { width: 16, height: 9, getContext: () => ({}) };
  w.toWorker({ t: "view", id: 1, canvas });
  w.toWorker({ t: "bind", ch: 3, id: 1 });
  const player = w.players[0];
  assert.equal(player.resets, 1, "新的连接从头开始");

  ws.onmessage({ data: packet(3, media.VIDEO, 9) });
  assert.deepEqual(player.pushed, [9]);
  assert.deepEqual(acks(ws), [], "还不知道 sid");
  w.toWorker({ t: "sid", ch: 3, sid: 5 });
  assert.deepEqual(acks(ws), [[...new Uint8Array(ackMessage(5, 9))]]);

  ws.onmessage({ data: packet(3, media.VIDEO, 10) });
  ws.onmessage({ data: packet(3, media.VIDEO, 11) });
  await new Promise((r) => setTimeout(r, ACK_INTERVAL_MS + 20));
  assert.deepEqual(acks(ws).at(-1), [...new Uint8Array(ackMessage(5, 11))]);
  assert.ok(acks(ws).length <= 3);

  const odd = packet(3, media.VIDEO, 12);
  new Uint8Array(odd)[6] = 9;
  ws.onmessage({ data: odd });
  await new Promise((r) => setTimeout(r, ACK_INTERVAL_MS + 20));
  assert.deepEqual(acks(ws).at(-1), [...new Uint8Array(ackMessage(5, 12))]);
  assert.deepEqual(player.pushed, [9, 10, 11]);

  const cursor = packet(3, media.CURSOR, 0);
  ws.onmessage({ data: cursor });
  const c = w.posted.at(-1)!;
  assert.equal(c.m.t, "cursor");
  assert.equal(c.m.id, 1);
  assert.equal(c.m.pkt.byteOffset, 4);
  assert.equal(c.transfer.length, 1);
  assert.equal(c.transfer[0], cursor);

  ws.onmessage({ data: '{"type":"server"}' });
  assert.deepEqual(plain(w.posted.at(-1)!.m), { t: "text", text: '{"type":"server"}' });
  ws.onmessage({ data: packet(4, media.VIDEO, 1) });
  assert.deepEqual(player.pushed, [9, 10, 11]);

  w.toWorker({ t: "bind", ch: 6, id: 1 });
  ws.onmessage({ data: packet(3, media.VIDEO, 13) });
  ws.onmessage({ data: packet(6, media.VIDEO, 1) });
  assert.deepEqual(player.pushed, [9, 10, 11, 1]);

  w.toWorker({ t: "send", text: '{"cmd":"input"}' });
  assert.equal(ws.sent.at(-1), '{"cmd":"input"}');

  ws.onclose();
  assert.deepEqual(plain(w.posted.at(-1)!.m), { t: "closed" });
  ws.onmessage({ data: packet(6, media.VIDEO, 2) });
  assert.deepEqual(player.pushed, [9, 10, 11, 1]);
});

test("Worker：关键帧不管是解码出错要的还是主线程要的，都在这里一起限流；还不知道 sid 时不要", async () => {
  const w = workerHarness();
  w.toWorker({ t: "open", url: "ws://x" });
  const ws = w.sockets[0];
  ws.readyState = 1;
  w.toWorker({ t: "view", id: 1, canvas: { width: 16, height: 9, getContext: () => ({}) } });
  w.toWorker({ t: "bind", ch: 3, id: 1 });
  const decoder = () => w.players[0].options.requestKeyframe();
  const sent = () => ws.sent.filter((d: unknown) => typeof d === "string").map((d: string) => JSON.parse(d));

  decoder();
  w.toWorker({ t: "keyframe", id: 1 });
  assert.deepEqual(sent(), [], "还没连上");
  w.toWorker({ t: "sid", ch: 3, sid: 5 });
  w.toWorker({ t: "keyframe", id: 1 });
  assert.deepEqual(sent(), [{ cmd: "keyframe", sid: 5 }]);
  decoder();
  w.toWorker({ t: "keyframe", id: 1 });
  assert.equal(sent().length, 1);
  await new Promise((r) => setTimeout(r, 520));
  decoder();
  assert.equal(sent().length, 2);
});

test("Worker：显示方式交给画面；报给主线程的是画面的大小；画面不要了连最后一帧也放掉", () => {
  const w = workerHarness();
  w.toWorker({ t: "view", id: 1, canvas: { width: 16, height: 9, getContext: () => ({}) } });
  const player = w.players[0];
  w.toWorker({ t: "layout", id: 1, stream: 0, area: { w: 1920, h: 1080 }, enhance: "medium" });
  assert.deepEqual(plain(player.layouts), [[{ w: 1920, h: 1080 }, "medium"]]);
  player.options.resized(1280, 720);
  assert.deepEqual(plain(w.posted.at(-1)!.m), { t: "size", id: 1, stream: 0, w: 1280, h: 720 });
  w.toWorker({ t: "layout", id: 1, stream: 2, area: null, enhance: "off" });
  w.toWorker({ t: "drop", id: 1 });
  assert.equal(player.disposed, 1);
  w.toWorker({ t: "layout", id: 1, stream: 0, area: null, enhance: "off" });
  assert.equal(player.layouts.length, 1, "画面已经不在了");
});

test("Worker：多屏时每一路画面一个解码器，按包头里的第几路交给它，各路分别确认、分别要关键帧", async () => {
  const w = workerHarness();
  w.toWorker({ t: "open", url: "ws://x" });
  const ws = w.sockets[0];
  ws.readyState = 1;
  const canvas = () => ({ width: 16, height: 9, getContext: () => ({}) });
  w.toWorker({ t: "view", id: 1, canvas: canvas() });
  w.toWorker({ t: "bind", ch: 3, id: 1 });
  w.toWorker({ t: "canvas", id: 1, stream: 1, canvas: canvas() });
  const [first, second] = w.players;
  const on = (stream: number, seq: number) => {
    const p = packet(3, media.VIDEO, seq);
    new Uint8Array(p)[4 + 12] = stream;
    return p;
  };
  ws.onmessage({ data: on(1, 7) });
  ws.onmessage({ data: on(0, 3) });
  ws.onmessage({ data: on(2, 5) });
  assert.deepEqual(first.pushed, [3]);
  assert.deepEqual(second.pushed, [7]);
  w.toWorker({ t: "sid", ch: 3, sid: 5 });
  const sorted = acks(ws).map((a: number[]) => a.join(",")).sort();
  assert.deepEqual(sorted, [ackMessage(5, 3, 0), ackMessage(5, 7, 1), ackMessage(5, 5, 2)].map((b) => [...new Uint8Array(b)].join(",")).sort());
  second.options.resized(1280, 1024);
  assert.deepEqual(plain(w.posted.at(-1)!.m), { t: "size", id: 1, stream: 1, w: 1280, h: 1024 });
  const sent = () => ws.sent.filter((d: unknown) => typeof d === "string").map((d: string) => JSON.parse(d));
  second.options.requestKeyframe();
  first.options.requestKeyframe();
  assert.deepEqual(sent(), [{ cmd: "keyframe", sid: 5, stream: 1 }, { cmd: "keyframe", sid: 5 }]);
  second.options.requestKeyframe();
  assert.equal(sent().length, 2);
  await new Promise((r) => setTimeout(r, 520));
  w.toWorker({ t: "keyframe", id: 1 });
  assert.deepEqual(sent().slice(2), [{ cmd: "keyframe", sid: 5 }, { cmd: "keyframe", sid: 5, stream: 1 }]);
  w.toWorker({ t: "bind", ch: 4, id: 1 });
  assert.ok(first.resets >= 2 && second.resets >= 1);
  w.toWorker({ t: "drop", id: 1 });
  assert.equal(first.disposed + second.disposed, 2);
});

test("Worker：本机麦克风编好的声音包按会话的 sid 发给控制端服务（还不知道 sid 时丢掉），端口交给编码器", () => {
  const w = workerHarness();
  w.toWorker({ t: "open", url: "ws://x" });
  const ws = w.sockets[0];
  ws.readyState = 1;
  w.toWorker({ t: "view", id: 1, canvas: { width: 16, height: 9, getContext: () => ({}) } });
  const mic = w.mics[0];
  const port = { close() {} };
  w.toWorker({ t: "mic", id: 1, port });
  assert.deepEqual(mic.ports, [port]);
  const pkt = Uint8Array.of(3, 1, 0, 24);
  mic.out(pkt);
  assert.deepEqual(acks(ws), [], "还没连上");
  w.toWorker({ t: "bind", ch: 3, id: 1 });
  mic.out(pkt);
  assert.deepEqual(acks(ws), [], "还不知道 sid");
  w.toWorker({ t: "sid", ch: 3, sid: 5 });
  mic.out(pkt);
  assert.deepEqual(acks(ws), [[...new Uint8Array(media.micMessage(5, pkt))]]);
  w.toWorker({ t: "drop", id: 1 });
  assert.deepEqual(mic.ports, [port, null]);
  let closed = false;
  w.toWorker({ t: "mic", id: 1, port: { close() { closed = true; } } });
  assert.ok(closed);
});

test("Worker：发不出去的积压太多就断开", () => {
  const w = workerHarness();
  w.toWorker({ t: "open", url: "ws://x" });
  const ws = w.sockets[0];
  ws.readyState = 1;
  ws.bufferedAmount = 3 * 1024 * 1024;
  w.toWorker({ t: "send", text: "{}" });
  assert.deepEqual(ws.sent, []);
  assert.equal(ws.closed[0], 1013);
});

test("deviceStatus 与 serverMeta 消息会推给对应监听者并支持取消订阅", async () => {
  const h = linkHarness();
  await tick();
  h.fromWorker({ t: "open" });

  const statuses: any[] = [];
  const metas: any[] = [];
  const offStatus = h.link.onDeviceStatus((u: any) => statuses.push(u));
  const offMeta = h.link.onServerMeta((m: any) => metas.push(m));

  h.text({
    type: "serverMeta",
    apiUrl: "https://relay.example.com:8443",
    account: { userId: "u1", username: "alice" },
  });
  h.text({
    type: "deviceStatus",
    deviceId: "dev1",
    code: 654321,
    online: true,
    name: "Studio PC",
    os: "Windows",
  });

  offStatus();
  offMeta();

  h.text({
    type: "deviceStatus",
    deviceId: "dev1",
    code: 0,
    online: false,
    name: "Studio PC",
    os: "Windows",
  });
  h.text({
    type: "serverMeta",
    apiUrl: null,
    account: null,
  });

  assert.deepEqual(plain(metas), [
    {
      apiUrl: "https://relay.example.com:8443",
      account: { userId: "u1", username: "alice" },
    },
  ]);
  assert.deepEqual(plain(statuses), [
    {
      deviceId: "dev1",
      code: 654321,
      online: true,
      name: "Studio PC",
      os: "Windows",
    },
  ]);
});

test("Worker：decoderProfiles 消息同步到 codec，dropCanvas 只销毁对应流，unbind 重置音频额外延迟，open 替换旧连接并屏蔽过期回调", () => {
  const w = workerHarness();
  const canvas = () => ({ width: 16, height: 9, getContext: () => ({}) });

  w.toWorker({ t: "decoderProfiles", profiles: { h264: { codec: "avc1.640028", optimizeForLatency: true } } });
  assert.deepEqual(plain(w.appliedProfiles), [{ h264: { codec: "avc1.640028", optimizeForLatency: true } }]);

  w.toWorker({ t: "open", url: "ws://one" });
  const ws1 = w.sockets[0];
  const savedOnOpen = ws1.onopen;
  const savedOnMsg = ws1.onmessage;
  const savedOnClose = ws1.onclose;
  ws1.readyState = 1;

  w.toWorker({ t: "view", id: 1, canvas: canvas() });
  w.toWorker({ t: "canvas", id: 1, stream: 1, canvas: canvas() });
  const [p0, p1] = w.players;
  w.toWorker({ t: "bind", ch: 9, id: 1 });
  assert.deepEqual(w.audioExtraDelays, [0]);
  w.toWorker({ t: "unbind", ch: 9 });
  assert.deepEqual(w.audioExtraDelays, [0, 0]);

  w.toWorker({ t: "dropCanvas", id: 1, stream: 1 });
  assert.equal(p0.disposed, 0);
  assert.equal(p1.disposed, 1);

  w.toWorker({ t: "open", url: "ws://two" });
  const ws2 = w.sockets[1];
  assert.equal(ws1.closed[0], 1000);
  const postedCount = w.posted.length;
  savedOnOpen?.();
  savedOnMsg?.({ data: '{"type":"server"}' });
  savedOnClose?.();
  assert.equal(w.posted.length, postedCount, "旧 WebSocket 回调必须被忽略");
  ws2.readyState = 1;
  ws2.onopen?.();
  assert.deepEqual(plain(w.posted.at(-1)!.m), { t: "open" });
});

test("ConsoleLink：普通 RPC 超时与 MAX_PENDING 仅拒绝调用不关连接，ping 超时才关闭连接；offerFiles 按 sid 淘汰并保留活跃读取、unbind 时清理", async () => {
  const timers = new Map<number, { fn: () => void; ms: number }>();
  let nextTimerId = 1;
  const h = linkHarness({
    setTimeout: ((fn: () => void, ms = 0) => {
      const id = nextTimerId++;
      timers.set(id, { fn, ms });
      return id;
    }) as typeof setTimeout,
    clearTimeout: ((id: number) => {
      timers.delete(id);
    }) as typeof clearTimeout,
  });
  await tick();
  h.fromWorker({ t: "open" });

  const rpc = h.link.command({ cmd: "keyframe", sid: 5 });
  for (const [id, t] of [...timers.entries()]) {
    if (t.ms >= 30_000) { timers.delete(id); t.fn(); }
  }
  await assert.rejects(rpc, (e: any) => e === h.LOST);
  assert.equal(h.posted.some((m) => m.t === "close"), false);

  h.triggerPing();
  for (const [id, t] of [...timers.entries()]) {
    if (t.ms >= 30_000) { timers.delete(id); t.fn(); }
  }
  assert.ok(h.posted.some((m) => m.t === "close" && m.reason === "command timeout"));

  const closeBeforeMax = h.posted.filter((m) => m.t === "close").length;
  const inflight: Promise<unknown>[] = [];
  for (let i = 0; i < 128; i++) inflight.push(h.link.command({ cmd: "keyframe", sid: 5 }));
  await assert.rejects(h.link.command({ cmd: "keyframe", sid: 5 }), (e: any) => e === h.LOST);
  assert.equal(h.posted.filter((m) => m.t === "close").length, closeBeforeMax);
  for (const r of h.sent().filter((c) => c.cmd === "keyframe" && c.id)) {
    h.text({ type: "reply", id: r.id, ok: {} });
  }
  await Promise.allSettled(inflight);

  const view = h.link.view({ transferControlToOffscreen: () => ({}) }, {});
  void h.link.connect("111111", opts, view, () => {}, false);
  const c1 = h.sent().find((m) => m.cmd === "connect" && m.code === "111111");
  h.text({ type: "reply", id: c1.id, ok: { sid: 1 } });

  void h.link.connect("222222", opts, view, () => {}, false);
  const c2 = h.sent().find((m) => m.cmd === "connect" && m.code === "222222");
  h.text({ type: "reply", id: c2.id, ok: { sid: 2 } });

  let releaseList!: () => void;
  const gate = new Promise<void>((res) => { releaseList = res; });
  const offer = (name: string, wait?: Promise<void>) => ({
    items: () => [{ path: [name], kind: "dir", size: 0, mtime: null }],
    has: (n: string) => n === name,
    list: async () => { if (wait) await wait; return [{ path: [name], kind: "dir", size: 0, mtime: null }]; },
    read: async () => new Uint8Array(0),
  });

  const pF1 = h.link.offerFiles(1, offer("f1.txt", gate));
  h.text({ type: "reply", id: h.sent().at(-1).id, ok: {} });
  await pF1;

  h.text({ type: "fileList", req: 10, path: ["f1.txt"] });

  for (const name of ["f2.txt", "f3.txt"]) {
    const p = h.link.offerFiles(1, offer(name));
    h.text({ type: "reply", id: h.sent().at(-1).id, ok: {} });
    await p;
  }
  const pOther = h.link.offerFiles(2, offer("other.txt"));
  h.text({ type: "reply", id: h.sent().at(-1).id, ok: {} });
  await pOther;

  releaseList();
  await tick();
  const list10 = h.sent().find((m) => m.cmd === "fileListed" && m.req === 10);
  assert.equal(list10.error, undefined);
  assert.equal(list10.entries.length, 1);

  h.text({ type: "fileList", req: 11, path: ["f1.txt"] });
  await tick();
  assert.equal(h.sent().find((m) => m.cmd === "fileListed" && m.req === 11).error, "expired");

  h.text({ type: "event", ch: c1.ch, event: { type: "closed", reason: { kind: "hostEnded" }, retry: false } });
  h.text({ type: "fileList", req: 12, path: ["f2.txt"] });
  h.text({ type: "fileList", req: 13, path: ["other.txt"] });
  await tick();
  assert.equal(h.sent().find((m) => m.cmd === "fileListed" && m.req === 12).error, "expired");
  assert.equal(h.sent().find((m) => m.cmd === "fileListed" && m.req === 13).error, undefined);
});

test("ConsoleLink.setDecoderProfiles 在无视图时也能向 Worker 同步探测到的解码器配置", async () => {
  const h = linkHarness();
  const w = workerHarness();
  const profiles = { h265: { codec: "hev1.1.6.L120.B0", optimizeForLatency: false } };

  h.link.setDecoderProfiles(profiles);
  assert.deepEqual(plain(h.posted.at(-1)), { t: "decoderProfiles", profiles });

  w.toWorker({ t: "decoderProfiles", profiles });
  assert.deepEqual(plain(w.appliedProfiles), [profiles]);
});

test("Worker：RAW_VIDEO 包转发给 pushRaw 并照常发送 seq ack", () => {
  const w = workerHarness();
  w.toWorker({ t: "open", url: "ws://127.0.0.1:1/token" });
  const ws = w.sockets[0];
  ws.readyState = 1;
  ws.onopen();

  const canvas = { width: 16, height: 9, getContext: () => ({}) };
  w.toWorker({ t: "view", id: 1, canvas });
  w.toWorker({ t: "bind", ch: 3, id: 1 });
  w.toWorker({ t: "sid", ch: 3, sid: 7 });

  const b = new Uint8Array(4 + media.RAW_HEADER_LEN + 6);
  const dv = new DataView(b.buffer);
  dv.setUint32(0, 3, true);
  b[4] = media.RAW_VIDEO;
  b[5] = 0;
  b[6] = media.RAW_PIX_NV12;
  b[7] = 1;
  dv.setUint32(8, 77, true);
  dv.setBigUint64(12, 8888n, true);
  dv.setUint32(20, 4, true);
  dv.setUint32(24, 2, true);
  dv.setUint32(28, 4, true);
  dv.setUint32(32, 2, true);
  b.set([1, 2, 3, 4, 5, 6], 4 + media.RAW_HEADER_LEN);

  ws.onmessage({ data: b.buffer });
  assert.deepEqual(plain(w.players[0].raw), [
    [
      {
        stream: 0,
        pixFmt: media.RAW_PIX_NV12,
        key: true,
        seq: 77,
        tsUs: 8888,
        codedWidth: 4,
        codedHeight: 2,
        displayWidth: 4,
        displayHeight: 2,
      },
      [1, 2, 3, 4, 5, 6],
    ],
  ]);
  assert.deepEqual(acks(ws), [[...new Uint8Array(ackMessage(7, 77, 0))]]);
});

test("ConsoleLink.setSuspended 停止心跳与重连、取消未决地址解析并屏蔽 consoleLost；恢复时立即重连", async () => {
  let intervalCount = 0;
  const clearedIntervals: number[] = [];
  let reconnectTimers = 0;
  const h = linkHarness({
    setInterval: () => ++intervalCount,
    clearInterval: (id: number) => clearedIntervals.push(id),
    setTimeout: ((fn: () => void, ms = 0) => {
      if (ms >= 500 && ms <= 5000) reconnectTimers++;
      return setTimeout(fn, ms);
    }) as typeof setTimeout,
  });
  await tick();
  assert.equal(intervalCount, 1);
  assert.equal(h.posted.filter((m) => m.t === "open").length, 1);

  const statuses: any[] = [];
  h.link.onServerStatus((s: any) => statuses.push(s));
  h.fromWorker({ t: "open" });
  h.text({ type: "server", state: { state: "connected" } });

  h.link.setSuspended(true);
  assert.deepEqual(plain(h.posted.at(-1)), { t: "suspend" });
  assert.deepEqual(clearedIntervals, [1]);
  assert.equal(statuses.some((s) => s.state === "disconnected"), false, "主动挂起不得触发 consoleLost");

  // 重复挂起应为幂等，且挂起期间的 closed / open 事件均被忽略
  h.link.setSuspended(true);
  assert.equal(h.posted.filter((m) => m.t === "suspend").length, 1);
  const timersBeforeClosed = reconnectTimers;
  h.fromWorker({ t: "closed" });
  h.fromWorker({ t: "open" });
  assert.equal(reconnectTimers, timersBeforeClosed);
  assert.equal(statuses.some((s) => s.state === "disconnected"), false);

  h.link.setSuspended(false);
  assert.deepEqual(plain(statuses.at(-1)), { state: "connecting" });
  assert.equal(intervalCount, 2);
  await tick();
  assert.equal(h.posted.filter((m) => m.t === "open").length, 2);

  // 未决的 url() 在挂起后才返回时应被取消，不再发送 open
  let resolveUrl!: (u: string) => void;
  const pendingUrl = linkHarness({
    url: () => new Promise<string>((r) => { resolveUrl = r; }),
  });
  pendingUrl.link.setSuspended(true);
  resolveUrl("ws://127.0.0.1:99/late");
  await tick();
  assert.equal(pendingUrl.posted.some((m) => m.t === "open"), false);
});

test("Worker：收到 suspend 时解绑通道、以 1000 关闭 WebSocket 并忽略过期回调", () => {
  const w = workerHarness();
  w.toWorker({ t: "open", url: "ws://127.0.0.1:1/token" });
  const ws = w.sockets[0];
  const savedOnOpen = ws.onopen;
  const savedOnMsg = ws.onmessage;
  const savedOnClose = ws.onclose;
  ws.readyState = 1;
  ws.onopen();

  w.toWorker({ t: "view", id: 1, canvas: { width: 16, height: 9, getContext: () => ({}) } });
  w.toWorker({ t: "bind", ch: 5, id: 1 });

  w.toWorker({ t: "suspend" });
  assert.deepEqual(ws.closed, [1000, "suspended"]);
  assert.equal(ws.onopen, null);
  assert.equal(ws.onmessage, null);
  assert.equal(ws.onclose, null);

  const count = w.posted.length;
  savedOnOpen?.();
  savedOnMsg?.({ data: '{"type":"server"}' });
  savedOnClose?.();
  assert.equal(w.posted.length, count);
});

test("Worker：canvas 带 firstSeq 时丢弃旧 VIDEO 和 RAW_VIDEO 帧但仍确认 seq，从 firstSeq 起恢复渲染并携带 size.firstSeq", async () => {
  const w = workerHarness();
  w.toWorker({ t: "open", url: "ws://127.0.0.1:1/token" });
  const ws = w.sockets[0];
  ws.readyState = 1;
  ws.onopen();

  const canvas = () => ({ width: 16, height: 9, getContext: () => ({}) });
  w.toWorker({ t: "view", id: 1, canvas: canvas() });
  w.toWorker({ t: "bind", ch: 3, id: 1 });
  w.toWorker({ t: "sid", ch: 3, sid: 7 });

  w.toWorker({ t: "canvas", id: 1, stream: 0, canvas: canvas(), firstSeq: 10 });
  const sent = () => ws.sent.filter((d: unknown) => typeof d === "string").map((d: string) => JSON.parse(d));
  assert.deepEqual(sent(), [{ cmd: "keyframe", sid: 7 }]);

  ws.onmessage({ data: packet(3, media.VIDEO, 8) });
  ws.onmessage({ data: packet(3, media.VIDEO, 9) });
  assert.deepEqual(w.players[1].pushed, []);
  await new Promise((r) => setTimeout(r, ACK_INTERVAL_MS + 20));
  assert.deepEqual(acks(ws).at(-1), [...new Uint8Array(ackMessage(7, 9))]);

  ws.onmessage({ data: packet(3, media.VIDEO, 10) });
  assert.deepEqual(w.players[1].pushed, [10]);
  w.players[1].options.resized(800, 600);
  assert.deepEqual(plain(w.posted.at(-1)!.m), { t: "size", id: 1, stream: 0, w: 800, h: 600, firstSeq: 10 });

  w.toWorker({ t: "canvas", id: 1, stream: 0, canvas: canvas(), firstSeq: 80 });
  const rawPkt = (seq: number) => {
    const b = new Uint8Array(4 + media.RAW_HEADER_LEN + 6);
    const dv = new DataView(b.buffer);
    dv.setUint32(0, 3, true);
    b[4] = media.RAW_VIDEO;
    b[5] = 0;
    b[6] = media.RAW_PIX_NV12;
    b[7] = 1;
    dv.setUint32(8, seq, true);
    dv.setBigUint64(12, 8888n, true);
    dv.setUint32(20, 4, true);
    dv.setUint32(24, 2, true);
    dv.setUint32(28, 4, true);
    dv.setUint32(32, 2, true);
    b.set([1, 2, 3, 4, 5, 6], 4 + media.RAW_HEADER_LEN);
    return b.buffer;
  };

  ws.onmessage({ data: rawPkt(77) });
  assert.deepEqual(w.players[2].raw, []);
  await new Promise((r) => setTimeout(r, ACK_INTERVAL_MS + 20));
  assert.deepEqual(acks(ws).at(-1), [...new Uint8Array(ackMessage(7, 77, 0))]);

  ws.onmessage({ data: rawPkt(80) });
  assert.equal(w.players[2].raw.length, 1);
  assert.equal((w.players[2].raw[0] as any)[0].seq, 80);
});
