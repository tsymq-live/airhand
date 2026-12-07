import type { Codec } from "./api";

function findNal(data: Uint8Array, want: (header: number) => boolean): Uint8Array | null {
  for (let i = 0; i + 3 < data.length; i++) {
    if (data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1) {
      const h = data[i + 3];
      if (want(h)) return data.subarray(i + 3);
      i += 2;
    }
  }
  return null;
}

const hex2 = (v: number) => v.toString(16).padStart(2, "0");

export interface DecoderProfile {
  codec: string;
  optimizeForLatency: boolean;
}

export type DecoderProfiles = Partial<Record<Codec, DecoderProfile>>;

const PROBE_CANDIDATES: Record<Codec, { codec: string; hw: HardwareAcceleration; latency: boolean }[]> = {
  h264: [{ codec: "avc1.640033", hw: "no-preference", latency: true }],
  h265: [
    { codec: "hvc1.1.6.L153.B0", hw: "prefer-hardware", latency: true },
    { codec: "hvc1.1.6.L123.B0", hw: "prefer-hardware", latency: true },
    { codec: "hvc1.1.6.L120.B0", hw: "prefer-hardware", latency: true },
    { codec: "hev1.1.6.L153.B0", hw: "prefer-hardware", latency: true },
    { codec: "hev1.1.6.L123.B0", hw: "prefer-hardware", latency: true },
    { codec: "hev1.1.6.L120.B0", hw: "prefer-hardware", latency: true },
    { codec: "hvc1.1.6.L153.B0", hw: "prefer-hardware", latency: false },
    { codec: "hvc1.1.6.L123.B0", hw: "prefer-hardware", latency: false },
    { codec: "hvc1.1.6.L120.B0", hw: "prefer-hardware", latency: false },
    { codec: "hev1.1.6.L153.B0", hw: "prefer-hardware", latency: false },
    { codec: "hev1.1.6.L123.B0", hw: "prefer-hardware", latency: false },
    { codec: "hev1.1.6.L120.B0", hw: "prefer-hardware", latency: false },
  ],
  av1: [
    { codec: "av01.0.13M.08", hw: "prefer-hardware", latency: true },
    { codec: "av01.0.08M.08", hw: "prefer-hardware", latency: true },
    { codec: "av01.0.13M.08", hw: "prefer-hardware", latency: false },
    { codec: "av01.0.08M.08", hw: "prefer-hardware", latency: false },
  ],
};

let matchedProfile: DecoderProfiles = {};

export function codecString(codec: Codec, keyframe: Uint8Array): string {
  switch (codec) {
    case "h264": {
      const sps = findNal(keyframe, (h) => (h & 0x1f) === 7);
      if (sps && sps.length >= 4) return `avc1.${hex2(sps[1])}${hex2(sps[2])}${hex2(sps[3])}`;
      return "avc1.640033";
    }
    case "h265":
      return matchedProfile.h265?.codec ?? "hvc1.1.6.L153.B0";
    case "av1":
      return matchedProfile.av1?.codec ?? "av01.0.13M.08";
  }
}

export function decoderOptimizeForLatency(codec: Codec): boolean {
  return matchedProfile[codec]?.optimizeForLatency ?? true;
}

export function splitAnnexB(data: Uint8Array): Uint8Array[] {
  const nals: Uint8Array[] = [];
  let start = -1;
  let i = 0;
  while (i + 2 < data.length) {
    if (data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1) {
      if (start >= 0) {
        let end = i;
        while (end > start && data[end - 1] === 0) end--;
        if (end > start) nals.push(data.subarray(start, end));
      }
      i += 3;
      start = i;
    } else {
      i++;
    }
  }
  if (start >= 0 && start < data.length) nals.push(data.subarray(start));
  return nals;
}

export function avcC(sps: Uint8Array, pps: Uint8Array): Uint8Array {
  const out = new Uint8Array(11 + sps.length + pps.length);
  out.set([1, sps[1], sps[2], sps[3], 0xff, 0xe1, sps.length >> 8, sps.length & 0xff]);
  out.set(sps, 8);
  let o = 8 + sps.length;
  out.set([1, pps.length >> 8, pps.length & 0xff], o);
  out.set(pps, o + 3);
  return out;
}

export function annexBToAvc(data: Uint8Array): { sps?: Uint8Array; pps?: Uint8Array; data: Uint8Array } {
  let sps: Uint8Array | undefined;
  let pps: Uint8Array | undefined;
  const keep: Uint8Array[] = [];
  for (const nal of splitAnnexB(data)) {
    const type = nal[0] & 0x1f;
    if (type === 7) sps ??= nal;
    else if (type === 8) pps ??= nal;
    else if (type !== 9) keep.push(nal);
  }
  const out = new Uint8Array(keep.reduce((n, k) => n + 4 + k.length, 0));
  let o = 0;
  for (const k of keep) {
    out.set([k.length >>> 24, (k.length >> 16) & 0xff, (k.length >> 8) & 0xff, k.length & 0xff], o);
    out.set(k, o + 4);
    o += 4 + k.length;
  }
  return { sps, pps, data: out };
}

const ua = typeof navigator === "undefined" ? "" : navigator.userAgent;
const isWebKitGtk = /Linux/.test(ua) && /AppleWebKit/.test(ua) && !/Chrome|Chromium|Edg\//.test(ua);
let needsAvc = isWebKitGtk;

export function h264NeedsAvc(): boolean {
  return needsAvc;
}

export function markH264NeedsAvc() {
  if (!needsAvc) console.info("Annex-B H.264 isn't supported here, decoding as AVC");
  needsAvc = true;
}

export const CODEC_PRIORITY: readonly Codec[] = ["av1", "h265", "h264"];

export function codecUsable(c: Codec, decoders: Codec[], hostCodecs?: Codec[]): boolean {
  return c === "h264" || (decoders.includes(c) && (hostCodecs?.includes(c) ?? true));
}

export function bestCodec(decoders: Codec[], hostCodecs?: Codec[]): Codec {
  return CODEC_PRIORITY.find((c) => codecUsable(c, decoders, hostCodecs)) ?? "h264";
}

export function matchedDecoderProfiles(): DecoderProfiles {
  return { ...matchedProfile };
}

export function applyDecoderProfiles(profiles: DecoderProfiles): void {
  matchedProfile = { ...matchedProfile, ...profiles };
}

export function needsWindowsHevcExtension(
  uaRaw = typeof navigator === "undefined" ? "" : navigator.userAgent,
  platformRaw = typeof navigator === "undefined" ? "" : navigator.platform,
  desktop = false,
): boolean {
  const isWin = /Windows/i.test(uaRaw) || /Win/i.test(platformRaw);
  if (!isWin) return false;
  if (desktop) return true;
  return /\bEdg\/|\bFirefox\//.test(uaRaw);
}

let probeCache: Promise<Codec[]> | null = null;

export function resetDecoderProbeForTest() {
  probeCache = null;
  matchedProfile = {};
}

export function supportedDecoders(): Promise<Codec[]> {
  probeCache ??= (async () => {
    const out: Codec[] = [];
    for (const c of ["h264", "h265", "av1"] as Codec[]) {
      for (const cand of PROBE_CANDIDATES[c]) {
        try {
          const r = await VideoDecoder.isConfigSupported({
            codec: cand.codec,
            codedWidth: 1920,
            codedHeight: 1080,
            hardwareAcceleration: cand.hw,
            ...(cand.latency ? { optimizeForLatency: true } : {}),
          });
          if (r.supported) {
            matchedProfile[c] ??= { codec: cand.codec, optimizeForLatency: cand.latency };
            out.push(c);
            break;
          }
        } catch {
        }
      }
    }
    if (!out.includes("h264")) out.unshift("h264");
    console.info("supported video decoders:", out, matchedProfile);
    return out;
  })();
  return probeCache;
}
