import { readDefaults } from "../src/lib/connection-defaults.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import fs from "node:fs";
import vm from "node:vm";
import { stripTypeScriptTypes } from "node:module";
import { ConnectionAttempt } from "../src/lib/connection-attempt.ts";
import { isMutableNoticeKind, VIRTUAL_SCALES, MUTABLE_NOTICE_KINDS } from "../src/lib/device-prefs.ts";
import { isValidUnlockPin } from "../src/lib/devices.ts";
import { renderPlan } from "../src/lib/enhance.ts";
import { fitSize, stricter, viewMaxShort } from "../src/lib/fit.ts";
import { rivVideoMask } from "../src/lib/riv.ts";
import * as media from "../src/lib/media.ts";
import { hitTest, layoutTiles, placeDisplays } from "../src/lib/screens.ts";
import { LocalCursor } from "../src/lib/cursor.ts";
import { RemoteInput } from "../src/lib/input.ts";

function loadRecovers(): Record<string, string> {
  const src = fs.readFileSync(new URL("../src/lib/messages.ts", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const js = stripTypeScriptTypes(src).replace(/\bexport\s+/g, "") + "\nglobalThis.RECOVERS = RECOVERS;";
  const box: any = { t: (k: string) => k };
  vm.runInNewContext(js, box);
  return box.RECOVERS;
}
const RECOVERS = loadRecovers();

const plain = (v: unknown) => JSON.parse(JSON.stringify(v));

function fakeCanvas() {
  const style: any = {};
  const px = (v: string | undefined) => parseFloat(v ?? "0") || 0;
  return {
    style,
    removed: false,
    remove() { this.removed = true; },
    getBoundingClientRect: () => ({ left: px(style.left), top: px(style.top), width: px(style.width), height: px(style.height) }),
  };
}

function fakePopout(w: number, h: number) {
  const p: any = {
    screen: { style: {}, addEventListener() {}, focus() {}, getBoundingClientRect: () => ({ left: 0, top: 0 }) },
    root: {
      classList: { add() {} },
      addEventListener() {},
      ownerDocument: { pointerLockElement: null, addEventListener() {} },
    },
    viewport: { w, h }, dpr: 1, closed: false, hidden: false,
    onClosed: null, onResize: null, onVisibilityChange: null, onChange: null,
    hide(v: boolean) {
      p.hidden = v;
      p.onVisibilityChange?.();
    },
    focus() {},
    close() {
      if (p.closed) return;
      p.closed = true;
      p.onClosed?.();
    },
  };
  return p;
}

function sessionHarness(connect?: (code: string, resume: any, opts: any) => Promise<any>, dpr = 1) {
  const source = fs.readFileSync(new URL("../src/lib/session.ts", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const js = stripTypeScriptTypes(source).replace(/\bexport\s+/g, "") + "\nglobalThis.RemoteSession = RemoteSession;";
  let sink: any;
  let resolve: (value: any) => void = () => {};
  const calls: any[] = [];
  const timers: (() => void)[] = [];
  const storeState: any = { sessions: [], enhance: "off", systemCursor: false, decoders: ["h264"] };
  const sandbox: any = { console, performance, clearTimeout, setTimeout, queueMicrotask, ConnectionAttempt, OS: "win",
    fitSize, stricter, viewMaxShort, renderPlan, media, hitTest, layoutTiles, placeDisplays, RemoteInput, devicePixelRatio: dpr,
    readDefaults, isMutableNoticeKind, VIRTUAL_SCALES, MUTABLE_NOTICE_KINDS, RECOVERS, isValidUnlockPin,
    codecUsable: () => true, bestCodec: () => "h264", hevcProbeStatus: () => "supported:test",
    nativeDecodeCodecs: () => [], canFallbackToNativeDecoder: () => false,
    enableNativeDecoder: () => false, disableNativeDecoder() {},
    store: { get: () => storeState },
    MAX_PADS: 4,
    gamepads: {
      claim: () => calls.push(["claim"]),
      release: () => calls.push(["release"]),
      resync: () => calls.push(["resync"]),
      rumble: (_s: any, pad: number, large: number, small: number) => calls.push(["rumble", pad, large, small]),
    },
    toProblem: (e: any) => e,
    api: {
      connect: (c: any, o: any, _view: any, onEvent: any) => {
        sink = onEvent;
        return connect ? connect(c, o.resume, o) : new Promise(res => { resolve = res; });
      },
      command: async (c: any) => {
        calls.push(
          c.cmd === "settings" ? [c.cmd, c.sid, c.settings]
          : c.cmd === "mic" ? [c.cmd, c.sid, c.enabled]
          : c.cmd === "privacy" ? [c.cmd, c.sid, c.on]
          : c.cmd === "view" ? [c.cmd, c.sid, plain(c.streams)]
          : c.cmd === "application" ? [c.cmd, c.sid, c.window]
          : [c.cmd, c.sid],
        );
      },
    },
    window: { setTimeout: (fn: () => void) => { timers.push(fn); return timers.length; } },
  };
  vm.runInNewContext(js, sandbox);
  const session = Object.create(sandbox.RemoteSession.prototype);
  Object.assign(session, {
    codecFailures: new Set(),
    attempt: new ConnectionAttempt(), disposed: false, sid: null, state: "connecting", settings: {},
    mainVideo: "active", videoMode: "active",
    sentView: null, viewAt: -Infinity, viewport: null, displays: [], currentDisplay: 0,
    shown: [0], maxStreams: 1, allDisplays: false, wantName: null, sentLayouts: [],
    canvases: [fakeCanvas()], canvasHome: [null], screen: { style: {}, getBoundingClientRect: () => ({ left: 0, top: 0 }) },
    newCanvas(home: any) { const c: any = fakeCanvas(); c.home = home; return c; },
    popouts: new Map(), opening: new Map(),
    view: { setSync() {}, setAudio() {}, setLayout() {}, dispose() {}, addCanvas() {}, requestKeyframe() { calls.push(["keyframe"]); } },
    frames: [{ w: 16, h: 9 }],
    input: { cursor: { set() {}, attach() {}, detach() {} }, reset() {} },
    cursorSlots: new Map(), resume: null, hostKey: null, safety: null, pairing: null,
    onlineAt: -1, attemptAt: 0, retries: 0,
    blockingNotice: null, toastNotice: null, toolbarNoticeSeq: 0, noOpus: false,
    activeToolbarNotices: new Map(), sessionDismissed: new Set(), mutedNotices: new Set(),
    mutedNoticesTouched: false, toastSeq: 0, audioToastShown: false, noOpusToastShown: false,
    sessionToasted: new Set(),
    emit() {}, syncAudio() {}, syncMic() {}, applySyncState() {}, onConnected() { calls.push("connected"); },
  });
  return { session, create: (_mode?: string, _prefs?: unknown, _opts?: unknown) => {
    const created = Object.create(sandbox.RemoteSession.prototype);
    Object.assign(created, {
      codecFailures: new Set(),
      attempt: new ConnectionAttempt(), disposed: false, sid: null, state: "connecting", settings: {},
      mainVideo: "active", videoMode: "active", sentView: null, viewAt: -Infinity, viewport: null,
      displays: [], currentDisplay: 0, shown: [0], maxStreams: 1, allDisplays: false, wantName: null,
      sentLayouts: [], canvases: [fakeCanvas()], canvasHome: [null],
      screen: { style: {}, getBoundingClientRect: () => ({ left: 0, top: 0 }) },
      newCanvas(home: any) { const c: any = fakeCanvas(); c.home = home; return c; },
      popouts: new Map(), opening: new Map(),
      view: { setSync() {}, setAudio() {}, setLayout() {}, dispose() {}, addCanvas() {}, requestKeyframe() {} },
      audio: { disable() {} },
      scroller: { detach() {} },
      frames: [{ w: 16, h: 9 }], input: { cursor: { set() {}, attach() {}, detach() {} }, reset() {}, releaseAll() {}, dispose() {} },
      cursorSlots: new Map(), resume: null, hostKey: null, safety: null, pairing: null, onlineAt: -1,
      attemptAt: 0, retries: 0, blockingNotice: null, toastNotice: null, toolbarNoticeSeq: 0, noOpus: false,
      activeToolbarNotices: new Map(), sessionDismissed: new Set(), mutedNotices: new Set(),
      mutedNoticesTouched: false, toastSeq: 0, audioToastShown: false, noOpusToastShown: false,
      sessionToasted: new Set(), emit() {}, syncAudio() {}, syncMic() {}, applySyncState() {},
      onConnected() { calls.push("connected"); },
    });
    return created;
  }, calls, timers, store: storeState, sandbox, event: (ev: any) => sink(ev), resolve: () => resolve({ sid: 7, resume: [], hostName: "host", hostOs: "Android" }) };
}

test("Ctrl / Command 互换只在 Mac 控制 Mac 或 Windows 桌面时可用", () => {
  const h = sessionHarness();
  const s = h.session;
  s.hostPlatform = "windows";
  assert.equal(s.canSwapCtrlCommand, false);
  h.sandbox.OS = "mac";
  assert.equal(s.canSwapCtrlCommand, true);
  s.setSwapCtrlCommand(true);
  assert.equal(s.swapCtrlCommand, true);
  s.application = true;
  assert.equal(s.canSwapCtrlCommand, false);
  s.setSwapCtrlCommand(false);
  assert.equal(s.swapCtrlCommand, true);
  s.hostPlatform = "mac";
  assert.equal(s.canSwapCtrlCommand, true);
});

test("文字分块保留 emoji 的代理对，每块都能独立编码成 UTF-8", () => {
  const { session } = sessionHarness();
  const pieces: string[] = [];
  session.input = { enqueue(events: any[]) { pieces.push(...events.map(e => e.text)); } };
  const text = "x".repeat(511) + "😀" + "𠮷".repeat(600) + "\r\n末尾";
  session.sendText(text);
  assert.equal(pieces.join(""), text.replace(/\r\n/g, "\r"));
  for (const piece of pieces) {
    assert.ok(Array.from(piece).length <= 512);
    assert.equal(Buffer.from(piece, "utf8").toString("utf8"), piece);
  }
});

test("Closed before connect reply cannot resurrect SID, erase reason or remember a device", async () => {
  const h = sessionHarness();
  const connecting = h.session.start();
  h.event({ type: "closed", reason: { kind: "codeChanged" }, retry: false });
  h.resolve();
  await connecting;
  assert.equal(h.session.state, "closed");
  assert.equal(h.session.sid, null);
  assert.equal(h.session.closedReason.kind, "codeChanged");
  assert.deepEqual(h.calls, [["disconnect", 7]]);
});

test("按显示区域请求分辨率：空闲时马上发，连续变化时停下来再发，原始大小时不限", () => {
  const h = sessionHarness();
  const s = h.session;
  Object.assign(s, {
    sid: 7, scaleMode: "fit", interactive: true,
    settings: { fps: 30, bitrateKbps: 4000, maxShort: 1080, adaptive: true, codec: "h264" },
    displays: [{ index: 0, name: "A", width: 2880, height: 1800 }], viewport: { w: 1600, h: 1000 },
  });
  const views = () => h.calls.filter((c) => c[0] === "view").map((c) => c[2]);

  s.updateView();
  assert.deepEqual(views(), [[{ display: 0, maxShort: 1000 }]], "空闲时马上发");
  s.updateView();
  assert.equal(views().length, 1, "没变不重发");

  s.viewport = { w: 1500, h: 900 };
  s.updateView();
  s.viewport = { w: 1400, h: 850 };
  s.updateView();
  assert.equal(views().length, 1);
  h.timers.at(-1)!();
  assert.deepEqual(views().at(-1), [{ display: 0, maxShort: 850 }]);

  s.settings = { ...s.settings, maxShort: 720 };
  s.pushSettings();
  assert.equal(h.calls.filter((c) => c[0] === "settings").at(-1)[2].maxShort, 720);

  s.scaleMode = "native";
  s.viewAt = -Infinity;
  s.updateView();
  assert.deepEqual(views().at(-1), [{ display: 0, maxShort: 0 }]);
});

test("多屏：同时看所有显示器时每一路按它在拼好的画面里的大小要分辨率，选了的那个在第 0 路；切换马上发", () => {
  const h = sessionHarness();
  const s = h.session;
  const displays = [
    { index: 0, name: "A", x: 0, y: 0, width: 3840, height: 2160, primary: true },
    { index: 1, name: "B", x: 3840, y: 1080, width: 1920, height: 1080, primary: false },
  ];
  Object.assign(s, { sid: 7, scaleMode: "fit", interactive: true, viewport: { w: 2880, h: 1080 }, emit() {}, releaseAll() {} });
  s.onEvent({ type: "hello", hostname: "pc", os: "Windows", version: "1", displays, current: 1, shown: [1], maxStreams: 4,
    codecs: ["h264"], platform: "windows", touch: false, actions: [] });
  const views = () => h.calls.filter((c) => c[0] === "view").map((c) => c[2]);
  assert.equal(s.canShowAll, true);
  assert.deepEqual(views(), [[{ display: 1, maxShort: 0 }]]);
  s.setAllDisplays(true);
  assert.deepEqual(views().at(-1), [{ display: 1, maxShort: 540 }, { display: 0, maxShort: 1080 }]);
  s.onEvent({ type: "displays", displays, current: 1, shown: [1, 0] });
  assert.equal(s.canvases.length, 2);
  s.hostEl = { getBoundingClientRect: () => ({ width: 2880, height: 1080 }) };
  s.frames = [{ w: 960, h: 540 }, { w: 1920, h: 1080 }];
  s.applyCursor = () => {};
  s.layout();
  assert.equal(s.screen.style.width, "2880px");
  const [b, a] = s.canvases.map((c: any) => c.getBoundingClientRect());
  assert.deepEqual(plain(a), { left: 0, top: 0, width: 1920, height: 1080 });
  assert.deepEqual(plain(b), { left: 1920, top: 540, width: 960, height: 540 });
  assert.deepEqual(plain(s.locate(2000, 600)), { x: 80 / 960, y: 60 / 540, stream: 0 });
  assert.deepEqual(plain(s.locate(100, 100)), { x: 100 / 1920, y: 100 / 1080, stream: 1 });
  assert.deepEqual(plain(s.locate(2400, 100)), { x: 0.5, y: 0, stream: 0 });
  s.selectDisplay(0);
  assert.deepEqual(views().at(-1), [{ display: 0, maxShort: 1080 }]);
  assert.equal(s.allDisplays, false);
  s.onEvent({ type: "displays", displays: [displays[1], displays[0]], current: 1, shown: [1] });
  assert.deepEqual(views().at(-1), [{ display: 1, maxShort: 1080 }]);
  const sent = views().length;
  s.onEvent({ type: "displays", displays: [displays[1], displays[0]], current: 1, shown: [1] });
  assert.equal(views().length, sent, "没变不重发");
});

test("弹出窗口：一个显示器放到单独的窗口里，主窗口拼剩下的；每一路按各自的窗口要分辨率；关掉窗口就放回来", () => {
  const h = sessionHarness();
  const s = h.session;
  const displays = [
    { index: 0, name: "A", x: 0, y: 0, width: 3840, height: 2160, primary: true },
    { index: 1, name: "B", x: 3840, y: 1080, width: 1920, height: 1080, primary: false },
  ];
  const added: any[] = [];
  Object.assign(s, {
    sid: 7, scaleMode: "fit", interactive: true, viewport: { w: 2880, h: 1080 }, emit() {},
    hostEl: { getBoundingClientRect: () => ({ width: 2880, height: 1080 }) },
    input: { mode: "auto", releaseAll() {}, reset() {}, setRemoteCursorHidden() {} },
    applyCursor() {}, cursorVisible: true,
  });
  s.view = { ...s.view, addCanvas: (i: number, c: any) => added.push([i, c.home ?? null]) };
  s.onEvent({ type: "hello", hostname: "pc", os: "Windows", version: "1", displays, current: 0, shown: [0], maxStreams: 4,
    codecs: ["h264"], platform: "windows", touch: false, actions: [] });
  s.state = "live";
  const views = () => h.calls.filter((c) => c[0] === "view").map((c) => c[2]);

  assert.equal(s.canPopOut(0), false);
  assert.equal(s.canPopOut(1), true);
  s.setAllDisplays(true);
  s.onEvent({ type: "displays", displays, current: 0, shown: [0, 1] });
  s.frames = [{ w: 1920, h: 1080 }, { w: 960, h: 540 }];
  assert.equal(s.canPopOut(0), true);
  assert.equal(s.canPopOut(1), true);

  const p = fakePopout(1920, 1080);
  s.attachPopout("B", p);
  assert.equal(s.isPopped(1), true);
  assert.equal(s.popouts.get("B").input.shouldSyncCapsLock(), true, "握手之后打开的窗口也同步 Caps Lock");
  assert.equal(s.canPopOut(0), false, "主窗口里只剩 A 了");
  assert.deepEqual(added.at(-1), [1, p]);
  assert.equal(s.canvases[1].home, p);
  assert.deepEqual(views().at(-1), [{ display: 0, maxShort: 1080 }, { display: 1, maxShort: 0 }]);
  assert.equal(s.screen.style.width, "1920px");
  assert.equal(p.screen.style.width, "1920px", "画面还是旧的大小：小于窗口，等比放大到放得下");
  assert.deepEqual(plain(s.locate(1900, 1000)), { x: 1900 / 1920, y: 1000 / 1080, stream: 0 });
  assert.equal(s.locatePopout(p, 10, 10).stream, 1);

  p.close();
  assert.equal(s.isPopped(1), false);
  assert.deepEqual(added.at(-1), [1, null]);
  assert.deepEqual(views().at(-1), [{ display: 0, maxShort: 1080 }, { display: 1, maxShort: 540 }]);
  assert.equal(s.screen.style.width, "2880px");

  s.setAllDisplays(false);
  s.onEvent({ type: "displays", displays, current: 0, shown: [0] });
  const q = fakePopout(1280, 720);
  s.attachPopout("B", q);
  assert.deepEqual(views().at(-1), [{ display: 0, maxShort: 1080 }, { display: 1, maxShort: 720 }]);
  assert.equal(s.canvases[1].home, q);
  s.onEvent({ type: "displays", displays: [displays[0]], current: 0, shown: [0] });
  assert.equal(q.closed, true);
  assert.equal(s.popoutWindows.length, 0);
});

test("画面增强：只给正在操作的会话，关着时不发显示区域；增强时和 1:1 一样对齐到设备像素", () => {
  const h = sessionHarness();
  const s = h.session;
  const layouts: any[] = [];
  const style: any = {};
  const area = (width: number, height: number) => ({ getBoundingClientRect: () => ({ width, height }) });
  Object.assign(s, {
    view: { setLayout: (_stream: number, a: any, l: string) => layouts.push([a, l]) },
    hostEl: area(1920, 1080),
    screen: { style, getBoundingClientRect: () => ({ left: 10.3, top: 5.6 }) },
    frames: [{ w: 1280, h: 720 }], scaleMode: "fit", interactive: true,
    applyCursor() {}, updateView() {},
  });
  s.layout();
  assert.deepEqual(plain(layouts), [[null, "off"]]);
  assert.equal(style.width, "1920px");
  assert.equal(s.canvases[0].style.width, "1920px");
  assert.equal(style.left, "", "浏览器要放大，对齐也没用");
  s.hostEl = area(1600, 900);
  s.layout();
  assert.equal(layouts.length, 1);

  h.store.enhance = "medium";
  s.refreshLayout();
  assert.deepEqual(plain(layouts.at(-1)), [{ w: 1600, h: 900 }, "medium"]);
  assert.equal(style.width, "1600px");
  assert.notEqual(style.left, "", "canvas 就是显示的大小：对齐到设备像素");
  s.layout();
  assert.equal(layouts.length, 2, "没变不重发");

  s.interactive = false;
  s.layout();
  assert.deepEqual(plain(layouts.at(-1)), [null, "off"]);
  Object.assign(s, { interactive: true, scaleMode: "native" });
  s.layout();
  assert.deepEqual(plain(layouts.at(-1)), [null, "medium"]);
});

test("720p 本地放大保留可见区域中心，不要求被控端改传 4K", () => {
  const h = sessionHarness();
  const s = h.session;
  const style: any = {};
  const host: any = {
    scrollLeft: 0, scrollTop: 0, classList: { toggle() {} },
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 1200, height: 800 }),
  };
  const size = (v: string | undefined) => parseFloat(v ?? "0") || 0;
  const screen: any = {
    style,
    getBoundingClientRect: () => {
      const width = size(style.width), height = size(style.height);
      return {
        left: width > 1200 ? -host.scrollLeft : (1200 - width) / 2,
        top: height > 800 ? -host.scrollTop : (800 - height) / 2,
        width, height,
      };
    },
  };
  Object.assign(s, {
    sid: 7, scaleMode: "native", zoom: 1, interactive: true, hostEl: host, screen,
    frames: [{ w: 1152, h: 720 }],
    displays: [{ index: 0, name: "A", width: 3456, height: 2160 }],
    settings: { fps: 30, bitrateKbps: 1200, maxShort: 720, adaptive: true, codec: "h264" },
    applyCursor() {},
  });
  s.layout();
  assert.equal(style.width, "1152px");
  s.setScaleMode("native", 3);
  assert.equal(style.width, "3456px");
  assert.equal(style.height, "2160px");
  assert.equal(host.scrollLeft, 1128);
  assert.equal(host.scrollTop, 680);
  assert.deepEqual(plain(s.wantedView()), [{ display: 0, maxShort: 0 }]);
  assert.equal(s.settings.maxShort, 720);
  assert.equal(h.calls.some((c) => c[0] === "settings"), false);
  s.setScaleMode("fit");
  assert.equal(host.scrollLeft, 0);
  assert.equal(host.scrollTop, 0);
});

test("多屏本地放大：每一路按放大后的位置摆、相邻的正好接上；放大时不按窗口限制每一路的分辨率", () => {
  const h = sessionHarness();
  const s = h.session;
  const displays = [
    { index: 0, name: "A", x: 0, y: 0, width: 1920, height: 1080, primary: true },
    { index: 1, name: "B", x: 1920, y: 56, width: 1280, height: 1024, primary: false },
  ];
  Object.assign(s, { sid: 7, scaleMode: "fit", zoom: 1, interactive: true, viewport: { w: 2880, h: 1080 }, emit() {}, releaseAll() {} });
  s.onEvent({ type: "hello", hostname: "pc", os: "Windows", version: "1", displays, current: 0, shown: [0], maxStreams: 4,
    codecs: ["h264"], platform: "windows", touch: false, actions: [] });
  s.setAllDisplays(true);
  s.onEvent({ type: "displays", displays, current: 0, shown: [0, 1] });
  s.hostEl = { getBoundingClientRect: () => ({ width: 2880, height: 1080 }), classList: { toggle() {} } };
  s.frames = [{ w: 1920, h: 1080 }, { w: 1280, h: 1024 }];
  s.applyCursor = () => {};

  s.setScaleMode("native", 1.5);
  assert.equal(s.screen.style.width, "4800px");
  assert.equal(s.screen.style.height, "1620px");
  const [a, b] = s.canvases.map((c: any) => plain(c.getBoundingClientRect()));
  assert.deepEqual(a, { left: 0, top: 0, width: 2880, height: 1620 });
  assert.deepEqual(b, { left: 2880, top: 84, width: 1920, height: 1536 });
  assert.deepEqual(plain(s.wantedView()), [{ display: 0, maxShort: 0 }, { display: 1, maxShort: 0 }]);

  s.setScaleMode("localFit");
  assert.equal(s.screen.style.width, "2880px");
  assert.ok(s.wantedView().every((v: any) => v.maxShort === 0));
  s.setScaleMode("fit");
  assert.equal(s.screen.style.width, "2880px");
  assert.ok(s.wantedView().every((v: any) => v.maxShort > 0));
});

test("本地缩放的倍率夹在 0.5 和最大一档之间，不是数的当 1，适应窗口时不放大", () => {
  const s = sessionHarness().session;
  Object.assign(s, { scaleMode: "fit", zoom: 1, interactive: true, hostEl: null });
  const state = () => [s.scaleMode, s.zoom];
  s.setScaleMode("native", 99);
  assert.deepEqual(state(), ["native", 4]);
  s.setScaleMode("native", NaN);
  assert.deepEqual(state(), ["native", 1]);
  s.setScaleMode("native", 2);
  s.setScaleMode("native", 0.2);
  assert.deepEqual(state(), ["native", 0.5]);
  s.setScaleMode("native", 0.75);
  assert.deepEqual(state(), ["native", 0.75]);
  s.setScaleMode("native", 3);
  s.setScaleMode("fit", 3);
  assert.deepEqual(state(), ["fit", 1]);
});

const granted = { sid: 7, resume: [9], hostName: "host", hostOs: "Windows", hostKey: "ab".repeat(32), safety: "123-456" };

test("开始时的画质和要不要声音在连接选项里（对方在握手里就知道），连上之后不再另外发", async () => {
  let opts: any;
  const h = sessionHarness(async (_code, _resume, o) => {
    opts = o;
    return granted;
  });
  const s = h.session;
  let enabled = 0;
  const settings = { fps: 60, bitrateKbps: 8000, maxShort: 1080, adaptive: true, codec: "h265" };
  Object.assign(s, {
    settings, audioEnabled: true, foreground: true, audioOn: false,
    audio: { enable() { enabled++; }, disable() {} },
  });
  delete s.syncAudio;
  await s.start();
  assert.deepEqual(JSON.parse(JSON.stringify(opts.settings)), settings);
  assert.equal(opts.audio, true);
  assert.equal(s.audioOn, true);
  assert.equal(enabled, 1);
  assert.deepEqual(h.calls.filter((c) => Array.isArray(c) && (c[0] === "audio" || c[0] === "settings")), []);

  let opts2: any;
  const h2 = sessionHarness(async (_code, _resume, o) => {
    opts2 = o;
    return granted;
  });
  Object.assign(h2.session, { settings, audioEnabled: true, foreground: false });
  await h2.session.start();
  assert.equal(opts2.audio, false);
});

test("后台会话：握手和切换标签都按帧率同比降码率，弹出窗口和切回前台恢复原画质", async () => {
  let initial: any;
  const h = sessionHarness(async (_code, _resume, opts) => {
    initial = opts.settings;
    return granted;
  });
  const s = h.session;
  const settings = Object.freeze({ fps: 60, bitrateKbps: 12000, maxShort: 1080, adaptive: true, codec: "h264" });
  const background = { ...settings, fps: 5, bitrateKbps: 1000 };
  s.settings = settings;
  s.input = { mode: "auto", releaseAll() {}, reset() {}, setRemoteCursorHidden() {} };
  s.applyCursor = () => {};
  s.view.requestKeyframe = () => {};
  s.setVisible(false);
  await s.start();
  assert.deepEqual(plain(initial), background);

  s.setVisible(true);
  s.setVisible(false);
  const popout = fakePopout(1280, 720);
  s.attachPopout("B", popout);
  popout.close();
  const sent = h.calls.filter((c) => c[0] === "settings").map((c) => plain(c[2]));
  assert.deepEqual(sent, [settings, background, settings, background]);
  assert.equal(s.settings, settings);
});

test("后台限速：按当前画质计算整数 kbps，不低于协议下限，不提高低帧率", () => {
  const s = sessionHarness().session;
  s.setVisible(false);
  for (const [fps, bitrateKbps, wantFps, wantKbps] of [
    [30, 4000, 5, 667],
    [120, 500, 5, 100],
    [5, 1200, 5, 1200],
    [2, 500, 2, 500],
  ]) {
    const settings = { fps, bitrateKbps, maxShort: 720, adaptive: false, codec: "h265" };
    s.updateSettings(settings, false);
    assert.deepEqual(plain(s.effectiveSettings()), { ...settings, fps: wantFps, bitrateKbps: wantKbps });
  }
});

test("控制台最小化时暂停视频，不切换前台会话；恢复到总览时恢复各自画质并要关键帧", () => {
  const source = fs.readFileSync(new URL("../src/lib/store.ts", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const store = vm.runInNewContext(stripTypeScriptTypes(source).replace(/\bexport\s+/g, "") + "\nstore", {
    TOOLBAR_EDGES: [], ENHANCE_LEVELS: [], SCROLL_STYLES: [],
    fmtCode: (s: string) => s,
    api: { settings: { setDisplay: async () => {} } },
    localStorage: { getItem: () => null, setItem() {} },
    useCallback: (f: unknown) => f,
    useSyncExternalStore: () => {},
  });
  const a = sessionHarness(), b = sessionHarness();
  const settings = Object.freeze({ fps: 120, bitrateKbps: 10000, maxShort: 0, adaptive: true, codec: "h265" });
  const background = { ...settings, fps: 5, bitrateKbps: 417 };
  const paused = { ...background, videoPaused: true };
  for (const [id, h] of [a, b].entries()) {
    Object.assign(h.session, { id: `s${id}`, sid: 7, kind: "desktop", settings, interactive: false, gamepadClaimed: false });
  }
  const videoCalls = (h: typeof a) => h.calls.filter((c) => c[0] === "settings" || c[0] === "keyframe");
  store.add(a.session);
  store.setConsoleHidden(true);
  store.setConsoleHidden(true);
  assert.equal(a.session.foreground, true);
  assert.deepEqual(plain(videoCalls(a)), [["settings", 7, paused]]);
  store.setConsoleHidden(false);
  assert.deepEqual(plain(videoCalls(a).slice(1)), [["settings", 7, settings], ["keyframe"]]);
  store.add(b.session);
  assert.deepEqual(plain(a.session.effectiveSettings()), background);
  store.setConsoleHidden(true);
  store.setView("grid");
  for (const h of [a, b]) assert.deepEqual(plain(h.session.effectiveSettings()), paused);
  b.session.updateSettings({ ...settings, fps: 60 });
  assert.equal(b.session.effectiveSettings().videoPaused, true);
  store.setConsoleHidden(false);
  for (const h of [a, b]) {
    assert.deepEqual(plain(videoCalls(h).slice(-2)), [["settings", 7, h.session.settings], ["keyframe"]]);
    assert.equal(h.session.foreground, false);
  }
  assert.equal(a.session.settings, settings);
});

test("控制台隐藏后只保留可见弹窗；最后一个弹窗最小化、还原、关闭时重新判断", () => {
  const { session: s, calls } = sessionHarness();
  const settings = { fps: 60, bitrateKbps: 8000, maxShort: 720, adaptive: false, codec: "h264" };
  Object.assign(s, { sid: 7, settings });
  s.input.releaseAll = () => {};
  const a = fakePopout(1280, 720), b = fakePopout(1280, 720);
  s.attachPopout("A", a);
  s.attachPopout("B", b);
  s.setVisible(true, true);
  a.hide(true);
  assert.deepEqual(plain(s.effectiveSettings()), settings);
  b.hide(true);
  a.hide(false);
  a.close();
  b.close();
  const paused = { ...settings, fps: 5, bitrateKbps: 667, videoPaused: true };
  assert.deepEqual(plain(calls.filter((c) => c[0] === "settings" || c[0] === "keyframe")), [
    ["settings", 7, paused], ["settings", 7, settings], ["keyframe"], ["settings", 7, paused],
  ]);
});

test("暂停状态随重连握手发送，连接期间还原到后台，即使限速参数相同也要撤回暂停", async () => {
  let initial: any;
  const h = sessionHarness(async (_code, _resume, opts) => {
    initial = opts.settings;
    return granted;
  });
  const s = h.session;
  s.settings = { fps: 60, bitrateKbps: 12000, maxShort: 1080, adaptive: true, codec: "h264" };
  s.setVisible(false, true);
  const connecting = s.start();
  s.setVisible(false, false);
  await connecting;
  const background = { ...s.settings, fps: 5, bitrateKbps: 1000 };
  assert.deepEqual(plain(initial), { ...background, videoPaused: true });
  assert.deepEqual(plain(h.calls.filter((c) => c[0] === "settings" || c[0] === "keyframe")), [
    ["settings", granted.sid, background], ["keyframe"],
  ]);
});

test("游戏模式：连接选项里就让对方把光标画进画面；换了模式马上发新的画质；保存的画质里不带它", async () => {
  let opts: any;
  const h = sessionHarness(async (_code, _resume, o) => {
    opts = o;
    return granted;
  });
  const s = h.session;
  const settings = { fps: 60, bitrateKbps: 8000, maxShort: 1080, adaptive: true, codec: "h265", drawCursor: false };
  const input: any = { mode: "game", relative: true, reset() {} };
  Object.assign(s, { settings, input });
  await s.start();
  assert.equal(opts.settings.drawCursor, true);
  assert.equal(s.settings.drawCursor, false, "the saved quality isn't touched");
  assert.deepEqual(h.calls.filter((c) => Array.isArray(c) && c[0] === "settings"), []);

  input.mode = "auto";
  s.pushSettings();
  const sent = h.calls.filter((c) => Array.isArray(c) && c[0] === "settings");
  assert.equal(sent.length, 1);
  assert.equal("drawCursor" in sent[0][2], false);

  const style: any = {};
  Object.assign(s, { screen: { style } });
  input.cursor = new LocalCursor(s.screen);
  input.mode = "game";
  s.refreshCursor();
  assert.equal(style.cursor, "none");
  input.relative = false;
  s.refreshCursor();
  assert.equal(style.cursor, "default");
});

test("对方是手机：没有鼠标模式，记着的游戏模式也改回自动（不让对方画光标）", () => {
  const h = sessionHarness();
  const s = h.session;
  const modes: any[] = [];
  const input: any = { mode: "game", reset() {}, setMode(m: string, notify: boolean) { modes.push([m, notify]); this.mode = m; } };
  Object.assign(s, { sid: 7, settings: { fps: 30, bitrateKbps: 4000, maxShort: 1080, adaptive: true, codec: "h264" }, input });
  h.session.onEvent({
    type: "hello", hostname: "phone", os: "Android 15", platform: "android", actions: [], version: "0.3.0",
    displays: [], current: 0, shown: [], codecs: ["h264"],
  });
  assert.deepEqual(modes, [["auto", false]]);
  const sent = h.calls.filter((c) => Array.isArray(c) && c[0] === "settings");
  assert.equal(sent.length, 1);
  assert.equal("drawCursor" in sent[0][2], false);
});

test("端到端：记下对方的公钥、之后只认它；要配对码时不自动重连，输入之后带着它连一次", async () => {
  const tried: any[] = [];
  let answer: () => Promise<any> = async () => { throw { kind: "pairingRequired" }; };
  const h = sessionHarness(async (_code, _resume, opts) => {
    tried.push({ hostKey: opts.hostKey, pairing: opts.pairing });
    return answer();
  });
  await h.session.connect().catch((e: any) => h.session.scheduleRetry(e));
  assert.equal(h.session.state, "closed", "要用户输入配对码，不自动重连");
  assert.equal(h.timers.length, 0);

  answer = async () => granted;
  h.session.pairWith("482 913");
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(tried.at(-1), { hostKey: null, pairing: "482913" });
  assert.equal(h.session.hostKey, granted.hostKey);
  assert.equal(h.session.safety, "123-456");

  h.session.sid = null;
  await h.session.connect();
  assert.deepEqual(tried.at(-1), { hostKey: granted.hostKey, pairing: null });

  answer = async () => { throw { kind: "hostKeyChanged" }; };
  h.session.sid = null;
  await h.session.connect().catch((e: any) => h.session.scheduleRetry(e));
  assert.equal(h.session.state, "closed");
  assert.equal("trustNewIdentity" in h.session, false);
  const changed = { ...granted, hostKey: "cd".repeat(32) };
  answer = async () => changed;
  h.session.pairWith("135 790");
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(tried.at(-1), { hostKey: granted.hostKey, pairing: "135790" });
  assert.equal(h.session.hostKey, changed.hostKey);
});

test("从我的设备打开不在线的设备：带着凭证等它上线，不再拿控制码试一次（那样会算一次猜错）", async () => {
  const tried: any[] = [];
  const h = sessionHarness(async (_code, resume) => {
    tried.push(resume);
    throw { kind: "hostOffline" };
  });
  h.session.resume = [1, 2, 3];
  await h.session.open();
  assert.deepEqual(tried, [[1, 2, 3]]);
  assert.equal(h.session.state, "waiting");
});

test("凭证作废了（kicked）：还没连上过就用控制码直接连，连上过就不再自动重连", async () => {
  const tried: any[] = [];
  const h = sessionHarness(async (_code, resume) => {
    tried.push(resume);
    if (resume !== null) throw { kind: "kicked" };
    return granted;
  });
  h.session.resume = [1];
  await h.session.open();
  assert.deepEqual(tried, [[1], null]);
  assert.equal(h.session.sid, 7);
  assert.deepEqual(h.session.resume, [9]);

  tried.length = 0;
  h.session.sid = null;
  await h.session.connect().catch((e: any) => h.session.scheduleRetry(e));
  assert.deepEqual(tried, [[9]]);
  assert.equal(h.session.state, "closed");
  assert.equal(h.session.closedReason.kind, "kicked");
  assert.equal(h.session.resume, null, "之后手动重连是普通的连接请求");
});

test("光标形状按槽位缓存：只带槽位的包换成缓存里的形状，新的会话清空", () => {
  const h = sessionHarness();
  const s = h.session;
  Object.assign(s, { input: { reset() {}, setRemoteCursorHidden() {} }, applyCursor() {} });
  const header = (flags: number, slot: number, w = 0) => {
    const b = new Uint8Array(media.HEADER_LEN + w * w * 4);
    b[0] = media.CURSOR;
    b[1] = flags;
    b[2] = slot;
    b[3] = media.HEADER_LEN;
    const dv = new DataView(b.buffer);
    dv.setUint16(8, w, true);
    dv.setUint16(10, w, true);
    b.fill(slot, media.HEADER_LEN);
    return b;
  };
  const push = (b: Uint8Array) => s.onCursor(b);
  push(header(1 | 2, 3, 2));
  const three = s.cursorRaw;
  assert.equal(three.w, 2);
  push(header(1 | 2, 5, 1));
  assert.equal(s.cursorRaw.w, 1);
  push(header(1 | 4, 3));
  assert.equal(s.cursorRaw, three, "槽位 3 里的形状");
  assert.equal(three.rgba[0], 3);
  push(header(1 | 4, 9));
  assert.equal(s.cursorRaw, three);
  push(header(0, 0));
  assert.equal(s.cursorRaw, three);
  assert.equal(s.cursorVisible, false);
  void s.start();
  assert.equal(s.cursorSlots.size, 0);
});

test("光标画在画面里（对方拖动、缩放窗口）：默认照样显示本地光标，设置里关了就不显示；鼠标照常用绝对坐标", () => {
  const h = sessionHarness();
  const s = h.session;
  h.store.localCursor = true;
  const style: any = {};
  const hidden: boolean[] = [];
  Object.assign(s, { screen: { style }, input: { cursor: new LocalCursor({ style } as HTMLElement), relative: false, setRemoteCursorHidden(h: boolean) { hidden.push(h); } } });
  const push = (flags: number) => {
    const b = new Uint8Array(media.HEADER_LEN);
    b[0] = media.CURSOR;
    b[1] = flags;
    b[3] = media.HEADER_LEN;
    s.onCursor(b);
  };
  push(1);
  assert.equal(style.cursor, "default", "还没有形状：普通的指针");
  push(1 | 8);
  assert.equal(style.cursor, "default", "默认照样显示本机的光标");
  h.store.localCursor = false;
  s.refreshCursor();
  assert.equal(style.cursor, "none", "关掉之后马上不显示");
  push(1);
  assert.equal(style.cursor, "default", "画面里没有光标了：照常显示");
  push(1 | 8);
  assert.equal(style.cursor, "none");
  assert.deepEqual(hidden, [false, false, false, false], "一直没有改发相对移动");
});

test("使用本机系统光标：开启后保留本机默认系统光标（含放大样式），关闭恢复对端位图，游戏模式与隐藏本机光标时仍受各自规则约束", () => {
  const h = sessionHarness();
  const s = h.session;
  h.store.localCursor = true;
  h.store.systemCursor = false;
  const style: any = {};
  const input: any = { mode: "auto", relative: false, setRemoteCursorHidden() {} };
  Object.assign(s, { screen: { style }, input });
  input.cursor = new LocalCursor(s.screen);
  const remoteCss = "url(data:image/png;base64,fake) 0 0, default";
  s.cursorRaw = { w: 16, h: 16, hx: 0, hy: 0, rgba: new Uint8ClampedArray(16 * 16 * 4), made: [{ scale: 1, url: "data:image/png;base64,fake", hx: 0, hy: 0 }] };
  s.cursorVisible = true;
  s.cursorInFrame = false;

  s.refreshCursor();
  assert.equal(style.cursor, remoteCss, "未开启时显示对端光标位图");

  h.store.systemCursor = true;
  s.refreshCursor();
  assert.equal(style.cursor, "default", "开启使用本机系统光标后保留 default");

  s.cursorInFrame = true;
  h.store.localCursor = false;
  s.refreshCursor();
  assert.equal(style.cursor, "none", "画面内含光标且关闭本地光标时仍隐藏避免重影");

  h.store.localCursor = true;
  input.mode = "game";
  input.relative = true;
  s.refreshCursor();
  assert.equal(style.cursor, "none", "游戏模式锁定鼠标时仍隐藏本机光标");

  input.mode = "auto";
  input.relative = false;
  s.cursorInFrame = false;
  h.store.systemCursor = false;
  s.refreshCursor();
  assert.equal(style.cursor, remoteCss, "关闭使用本机系统光标后可立即恢复对端位图");
});

test("后台会话断开或重连时，独立窗口不等主画面重新挂载就停用软件光标", async () => {
  for (const retry of [false, true]) {
    const h = sessionHarness(async () => granted);
    const s = h.create("desktop", undefined, { mouse: "desktop" });
    await s.start();
    h.event({
      type: "hello", hostname: "host", os: "Windows", platform: "windows", actions: [], version: "0.6.24",
      maxStreams: 1,
      displays: [{ index: 0, name: "Screen", x: 0, y: 0, width: 1280, height: 720, primary: true }],
      current: 0, shown: [0], codecs: ["h264"],
    });
    s.setVisible(false);
    const p = fakePopout(1280, 720);
    p.fullscreen = true;
    s.attachPopout("B", p);
    const other = s.popouts.get("B").input;
    const rendered: unknown[] = [];
    other.cursor.set = (shape: unknown, software: boolean) => rendered.push([shape, software]);
    h.store.softwareCursor = "fullscreen";
    h.store.localCursor = false;
    s.cursorInFrame = true;
    s.refreshCursor();
    assert.deepEqual(rendered.at(-1), ["none", true]);
    h.event({ type: "closed", reason: { kind: retry ? "serverLost" : "kicked" }, retry });
    assert.equal(other.interactive, false);
    assert.deepEqual(rendered.at(-1), ["default", false]);
    s.dispose();
  }
});

test("手柄：对方说了能不能接、正在查看并可以操作时才交给这个会话；能接时发，接不了时按下按钮说一声为什么；震动交给手柄", () => {
  const h = sessionHarness();
  const s = h.session;
  const sent: any[] = [];
  Object.assign(s, {
    sid: 7, foreground: false, interactive: false, gamepadState: null, gamepadDetail: null, gamepadEnabled: true,
    gamepadClaimed: false, gamepadTold: false, blockingNotice: null, toastNotice: null, hostPlatform: "windows",
    input: { enqueue: (events: any[], urgent: boolean) => sent.push([plain(events), urgent]), releaseAll() {}, interactive: false },
    layout() {},
  });
  const hub = () => h.calls.filter((c) => Array.isArray(c) && ["claim", "release", "resync"].includes(c[0])).map((c) => c[0]);
  const press = [{ type: "gamepad", pad: 0, buttons: 0x1000 }];

  s.setForeground(true);
  s.setInteractive(true);
  assert.deepEqual(hub(), []);
  s.onEvent({ type: "gamepad", state: "noDriver", detail: null });
  assert.deepEqual(hub(), ["claim"]);
  s.gamepadInput([{ type: "gamepad", pad: 0, leftX: 900 }], false);
  assert.equal(s.toastNotice, null, "只动了摇杆：不说");
  s.gamepadInput(press, true);
  assert.deepEqual(plain(s.toastNotice?.notice), { kind: "gamepadUnavailable", state: "noDriver", platform: "windows", detail: null });
  assert.equal(s.toastNotice?.mutable, "gamepadUnavailable");
  assert.equal(s.blockingNotice, null);
  s.dismissToast();
  s.gamepadInput(press, true);
  assert.equal(s.toastNotice, null, "一次连接只说一次");
  assert.deepEqual(sent, []);
  s.onEvent({ type: "gamepad", state: "ready", detail: null });
  assert.deepEqual(hub(), ["claim", "resync"]);
  s.gamepadInput(press, true);
  assert.deepEqual(sent, [[press, true]]);
  s.onEvent({ type: "gamepad", state: "failed", detail: "timeout" });
  s.gamepadInput(press, true);
  assert.equal(sent.length, 2);
  s.onEvent({ type: "rumble", pad: 1, large: 200, small: 10 });
  assert.deepEqual(h.calls.at(-1), ["rumble", 1, 200, 10]);
  s.setGamepadEnabled(false);
  assert.deepEqual(sent.at(-1), [[0, 1, 2, 3].map((pad) => ({ type: "gamepadRemoved", pad })), true]);
  s.gamepadInput(press, true);
  assert.equal(sent.length, 3);
  s.setGamepadEnabled(true);
  assert.deepEqual(hub(), ["claim", "resync", "resync"]);
  s.setInteractive(false);
  assert.deepEqual(hub(), ["claim", "resync", "resync", "release"]);
  s.setInteractive(true);
  s.sid = null;
  s.syncGamepads();
  assert.deepEqual(hub(), ["claim", "resync", "resync", "release", "claim", "release"]);
});

test("麦克风：对方说了能接、开关打开、正在查看时才告诉对方打开；对方 ready 才采集；切走、断开、本机不允许时关掉", async () => {
  const h = sessionHarness();
  const s = h.session;
  const capture: string[] = [];
  let refuse: string | null = null;
  Object.assign(s, {
    sid: 7, foreground: true, micEnabled: false, micState: null, micDetail: null, micError: null,
    micOn: false, micCapturing: false,
    mic: {
      start: async () => {
        capture.push("start");
        if (refuse) throw refuse;
      },
      stop: () => capture.push("stop"),
    },
  });
  delete s.syncMic;
  const mics = () => h.calls.filter((c) => Array.isArray(c) && c[0] === "mic").map((c) => c[2]);
  const settle = () => new Promise((r) => setTimeout(r, 0));

  s.setMicEnabled(true);
  assert.deepEqual(mics(), []);
  s.onEvent({ type: "mic", state: "noDriver", detail: "usbip-win2 is not installed" });
  assert.equal(s.micDetail, "usbip-win2 is not installed");
  s.onEvent({ type: "mic", state: "preparing", detail: null });
  assert.equal(s.micDetail, null);
  assert.deepEqual(mics(), [true]);
  assert.deepEqual(capture, []);
  s.onEvent({ type: "mic", state: "ready", detail: null });
  assert.deepEqual(capture, ["start"]);
  assert.equal(s.micLive, true);
  assert.deepEqual(mics(), [true]);
  s.onEvent({ type: "mic", state: "failed", detail: "0x8889000A" });
  assert.deepEqual(capture, ["start", "stop"]);
  assert.equal(s.micDetail, "0x8889000A");
  s.onEvent({ type: "mic", state: "ready", detail: null });
  s.setForeground(false);
  assert.deepEqual(mics(), [true, false]);
  assert.deepEqual(capture, ["start", "stop", "start", "stop"]);
  s.setForeground(true);
  assert.deepEqual(mics(), [true, false, true]);
  s.setMicEnabled(false);
  refuse = "denied";
  s.setMicEnabled(true);
  await settle();
  assert.equal(s.micError, "denied");
  assert.equal(s.micEnabled, false);
  assert.equal(s.micLive, false);
  assert.deepEqual(mics(), [true, false, true, false, true, false]);
  refuse = null;
  s.setMicEnabled(true);
  assert.equal(s.micError, null);
  assert.equal(s.micLive, true);
  const sent = mics().length;
  s.sid = null;
  s.syncMic();
  assert.equal(capture.at(-1), "stop");
  assert.equal(mics().length, sent);
  s.sid = 8;
  s.micState = "unsupported";
  s.syncMic();
  assert.equal(mics().length, sent);
});

test("防窥模式：对方说了状态才能开；打开时先显示正在打开；开着时重连在连接选项里带上；对方说没能打开就关掉", async () => {
  let opts: any;
  const h = sessionHarness(async (_code, _resume, o) => {
    opts = o;
    return granted;
  });
  const s = h.session;
  Object.assign(s, { privacyWanted: false, privacyState: null, privacyDetail: null });
  await s.start();
  assert.equal(opts.privacy, false);
  const sent = () => h.calls.filter((c) => Array.isArray(c) && c[0] === "privacy");

  s.setPrivacy(true);
  assert.deepEqual(sent(), []);
  h.event({ type: "privacy", state: "off", detail: null });
  assert.equal(s.privacyWanted, false);

  s.setPrivacy(true);
  assert.deepEqual(sent(), [["privacy", 7, true]]);
  assert.equal(s.privacyState, "starting");
  h.event({ type: "privacy", state: "on", detail: null });
  assert.equal(s.privacyWanted, true);

  // USB HID 就绪后只遮屏，不宣称已拦截本机键鼠；重连保持开启。
  h.event({ type: "privacy", state: "screenOnly", detail: null });
  assert.equal(s.privacyWarning, true);
  assert.equal(s.privacyWanted, true);

  await s.start();
  assert.equal(opts.privacy, true);
  assert.equal(s.privacyState, null);
  assert.equal(sent().length, 1, "重连不另外发命令");

  h.event({ type: "privacy", state: "failed", detail: "the virtual display didn't show up" });
  assert.equal(s.privacyWanted, false);
  assert.equal(s.privacyDetail, "the virtual display didn't show up");
  await s.start();
  assert.equal(opts.privacy, false);
});

test("stale completion cannot finish a newer attempt", () => {
  const attempt = new ConnectionAttempt();
  const old = attempt.begin();
  attempt.invalidate();
  const current = attempt.begin();
  attempt.finish(old);
  assert.equal(attempt.accepts(old), false);
  assert.equal(attempt.accepts(current), true);
  assert.equal(attempt.attempting, true);
  attempt.finish(current);
  assert.equal(attempt.attempting, false);
});

test("对方 Mac 走 Wi-Fi 的提示：与工具栏其他提示共存、不遮挡画面，撤下时只撤自己，忽略或静音后不再提示", () => {
  const h = sessionHarness();
  const s = h.session;
  const awdl = (active: boolean) => s.onEvent({ type: "notice", notice: { kind: "awdl", active } });
  awdl(true);
  assert.equal(s.blockingNotice, null);
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["awdl"]);
  awdl(false);
  assert.deepEqual(plain(s.toolbarNotices), []);
  s.onEvent({ type: "notice", notice: { kind: "missingPermissions", screen: false, input: true } });
  awdl(true);
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["missingPermissions", "awdl"]);
  awdl(false);
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["missingPermissions"]);
  s.dismissToolbarNotice("missingPermissions");
  assert.deepEqual(plain(s.toolbarNotices), []);
  awdl(true);
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["awdl"]);
  s.dismissToolbarNotice("awdl");
  awdl(false);
  awdl(true);
  assert.deepEqual(plain(s.toolbarNotices), []);
  s.onEvent({ type: "notice", notice: { kind: "noDisplays" } });
  assert.equal(s.blockingNotice?.kind, "noDisplays");
});

test("对方电脑被标记成 Windows To Go 的提示：收进工具栏、不遮挡画面，静音后持久生效且和 Wi-Fi 提示互不干扰", () => {
  const h = sessionHarness();
  const s = h.session;
  const wtg = () => s.onEvent({ type: "notice", notice: { kind: "windowsToGo" } });
  wtg();
  assert.equal(s.blockingNotice, null);
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["windowsToGo"]);
  s.muteNotice("windowsToGo");
  assert.deepEqual(plain(s.toolbarNotices), []);
  wtg();
  assert.deepEqual(plain(s.toolbarNotices), []);
  assert.deepEqual(plain(s.mutedNoticeKinds), ["windowsToGo"]);
  s.onEvent({ type: "notice", notice: { kind: "awdl", active: true } });
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["awdl"]);
  const other = sessionHarness().session;
  other.onEvent({ type: "notice", notice: { kind: "noDisplays" } });
  other.onEvent({ type: "notice", notice: { kind: "windowsToGo" } });
  assert.equal(other.blockingNotice?.kind, "noDisplays");
  assert.deepEqual(plain(other.toolbarNotices.map((n: any) => n.kind)), ["windowsToGo"]);
});

function createRealSession(
  saved?: any,
  optsCfg: {
    os?: string;
    codecs?: string[];
    sidStart?: number;
    qualityCodec?: "h264" | "h265";
    extra?: any;
    nativeDecoders?: string[];
    activeNative?: string[];
  } = {},
) {
  const source = fs
    .readFileSync(new URL("../src/lib/session.ts", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const js =
    stripTypeScriptTypes(source).replace(/\bexport\s+/g, "") +
    "\nglobalThis.RemoteSession = RemoteSession;";
  const connectCalls: any[] = [];
  const commands: any[] = [];
  const fakeEl = () => ({
    className: "",
    classList: { toggle() {} },
    style: {},
    tabIndex: 0,
    appendChild() {},
    removeChild() {},
    remove() {},
    addEventListener() {},
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 800, height: 600 }),
  });
  let sidSeq = (optsCfg.sidStart ?? 11) - 1;
  let onEv: any;
  let onUndecodableCb: any;
  let onRecoveredCb: any;
  let deferConnect = false;
  let resolveConnect: (() => void) | null = null;
  let decoders = [...(optsCfg.codecs ?? ["h264", "h265"])];
  const availableNative = new Set<string>(optsCfg.nativeDecoders ?? []);
  const activeNative = new Set<string>(optsCfg.activeNative ?? []);
  const failedNative = new Set<string>();
  const hostOs = optsCfg.os ?? "Windows 11";
    const mediaEvents: string[] = [];
    let focusCalls = 0;
    const sandbox: any = {
    OS: "win", console, performance, clearTimeout, setTimeout, queueMicrotask,
    Date, Math, Number, String, Boolean, Array, Object, Set, Map, WeakMap,
    ConnectionAttempt, fitSize, stricter, viewMaxShort, renderPlan, media, rivVideoMask,
    hitTest, layoutTiles, placeDisplays, readDefaults, isMutableNoticeKind, VIRTUAL_SCALES, MUTABLE_NOTICE_KINDS,
    RECOVERS, isValidUnlockPin,
    CODEC_LABEL: { h264: "H.264", h265: "H.265", vp9: "VP9", av1: "AV1" },
    devicePixelRatio: 1,
    codecUsable: (c: any, d: any, h: any) =>
      c === "h264" || (d.includes(c) && (h?.includes(c) ?? true)),
    bestCodec: (d: any, h: any) =>
      ["av1", "h265", "h264"].find(
        (c) => c === "h264" || (d.includes(c) && (h?.includes(c) ?? true)),
      ) ?? "h264",
    hevcProbeStatus: () => "supported:test",
    nativeDecodeCodecs: () => [...activeNative],
    canFallbackToNativeDecoder: (c: string) =>
      availableNative.has(c) && !activeNative.has(c) && !failedNative.has(c),
    enableNativeDecoder: (c: string, retry = false) => {
      if (retry && !failedNative.delete(c)) return false;
      if (!availableNative.has(c) || failedNative.has(c)) return false;
      activeNative.add(c);
      return true;
    },
    disableNativeDecoder: (c: string) => {
      activeNative.delete(c);
      failedNative.add(c);
    },
    store: {
      get: () => ({ enhance: "off", decoders: [...decoders], scrollStyle: "bar", appLocked: false }),
      setDecoders(next: string[]) { decoders = [...next]; },
    },
    MAX_PADS: 4,
    gamepads: {
      claim() { mediaEvents.push("gamepad:claim"); },
      release() { mediaEvents.push("gamepad:release"); },
      resync() {},
      rumble() {},
    },
    document: { createElement: () => fakeEl() },
    AudioOutput: class {
      onUnsupported: any = null;
      enable() { mediaEvents.push("audio:enable"); }
      disable() { mediaEvents.push("audio:disable"); }
    },
    CameraCapture: class {
      start(generation: number) { mediaEvents.push("camera:" + generation); }
      stop() { mediaEvents.push("camera:stop"); }
    },
    MicCapture: class { start() { return Promise.resolve(); } stop() {} },
    ViewScroll: class { attach() {} detach() {} },
    RemoteInput: class {
      nativeAllowed = true;
      setNativeCaptureAllowed(enabled: boolean) { this.nativeAllowed = enabled; }
      cursor = { set() {}, attach() {}, detach() {} };
      mode = "auto";
      relative = false;
      gamePaused = false;
      interactive = false;
      locked = false;
      onModeChange: any = null;
      onMouseMode: any = null;
      shouldSwapCtrlCommand: any = null;
      onReleaseAll: any = null;
      setMode(m: string, notify = true) { this.mode = m; if (notify) this.onMouseMode?.(m); }
      setRemoteCursorHidden() {}
      reset() {}
      releaseAll() { mediaEvents.push("input:releaseAll"); }
      dispose() {}
      focus() { focusCalls++; mediaEvents.push("input:focus"); }
      enqueue() {}
      repoint() {}
    },
    toProblem: (e: any) => e,
    api: {
      kind: "desktop",
      view: (_canvas: any, hooks?: any) => {
        onUndecodableCb = hooks?.undecodable;
        onRecoveredCb = hooks?.recovered;
        return {
          setScreenOutput(g: number) { mediaEvents.push("screen:" + g); },
          setSync() {}, setAudio() {}, setMic() {}, setLayout() {}, dispose() {},
          addCanvas() {}, requestKeyframe() {}, audioClock() {},
        };
      },
      connect: (code: string, opts: any, _view: any, cb: any, clipboard?: boolean) => {
        connectCalls.push({ code, opts: plain(opts), clipboard });
        onEv = cb;
        const result = {
          sid: ++sidSeq,
          code,
          hostName: "Box",
          hostOs,
          resume: [1, 2],
          hostKey: "aa".repeat(32),
          safety: "1234",
        };
        if (deferConnect) {
          return new Promise((res) => { resolveConnect = () => res(result); });
        }
        return Promise.resolve(result);
      },
      command: async (c: any) => { commands.push(plain(c)); },
    },
    window: { setTimeout },
  };
  vm.runInNewContext(js, sandbox);
  const q = {
    fps: 60,
    bitrateKbps: 8000,
    maxShort: 1080,
    adaptive: true,
    codec: (optsCfg.qualityCodec ?? "h264") as "h264" | "h265",
  };
  const session = saved === false ? null : new sandbox.RemoteSession("482913", q, saved, null, optsCfg.extra);
  return {
    RemoteSession: sandbox.RemoteSession,
    q,
    session,
    connectCalls,
    commands,
    mediaEvents,
    getFocusCalls: () => focusCalls,
    getDecoders: () => [...decoders],
    emit: (ev: any) => onEv(ev),
    triggerUndecodable: (codec: string) => onUndecodableCb?.(codec),
    triggerRecovered: (codec = "h264") => onRecoveredCb?.(codec),
    setDeferConnect: (v: boolean) => { deferConnect = v; },
    resolveConnect: () => resolveConnect?.(),
  };
}

test("构造函数按 saved.prefs 恢复所有单设备配置；用户改设置触发 onPrefsChange，主机失败事件/编码回退不覆盖用户偏好", async () => {
  const r = createRealSession(
    {
      resume: [9],
      name: "Box",
      os: "Windows 11",
      hostKey: "aa".repeat(32),
      mouse: "desktop",
      swapCtrlCommand: true,
      prefs: {
        privacy: true,
        audio: false,
        avSync: true,
        mic: true,
        clipboardSync: false,
        gamepad: false,
        scaleMode: "native",
        zoom: 2,
        allDisplays: true,
        displayName: "DISP-2",
        updatedAt: 5000,
      },
    },
    { qualityCodec: "h265" },
  );
  const s = r.session;
  assert.equal(s.privacyWanted, true);
  assert.equal(s.audioEnabled, false);
  assert.equal(s.avSync, true);
  assert.equal(s.micEnabled, true);
  assert.equal(s.clipboardSync, false);
  assert.equal(s.gamepadEnabled, false);
  assert.equal(s.scaleMode, "native");
  assert.equal(s.zoom, 2);
  assert.equal(s.allDisplays, true);
  assert.equal(s.mouseMode, "desktop");
  assert.equal(s.swapCtrlCommand, true);
  assert.deepEqual(plain(s.exportPrefs()), {
    quality: r.q,
    mouse: "desktop",
    swapCtrlCommand: true,
    privacy: true,
    autoHostMute: false,
    audio: false,
    avSync: true,
    mic: true,
    clipboardSync: false,
    gamepad: false,
    scaleMode: "native",
    zoom: 2,
    allDisplays: true,
    displayName: "DISP-2",
    updatedAt: 5000,
  });

  await s.start();
  assert.equal(r.connectCalls[0].opts.privacy, true);
  assert.equal(r.connectCalls[0].opts.audio, false);
  assert.equal(r.connectCalls[0].clipboard, false);

  let prefChanges = 0;
  s.onPrefsChange = () => { prefChanges++; };
  r.emit({ type: "privacy", state: "failed", detail: "no driver" });
  assert.equal(s.privacyWanted, false);
  assert.equal(s.exportPrefs().privacy, true);
  assert.equal(prefChanges, 0);

  s.updateSettings({ ...r.q, codec: "h264" }, false);
  assert.equal(prefChanges, 0);
  assert.equal(s.exportPrefs().updatedAt, 5000);

  s.micFailed("denied");
  assert.equal(s.micEnabled, false);
  assert.equal(s.exportPrefs().mic, true);
  assert.equal(prefChanges, 0);

  s.setPrivacy(false);
  s.setAudioEnabled(true);
  s.setAvSync(false);
  s.setClipboardSync(true);
  s.setGamepadEnabled(true);
  s.setScaleMode("fit");
  r.emit({ type: "displays", displays: [{ index: 0, name: "DISP-1", x: 0, y: 0, width: 1920, height: 1080, primary: true }], current: 0, shown: [0] });
  s.selectDisplay(0);
  assert.equal(prefChanges, 7);
  const exported = plain(s.exportPrefs());
  assert.equal(exported.privacy, false);
  assert.equal(exported.audio, true);
  assert.equal(exported.avSync, false);
  assert.equal(exported.clipboardSync, true);
  assert.equal(exported.gamepad, true);
  assert.equal(exported.scaleMode, "fit");
  assert.equal(exported.zoom, 1);
  assert.equal(exported.allDisplays, false);
  assert.equal(exported.displayName, "DISP-1");
  assert.ok(exported.updatedAt >= 5000);
});

test("声音与编码失败提示：进入第 1 层图标与第 3 层一次性轻提示，切标签/重订阅不重复弹出，支持单设备永久静音与恢复", async () => {
  const r = createRealSession();
  const s = r.session;
  await s.start();
  s.setForeground(true);

  let prefChanges = 0;
  s.onPrefsChange = () => { prefChanges++; };

  r.emit({ type: "notice", notice: { kind: "audioFailed", detail: "no default audio output device: 0x80070490" } });
  assert.equal(s.blockingNotice, null);
  assert.equal(s.audioError, "no default audio output device: 0x80070490");
  assert.equal(s.toastNotice?.notice.kind, "audioFailed");
  assert.equal(s.toastNotice?.action, "muteAudio");
  assert.equal(s.toastNotice?.mutable, "audioFailed");
  s.dismissToast();
  assert.equal(s.toastNotice, null);

  s.setForeground(false);
  s.setForeground(true);
  r.emit({ type: "notice", notice: { kind: "audioFailed", detail: "no default audio output device: 0x80070490" } });
  assert.equal(s.toastNotice, null);
  assert.equal(s.audioError, "no default audio output device: 0x80070490");

  r.emit({ type: "notice", notice: { kind: "audioRecovered" } });
  assert.equal(s.audioError, null);
  r.emit({ type: "notice", notice: { kind: "audioFailed", detail: "0x80070490" } });
  assert.equal(s.toastNotice?.notice.kind, "audioFailed");
  s.dismissToast();

  s.setAudioEnabled(false);
  s.setAudioEnabled(true);
  r.emit({ type: "notice", notice: { kind: "audioFailed", detail: "0x80070490" } });
  assert.equal(s.toastNotice?.notice.kind, "audioFailed");

  s.muteNotice("audioFailed");
  assert.equal(s.toastNotice, null);
  assert.equal(s.audioError, "0x80070490");
  assert.deepEqual(plain(s.exportPrefs().mutedNotices), ["audioFailed"]);
  const prefsAfterMute = prefChanges;
  assert.ok(prefsAfterMute >= 1);

  s.audio.onUnsupported();
  assert.equal(s.noOpus, true);
  assert.equal(s.toastNotice?.notice.kind, "noOpus");
  assert.equal(s.toastNotice?.mutable, "noOpus");
  s.dismissToast();
  s.audio.onUnsupported();
  assert.equal(s.toastNotice, null);
  s.muteNotice("noOpus");
  assert.deepEqual(plain(s.exportPrefs().mutedNotices), ["audioFailed", "noOpus"]);

  const r2 = createRealSession({ prefs: plain(s.exportPrefs()) });
  await r2.session.start();
  r2.session.setForeground(true);
  r2.emit({ type: "notice", notice: { kind: "audioFailed", detail: "0x80070490" } });
  r2.session.audio.onUnsupported();
  assert.equal(r2.session.audioError, "0x80070490");
  assert.equal(r2.session.noOpus, true);
  assert.equal(r2.session.toastNotice, null);
});

test("第 2 层工具栏提示队列：多种提示共存、权限升级/降级迁移、以及取消静音清空写回 mutedNotices: []", async () => {
  const r = createRealSession({ prefs: { mutedNotices: ["awdl"] } });
  const s = r.session;
  await s.start();
  s.setForeground(true);

  let prefChanges = 0;
  s.onPrefsChange = () => { prefChanges++; };

  r.emit({ type: "notice", notice: { kind: "awdl", active: true } });
  assert.deepEqual(plain(s.toolbarNotices), []);

  r.emit({ type: "notice", notice: { kind: "missingPermissions", screen: false, input: true } });
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["missingPermissions"]);
  assert.equal(s.blockingNotice, null);
  assert.equal(s.toastNotice?.notice.kind, "missingPermissions");
  s.dismissToast();
  r.emit({ type: "notice", notice: { kind: "missingPermissions", screen: false, input: true } });
  assert.equal(s.toastNotice, null);

  r.emit({ type: "displays", displays: [{ index: 0, name: "DISP-1", x: 0, y: 0, width: 1920, height: 1080, primary: true }], current: 0, shown: [0] });
  r.emit({ type: "notice", notice: { kind: "wayland" } });
  r.emit({ type: "notice", notice: { kind: "windowsToGo" } });
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["missingPermissions", "wayland", "windowsToGo"]);

  r.emit({ type: "notice", notice: { kind: "missingPermissions", screen: true, input: true } });
  assert.equal(s.blockingNotice?.kind, "missingPermissions");
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["wayland", "windowsToGo"]);

  r.emit({ type: "notice", notice: { kind: "missingPermissions", screen: false, input: true } });
  assert.equal(s.blockingNotice, null);
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["wayland", "windowsToGo", "missingPermissions"]);

  r.emit({ type: "notice", notice: { kind: "missingPermissions", screen: false, input: false } });
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["wayland", "windowsToGo"]);

  s.clearMutedNotices();
  assert.deepEqual(plain(s.mutedNoticeKinds), []);
  assert.deepEqual(plain(s.exportPrefs().mutedNotices), []);
  assert.equal(prefChanges, 1);
  assert.deepEqual(plain(s.toolbarNotices.map((n: any) => n.kind)), ["awdl", "wayland", "windowsToGo"]);

  const ios = createRealSession(undefined, { os: "iOS 18" });
  await ios.session.start();
  ios.session.setForeground(true);
  ios.emit({
    type: "hello",
    hostname: "iPhone",
    os: "iOS 18",
    platform: "ios",
    actions: [],
    version: "0.4.1",
    maxStreams: 1,
    displays: [{ index: 0, name: "Screen", x: 0, y: 0, width: 1170, height: 2532, primary: true }],
    current: 0,
    shown: [0],
    codecs: ["h264"],
  });
  assert.deepEqual(plain(ios.session.toolbarNotices.map((n: any) => n.kind)), ["iosViewOnly"]);
  assert.equal(ios.session.blockingNotice, null);
  assert.equal(ios.session.toastNotice?.notice.kind, "iosViewOnly");

  const android = createRealSession(undefined, { os: "Android 15" });
  await android.session.start();
  android.emit({
    type: "hello",
    hostname: "Pixel",
    os: "Android 15",
    platform: "android",
    actions: [],
    version: "0.4.1",
    maxStreams: 1,
    displays: [{ index: 0, name: "Screen", x: 0, y: 0, width: 1080, height: 2400, primary: true }],
    current: 0,
    shown: [0],
    codecs: ["h264"],
  });
  android.emit({ type: "notice", notice: { kind: "missingPermissions", screen: false, input: true } });
  assert.deepEqual(plain(android.session.toolbarNotices.map((n: any) => n.kind)), ["androidNoInput"]);
  assert.equal(android.session.blockingNotice, null);
  android.emit({ type: "notice", notice: { kind: "missingPermissions", screen: false, input: false } });
  assert.deepEqual(plain(android.session.toolbarNotices), []);
});

test("第 4 层阻塞提示与解码回退：noDisplays、captureFailed、h264Undecodable 正确上墙与恢复撤下，非 H264 触发第 3 层 codecFallback", async () => {
  const r = createRealSession();
  const s = r.session;
  await s.start();

  r.emit({ type: "notice", notice: { kind: "captureFailed", detail: "dxgi lost" } });
  assert.equal(s.blockingNotice?.kind, "captureFailed");
  r.emit({ type: "notice", notice: { kind: "captureRecovered" } });
  assert.equal(s.blockingNotice, null);

  r.emit({ type: "notice", notice: { kind: "noDisplays" } });
  assert.equal(s.blockingNotice?.kind, "noDisplays");
  s.dismissBlockingNotice();
  assert.equal(s.blockingNotice, null);

  s.updateSettings({ ...s.settings, codec: "h265" }, false);
  r.triggerUndecodable("h265");
  assert.equal(s.blockingNotice, null);
  assert.equal(s.toastNotice?.notice.kind, "codecFallback");

  const h264Only = createRealSession(undefined, { codecs: ["h264"] });
  await h264Only.session.start();
  h264Only.triggerUndecodable("h264");
  assert.equal(h264Only.session.blockingNotice?.kind, "h264Undecodable");
  h264Only.triggerRecovered("h264");
  assert.equal(h264Only.session.blockingNotice, null);
  h264Only.triggerUndecodable("h264");
  assert.equal(h264Only.session.blockingNotice?.kind, "h264Undecodable");
  h264Only.session.dismissBlockingNotice();
  assert.equal(h264Only.session.blockingNotice, null);
  s.dispose();
  h264Only.session.dispose();
});

test("被控端编码器回退与双向看门狗：主机切回 H.264 时保留 hostCodecs，或切换超时自动回退；正常 recovered 则取消超时", async () => {
  const r = createRealSession(undefined, { codecs: ["h264", "h265", "av1"] });
  const s = r.session;
  (s as any).codecWatchTimeoutMs = 60;
  (s as any).hostFallbackSettleMs = 20;
  try {
    await s.start();
    r.emit({
      type: "hello",
      hostname: "Box",
      os: "Windows 11",
      platform: "windows",
      actions: [],
      version: "0.4.1",
      maxStreams: 1,
      displays: [{ index: 0, name: "Screen", x: 0, y: 0, width: 1920, height: 1080, primary: true }],
      current: 0,
      shown: [0],
      codecs: ["h264", "h265", "av1"],
    });

    s.updateSettings({ ...s.settings, codec: "av1" });
    r.emit({ type: "encoder", stream: 0, codec: "h264", name: "H264 HW", hardware: true, width: 1920, height: 1080 });
    await new Promise((res) => setTimeout(res, 40));
    assert.equal(s.settings.codec, "h265");
    assert.deepEqual(plain(s.hostCodecs), ["h264", "h265", "av1"]);
    assert.equal(s.toastNotice?.notice.kind, "encoderFallback");
    assert.deepEqual(r.getDecoders(), ["h264", "h265", "av1"]);

    r.emit({ type: "encoder", stream: 0, codec: "h265", name: "HEVC HW", hardware: true, width: 1920, height: 1080 });
    r.triggerRecovered("h265");
    await new Promise((res) => setTimeout(res, 80));
    assert.equal(s.settings.codec, "h265");
    assert.deepEqual(plain(s.hostCodecs), ["h264", "h265", "av1"]);

    s.hostCodecs = ["h264", "av1"];
    s.updateSettings({ ...s.settings, codec: "av1" });
    await new Promise((res) => setTimeout(res, 80));
    assert.equal(s.settings.codec, "h264");
    assert.deepEqual(plain(s.hostCodecs), ["h264", "av1"]);
    assert.equal(s.toastNotice?.notice.kind, "encoderFallback");
  } finally {
    s.dispose();
  }
});

test("Windows 虚拟屏 DPI 随连接恢复，切回自动时清除手动比例，旧版不发送", async () => {
  const r = createRealSession({
    name: "Box", os: "Windows 11", hostKey: "aa".repeat(32),
    prefs: { virtualDisplay: true, virtualScale: 150, updatedAt: 100 },
  }, { sidStart: 12 });
  const s = r.session;
  try {
    await s.start();
    assert.equal(r.connectCalls[0].opts.virtualDisplay.scale, 150);
    Object.assign(s, { hostPlatform: "windows", hostVersion: "0.6.11", virtualDisplayState: "on" });
    r.commands.length = 0;
    s.setVirtualScale(125);
    assert.equal(r.commands.length, 0);
    s.hostVersion = "0.6.12";
    s.setVirtualScale(125);
    assert.equal(r.commands[0].scale, 125);
    s.setVirtualPosition(3);
    assert.equal(r.commands[1].position, 3);
    assert.equal(r.commands[1].scale, 125);
    r.commands.splice(1);
    assert.equal(s.exportPrefs().virtualScale, 125);
    s.setVirtualScale(0);
    assert.equal(r.commands[1].scale, undefined);
    assert.equal(s.exportPrefs().virtualScale, 0);
  } finally {
    s.dispose();
  }
});

test("虚拟屏幕与防窥模式联动：开防窥自动开虚拟屏、关防窥保留虚拟屏、关虚拟屏自动关防窥，以及自定义分辨率与多开选项", async () => {
  const r = createRealSession(
    {
      name: "Box",
      os: "Windows 11",
      hostKey: "aa".repeat(32),
      prefs: { virtualDisplay: true, virtualWidth: 2561, virtualHeight: 1441, updatedAt: 100 },
    },
    { sidStart: 12 },
  );
  const s = r.session;
  assert.equal(s.virtualDisplayWanted, true);
  assert.equal(s.virtualWidth, 2560);
  assert.equal(s.virtualHeight, 1440);

  await s.start();
  assert.deepEqual(r.connectCalls[0].opts.virtualDisplay, { on: true, width: 2560, height: 1440 });
  assert.equal(r.connectCalls[0].opts.privacy, false);

  r.emit({ type: "virtualDisplay", state: "off", index: null, width: 2560, height: 1440, detail: null });
  r.emit({ type: "privacy", state: "off", detail: null });

  s.setVirtualDisplay(false);
  r.commands.length = 0;
  s.setPrivacy(true);
  assert.deepEqual(r.commands, [{ cmd: "privacy", sid: 12, on: true }]);
  assert.equal(s.virtualDisplayWanted, false);
  assert.equal(s.privacyWanted, true);

  r.emit({ type: "virtualDisplay", state: "unavailable", index: null, width: 0, height: 0, detail: null });
  r.commands.length = 0;
  s.setPrivacy(true);
  assert.deepEqual(r.commands, [{ cmd: "privacy", sid: 12, on: true }]);

  r.emit({ type: "virtualDisplay", state: "on", index: 2, width: 2560, height: 1440, detail: null });
  r.emit({ type: "privacy", state: "on", detail: null });

  r.commands.length = 0;
  s.setPrivacy(false);
  assert.deepEqual(r.commands, [{ cmd: "privacy", sid: 12, on: false }]);
  assert.equal(s.virtualDisplayWanted, true);

  r.commands.length = 0;
  s.setVirtualResolution(301, 1920);
  assert.equal(s.virtualWidth, 640);
  assert.equal(s.virtualHeight, 1920);
  assert.deepEqual(r.commands, [{ cmd: "virtualDisplay", sid: 12, on: true, width: 640, height: 1920 }]);

  s.setPrivacy(true);
  r.commands.length = 0;
  s.setVirtualDisplay(false);
  assert.deepEqual(r.commands, [], "display controls must never release privacy");
  assert.equal(s.privacyWanted, true);
  s.setPrivacy(false);
  r.emit({ type: "privacy", state: "off", detail: null });
  s.setVirtualDisplay(false);
  assert.deepEqual(r.commands, [
    { cmd: "privacy", sid: 12, on: false },
    { cmd: "virtualDisplay", sid: 12, on: false, width: 640, height: 1920 },
  ]);
  assert.equal(s.privacyWanted, false);
  assert.equal(s.virtualDisplayWanted, false);
  const exported = plain(s.exportPrefs());
  assert.equal(exported.privacy, false);
  assert.equal(exported.virtualDisplay, false);
  assert.equal(exported.virtualWidth, 640);
  assert.equal(exported.virtualHeight, 1920);

  const sExtra = new r.RemoteSession(
    "482913",
    r.q,
    { name: "Box", os: "Windows 11", hostKey: "aa".repeat(32), prefs: {} },
    null,
    { virtualDisplay: { on: true, width: 1921, height: 1081 }, forceVirtualDisplay: true },
  );
  await sExtra.start();
  assert.equal(sExtra.initialVirtualDisplay, true);
  assert.deepEqual(r.connectCalls[1].opts.virtualDisplay, { on: true, width: 1920, height: 1080 });
  assert.equal(sExtra.exportPrefs().virtualDisplay, true);
  assert.equal(sExtra.exportPrefs().virtualWidth, 1920);
  assert.equal(sExtra.exportPrefs().virtualHeight, 1080);

  const sUntouched = new r.RemoteSession(
    "482913",
    r.q,
    { name: "Box", os: "Windows 11", hostKey: "aa".repeat(32), prefs: {} },
  );
  assert.equal(sUntouched.initialVirtualDisplay, false);
  assert.equal(sUntouched.exportPrefs().virtualDisplay, undefined);
});

test("Windows 自动解锁：按连接顺序与对端平台发送 unlockPin、状态提示与失败锁定保护", async () => {
  const r = createRealSession(false, { sidStart: 21 });
  const { commands, q, RemoteSession } = r;
  const hello = (platform: string) => ({
    type: "hello",
    hostname: "Box",
    os: platform === "windows" ? "Windows 11" : "macOS",
    platform,
    version: "0.4.1",
    codecs: ["h264"],
    displays: [{ index: 0, name: "Main", width: 1920, height: 1080, x: 0, y: 0, primary: true }],
    current: 0,
    shown: [0],
    actions: [],
  });

  const s1 = new RemoteSession("482913", q, {
    name: "Box",
    os: "Windows 11",
    hostKey: "aa".repeat(32),
    unlockPin: "258099",
    prefs: {},
  });
  await s1.start();
  assert.equal(commands.filter((c: any) => c.cmd === "unlockPin").length, 0);
  r.emit(hello("windows"));
  assert.deepEqual(commands.filter((c: any) => c.cmd === "unlockPin"), [{ cmd: "unlockPin", sid: 21, pin: "258099" }]);
  assert.equal("unlockPin" in s1.exportPrefs(), false);

  for (const [state, kind] of [
    ["unlocked", "unlockSucceeded"],
    ["blocked", "unlockBlocked"],
    ["unsupported", "unlockUnsupported"],
    ["failed", "unlockFailed"],
  ]) {
    r.emit({ type: "unlock", state });
    assert.equal(s1.toastNotice?.notice.kind, kind);
  }
  r.emit({ type: "unlock", state: "notLocked" });
  assert.equal(s1.toastNotice?.notice.kind, "unlockFailed");

  commands.length = 0;
  await s1.start();
  r.emit(hello("windows"));
  assert.equal(commands.filter((c: any) => c.cmd === "unlockPin").length, 0);
  s1.setUnlockPin("654321");
  assert.deepEqual(commands.filter((c: any) => c.cmd === "unlockPin"), [{ cmd: "unlockPin", sid: 22, pin: "654321" }]);

  const s2 = new RemoteSession("731205", q, {
    name: "Box2",
    os: "Windows 11",
    hostKey: "bb".repeat(32),
    unlockPin: "112233",
    prefs: {},
  });
  commands.length = 0;
  r.setDeferConnect(true);
  const p = s2.start();
  r.emit(hello("windows"));
  assert.equal(commands.filter((c: any) => c.cmd === "unlockPin").length, 0);
  r.resolveConnect();
  await p;
  assert.deepEqual(commands.filter((c: any) => c.cmd === "unlockPin"), [{ cmd: "unlockPin", sid: 23, pin: "112233" }]);
  r.emit({ type: "unlock", state: "blocked" });
  r.setDeferConnect(false);
  commands.length = 0;
  await s2.start();
  r.emit(hello("windows"));
  assert.deepEqual(commands.filter((c: any) => c.cmd === "unlockPin"), [{ cmd: "unlockPin", sid: 24, pin: "112233" }]);

  for (const plat of ["mac", "linux", "android", "ios"]) {
    const sOther = new RemoteSession("888999", q, {
      name: "Other",
      os: plat,
      hostKey: "cc".repeat(32),
      unlockPin: "123456",
      prefs: {},
    });
    commands.length = 0;
    await sOther.start();
    r.emit(hello(plat));
    assert.equal(commands.filter((c: any) => c.cmd === "unlockPin").length, 0, plat);
  }
});

test("setAppLocked(true) 停用音频、麦克风、手柄并屏蔽 focus()，解锁后恢复", async () => {
  const r = createRealSession(undefined, { sidStart: 30 });
  const s = r.session;
  await s.start();
  s.setForeground(true);
  s.setInteractive(true);
  r.emit({
    type: "hello",
    hostname: "Box",
    os: "Windows 11",
    platform: "windows",
    actions: [],
    version: "0.4.1",
    maxStreams: 1,
    displays: [{ index: 0, name: "Main", x: 0, y: 0, width: 1920, height: 1080, primary: true }],
    current: 0,
    shown: [0],
    codecs: ["h264"],
  });
  s.setAudioEnabled(true);
  s.setMicEnabled(true);
  r.emit({ type: "mic", state: "ready", detail: null });
  r.emit({ type: "gamepad", state: "ready", detail: null });

  r.commands.length = 0;
  r.mediaEvents.length = 0;
  const focusBeforeLock = r.getFocusCalls();

  s.setAppLocked(true);
  assert.equal(s.input.interactive, false);
  s.focus();
  assert.equal(r.getFocusCalls(), focusBeforeLock);
  assert.ok(r.mediaEvents.includes("input:releaseAll"));
  assert.ok(r.mediaEvents.includes("audio:disable"));
  assert.ok(r.mediaEvents.includes("gamepad:release"));
  assert.ok(r.commands.some((c: any) => c.cmd === "audio" && c.enabled === false));
  assert.ok(r.commands.some((c: any) => c.cmd === "mic" && c.enabled === false));

  r.commands.length = 0;
  r.mediaEvents.length = 0;
  s.setAppLocked(false);
  assert.equal(s.input.interactive, true);
  s.focus();
  assert.equal(r.getFocusCalls(), focusBeforeLock + 1);
  assert.ok(r.mediaEvents.includes("audio:enable"));
  assert.ok(r.mediaEvents.includes("gamepad:claim"));
  assert.ok(r.commands.some((c: any) => c.cmd === "audio" && c.enabled === true));
  assert.ok(r.commands.some((c: any) => c.cmd === "mic" && c.enabled === true));

  s.dispose();
});

test("placeCanvases 从 2 路缩减为 1 路时调用 view.removeCanvas(1) 并截断数组；无画布时 locate/locatePopout 返回 null", () => {
  const h = sessionHarness();
  const s = h.session;
  const removedStreams: number[] = [];
  s.displays = [
    { index: 0, name: "A", x: 0, y: 0, width: 1920, height: 1080, primary: true },
    { index: 1, name: "B", x: 1920, y: 0, width: 1920, height: 1080, primary: false },
  ];
  s.view = {
    ...s.view,
    removeCanvas: (stream: number) => removedStreams.push(stream),
  };

  s.placeCanvases([0, 1]);
  assert.equal(s.canvases.length, 2);
  const secondCanvas = s.canvases[1];

  s.placeCanvases([0]);
  assert.equal(s.canvases.length, 1);
  assert.equal(s.canvasHome.length, 1);
  assert.equal(s.sentLayouts.length, 1);
  assert.equal(secondCanvas.removed, true);
  assert.deepEqual(removedStreams, [1]);

  s.placeCanvases([]);
  assert.equal(s.canvases.length, 0);
  assert.equal(s.locate(100, 100), null);
  assert.equal(s.locatePopout(fakePopout(800, 600), 100, 100), null);
});

test("原生 H.265 解码：建连携带 nativeDecode、WebCodecs 失败先切原生、原生失败再降回 H.264", async () => {
  const hello = {
    type: "hello",
    hostname: "Box",
    os: "Windows 11",
    platform: "windows",
    version: "0.4.1",
    codecs: ["h264", "h265"],
    displays: [{ index: 0, name: "Main", width: 1920, height: 1080, x: 0, y: 0, primary: true }],
    current: 0,
    shown: [0],
    actions: [],
  };

  // 1) WebCodecs 不可用、原生已激活时，connect 选项带 nativeDecode
  const rPre = createRealSession(false, {
    qualityCodec: "h265",
    codecs: ["h264", "h265"],
    nativeDecoders: ["h265"],
    activeNative: ["h265"],
    sidStart: 51,
  });
  const sPre = new rPre.RemoteSession("482913", rPre.q, { name: "Box", os: "Windows 11", hostKey: "aa".repeat(32) });
  await sPre.start();
  assert.deepEqual(rPre.connectCalls[0].opts.nativeDecode, ["h265"]);

  // 2) WebCodecs 先尝试 H.265，undecodable 时切到原生解码并要关键帧，不降级 H.264
  const rFb = createRealSession(false, {
    qualityCodec: "h265",
    codecs: ["h264", "h265"],
    nativeDecoders: ["h265"],
    sidStart: 61,
  });
  const sFb = new rFb.RemoteSession("482913", rFb.q, { name: "Box", os: "Windows 11", hostKey: "aa".repeat(32) });
  await sFb.start();
  assert.equal(rFb.connectCalls[0].opts.nativeDecode, undefined);
  rFb.emit(hello);
  rFb.commands.length = 0;

  rFb.triggerUndecodable("h265");
  assert.deepEqual(rFb.commands, [
    { cmd: "nativeDecode", sid: 61, codecs: ["h265"] },
    { cmd: "keyframe", sid: 61 },
  ]);
  assert.equal(sFb.settings.codec, "h265");
  assert.deepEqual(rFb.getDecoders(), ["h264", "h265"]);

  // 3) 原生也失败时收到 nativeDecodeFailed，保留 h265 手动重试并切换为 H.264
  rFb.commands.length = 0;
  rFb.emit({ type: "nativeDecodeFailed", codec: "h265", reason: "d3d11va init error" });
  assert.deepEqual(rFb.getDecoders(), ["h264", "h265"]);
  assert.equal(sFb.settings.codec, "h264");
  assert.deepEqual(plain(sFb.toastNotice?.notice), { kind: "codecFallback", codec: "H.265", to: "H.264" });
  assert.equal(rFb.commands.some((c: any) => c.cmd === "settings" && c.settings.codec === "h264"), true);
  rFb.commands.length = 0;
  sFb.updateSettings({ ...sFb.settings, codec: "h265" });
  assert.equal(rFb.commands.some((c: any) => c.cmd === "nativeDecode" && c.codecs.includes("h265")), true);
  rFb.triggerRecovered("h265");
  sFb.dispose();
});

test("小数倍 DPR 下按四舍五入计算视口物理尺寸，避免 1 像素截断黑边", () => {
  const h = sessionHarness(undefined, 1.5);
  const s = h.session;
  Object.assign(s, {
    sid: 7,
    scaleMode: "fit",
    interactive: true,
    displays: [{ index: 0, name: "A", width: 1920, height: 1080 }],
    frames: [{ w: 1920, h: 1080 }],
    hostEl: { getBoundingClientRect: () => ({ width: 1360, height: 765.3333333333333 }) },
    applyCursor() {},
    emit() {},
  });
  s.layout();
  assert.deepEqual(plain(s.viewport), { w: 2040, h: 1148 });
  assert.equal(s.screen.style.width, `${2040 / 1.5}px`);
  assert.equal(s.screen.style.height, `${1148 / 1.5}px`);
});

test("系统快捷键默认跟随焦点，窗口接管只属于当前连接，应用锁或不可交互时释放", () => {
  const r1 = createRealSession();
  const r2 = createRealSession();
  const s = new r1.RemoteSession("482913", r1.q, { name: "Box", os: "Windows 11", hostKey: "aa".repeat(32) });
  const other = new r2.RemoteSession("482914", r2.q, { name: "Box2", os: "Windows 11", hostKey: "bb".repeat(32) });
  assert.equal(s.shortcutMode, "focus");
  s.setShortcutMode("fullscreen");
  assert.equal(s.shortcutMode, "fullscreen");
  assert.equal(other.shortcutMode, "focus");
  s.state = "live";
  assert.equal(s.canCaptureKeyboard, false);
  s.sid = 7;
  assert.equal(s.input.nativeAllowed, false);
  s.setShortcutCapture(s.screen, true);
  assert.equal(s.input.nativeAllowed, true);
  s.setShortcutMode("local");
  s.setShortcutCapture(s.screen, true);
  assert.equal(s.input.nativeAllowed, false);
  assert.equal(s.canCaptureKeyboard, true);
  s.setAppLocked(true);
  assert.equal(s.canCaptureKeyboard, false);
  s.setAppLocked(false);
  assert.equal(s.canCaptureKeyboard, true);
  s.hostPlatform = "ios";
  assert.equal(s.canCaptureKeyboard, false);
  s.hostPlatform = "windows";
  s.state = "reconnecting";
  assert.equal(s.canCaptureKeyboard, false);
});

test("媒体路径初始为空，收到统计后更新，重连时重置", async () => {
  const r = createRealSession();
  const s = new r.RemoteSession("482913", r.q, { name: "Box", os: "Windows 11", hostKey: "aa".repeat(32) });
  assert.equal(s.stats.direct, null);
  await s.start();
  r.emit({
    type: "stats",
    fps: 60,
    kbps: 4000,
    rttMs: 12,
    jitterMs: 1,
    stallPct: 0,
    width: 1920,
    height: 1080,
    frames: 60,
    direct: true,
  });
  assert.equal(s.stats.direct, true);
  s.sid = null;
  await s.start();
  assert.equal(s.stats.direct, null);
});

test("自动防窥失败或缺少权限时单独提示，不顶掉其他提示", async () => {
  const r = createRealSession();
  const s = new r.RemoteSession("482913", r.q, { name: "Box", os: "Windows 11", hostKey: "aa".repeat(32) });
  await s.start();
  s.onEvent({ type: "notice", notice: { kind: "noDisplays" } });
  s.onEvent({ type: "privacy", state: "unavailable", detail: null });
  assert.equal(s.privacyWarning, false);
  s.onEvent({ type: "privacy", state: "unavailable", detail: "privacy mode is unavailable" });
  assert.equal(s.privacyWarning, true);
  assert.equal(s.blockingNotice?.kind, "noDisplays");
  s.dismissPrivacyWarning();
  assert.equal(s.privacyWarning, false);
  assert.equal(s.blockingNotice?.kind, "noDisplays");
  s.onEvent({ type: "privacy", state: "failed", detail: "timed out" });
  assert.equal(s.privacyWarning, true);
  s.onEvent({ type: "privacy", state: "screenOnly", detail: null });
  assert.equal(s.privacyWarning, true);
  s.onEvent({ type: "privacy", state: "on", detail: null });
  assert.equal(s.privacyWarning, false);
});

test("被控端静音和声音播放独立；只在对方支持时发送，重连等待新会话确认支持", async () => {
  const r = createRealSession();
  const s = new r.RemoteSession("482913", r.q, { name: "Box", os: "Windows 11", hostKey: "aa".repeat(32) });
  const sent = () => r.commands.filter((c) => c.cmd === "hostMute");
  const report = (on: boolean, failed = false) => r.emit({ type: "hostMute", on, failed });

  r.setDeferConnect(true);
  let connecting = s.start();
  r.resolveConnect();
  await connecting;

  s.setHostMute(true);
  assert.deepEqual(sent(), []);
  report(false);
  assert.deepEqual(sent(), []);
  s.setHostMute(true);
  assert.deepEqual(sent(), [{ cmd: "hostMute", sid: 11, on: true }]);
  report(true, true);
  assert.equal(s.hostMuteFailed, true);
  report(true);
  assert.equal(s.hostMuteFailed, false);
  s.setAudioEnabled(false);
  s.setAudioEnabled(true);
  assert.equal(s.hostMute, true);
  assert.equal(sent().length, 1);

  // 能力通知可以在 connect 返回前或后到达，两种顺序都只补发一次。
  for (const [idx, early] of [true, false].entries()) {
    const before = sent().length;
    s.sid = null;
    connecting = s.start();
    assert.equal(s.hostMute, null);
    if (early) report(false);
    assert.equal(sent().length, before);
    r.setDeferConnect(false);
    r.resolveConnect();
    await connecting;
    if (!early) report(false);
    report(true);
    assert.deepEqual(sent().slice(before), [{ cmd: "hostMute", sid: 12 + idx, on: true }]);
    r.setDeferConnect(true);
  }

  s.setHostMute(false);
  report(false);
  assert.deepEqual(sent().at(-1), { cmd: "hostMute", sid: 13, on: false });
  assert.equal(s.audioEnabled, true);
});

test("仅观看模式抑制控制权限、提示与控制状态变更，但保留设备原偏好并允许本端声音开关", async () => {
  const r = createRealSession(
    {
      prefs: {
        clipboardSync: true,
        gamepad: true,
        mouse: "game",
        audio: true,
        privacy: true,
        virtualDisplay: true,
      },
    },
    { extra: { viewOnly: true } },
  );
  const s = r.session;
  assert.equal(s.viewOnly, true);
  assert.equal(s.canCaptureKeyboard, false);
  assert.equal(s.clipboardSync, false);
  assert.equal(s.gamepadEnabled, false);
  assert.equal(s.privacyWanted, false);
  assert.equal(s.virtualDisplayWanted, false);
  assert.equal(s.mouseMode, "desktop");

  const savedPrefs = plain(s.exportPrefs());
  assert.equal(savedPrefs.clipboardSync, true);
  assert.equal(savedPrefs.gamepad, true);
  assert.equal(savedPrefs.mouse, "game");
  assert.equal(savedPrefs.privacy, true);
  assert.equal(savedPrefs.virtualDisplay, true);

  await s.start();
  assert.equal(r.connectCalls.length, 1);
  assert.equal(r.connectCalls[0].opts.viewOnly, true);
  assert.equal(Boolean(r.connectCalls[0].opts.privacy), false);
  assert.equal(Boolean(r.connectCalls[0].opts.virtualDisplay), false);
  assert.equal(r.connectCalls[0].clipboard, false);

  r.emit({
    type: "hello",
    hostname: "iPhone",
    os: "iOS 18",
    platform: "ios",
    actions: ["home"],
    version: 3,
    maxStreams: 1,
    displays: [{ index: 0, width: 1200, height: 800, left: 0, top: 0, primary: true, scale: 1 }],
    current: 0,
    shown: [0],
    codecs: ["h264"],
  });
  assert.deepEqual(plain(s.toolbarNotices), []);

  r.emit({ type: "hostMute", on: false, failed: false });
  r.emit({ type: "mic", state: "ready", detail: null });
  r.emit({ type: "privacy", state: "on", detail: null });
  r.emit({ type: "virtualDisplay", state: "on", display: 1, width: 1920, height: 1080 });
  r.emit({ type: "gamepad", state: "ready", detail: null });
  r.emit({ type: "clipboardFiles", clip: 1, items: [] });
  r.emit({ type: "notice", notice: { kind: "missingPermissions", screen: false, input: true } });

  assert.equal(s.hostMute, null);
  assert.equal(s.micState, null);
  assert.equal(s.privacyState, null);
  assert.equal(s.virtualDisplayState, null);
  assert.equal(s.gamepadState, null);
  assert.equal(s.remoteFiles, null);
  assert.equal(s.blockingNotice, null);
  assert.deepEqual(plain(s.toolbarNotices), []);

  s.setClipboardSync(true);
  s.setGamepadEnabled(true);
  s.setHostMute(true);
  s.setMicEnabled(true);
  s.setPrivacy(true);
  s.setVirtualDisplay(true);
  s.setMouseMode("game");
  s.sendSystem("ctrlAltDel");
  s.sendCombo(["Control", "c"]);
  s.sendText("blocked");
  assert.deepEqual(
    plain(r.commands.filter((c) => ["mic", "hostMute", "privacy", "virtualDisplay", "system", "unlock"].includes(c.cmd))),
    [],
  );

  s.setAudioEnabled(false);
  assert.equal(s.audioEnabled, false);
  s.setAudioEnabled(true);
  assert.equal(s.audioEnabled, true);
});

test("Wayland 提示按是否已有显示器区分阻断与次级，且 Linux missingPermissions 文案独立映射", async () => {
  const src = fs.readFileSync(new URL("../src/lib/messages.ts", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const js = stripTypeScriptTypes(src).replace(/\bexport\s+/g, "") + "\nglobalThis.noticeText = noticeText;";
  const box: any = { t: (k: string, p?: any) => (p ? `${k}:${JSON.stringify(p)}` : k) };
  vm.runInNewContext(js, box);

  assert.equal(box.noticeText({ kind: "missingPermissions", screen: true, input: true }, "linux"), "notice.waylandWaiting");
  assert.equal(box.noticeText({ kind: "missingPermissions", screen: false, input: true }, "linux"), "notice.waylandInput");
  assert.equal(box.noticeText({ kind: "missingPermissions", screen: false, input: false }, "linux"), "");
  assert.match(box.noticeText({ kind: "missingPermissions", screen: true, input: false }, "macos"), /^notice\.missingPermissions:/);

  const r = createRealSession();
  const s = r.session;
  await s.start();
  r.emit({ type: "notice", notice: { kind: "missingPermissions", screen: true, input: true } });
  assert.deepEqual(plain(s.blockingNotice), { kind: "missingPermissions", screen: true, input: true });
  r.emit({ type: "notice", notice: { kind: "missingPermissions", screen: false, input: false } });
  r.emit({ type: "notice", notice: { kind: "wayland" } });
  assert.deepEqual(plain(s.blockingNotice), { kind: "wayland" });
  assert.deepEqual(plain(s.toolbarNotices), []);
});

test("远程应用模式禁用音频、防窥、虚拟屏、手柄与游戏鼠标，并完整保留设备原偏好", async () => {
  const r = createRealSession(
    {
      prefs: {
        clipboardSync: true,
        gamepad: true,
        mouse: "game",
        audio: true,
        avSync: true,
        privacy: true,
        virtualDisplay: true,
      },
    },
    { extra: { application: true } },
  );
  const s = r.session;
  assert.equal(s.application, true);
  assert.equal(s.viewOnly, false);
  assert.equal(s.canCaptureKeyboard, false);
  assert.equal(s.clipboardSync, true);
  assert.equal(s.gamepadEnabled, false);
  assert.equal(s.privacyWanted, false);
  assert.equal(s.virtualDisplayWanted, false);
  assert.equal(s.audioEnabled, false);
  assert.equal(s.avSync, false);
  assert.equal(s.mouseMode, "desktop");

  const exported = s.exportPrefs();
  assert.equal(exported.audio, true);
  assert.equal(exported.avSync, true);
  assert.equal(exported.clipboardSync, true);
  assert.equal(exported.gamepad, true);
  assert.equal(exported.mouse, "game");
  assert.equal(exported.privacy, true);
  assert.equal(exported.virtualDisplay, true);

  await s.start();
  assert.equal(r.connectCalls.length, 1);
  assert.equal(r.connectCalls[0].opts.application, true);
  assert.equal(r.connectCalls[0].opts.audio, false);
  assert.deepEqual(plain(r.connectCalls[0].opts.view), []);

  s.state = "live";
  s.hostActions = ["ctrlAltDel"];
  s.setClipboardSync(true);
  s.setGamepadEnabled(true);
  s.setPrivacy(true);
  s.setVirtualDisplay(true);
  s.setAudioEnabled(true);
  s.setAvSync(true);
  s.setMouseMode("game");
  s.sendSystem("ctrlAltDel");
  assert.deepEqual(
    plain(r.commands.filter((c: any) => ["clipboardSync", "privacy", "virtualDisplay", "audio", "system"].includes(c.cmd))),
    [],
  );
  assert.equal(s.audioEnabled, false);
  assert.equal(s.avSync, false);
  assert.equal(s.mouseMode, "desktop");
});

test("应用会话：不选屏，弹窗被拦截时在标签内接收，关闭目标和重连不会恢复旧窗口", async () => {
  const attempts: any[] = [];
  const h = sessionHarness(async (_code, _resume, opts) => {
    attempts.push(opts);
    return { sid: 7, resume: [], hostName: "PC", hostOs: "Windows" };
  });
  const s = h.session;
  const canvases: any[] = [];
  Object.assign(s.screen, { appendChild() {}, replaceChildren() {} });
  Object.assign(s, {
    application: true, audioEnabled: false, clipboardSync: false, foreground: true,
    scaleMode: "fit", hostPlatform: "windows", appLocked: false,
    appWindows: [], appWindow: null, appState: null, appFirstSeq: undefined, appReady: false, appPopupBlocked: false, appSeparate: false,
    canvases: [Object.assign(s.canvases[0], { remove() {} })],
    newCanvas(home: any) { const c: any = Object.assign(fakeCanvas(), { remove() {} }); c.home = home; return c; },
    input: { mode: "desktop", interactive: false, reset() {}, releaseAll() {}, setRemoteCursorHidden() {} },
    applyCursor() {}, popOut: () => false, viewport: { w: 800, h: 600 },
    hostEl: { getBoundingClientRect: () => ({ width: 800, height: 600 }) },
  });
  s.view.addCanvas = (_i: number, c: any, seq: number) => canvases.push([c.home, seq]);
  await s.start();
  s.state = "live";
  const w = { id: 12, title: "Editor", width: 1600, height: 1200 };
  const report = (state: string, windows = [w], firstSeq = 4) =>
    h.event({ type: "applications", windows, firstSeq, state });
  report("choose");
  s.selectApplication(99, true);
  assert.equal(s.appWindow, null);
  assert.equal(h.calls.some((c) => c[0] === "view" || c[0] === "application"), false);
  s.selectApplication(12, true);
  assert.equal(s.appPopupBlocked, true);
  assert.deepEqual(h.calls.at(-1), ["application", 7, 12]);
  assert.equal(s.appInteractive, false);
  report("active");
  assert.deepEqual(canvases, [[null, 4]]);
  assert.deepEqual(h.calls.at(-1), ["view", 7, [{ display: 0, maxShort: 600 }]]);
  s.appReady = true;
  assert.equal(s.appInteractive, true);
  assert.equal(s.canCaptureKeyboard, true);
  report("minimized");
  assert.equal(s.appInteractive, false);
  report("active", [{ ...w, title: "Saved" }]);
  assert.equal(s.appWindow.title, "Saved");
  assert.equal(canvases.length, 1, "更改标题不重建解码器");
  const p = fakePopout(1600, 1200);
  s.attachPopout(s.displays[0].name, p);
  assert.deepEqual(canvases.at(-1), [p, 4], "唯一的一路可以放在独立窗口");
  p.hide(true);
  assert.equal(s.effectiveSettings().videoPaused, true, "应用弹出后主窗口不再显示画面");
  p.close();
  assert.equal(s.effectiveSettings().videoPaused, undefined);
  assert.deepEqual(canvases.at(-1), [null, 4]);
  report("closed", [], 0);
  assert.equal(s.appWindow, null);
  assert.equal(s.appInteractive, false);
  report("active");
  assert.equal(s.appWindow, null, "过期状态不能恢复已经关闭的窗口");
  report("choose");
  s.selectApplication(12, false);
  report("active", [w], 30);
  s.listApplications();
  assert.deepEqual(h.calls.at(-1), ["application", 7, null]);
  assert.equal(s.appInteractive, false);
  await s.start();
  assert.equal(attempts.length, 2);
  for (const opts of attempts) {
    assert.equal(opts.application, true);
    assert.equal(opts.audio, false);
    assert.deepEqual(plain(opts.view), []);
  }
  assert.equal(s.appWindow, null);
});

test("摄像头只响应当前开关的读取请求，锁定或切换连接即停止共享", () => {
  const { session: s, mediaEvents } = createRealSession();
  Object.assign(s, { state: "live", sid: 7, foreground: true });
  const status = (generation: number, state: string) => s.onEvent({ type: "camera", generation, state });
  status(0, "available");
  s.setCameraEnabled(true);
  status(1, "ready");
  assert.ok(!mediaEvents.includes("camera:1"));
  status(1, "streaming");
  assert.ok(mediaEvents.includes("camera:1"));
  s.setScreenEnabled(true);
  s.setAppLocked(true);
  assert.equal(s.cameraEnabled, false);
  assert.equal(s.screenEnabled, false);
  assert.ok(mediaEvents.includes("camera:stop") && mediaEvents.includes("screen:0"));
  s.setAppLocked(false);
  s.setCameraEnabled(true);
  status(1, "streaming");
  assert.equal(mediaEvents.filter(e => e === "camera:1").length, 1);
  status(2, "streaming");
  assert.ok(mediaEvents.includes("camera:2"));
  s.setForeground(false);
  assert.equal(s.cameraEnabled, false);
  s.dispose();
});

test("仅观看和远程应用不能开启本机摄像头", () => {
  for (const extra of [{ viewOnly: true }, { application: true }]) {
    const { session: s } = createRealSession(undefined, { extra });
    Object.assign(s, { state: "live", sid: 7, foreground: true });
    s.onEvent({ type: "camera", generation: 0, state: "available" });
    s.setCameraEnabled(true);
    assert.equal(s.cameraEnabled, false);
    s.dispose();
  }
});

test("RIV limits video negotiation to WebCodecs and keeps lossless mode per session", async () => {
  const r = createRealSession(undefined, { codecs: ["h264", "h265", "av1", "av1High", "riv"], activeNative: ["h265"] });
  const s = r.session;
  try {
    await s.start();
    s.hostCodecs = ["h264", "riv"];
    s.updateSettings({ ...s.settings, codec: "riv" });
    assert.equal(s.effectiveSettings().rivVideoMask, 20);
    s.onUndecodable("riv", "av1");
    assert.equal(s.effectiveSettings().rivVideoMask, 16);
    s.setRivLossless(true);
    assert.equal(s.effectiveSettings().codec, "riv");
    assert.equal(s.effectiveSettings().rivVideoMask, undefined);
    s.hostCodecs = ["h264"];
    assert.equal(s.effectiveSettings().codec, "h264");
  } finally { s.dispose(); }
});

test("权限切换必须等到新会话授权完成，拒绝和重复点击不影响原会话", async () => {
  const { session: s } = sessionHarness();
  s.state = "live";
  s.sid = 3;
  const other = sessionHarness();
  other.session.viewOnly = true;
  const pending = s.authorizeMode(other.session);
  assert.equal(s.switchingMode, true);
  assert.equal(await s.authorizeMode(other.session), false);
  assert.equal(s.sid, 3);
  other.session.state = "live";
  other.resolve();
  assert.equal(await pending, true);
  assert.equal(s.switchingMode, false);
  const denied = sessionHarness(async () => { throw new Error("denied"); });
  await assert.rejects(s.authorizeMode(denied.session), /denied/);
  assert.equal(s.sid, 3);
  assert.equal(s.state, "live");
  assert.equal(s.switchingMode, false);
});

test("single desktop tab stays detached through layout refresh and pauses when hidden", () => {
  const { session: s } = sessionHarness();
  const p = fakePopout(800, 600);
  s.popouts.set("A", { popout: p, wholeTab: true });
  s.setShown([{ name: "A", index: 0, width: 1920, height: 1080 }], 0, [0]);
  s.placeCanvases([0]);
  assert.equal(s.canvasHome[0], p);
  assert.equal(p.closed, false);
  p.hidden = true;
  s.syncVideo();
  assert.equal(s.videoMode, "paused");
  p.hidden = false;
  s.syncVideo();
  assert.equal(s.videoMode, "active");
});

test("local ink stays local if a host offers annotation mid-stroke", () => {
  const { session: s, calls } = sessionHarness();
  Object.assign(s, { state: "live", sid: 7, annotationGeneration: 0, input: { releaseAll() {} }, syncGamepads() {} });
  s.setAnnotating(true);
  assert.equal(s.localAnnotation, true);
  s.annotationGeneration = 3;
  s.annotate(3, { type: "undo" });
  s.setAnnotating(false);
  assert.deepEqual(calls, []);
  s.setAnnotating(true);
  s.annotate(3, { type: "undo" });
  s.setAnnotating(false);
  assert.deepEqual(calls, [["annotate", 7], ["annotate", 7]]);
  s.privacyWanted = true;
  s.setAnnotating(true);
  assert.equal(s.localAnnotation, true);
  s.setAnnotating(false);
  assert.equal(calls.length, 2);
  s.viewOnly = true;
  assert.equal(s.canAnnotate, false);
});


test("同一被控端并开应用时仅对已含指针的桌面去重，最后一个窗口退出后恢复偏好", () => {
  const { session: desktop, store } = sessionHarness();
  const style: any = {};
  Object.assign(desktop, {
    kind: "desktop", hostKey: "host-A", code: "123456", cursorVisible: true, cursorInFrame: true,
    input: { mode: "desktop", relative: false, cursor: new LocalCursor({ style } as HTMLElement) },
  });
  const app = (hostKey: string) => Object.assign(Object.create(Object.getPrototypeOf(desktop)), {
    kind: "desktop", application: true, state: "live", code: desktop.code, hostKey, appWindow: { id: 1 },
  });
  const a = app("host-A"), b = app("host-A"), other = app("host-B");
  store.localCursor = true;
  store.sessions = [desktop, a, b, other];
  desktop.refreshCursor();
  other.syncSharedPointer();
  assert.equal(style.cursor, "default");
  a.syncSharedPointer();
  assert.equal(style.cursor, "none");
  desktop.cursorInFrame = false;
  desktop.refreshCursor();
  assert.equal(style.cursor, "default");
  desktop.cursorInFrame = true;
  b.syncSharedPointer();
  a.appWindow = null;
  a.syncSharedPointer();
  assert.equal(style.cursor, "none");
  b.disposed = true;
  b.syncSharedPointer();
  assert.equal(style.cursor, "default");
  assert.equal(store.localCursor, true);
});

test("desktop shortcut waits for the connection and selects a unique title on the pinned host only once", () => {
  const { session: s } = sessionHarness();
  const opens: number[] = [];
  Object.assign(s, {
    application: true, hostKey: "A", appShortcut: { hostKey: "A", title: "Editor" },
    appWindows: [{ id: 31, title: "Editor" }], state: "live", appState: "choose",
    selectApplication(id: number, separate: boolean) { assert.equal(separate, true); opens.push(id); },
  });
  s.tryAppShortcut();
  assert.deepEqual(opens, []);
  s.sid = 7;
  s.tryAppShortcut();
  s.tryAppShortcut();
  assert.deepEqual(opens, [31]);
  for (const [key, titles] of [["A", ["Editor", "Editor"]], ["A", ["Editor 2"]], ["B", ["Editor"]]] as const) {
    s.appShortcut = { hostKey: key, title: "Editor" };
    s.appWindows = titles.map((title, id) => ({ title, id }));
    s.tryAppShortcut();
    assert.equal(s.shortcutMiss, true);
    assert.deepEqual(opens, [31]);
  }
});

function dragWindows(desktop = false) {
  const { session: s, sandbox } = sessionHarness();
  if (desktop) sandbox.api.kind = "desktop";
  const sent: any[] = [];
  const displays = ["A", "B", "C"].map((name, index) => ({ name, index }));
  const windows = [0, -1000, 1000].map((screenX, i) =>
    Object.assign(i ? {} : sandbox.window, { screenX, screenY: i ? -100 : 0, innerWidth: 1000, innerHeight: 600 }));
  const screens = windows.map(() => Object.assign(new EventTarget(), {
    capture: 0, focus() {}, setPointerCapture(id: number) { this.capture = id; },
    hasPointerCapture(id: number) { return this.capture === id; },
  }));
  const hits: number[] = [];
  const canvases: any[] = windows.map((win, i) => ({
    ownerDocument: {
      defaultView: win, fullscreenElement: {}, hidden: false,
      elementFromPoint() { hits.push(i); return canvases[i]; },
    },
    getBoundingClientRect: () => ({ left: 100, top: 50, width: 800, height: 500 }),
  }));
  sandbox.document = canvases[0].ownerDocument;
  const homes = windows.map((win, i) => i
    ? { win, doc: canvases[i].ownerDocument, screen: screens[i], ready: true, hidden: false, closed: false } : null);
  Object.assign(s, {
    sid: 9, state: "live", displays, shown: [2, 0, 1], screen: screens[0], canvases, canvasHome: homes,
    command: (c: any) => sent.push(...c.events),
  });
  for (const [i, home] of homes.entries()) {
    const input = s.newInput(screens[i], (x: number, y: number) => home ? s.locatePopout(home, x, y) : s.locate(x, y), null, home);
    input.interactive = true;
    if (home) s.popouts.set(displays[s.shown[i]].name, { input, popout: home });
    else s.input = input;
  }
  const fire = (i: number, name: string, screenX: number, screenY: number, buttons = 1) => {
    screens[i].dispatchEvent(Object.assign(new Event(name, { cancelable: true }), {
      pointerType: "mouse", pointerId: 7, button: name === "pointermove" ? -1 : 0, buttons,
      screenX, screenY, clientX: screenX - windows[i].screenX, clientY: screenY - windows[i].screenY,
    }));
  };
  return { s, sent, hits, fire, homes, canvases };
}

test("全屏跨窗口拖动只切换画面坐标：主窗、负坐标弹窗及另一弹窗共用原按键和队列", async () => {
  const { s, sent, hits, fire } = dragWindows();
  fire(0, "pointerdown", 500, 300);
  fire(0, "pointermove", 700, 300);
  assert.deepEqual(hits, [], "窗口内的移动不检查其它窗口");
  fire(0, "pointermove", -500, 200);
  s.input.repoint();
  await Promise.resolve();
  assert.deepEqual(sent.at(-1), { type: "mouseMove", stream: 1, x: 0.5, y: 0.5 });
  fire(0, "pointermove", -600, 325);
  fire(0, "pointerup", -700, 325, 0);
  await Promise.resolve();
  assert.deepEqual(hits, [1, 1, 1]);
  const down = { type: "mouseButton", button: "left", down: true };
  const up = { ...down, down: false };
  assert.deepEqual(sent.splice(0), [
    { type: "mouseMove", x: 0.5, y: 0.5 }, down,
    { type: "mouseMove", stream: 1, x: 0.5, y: 0.5 },
    { type: "mouseMove", stream: 1, x: 0.25, y: 0.75 }, up,
  ]);
  // 没有中间 move 也要在松手前定位到目标；目标的显示器编号不是流号。
  fire(1, "pointerdown", -500, 200);
  fire(1, "pointerup", 1500, 200, 0);
  await Promise.resolve();
  assert.deepEqual(sent.splice(0), [
    { type: "mouseMove", stream: 1, x: 0.5, y: 0.5 }, down,
    { type: "mouseMove", stream: 2, x: 0.5, y: 0.5 }, up,
  ]);
  fire(2, "pointerdown", 1500, 200);
  fire(2, "pointerup", 300, 175, 0);
  await Promise.resolve();
  assert.deepEqual(sent, [
    { type: "mouseMove", stream: 2, x: 0.5, y: 0.5 }, down,
    { type: "mouseMove", x: 0.25, y: 0.25 }, up,
  ]);
});

test("跨窗口拖动不穿透工具栏，不借用隐藏、非全屏或已经换走的画面", async () => {
  for (const reason of ["toolbar", "hidden", "windowed", "stale", "inactive"]) {
    const { s, sent, fire, homes, canvases } = dragWindows();
    const doc = canvases[1].ownerDocument;
    if (reason === "toolbar") doc.elementFromPoint = () => ({});
    if (reason === "hidden") homes[1]!.hidden = true;
    if (reason === "windowed") doc.fullscreenElement = null;
    if (reason === "stale") doc.elementFromPoint = () => canvases[2];
    if (reason === "inactive") s.popouts.get("A").input.interactive = false;
    fire(0, "pointerdown", 500, 300);
    fire(0, "pointerup", -500, 200, 0);
    await Promise.resolve();
    assert.deepEqual(sent, [
      { type: "mouseMove", x: 0.5, y: 0.5 },
      { type: "mouseButton", button: "left", down: true },
      { type: "mouseButton", button: "left", down: false },
    ], reason);
  }
});

test("桌面端普通窗口拖到非全屏独立窗口，在目标屏释放按键", async () => {
  const { sent, fire, canvases } = dragWindows(true);
  for (const canvas of canvases) canvas.ownerDocument.fullscreenElement = null;
  fire(0, "pointerdown", 500, 300);
  fire(0, "pointerup", -500, 200, 0);
  await Promise.resolve();
  assert.deepEqual(sent.slice(-2), [
    { type: "mouseMove", stream: 1, x: 0.5, y: 0.5 },
    { type: "mouseButton", button: "left", down: false },
  ]);
});

test("反复切换编码时迟到的失败事件不清除 H.265 能力", async () => {
  const r = createRealSession(undefined, { codecs: ["h264", "h265", "av1"] });
  const s = r.session;
  try {
    await s.start();
    s.hostCodecs = ["h264", "h265", "av1"];
    for (let i = 0; i < 12; i++) {
      s.updateSettings({ ...s.settings, codec: i % 2 ? "av1" : "h264" });
      r.triggerUndecodable("h265");
      r.emit({ type: "nativeDecodeFailed", codec: "h265", reason: "stale" });
      s.updateSettings({ ...s.settings, codec: "h265" });
      r.triggerUndecodable("h264");
      r.triggerRecovered("h265");
      assert.equal(s.settings.codec, "h265");
      assert.equal(s.blockingNotice, null);
      assert.ok(s.hostCodecs.includes("h265") && r.getDecoders().includes("h265"));
    }
  } finally { s.dispose(); }
});

test("虚拟屏开启时画笔使用本地标注并保留仅观看限制", () => {
  const { session: s, calls } = sessionHarness();
  Object.assign(s, { state: "live", sid: 7, virtualDisplayState: "on", annotationGeneration: 8,
    input: { releaseAll() {} }, syncGamepads() {} });
  assert.equal(s.canAnnotate, true);
  s.setAnnotating(true);
  assert.equal(s.annotating, true);
  assert.equal(s.localAnnotation, true);
  s.annotate(8, { type: "clear" });
  assert.equal(calls.length, 0);
  s.setAnnotating(false);
  s.viewOnly = true;
  assert.equal(s.canAnnotate, false);
});
