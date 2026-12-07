import assert from "node:assert/strict";
import { test } from "node:test";
import {
  annexBToAvc,
  applyDecoderProfiles,
  avcC,
  bestCodec,
  codecString,
  codecUsable,
  decoderOptimizeForLatency,
  matchedDecoderProfiles,
  needsWindowsHevcExtension,
  resetDecoderProbeForTest,
  splitAnnexB,
  supportedDecoders,
} from "../src/lib/codec.ts";

const SPS = [0x67, 0x42, 0xc0, 0x28, 0xda, 0x01];
const PPS = [0x68, 0xce, 0x3c, 0x80];
const IDR = [0x65, 0x88, 0x84, 0x00, 0x00, 0x03, 0x00, 0x10];
const AUD = [0x09, 0xf0];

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
    assert.deepEqual(synced.h265, { codec: "hev1.1.6.L153.B0", optimizeForLatency: false });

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
