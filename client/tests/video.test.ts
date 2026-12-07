import assert from "node:assert/strict";
import { test } from "node:test";
import { applyDecoderProfiles, resetDecoderProbeForTest } from "../src/lib/codec.ts";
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
    assert.equal(enhanced.length, calls);
    assert.deepEqual([canvas.width, canvas.height], [1280, 720]);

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
