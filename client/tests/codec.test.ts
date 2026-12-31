import assert from "node:assert/strict";
import { test } from "node:test";
import {
  annexBToAvc,
  annexBToHevc,
  applyDecoderProfiles,
  avcC,
  bestCodec,
  canFallbackToNativeDecoder,
  codecString,
  codecUsable,
  decoderFormat,
  decoderHardwareAcceleration,
  decoderOptimizeForLatency,
  disableNativeDecoder,
  ebspToRbsp,
  enableNativeDecoder,
  hevcCodecStringFromSps,
  hevcProbeStatus,
  hvcC,
  isAppleWebKitUa,
  isWebKitGtkUa,
  markDecoderNoHwPref,
  matchedDecoderProfiles,
  nativeDecodeCodecs,
  needsWindowsHevcExtension,
  parseHevcSps,
  prefersHvccFirst,
  registerNativeDecoders,
  resetDecoderProbeForTest,
  splitAnnexB,
  supportedDecoders,
} from "../src/lib/codec.ts";

const SPS = [0x67, 0x42, 0xc0, 0x28, 0xda, 0x01];
const PPS = [0x68, 0xce, 0x3c, 0x80];
const IDR = [0x65, 0x88, 0x84, 0x00, 0x00, 0x03, 0x00, 0x10];
const AUD = [0x09, 0xf0];

const HEVC_VPS = [0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x99];
const HEVC_SPS_L123 = [0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0xb0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x7b, 0xa4, 0x98];
const HEVC_PPS = [0x44, 0x01, 0xc1, 0x72, 0xb4, 0x62, 0x40];
const HEVC_AUD = [0x46, 0x10];
const HEVC_IDR = [0x26, 0x01, 0xaf, 0x08];
const HEVC_DELTA = [0x02, 0x01, 0xd0, 0x11];

test("拆分 3 字节和 4 字节起始码，NAL 内部的 00 00 03 不受影响", () => {
  const data = new Uint8Array([0, 0, 0, 1, ...AUD, 0, 0, 1, ...SPS, 0, 0, 0, 1, ...PPS, 0, 0, 1, ...IDR]);
  const nals = splitAnnexB(data).map((n) => Array.from(n));
  assert.deepEqual(nals, [AUD, SPS, PPS, IDR]);
  assert.deepEqual(splitAnnexB(new Uint8Array([1, 2, 3])), []);
});

test("关键帧：参数集单独拿出来，其余改为 4 字节长度前缀，去掉访问单元分隔符", () => {
  const data = new Uint8Array([0, 0, 0, 1, ...AUD, 0, 0, 0, 1, ...SPS, 0, 0, 0, 1, ...PPS, 0, 0, 0, 1, ...IDR]);
  const r = annexBToAvc(data);
  assert.deepEqual(Array.from(r.sps!), SPS);
  assert.deepEqual(Array.from(r.pps!), PPS);
  assert.deepEqual(Array.from(r.data), [0, 0, 0, IDR.length, ...IDR]);
});

test("真彩：单独探测 AV1 High，不要求硬件 AV1，也不自动启用", async (t) => {
  const previous = globalThis.VideoDecoder;
  t.after(() => { globalThis.VideoDecoder = previous; });
  const high = "av01.1.13M.08.0.000.01.01.01.0";
  globalThis.VideoDecoder = class {
    static async isConfigSupported(config: VideoDecoderConfig) {
      return { supported: config.codec === high && config.hardwareAcceleration === "prefer-software" };
    }
  } as any;
  assert.equal(codecString("av1High", new Uint8Array()), high);
  resetDecoderProbeForTest();
  t.after(resetDecoderProbeForTest);
  const support = { decoders: await supportedDecoders() };
  assert.deepEqual(support.decoders, ["h264", "av1High"]);
  assert.ok(!codecUsable("av1High", support.decoders));
  assert.ok(codecUsable("av1High", support.decoders, ["av1High"]));
  assert.ok(!codecUsable("av1High", support.decoders, ["av1"]));
  assert.ok(!codecUsable("av1High", ["av1"], ["av1High"]));
  assert.equal(bestCodec(support.decoders, ["av1High", "h264"]), "h264");
});

test("非关键帧：多个 slice 都保留", () => {
  const p1 = [0x41, 0x9a, 0x01];
  const p2 = [0x41, 0x9b, 0x02, 0x03];
  const r = annexBToAvc(new Uint8Array([0, 0, 1, ...p1, 0, 0, 1, ...p2]));
  assert.equal(r.sps, undefined);
  assert.deepEqual(Array.from(r.data), [0, 0, 0, 3, ...p1, 0, 0, 0, 4, ...p2]);
});

test("avcC：profile/level 来自 SPS，NAL 长度字段 4 字节", () => {
  const c = Array.from(avcC(new Uint8Array(SPS), new Uint8Array(PPS)));
  assert.deepEqual(c, [1, 0x42, 0xc0, 0x28, 0xff, 0xe1, 0, SPS.length, ...SPS, 1, 0, PPS.length, ...PPS]);
});

test("编码格式优先级：AV1 > HEVC > H.264，取双方都支持的里最好的", () => {
  assert.equal(bestCodec(["h264", "h265", "av1"]), "av1");
  assert.equal(bestCodec(["h264", "h265"]), "h265");
  assert.equal(bestCodec(["h264"]), "h264");
  assert.equal(bestCodec(["h264", "h265", "av1"], ["h264", "h265"]), "h265");
  assert.equal(bestCodec(["h264", "av1"], ["h264", "h265", "av1"]), "av1");
  assert.equal(bestCodec(["h264", "av1"], ["h264", "h265"]), "h264");
  assert.equal(bestCodec([], []), "h264");
  assert.ok(codecUsable("h264", [], []));
  assert.ok(!codecUsable("av1", ["h264", "av1"], ["h264", "h265"]));
  assert.ok(codecUsable("h265", ["h264", "h265"], ["h264", "h265"]));
});

test("supportedDecoders：放宽 H.265 探测顺序，记住命中的 codec 与 optimizeForLatency", async () => {
  const prev = (globalThis as any).VideoDecoder;
  const tried: any[] = [];
  (globalThis as any).VideoDecoder = {
    async isConfigSupported(cfg: any) {
      tried.push({ codec: cfg.codec, latency: cfg.optimizeForLatency, hw: cfg.hardwareAcceleration });
      if (cfg.codec.startsWith("avc1.")) return { supported: true };
      if (cfg.codec === "hev1.1.6.L123.B0" && !cfg.optimizeForLatency) return { supported: true };
      return { supported: false };
    },
  };
  try {
    resetDecoderProbeForTest();
    const out = await supportedDecoders();
    assert.deepEqual(out, ["h264", "h265"]);
    assert.equal(codecString("h265", new Uint8Array(0)), "hev1.1.6.L123.B0");
    assert.equal(decoderOptimizeForLatency("h265"), false);
    assert.equal(decoderOptimizeForLatency("h264"), true);
    assert.ok(tried.some((t) => t.codec === "hvc1.1.6.L153.B0" && t.latency === true));
  } finally {
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = prev;
  }
});

test("supportedDecoders 覆盖 L120 与 hev1.1.6.L153.B0 候选，且可通过 matchedDecoderProfiles/applyDecoderProfiles 同步到 Worker", async () => {
  const prev = (globalThis as any).VideoDecoder;
  (globalThis as any).VideoDecoder = {
    async isConfigSupported(cfg: any) {
      if (cfg.codec.startsWith("avc1.")) return { supported: true };
      if (cfg.codec === "hev1.1.6.L153.B0" && !cfg.optimizeForLatency) return { supported: true };
      return { supported: false };
    },
  };
  try {
    resetDecoderProbeForTest();
    const out = await supportedDecoders();
    assert.deepEqual(out, ["h264", "h265"]);
    const synced = matchedDecoderProfiles();
    assert.deepEqual(synced.h265, {
      codec: "hev1.1.6.L153.B0",
      optimizeForLatency: false,
      hardwareAcceleration: "prefer-hardware",
    });

    resetDecoderProbeForTest();
    assert.equal(codecString("h265", new Uint8Array(0)), "hvc1.1.6.L153.B0");
    assert.equal(decoderOptimizeForLatency("h265"), true);

    applyDecoderProfiles(synced);
    assert.equal(codecString("h265", new Uint8Array(0)), "hev1.1.6.L153.B0");
    assert.equal(decoderOptimizeForLatency("h265"), false);

    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = {
      async isConfigSupported(cfg: any) {
        if (cfg.codec.startsWith("avc1.")) return { supported: true };
        if (cfg.codec === "hev1.1.6.L120.B0" && !cfg.optimizeForLatency) return { supported: true };
        return { supported: false };
      },
    };
    const out120 = await supportedDecoders();
    assert.deepEqual(out120, ["h264", "h265"]);
    assert.equal(codecString("h265", new Uint8Array(0)), "hev1.1.6.L120.B0");
    assert.equal(decoderOptimizeForLatency("h265"), false);
  } finally {
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = prev;
  }
});

test("needsWindowsHevcExtension 仅在 Windows 桌面端、Edge 或 Firefox 下提示缺失系统扩展", () => {
  const winUa = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
  const edgeUa = `${winUa} Edg/131.0.0.0`;
  const ffUa = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:134.0) Gecko/20100101 Firefox/134.0";
  const macUa = "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0) AppleWebKit/605.1.15 Safari/605.1.15";
  const linuxUa = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36";

  assert.equal(needsWindowsHevcExtension(winUa, "Win32", true), true);
  assert.equal(needsWindowsHevcExtension(edgeUa, "Win32", false), true);
  assert.equal(needsWindowsHevcExtension(ffUa, "Win32", false), true);
  assert.equal(needsWindowsHevcExtension(winUa, "Win32", false), false);
  assert.equal(needsWindowsHevcExtension(macUa, "MacIntel", true), false);
  assert.equal(needsWindowsHevcExtension(macUa, "MacIntel", false), false);
  assert.equal(needsWindowsHevcExtension(linuxUa, "Linux x86_64", true), false);
  assert.equal(needsWindowsHevcExtension(linuxUa, "Linux x86_64", false), false);
});

test("ebspToRbsp 与 HEVC SPS 解析、codecString 推导、hvcC 打包及 annexBToHevc", () => {
  const ebsp = new Uint8Array([0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x03, 0x01, 0x7b]);
  assert.deepEqual(Array.from(ebspToRbsp(ebsp)), [0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x7b]);

  const spsInfo = parseHevcSps(new Uint8Array(HEVC_SPS_L123))!;
  assert.equal(spsInfo.profileIdc, 1);
  assert.equal(spsInfo.tierFlag, 0);
  assert.equal(spsInfo.levelIdc, 123);
  assert.equal(spsInfo.chromaFormat, 1);
  assert.equal(spsInfo.bitDepthLumaMinus8, 0);
  assert.equal(hevcCodecStringFromSps(new Uint8Array(HEVC_SPS_L123), "hvc1"), "hvc1.1.6.L123.B0");
  assert.equal(hevcCodecStringFromSps(new Uint8Array(HEVC_SPS_L123), "hev1"), "hev1.1.6.L123.B0");

  const keyframe = new Uint8Array([
    0, 0, 0, 1, ...HEVC_AUD,
    0, 0, 0, 1, ...HEVC_VPS,
    0, 0, 0, 1, ...HEVC_SPS_L123,
    0, 0, 0, 1, ...HEVC_PPS,
    0, 0, 0, 1, ...HEVC_IDR,
  ]);
  resetDecoderProbeForTest();
  assert.equal(codecString("h265", keyframe), "hvc1.1.6.L123.B0");
  assert.equal(codecString("h265", keyframe, { preferProbed: true }), "hvc1.1.6.L153.B0");

  const conv = annexBToHevc(keyframe);
  assert.deepEqual(Array.from(conv.vps!), HEVC_VPS);
  assert.deepEqual(Array.from(conv.sps!), HEVC_SPS_L123);
  assert.deepEqual(Array.from(conv.pps!), HEVC_PPS);
  assert.deepEqual(Array.from(conv.data), [0, 0, 0, HEVC_IDR.length, ...HEVC_IDR]);

  const delta = annexBToHevc(new Uint8Array([0, 0, 1, ...HEVC_DELTA]));
  assert.equal(delta.vps, undefined);
  assert.deepEqual(Array.from(delta.data), [0, 0, 0, HEVC_DELTA.length, ...HEVC_DELTA]);

  const record = hvcC(conv.vps!, conv.sps!, conv.pps!);
  assert.equal(record[0], 1);
  assert.equal(record[1], 1);
  assert.equal(record[12], 123);
  assert.equal(record[21] & 0x03, 3);
  assert.equal(record[22], 3);
  assert.equal(record[23], 0x80 | 32);
});

test("supportedDecoders 在 Annex-B 全部不支持时回退到 HVCC 探测候选", async () => {
  const prev = (globalThis as any).VideoDecoder;
  (globalThis as any).VideoDecoder = {
    async isConfigSupported(cfg: any) {
      if (cfg.codec.startsWith("avc1.")) return { supported: true };
      if (cfg.codec === "hvc1.1.6.L123.B0" && !cfg.optimizeForLatency && cfg.description instanceof Uint8Array) {
        return { supported: true };
      }
      return { supported: false };
    },
  };
  try {
    resetDecoderProbeForTest();
    const out = await supportedDecoders();
    assert.deepEqual(out, ["h264", "h265"]);
    assert.equal(decoderFormat("h265"), "hvcc");
    assert.deepEqual(matchedDecoderProfiles().h265, {
      codec: "hvc1.1.6.L123.B0",
      optimizeForLatency: false,
      format: "hvcc",
      hardwareAcceleration: "prefer-hardware",
    });
    assert.equal(hevcProbeStatus(), "supported:hvc1.1.6.L123.B0/hvcc/std");
  } finally {
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = prev;
  }
});

test("原生 D3D11VA 解码器注册与 WebCodecs 混合优先级及失败禁用状态机", async () => {
  const prev = (globalThis as any).VideoDecoder;

  // 1) WebCodecs 不支持 H.265 时，原生注册前后顺序均可激活 H.265 原生解码
  (globalThis as any).VideoDecoder = {
    async isConfigSupported(cfg: any) {
      return { supported: cfg.codec.startsWith("avc1.") };
    },
  };
  try {
    resetDecoderProbeForTest();
    assert.deepEqual(registerNativeDecoders(["h265"]), ["h264", "h265"]);
    assert.deepEqual(nativeDecodeCodecs(), []);
    const probed = await supportedDecoders();
    assert.deepEqual(probed, ["h264", "h265"]);
    assert.deepEqual(nativeDecodeCodecs(), ["h265"]);
    assert.equal(hevcProbeStatus(), "native:d3d11va");

    // 2) WebCodecs 探测完成后再异步注册原生解码器也能立刻激活
    resetDecoderProbeForTest();
    assert.deepEqual(await supportedDecoders(), ["h264"]);
    assert.equal(hevcProbeStatus(), "unsupported");
    assert.deepEqual(registerNativeDecoders(["h265"]), ["h264", "h265"]);
    assert.deepEqual(nativeDecodeCodecs(), ["h265"]);
    assert.equal(hevcProbeStatus(), "native:d3d11va");
  } finally {
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = prev;
  }

  // 3) WebCodecs 支持 H.265 时优先 WebCodecs，失败后回退原生，原生也失败后永久禁用
  (globalThis as any).VideoDecoder = {
    async isConfigSupported(cfg: any) {
      return { supported: cfg.codec.startsWith("avc1.") || cfg.codec.startsWith("hvc1.") };
    },
  };
  try {
    resetDecoderProbeForTest();
    registerNativeDecoders(["h265"]);
    assert.deepEqual(await supportedDecoders(), ["h264", "h265"]);
    assert.deepEqual(nativeDecodeCodecs(), []);
    assert.equal(canFallbackToNativeDecoder("h265"), true);

    assert.equal(enableNativeDecoder("h265"), true);
    assert.deepEqual(nativeDecodeCodecs(), ["h265"]);
    assert.equal(canFallbackToNativeDecoder("h265"), false);
    assert.equal(hevcProbeStatus(), "native:d3d11va");

    disableNativeDecoder("h265");
    assert.deepEqual(nativeDecodeCodecs(), []);
    assert.equal(canFallbackToNativeDecoder("h265"), false);
    assert.equal(enableNativeDecoder("h265"), false);
    assert.equal(hevcProbeStatus(), "native-failed");
    assert.equal(enableNativeDecoder("h265", true), true);
    assert.deepEqual(nativeDecodeCodecs(), ["h265"]);
    assert.equal(enableNativeDecoder("h265", true), false);
  } finally {
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = prev;
  }
});

test("macOS WKWebView / Safari UA 优先按 HVCC 探测 H.265，Chrome on macOS 保持 Annex-B 优先，且记录 prefer-hardware", async () => {
  const macWkWebViewUa =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
  const macSafariUa =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15";
  const macChromeUa =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
  const linuxWebKitUa =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";

  assert.equal(isAppleWebKitUa(macWkWebViewUa), true);
  assert.equal(isAppleWebKitUa(macSafariUa), true);
  assert.equal(isAppleWebKitUa(macChromeUa), false);
  assert.equal(isAppleWebKitUa(linuxWebKitUa), false);
  assert.equal(isWebKitGtkUa(linuxWebKitUa), true);
  assert.equal(prefersHvccFirst(macWkWebViewUa), true);
  assert.equal(prefersHvccFirst(macSafariUa), true);
  assert.equal(prefersHvccFirst(macChromeUa), false);
  assert.equal(prefersHvccFirst(linuxWebKitUa), true);

  const prev = (globalThis as any).VideoDecoder;
  const hevcOrder: { hasDesc: boolean; codec: string; hw: string }[] = [];
  (globalThis as any).VideoDecoder = {
    async isConfigSupported(cfg: any) {
      if (cfg.codec.startsWith("hvc1.") || cfg.codec.startsWith("hev1.")) {
        hevcOrder.push({
          hasDesc: cfg.description instanceof Uint8Array,
          codec: cfg.codec,
          hw: cfg.hardwareAcceleration,
        });
      }
      return { supported: cfg.codec.startsWith("avc1.") || cfg.codec.startsWith("hvc1.") || cfg.codec.startsWith("av01.") };
    },
  };
  try {
    resetDecoderProbeForTest();
    const out = await supportedDecoders(macWkWebViewUa);
    assert.deepEqual(out, ["h264", "h265", "av1", "av1High"]);
    assert.equal(hevcOrder[0].hasDesc, true);
    assert.equal(decoderFormat("h265"), "hvcc");
    assert.equal(decoderHardwareAcceleration("h264"), "prefer-hardware");
    assert.equal(decoderHardwareAcceleration("h265"), "prefer-hardware");
    assert.equal(decoderHardwareAcceleration("av1"), "prefer-hardware");
    assert.deepEqual(matchedDecoderProfiles().h265, {
      codec: "hvc1.1.6.L153.B0",
      optimizeForLatency: true,
      format: "hvcc",
      hardwareAcceleration: "prefer-hardware",
    });

    markDecoderNoHwPref("h265");
    assert.equal(decoderHardwareAcceleration("h265"), "no-preference");
    assert.equal(decoderHardwareAcceleration("av1"), "prefer-hardware");

    hevcOrder.length = 0;
    resetDecoderProbeForTest();
    await supportedDecoders(macChromeUa);
    assert.equal(hevcOrder[0].hasDesc, false);
    assert.equal(decoderFormat("h265"), "annexb");
  } finally {
    resetDecoderProbeForTest();
    (globalThis as any).VideoDecoder = prev;
  }
});


test("RIV is preferred when available and falls back for legacy hosts", () => {
  assert.equal(bestCodec(["h264", "av1", "riv"]), "riv");
  assert.equal(bestCodec(["h264", "av1", "riv"], ["h264", "riv"]), "riv");
  assert.equal(bestCodec(["h264", "av1", "riv"], ["h264", "av1"]), "av1");
  assert.equal(bestCodec(["h264"], ["h264", "riv"]), "h264");
});
