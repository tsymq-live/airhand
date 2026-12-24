import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applyDecoderProfiles,
  decoderFormat,
  decoderHardwareAcceleration,
  decoderOptimizeForLatency,
  resetDecoderProbeForTest,
} from "../src/lib/codec.ts";
import * as media from "../src/lib/media.ts";
import { VideoPlayer } from "../src/lib/video.ts";

test("decoder configure errors recover; late output is closed without drawing", () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const decoders: any[] = [];
  let fail = true;
  let drawn = 0, closed = 0, unsupported = 0, keys = 0;
  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; decoders.push(this); }
    configure() { if (fail) throw new Error("unsupported config"); this.state = "configured"; }
    close() { this.state = "closed"; }
    decode() {}
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };
  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage() { drawn++; } } as any,
    sync: { onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() { keys++; }, unsupported() { unsupported++; }, recovered() {}, resized() {},
  });
  const key = { seq: 1, key: true, codec: "av1" as const, width: 16, height: 16, captureUs: 0 };
  const data = new Uint8Array(1);
  try {
    assert.doesNotThrow(() => player.push(key, data));
    assert.equal(unsupported, 1);
    assert.equal(keys, 1);
    assert.equal(decoders[0].state, "closed");
    fail = false;
    player.push(key, data);
    player.reset();
    decoders[1].callbacks.output({ close() { closed++; } });
    assert.equal(closed, 1);
    assert.equal(drawn, 0);
  } finally {
    player.reset();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("AV1 解码帧暴露对齐填充时裁到包头画面大小", () => {
  const previousDecoder = (globalThis as any).VideoDecoder;
  const previousChunk = (globalThis as any).EncodedVideoChunk;
  const previousCanvas = (globalThis as any).OffscreenCanvas;
  const decoders: any[] = [];
  const crops: any[] = [];
  (globalThis as any).OffscreenCanvas = class {
    width: number;
    height: number;
    source: any;
    constructor(width: number, height: number) { this.width = width; this.height = height; crops.push(this); }
    getContext() { return { drawImage: (frame: any) => { this.source = frame; } }; }
  };
  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; decoders.push(this); }
    configure() { this.state = "configured"; }
    close() { this.state = "closed"; }
    decode() {}
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };
  const draws: any[] = [];
  const sizes: number[][] = [];
  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage: (...args: any[]) => draws.push(args) } as any,
    sync: { onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() {}, unsupported() {}, recovered() {}, resized: (w, h) => sizes.push([w, h]),
  });
  const frame = {
    timestamp: 1000, displayWidth: 1920, displayHeight: 1088, codedWidth: 1920, codedHeight: 1088,
    visibleRect: { x: 0, y: 0, width: 1920, height: 1088 }, close() {},
  };
  try {
    player.push({ seq: 1, key: true, codec: "av1", width: 1920, height: 1080, captureUs: 0 }, new Uint8Array(1));
    decoders[0].callbacks.output(frame);
    assert.deepEqual(sizes, [[1920, 1080]]);
    assert.equal(crops.length, 1);
    assert.deepEqual([crops[0].width, crops[0].height], [1920, 1080]);
    assert.equal(crops[0].source, frame);
    assert.equal(draws.at(-1)?.[0], crops[0]);
    assert.equal(player.latest, crops[0]);
  } finally {
    player.dispose();
    (globalThis as any).VideoDecoder = previousDecoder;
    (globalThis as any).EncodedVideoChunk = previousChunk;
    (globalThis as any).OffscreenCanvas = previousCanvas;
  }
});

test("画面增强：canvas 变成显示的大小、用最后一帧马上重画；增强不了时用浏览器缩放；报的是画面的大小", () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const decoders: any[] = [];
  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; decoders.push(this); }
    configure() { this.state = "configured"; }
    close() { this.state = "closed"; }
    decode() {}
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };
  const canvas = { width: 16, height: 16 };
  const draws: any[][] = [];
  const ctx: any = { drawImage: (...args: any[]) => draws.push([...args, ctx.imageSmoothingQuality]) };
  const sizes: number[][] = [];
  const enhanced: any[][] = [];
  let enhanceWorks = true;
  const enhancedCanvas = { width: 0, height: 0 };
  const player = new VideoPlayer({
    canvas: canvas as any, ctx,
    sync: { onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() {}, unsupported() {}, recovered() {},
    resized: (w, h) => sizes.push([w, h]),
    enhance: (frame, w, h, level) => {
      enhanced.push([frame.timestamp, w, h, level]);
      return enhanceWorks ? enhancedCanvas as any : null;
    },
  });
  const frame = (timestamp: number, w = 1280, h = 720) => ({
    timestamp, displayWidth: w, displayHeight: h, closed: false, close() { this.closed = true; },
  });
  try {
    player.push({ seq: 1, key: true, codec: "av1", width: 1280, height: 720, captureUs: 0 }, new Uint8Array(1));
    const output = (f: any) => decoders[0].callbacks.output(f);

    const a = frame(1);
    output(a);
    assert.deepEqual(sizes, [[1280, 720]]);
    assert.deepEqual([canvas.width, canvas.height], [1280, 720]);
    assert.deepEqual(draws.at(-1)!.slice(0, 3), [a, 0, 0]);
    assert.equal(a.closed, false, "最后一帧留着重画用");
    const b = frame(2);
    output(b);
    assert.equal(a.closed, true);
    assert.deepEqual(sizes, [[1280, 720]], "大小没变不再报");

    player.setLayout({ w: 1920, h: 1080 }, "medium");
    assert.deepEqual(enhanced, [[2, 1920, 1080, "medium"]]);
    assert.deepEqual([canvas.width, canvas.height], [1920, 1080]);
    assert.deepEqual(draws.at(-1)!.slice(0, 3), [enhancedCanvas, 0, 0]);
    assert.deepEqual(sizes, [[1280, 720]], "报的还是画面的大小，不是 canvas 的");
    const n = draws.length;
    player.setLayout({ w: 1920, h: 1080 }, "medium");
    assert.equal(draws.length, n, "没变不重画");

    output(frame(3));
    assert.deepEqual(enhanced.at(-1), [3, 1920, 1080, "medium"]);

    enhanceWorks = false;
    player.setLayout({ w: 2560, h: 1440 }, "high");
    assert.deepEqual([canvas.width, canvas.height], [2560, 1440]);
    assert.deepEqual(draws.at(-1)!.slice(1), [0, 0, 2560, 1440, "high"]);

    enhanceWorks = true;
    const calls = enhanced.length;
    player.setLayout({ w: 1000, h: 600 }, "high");
    assert.equal(enhanced.length, calls + 1);
    assert.deepEqual(enhanced.at(-1), [3, 1000, 563, "high"]);
    assert.deepEqual([canvas.width, canvas.height], [1000, 563]);

    player.setLayout(null, "off");
    assert.deepEqual([canvas.width, canvas.height], [1280, 720]);
    assert.deepEqual(draws.at(-1)!.length, 4);

    const drawImage = ctx.drawImage;
    ctx.drawImage = (...args: any[]) => {
      if (args[0] === enhancedCanvas) throw new Error("unsupported");
      return drawImage(...args);
    };
    player.setLayout({ w: 1920, h: 1080 }, "low");
    assert.deepEqual(draws.at(-1)!.slice(1, 5), [0, 0, 1920, 1080]);
    const tried = enhanced.length;
    player.setLayout({ w: 2560, h: 1440 }, "low");
    assert.equal(enhanced.length, tried);
    assert.deepEqual(draws.at(-1)!.slice(1, 5), [0, 0, 2560, 1440]);

    const last = frame(4);
    output(last);
    player.dispose();
    assert.equal(last.closed, true, "不要这个画面了：最后一帧也放掉");
  } finally {
    player.dispose();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("首帧未解出时 decodeQueueSize 堆积不陷入重置死锁，等待首帧超时后触发 unsupported", async () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const decoders: any[] = [];
  const unsupported: string[] = [];
  let keys = 0;
  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 9;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; decoders.push(this); }
    configure() { this.state = "configured"; }
    close() { this.state = "closed"; }
    decode() {}
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };
  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage() {} } as any,
    sync: { onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() { keys++; },
    unsupported(c) { unsupported.push(c); },
    recovered() {},
    resized() {},
    firstFrameTimeoutMs: 25,
  });
  try {
    player.push({ seq: 1, key: true, codec: "av1", width: 1280, height: 720, captureUs: 0 }, new Uint8Array(4));
    player.push({ seq: 2, key: false, codec: "av1", width: 1280, height: 720, captureUs: 16000 }, new Uint8Array(4));
    player.push({ seq: 3, key: false, codec: "av1", width: 1280, height: 720, captureUs: 32000 }, new Uint8Array(4));
    assert.deepEqual(unsupported, []);
    assert.equal(decoders.length, 1);
    await new Promise((r) => setTimeout(r, 45));
    assert.deepEqual(unsupported, ["av1"]);
    assert.ok(keys >= 1);
  } finally {
    player.dispose();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("静止画面仅有一帧时解码超时触发 unsupported，正常出帧则取消超时并传递 recovered codec", async () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const decoders: any[] = [];
  const unsupported: string[] = [];
  const recovered: string[] = [];
  let decodeCalls = 0;
  let keys = 0;
  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; decoders.push(this); }
    configure() { this.state = "configured"; }
    close() { this.state = "closed"; }
    decode() { decodeCalls++; }
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };
  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage() {} } as any,
    sync: { onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() { keys++; },
    unsupported(c) { unsupported.push(c); },
    recovered(c) { recovered.push(c); },
    resized() {},
    firstFrameTimeoutMs: 25,
  });
  try {
    player.push({ seq: 1, key: true, codec: "av1", width: 1280, height: 720, captureUs: 0 }, new Uint8Array(4));
    player.push({ seq: 2, key: false, codec: "h264", width: 1280, height: 720, captureUs: 16000 }, new Uint8Array(4));
    assert.equal(decodeCalls, 1);
    assert.ok(keys >= 1);

    await new Promise((r) => setTimeout(r, 45));
    assert.deepEqual(unsupported, ["av1"]);

    player.push({ seq: 3, key: true, codec: "h265", width: 1280, height: 720, captureUs: 32000 }, new Uint8Array(4));
    decoders.at(-1).callbacks.output({
      timestamp: 3000, displayWidth: 1280, displayHeight: 720, close() {},
    });
    await new Promise((r) => setTimeout(r, 45));
    assert.deepEqual(recovered, ["h265"]);
    assert.deepEqual(unsupported, ["av1"]);
  } finally {
    player.dispose();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("非有限 onVideo 返回值回退为当前时间；溢出遇到关键帧立即重置并解码；flush(>8) 跳到最新关键帧；resized 抛错仍释放 frame", () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const decodedTs: number[] = [];
  let closes = 0;
  let lastCallbacks: any = null;
  (globalThis as any).VideoDecoder = class {
    state = "configured";
    decodeQueueSize = 0;
    constructor(cb: any) { lastCallbacks = cb; }
    configure() {}
    close() { closes++; this.state = "closed"; }
    decode(chunk: any) { decodedTs.push(chunk.timestamp); }
  };
  (globalThis as any).EncodedVideoChunk = class {
    timestamp: number;
    constructor(opts: any) { this.timestamp = opts.timestamp; }
  };

  let dueOverride = (now: number) => now;
  let keyRequests = 0;
  let throwResized = false;
  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage() {} } as any,
    sync: { onVideo: (_h: number, now: number) => dueOverride(now) } as any,
    requestKeyframe() { keyRequests++; },
    unsupported() {},
    recovered() {},
    resized() { if (throwResized) throw new Error("resize failed"); },
    firstFrameTimeoutMs: 5000,
  });
  try {
    dueOverride = () => Number.NaN;
    player.push({ seq: 1, key: true, codec: "h264", width: 640, height: 360, captureUs: 1000 }, new Uint8Array(4));
    assert.equal(decodedTs.length, 1);

    decodedTs.length = 0;
    dueOverride = (now) => now + 5000;
    for (let seq = 2; seq <= 12; seq++) {
      player.push(
        { seq, key: seq === 5 || seq === 10, codec: "h264", width: 640, height: 360, captureUs: seq * 1000 },
        new Uint8Array(4),
      );
    }
    assert.equal(decodedTs.length, 0);
    player.flush();
    assert.deepEqual(decodedTs, [10_000, 11_000, 12_000]);

    decodedTs.length = 0;
    closes = 0;
    keyRequests = 0;
    dueOverride = (now) => now + 5000;
    for (let seq = 13; seq <= 132; seq++) {
      player.push(
        { seq, key: seq === 13, codec: "h264", width: 640, height: 360, captureUs: seq * 1000 },
        new Uint8Array(4),
      );
    }
    assert.equal(closes, 0);
    player.push({ seq: 133, key: true, codec: "h264", width: 640, height: 360, captureUs: 133_000 }, new Uint8Array(4));
    assert.equal(closes, 1);
    assert.equal(keyRequests, 0);
    assert.deepEqual(decodedTs, [133_000]);

    throwResized = true;
    let frameClosed = 0;
    assert.throws(
      () =>
        lastCallbacks.output({
          timestamp: 133_000,
          displayWidth: 800,
          displayHeight: 600,
          close() { frameClosed++; },
        }),
      /resize failed/,
    );
    assert.equal(frameClosed, 1);
  } finally {
    player.dispose();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("同步的解码器探测 profile 会直接用于 VideoPlayer.configure，且省略不支持的 optimizeForLatency", () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const configs: any[] = [];
  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; }
    configure(cfg: any) { configs.push(cfg); this.state = "configured"; }
    close() { this.state = "closed"; }
    decode() {}
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };
  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage() {} } as any,
    sync: { onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() {}, unsupported() {}, recovered() {}, resized() {},
  });
  try {
    resetDecoderProbeForTest();
    applyDecoderProfiles({ h265: { codec: "hev1.1.6.L120.B0", optimizeForLatency: false } });
    player.push({ seq: 1, key: true, codec: "h265", width: 1920, height: 1080, captureUs: 0 }, new Uint8Array(4));
    assert.equal(configs.length, 1);
    assert.equal(configs[0].codec, "hev1.1.6.L120.B0");
    assert.equal("optimizeForLatency" in configs[0], false);
  } finally {
    player.dispose();
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("H.265 解码依次降级：先保留低延迟切换 HVCC+hvcC -> 再关闭 optimizeForLatency；仅全部失败才报 unsupported", async () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const configs: any[] = [];
  const decodedPayloads: { type: string; data: number[] }[] = [];
  const unsupported: string[] = [];
  const recovered: string[] = [];
  const decoders: any[] = [];

  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; decoders.push(this); }
    configure(cfg: any) {
      configs.push(cfg);
      if (cfg.optimizeForLatency || !cfg.description) throw new Error("reject");
      this.state = "configured";
    }
    close() { this.state = "closed"; }
    decode(chunk: any) { decodedPayloads.push({ type: chunk.type, data: Array.from(chunk.data) }); }
  };
  (globalThis as any).EncodedVideoChunk = class {
    type: string;
    data: Uint8Array;
    constructor(init: any) { this.type = init.type; this.data = init.data; }
  };

  const vps = [0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x99];
  const sps = [0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x7b, 0xa4, 0x98];
  const pps = [0x44, 0x01, 0xc1, 0x72, 0xb4, 0x62, 0x40];
  const idr = [0x26, 0x01, 0xaf, 0x08];
  const delta = [0x02, 0x01, 0xd0, 0x11];
  const keyBytes = new Uint8Array([
    0, 0, 0, 1, ...vps,
    0, 0, 0, 1, ...sps,
    0, 0, 0, 1, ...pps,
    0, 0, 0, 1, ...idr,
  ]);

  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage() {} } as any,
    sync: { enabled: false, onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() {},
    unsupported(c) { unsupported.push(c); },
    recovered(c) { recovered.push(c); },
    resized() {},
  });

  try {
    resetDecoderProbeForTest();
    player.push({ seq: 1, key: true, codec: "h265", width: 1280, height: 720, captureUs: 0 }, keyBytes);
    assert.equal(unsupported.length, 0);
    assert.equal(configs.length, 3);
    assert.equal(configs[0].optimizeForLatency, true);
    assert.equal(configs[0].description, undefined);
    assert.equal(configs[1].optimizeForLatency, true);
    assert.ok(configs[1].description instanceof Uint8Array);
    assert.equal("optimizeForLatency" in configs[2], false);
    assert.ok(configs[2].description instanceof Uint8Array);
    assert.equal(configs[2].codec, "hvc1.1.6.L123.B0");
    assert.deepEqual(decodedPayloads[0], { type: "key", data: [0, 0, 0, idr.length, ...idr] });
    assert.equal(player.debugStats().decoderCodec, "hvc1.1.6.L123.B0/hvcc/std");

    decoders.at(-1).callbacks.output({
      timestamp: 1000, displayWidth: 1280, displayHeight: 720, close() {},
    });
    assert.deepEqual(recovered, ["h265"]);
    assert.equal(decoderFormat("h265"), "hvcc");
    assert.equal(decoderOptimizeForLatency("h265"), false);

    player.push({ seq: 2, key: false, codec: "h265", width: 1280, height: 720, captureUs: 16000 }, new Uint8Array([0, 0, 1, ...delta]));
    assert.deepEqual(decodedPayloads[1], { type: "delta", data: [0, 0, 0, delta.length, ...delta] });

    // Exhausted fallbacks still notify unsupported("h265")
    resetDecoderProbeForTest();
    const failPlayer = new VideoPlayer({
      canvas: { width: 16, height: 16 } as any,
      ctx: { drawImage() {} } as any,
      sync: { enabled: false, onVideo: (_h: number, now: number) => now } as any,
      requestKeyframe() {},
      unsupported(c) { unsupported.push(c); },
      recovered() {},
      resized() {},
    });
    (globalThis as any).VideoDecoder = class {
      state = "unconfigured";
      decodeQueueSize = 0;
      constructor() {}
      configure() { throw new Error("always fail"); }
      close() { this.state = "closed"; }
      decode() {}
    };
    failPlayer.push({ seq: 3, key: true, codec: "h265", width: 1280, height: 720, captureUs: 0 }, keyBytes);
    assert.deepEqual(unsupported, ["h265"]);
    failPlayer.dispose();
  } finally {
    player.dispose();
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("H.265 优先尝试保留 optimizeForLatency 的 HVCC 回退（WKWebView 场景不误关低延迟）", () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const configs: any[] = [];
  const decoders: any[] = [];
  const recovered: string[] = [];

  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; decoders.push(this); }
    configure(cfg: any) {
      configs.push(cfg);
      if (!cfg.description) throw new Error("needs hvcC");
      this.state = "configured";
    }
    close() { this.state = "closed"; }
    decode() {}
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };

  const vps = [0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x99];
  const sps = [0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x7b, 0xa4, 0x98];
  const pps = [0x44, 0x01, 0xc1, 0x72, 0xb4, 0x62, 0x40];
  const idr = [0x26, 0x01, 0xaf, 0x08];
  const keyBytes = new Uint8Array([
    0, 0, 0, 1, ...vps,
    0, 0, 0, 1, ...sps,
    0, 0, 0, 1, ...pps,
    0, 0, 0, 1, ...idr,
  ]);

  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage() {} } as any,
    sync: { enabled: false, onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() {},
    unsupported() { assert.fail("should recover via HVCC+ll"); },
    recovered(c) { recovered.push(c); },
    resized() {},
  });

  try {
    resetDecoderProbeForTest();
    player.push({ seq: 1, key: true, codec: "h265", width: 1280, height: 720, captureUs: 0 }, keyBytes);
    assert.equal(configs.length, 2);
    assert.equal(configs[0].optimizeForLatency, true);
    assert.equal(configs[0].description, undefined);
    assert.equal(configs[1].optimizeForLatency, true);
    assert.ok(configs[1].description instanceof Uint8Array);
    assert.equal(player.debugStats().decoderCodec, "hvc1.1.6.L123.B0/hvcc/ll");

    decoders.at(-1).callbacks.output({
      timestamp: 1000, displayWidth: 1280, displayHeight: 720, close() {},
    });
    assert.deepEqual(recovered, ["h265"]);
    assert.equal(decoderFormat("h265"), "hvcc");
    assert.equal(decoderOptimizeForLatency("h265"), true);
  } finally {
    player.dispose();
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("H.265 在 HVCC 拒绝时仍可通过 annexbStd 回退到 Annex-B + 关闭 optimizeForLatency", () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const configs: any[] = [];
  const decoders: any[] = [];

  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; decoders.push(this); }
    configure(cfg: any) {
      configs.push(cfg);
      if (cfg.optimizeForLatency || cfg.description) throw new Error("only annexb std");
      this.state = "configured";
    }
    close() { this.state = "closed"; }
    decode() {}
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };

  const vps = [0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x99];
  const sps = [0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x7b, 0xa4, 0x98];
  const pps = [0x44, 0x01, 0xc1, 0x72, 0xb4, 0x62, 0x40];
  const idr = [0x26, 0x01, 0xaf, 0x08];
  const keyBytes = new Uint8Array([
    0, 0, 0, 1, ...vps,
    0, 0, 0, 1, ...sps,
    0, 0, 0, 1, ...pps,
    0, 0, 0, 1, ...idr,
  ]);

  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage() {} } as any,
    sync: { enabled: false, onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() {},
    unsupported() { assert.fail("should recover via annexbStd"); },
    recovered() {},
    resized() {},
  });

  try {
    resetDecoderProbeForTest();
    player.push({ seq: 1, key: true, codec: "h265", width: 1280, height: 720, captureUs: 0 }, keyBytes);
    assert.equal(configs.length, 4);
    assert.equal(configs[0].optimizeForLatency, true);
    assert.equal(configs[0].description, undefined);
    assert.equal(configs[1].optimizeForLatency, true);
    assert.ok(configs[1].description instanceof Uint8Array);
    assert.equal("optimizeForLatency" in configs[2], false);
    assert.ok(configs[2].description instanceof Uint8Array);
    assert.equal("optimizeForLatency" in configs[3], false);
    assert.equal(configs[3].description, undefined);

    decoders.at(-1).callbacks.output({
      timestamp: 1000, displayWidth: 1280, displayHeight: 720, close() {},
    });
    assert.equal(decoderFormat("h265"), "annexb");
    assert.equal(decoderOptimizeForLatency("h265"), false);
  } finally {
    player.dispose();
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("H.265 与 AV1 将 prefer-hardware 透传给 configure，并在硬解失败后回退到 no-preference", () => {
  const previous = (globalThis as any).VideoDecoder;
  const chunks = (globalThis as any).EncodedVideoChunk;
  const configs: any[] = [];
  const decoders: any[] = [];

  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    callbacks: any;
    constructor(callbacks: any) { this.callbacks = callbacks; decoders.push(this); }
    configure(cfg: any) {
      configs.push(cfg);
      if (cfg.hardwareAcceleration === "prefer-hardware") throw new Error("hw busy");
      this.state = "configured";
    }
    close() { this.state = "closed"; }
    decode() {}
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };

  const vps = [0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x99];
  const sps = [0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x7b, 0xa4, 0x98];
  const pps = [0x44, 0x01, 0xc1, 0x72, 0xb4, 0x62, 0x40];
  const idr = [0x26, 0x01, 0xaf, 0x08];
  const keyBytes = new Uint8Array([
    0, 0, 0, 1, ...vps,
    0, 0, 0, 1, ...sps,
    0, 0, 0, 1, ...pps,
    0, 0, 0, 1, ...idr,
  ]);

  const player = new VideoPlayer({
    canvas: { width: 16, height: 16 } as any,
    ctx: { drawImage() {} } as any,
    sync: { enabled: false, onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() {},
    unsupported(c) { assert.fail(`unexpected unsupported(${c})`); },
    recovered() {},
    resized() {},
  });

  try {
    resetDecoderProbeForTest();
    applyDecoderProfiles({
      h265: {
        codec: "hvc1.1.6.L153.B0",
        optimizeForLatency: true,
        format: "hvcc",
        hardwareAcceleration: "prefer-hardware",
      },
      av1: {
        codec: "av01.0.13M.08",
        optimizeForLatency: true,
        hardwareAcceleration: "prefer-hardware",
      },
    });
    assert.equal(decoderHardwareAcceleration("h265"), "prefer-hardware");
    assert.equal(decoderHardwareAcceleration("av1"), "prefer-hardware");

    // H.265 tries prefer-hardware (ll -> std), then drops to no-preference
    player.push({ seq: 1, key: true, codec: "h265", width: 1280, height: 720, captureUs: 0 }, keyBytes);
    assert.equal(configs[0].hardwareAcceleration, "prefer-hardware");
    assert.equal(configs.at(-1).hardwareAcceleration, "no-preference");
    assert.ok(configs.at(-1).description instanceof Uint8Array);
    decoders.at(-1).callbacks.output({
      timestamp: 1000, displayWidth: 1280, displayHeight: 720, close() {},
    });
    assert.equal(decoderHardwareAcceleration("h265"), "no-preference");

    // AV1 passes prefer-hardware, then immediately retries lastKey with no-preference
    const av1Idx = configs.length;
    player.push({ seq: 2, key: true, codec: "av1", width: 1280, height: 720, captureUs: 16000 }, new Uint8Array(4));
    assert.equal(configs[av1Idx].hardwareAcceleration, "prefer-hardware");
    assert.equal(configs[av1Idx + 1].hardwareAcceleration, "no-preference");
    assert.equal(decoderHardwareAcceleration("av1"), "no-preference");
  } finally {
    player.dispose();
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = previous;
    (globalThis as any).EncodedVideoChunk = chunks;
  }
});

test("RAW_VIDEO 32字节头解析不受 flags<24 影响，VideoPlayer.pushRaw 构造 NV12 VideoFrame 并合帧", () => {
  for (const flags of [0, 1]) {
    const pkt = new Uint8Array(media.RAW_HEADER_LEN + 6);
    const dv = new DataView(pkt.buffer);
    dv.setUint8(0, media.RAW_VIDEO);
    dv.setUint8(1, 2);
    dv.setUint8(2, media.RAW_PIX_NV12);
    dv.setUint8(3, flags);
    dv.setUint32(4, 99, true);
    dv.setBigUint64(8, 123456n, true);
    dv.setUint32(16, 4, true);
    dv.setUint32(20, 2, true);
    dv.setUint32(24, 2, true);
    dv.setUint32(28, 2, true);
    pkt.set([10, 20, 30, 40, 50, 60], media.RAW_HEADER_LEN);

    assert.equal(media.headerLen(dv), media.RAW_HEADER_LEN);
    assert.equal(media.kind(dv), media.RAW_VIDEO);
    assert.deepEqual(Array.from(media.payload(pkt, dv)), [10, 20, 30, 40, 50, 60]);
    assert.deepEqual(media.rawVideoHeader(dv), {
      stream: 2,
      pixFmt: media.RAW_PIX_NV12,
      key: flags === 1,
      seq: 99,
      tsUs: 123456,
      codedWidth: 4,
      codedHeight: 2,
      displayWidth: 2,
      displayHeight: 2,
    });
  }

  const prevDecoder = (globalThis as any).VideoDecoder;
  const prevChunk = (globalThis as any).EncodedVideoChunk;
  const prevFrame = (globalThis as any).VideoFrame;
  const decoders: any[] = [];
  const frames: any[] = [];
  const draws: any[] = [];
  const recovered: string[] = [];
  const sizes: number[][] = [];
  let dueOffset = 0;

  (globalThis as any).VideoDecoder = class {
    state = "unconfigured";
    decodeQueueSize = 0;
    constructor() { decoders.push(this); }
    configure() { this.state = "configured"; }
    close() { this.state = "closed"; }
    decode() {}
  };
  (globalThis as any).EncodedVideoChunk = class { constructor(_: any) {} };
  (globalThis as any).VideoFrame = class {
    data: Uint8Array;
    init: any;
    displayWidth: number;
    displayHeight: number;
    timestamp: number;
    closed = false;
    constructor(data: Uint8Array, init: any) {
      this.data = new Uint8Array(data);
      this.init = init;
      this.displayWidth = init.visibleRect?.width ?? init.codedWidth;
      this.displayHeight = init.visibleRect?.height ?? init.codedHeight;
      this.timestamp = init.timestamp;
      frames.push(this);
    }
    close() { this.closed = true; }
  };

  const canvas = { width: 16, height: 16 };
  const player = new VideoPlayer({
    canvas: canvas as any,
    ctx: { drawImage: (...args: any[]) => draws.push(args) } as any,
    sync: { onVideo: (_h: number, now: number) => now + dueOffset } as any,
    requestKeyframe() {},
    unsupported() {},
    recovered(c) { recovered.push(c); },
    resized(w, h) { sizes.push([w, h]); },
  });

  try {
    player.push({ seq: 1, key: true, codec: "h264", width: 4, height: 2, captureUs: 0 }, new Uint8Array([1, 2, 3, 4]));
    assert.equal(decoders[0].state, "configured");

    const rawHdr = {
      stream: 0,
      pixFmt: media.RAW_PIX_NV12,
      key: true,
      seq: 2,
      tsUs: 5000,
      codedWidth: 640,
      codedHeight: 384,
      displayWidth: 640,
      displayHeight: 360,
    };
    const nv12 = new Uint8Array((640 * 384 * 3) / 2);
    player.pushRaw(rawHdr, nv12);

    assert.equal(decoders[0].state, "closed");
    assert.deepEqual(recovered, ["h265"]);
    assert.deepEqual(sizes, [[640, 360]]);
    assert.equal(player.debugStats().decoderCodec, "native/d3d11va/nv12");
    assert.equal(frames[0].init.format, "NV12");
    assert.deepEqual(frames[0].init.visibleRect, { x: 0, y: 0, width: 640, height: 360 });
    assert.deepEqual(frames[0].init.colorSpace, {
      primaries: "bt709",
      transfer: "bt709",
      matrix: "bt709",
      fullRange: false,
    });
    assert.equal(draws.length, 1);

    // 延迟到达的两帧只保留最后一帧并在 flush 时渲染，旧帧被关闭防泄漏
    dueOffset = 500;
    player.pushRaw({ ...rawHdr, seq: 3, tsUs: 6000 }, nv12);
    player.pushRaw({ ...rawHdr, seq: 4, tsUs: 7000 }, nv12);
    assert.equal(frames[1].closed, true);
    assert.equal(frames[2].closed, false);
    assert.equal(draws.length, 1);
    player.flush();
    assert.equal(draws.length, 2);
    assert.equal(draws[1][0], frames[2]);
  } finally {
    player.dispose();
    (globalThis as any).VideoDecoder = prevDecoder;
    (globalThis as any).EncodedVideoChunk = prevChunk;
    (globalThis as any).VideoFrame = prevFrame;
  }
});

test("VideoPlayer.pushRaw 在浏览器拒绝 colorSpace 时回退不带 colorSpace 重试且不触发 unsupported", () => {
  const prevFrame = (globalThis as any).VideoFrame;
  const frames: any[] = [];
  const draws: any[] = [];
  const unsupported: string[] = [];

  (globalThis as any).VideoFrame = class {
    data: Uint8Array;
    init: any;
    displayWidth: number;
    displayHeight: number;
    timestamp: number;
    constructor(data: Uint8Array, init: any) {
      if (init.colorSpace !== undefined) {
        throw new TypeError("unsupported colorSpace");
      }
      this.data = new Uint8Array(data);
      this.init = init;
      this.displayWidth = init.visibleRect?.width ?? init.codedWidth;
      this.displayHeight = init.visibleRect?.height ?? init.codedHeight;
      this.timestamp = init.timestamp;
      frames.push(this);
    }
    close() {}
  };

  const canvas = { width: 16, height: 16 };
  const player = new VideoPlayer({
    canvas: canvas as any,
    ctx: { drawImage: (...args: any[]) => draws.push(args) } as any,
    sync: { onVideo: (_h: number, now: number) => now } as any,
    requestKeyframe() {},
    unsupported(c) { unsupported.push(c); },
    recovered() {},
    resized() {},
  });

  try {
    const nv12 = new Uint8Array((4 * 2 * 3) / 2);
    player.pushRaw(
      {
        stream: 0,
        pixFmt: media.RAW_PIX_NV12,
        key: true,
        seq: 1,
        tsUs: 1000,
        codedWidth: 4,
        codedHeight: 2,
        displayWidth: 4,
        displayHeight: 2,
      },
      nv12,
    );
    assert.deepEqual(unsupported, []);
    assert.equal(frames.length, 1);
    assert.equal(frames[0].init.colorSpace, undefined);
    assert.equal(draws.length, 1);
  } finally {
    player.dispose();
    (globalThis as any).VideoFrame = prevFrame;
  }
});

test("turning off enhancement releases GPU resources once and keeps the video player reusable", () => {
  const player = new VideoPlayer({} as any);
  let released = 0;
  player.setLayout(null, "low");
  (player as any).enhancer = { dispose() { released++; } };
  player.setLayout(null, "off");
  assert.equal(released, 1);
  player.dispose();
  assert.equal(released, 1);
});

test("channel reset drops retained video frames while decoder recovery keeps them for redraw", () => {
  const player = new VideoPlayer({} as any);
  let closed = 0;
  Object.assign(player, { last: { close() { closed++; } }, lastKey: {}, lastCrop: {} });
  player.reset();
  assert.equal(closed, 0);
  player.reset(true);
  assert.equal(closed, 1);
  assert.equal((player as any).lastKey, null);
  assert.equal((player as any).lastCrop, null);
  player.dispose();
  assert.equal(closed, 1);
});
