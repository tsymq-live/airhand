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
  format?: "annexb" | "hvcc";
  hardwareAcceleration?: HardwareAcceleration;
}

export type DecoderProfiles = Partial<Record<Codec, DecoderProfile>>;

interface ProbeCandidate {
  codec: string;
  hw: HardwareAcceleration;
  latency: boolean;
  format?: "annexb" | "hvcc";
  level?: number;
}

const PROBE_ANNEXB_H265: ProbeCandidate[] = [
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
];

const PROBE_HVCC_H265: ProbeCandidate[] = [
  { codec: "hvc1.1.6.L153.B0", hw: "prefer-hardware", latency: true, format: "hvcc", level: 153 },
  { codec: "hvc1.1.6.L123.B0", hw: "prefer-hardware", latency: true, format: "hvcc", level: 123 },
  { codec: "hvc1.1.6.L120.B0", hw: "prefer-hardware", latency: true, format: "hvcc", level: 120 },
  { codec: "hvc1.1.6.L153.B0", hw: "prefer-hardware", latency: false, format: "hvcc", level: 153 },
  { codec: "hvc1.1.6.L123.B0", hw: "prefer-hardware", latency: false, format: "hvcc", level: 123 },
  { codec: "hvc1.1.6.L120.B0", hw: "prefer-hardware", latency: false, format: "hvcc", level: 120 },
];

const PROBE_CANDIDATES: Record<Exclude<Codec, "riv">, ProbeCandidate[]> = {
  h264: [
    { codec: "avc1.640033", hw: "prefer-hardware", latency: true },
    { codec: "avc1.640033", hw: "no-preference", latency: true },
  ],
  h265: PROBE_ANNEXB_H265,
  av1High: [{ codec: "av01.1.13M.08.0.000.01.01.01.0", hw: "prefer-software", latency: true }],
  av1: [
    { codec: "av01.0.13M.08", hw: "prefer-hardware", latency: true },
    { codec: "av01.0.08M.08", hw: "prefer-hardware", latency: true },
    { codec: "av01.0.13M.08", hw: "prefer-hardware", latency: false },
    { codec: "av01.0.08M.08", hw: "prefer-hardware", latency: false },
  ],
};

let matchedProfile: DecoderProfiles = {};

export function ebspToRbsp(bytes: Uint8Array): Uint8Array {
  const out = new Uint8Array(bytes.length);
  let j = 0;
  let zeros = 0;
  for (let i = 0; i < bytes.length; i++) {
    const b = bytes[i];
    if (zeros >= 2 && b === 3 && i + 1 < bytes.length && bytes[i + 1] <= 3) {
      zeros = 0;
      continue;
    }
    out[j++] = b;
    zeros = b === 0 ? zeros + 1 : 0;
  }
  return out.subarray(0, j);
}

export interface HevcSpsInfo {
  maxSubLayersMinus1: number;
  temporalIdNested: number;
  profileSpace: number;
  tierFlag: number;
  profileIdc: number;
  compatBytes: Uint8Array;
  constraintBytes: Uint8Array;
  levelIdc: number;
  chromaFormat: number;
  bitDepthLumaMinus8: number;
  bitDepthChromaMinus8: number;
}

class BitReader {
  private bit = 0;
  private readonly data: Uint8Array;
  constructor(data: Uint8Array) {
    this.data = data;
  }
  get remainingBits(): number {
    return this.data.length * 8 - this.bit;
  }
  skip(n: number): boolean {
    if (this.bit + n > this.data.length * 8) return false;
    this.bit += n;
    return true;
  }
  readBit(): number | null {
    if (this.bit >= this.data.length * 8) return null;
    const v = (this.data[this.bit >> 3] >> (7 - (this.bit & 7))) & 1;
    this.bit++;
    return v;
  }
  readBits(n: number): number | null {
    if (this.bit + n > this.data.length * 8) return null;
    let v = 0;
    for (let i = 0; i < n; i++) {
      const b = this.readBit();
      if (b === null) return null;
      v = (v << 1) | b;
    }
    return v >>> 0;
  }
  readUe(): number | null {
    let zeros = 0;
    while (true) {
      const b = this.readBit();
      if (b === null) return null;
      if (b === 1) break;
      zeros++;
      if (zeros > 30) return null;
    }
    if (zeros === 0) return 0;
    const suffix = this.readBits(zeros);
    if (suffix === null) return null;
    return ((1 << zeros) - 1 + suffix) >>> 0;
  }
}

export function parseHevcSps(spsNal: Uint8Array): HevcSpsInfo | null {
  if (spsNal.length < 15) return null;
  if (((spsNal[0] >> 1) & 0x3f) !== 33) return null;
  const rbsp = ebspToRbsp(spsNal.subarray(2));
  if (rbsp.length < 13) return null;
  const maxSubLayersMinus1 = (rbsp[0] >> 1) & 0x07;
  const temporalIdNested = rbsp[0] & 0x01;
  const ptl0 = rbsp[1];
  const profileSpace = (ptl0 >> 6) & 0x03;
  const tierFlag = (ptl0 >> 5) & 0x01;
  const profileIdc = ptl0 & 0x1f;
  const compatBytes = rbsp.slice(2, 6);
  const constraintBytes = rbsp.slice(6, 12);
  const levelIdc = rbsp[12];

  let chromaFormat = 1;
  let bitDepthLumaMinus8 = 0;
  let bitDepthChromaMinus8 = 0;
  const br = new BitReader(rbsp.subarray(13));
  if (maxSubLayersMinus1 > 0) {
    const flags: number[] = [];
    for (let i = 0; i < maxSubLayersMinus1; i++) {
      const sp = br.readBit();
      const sl = br.readBit();
      if (sp === null || sl === null) return {
        maxSubLayersMinus1, temporalIdNested, profileSpace, tierFlag, profileIdc,
        compatBytes, constraintBytes, levelIdc, chromaFormat, bitDepthLumaMinus8, bitDepthChromaMinus8,
      };
      flags.push((sp << 1) | sl);
    }
    if (!br.skip((8 - maxSubLayersMinus1) * 2)) {
      return {
        maxSubLayersMinus1, temporalIdNested, profileSpace, tierFlag, profileIdc,
        compatBytes, constraintBytes, levelIdc, chromaFormat, bitDepthLumaMinus8, bitDepthChromaMinus8,
      };
    }
    for (const f of flags) {
      if ((f & 2) !== 0 && !br.skip(88)) {
        return {
          maxSubLayersMinus1, temporalIdNested, profileSpace, tierFlag, profileIdc,
          compatBytes, constraintBytes, levelIdc, chromaFormat, bitDepthLumaMinus8, bitDepthChromaMinus8,
        };
      }
      if ((f & 1) !== 0 && !br.skip(8)) {
        return {
          maxSubLayersMinus1, temporalIdNested, profileSpace, tierFlag, profileIdc,
          compatBytes, constraintBytes, levelIdc, chromaFormat, bitDepthLumaMinus8, bitDepthChromaMinus8,
        };
      }
    }
  }
  const spsId = br.readUe();
  const cf = br.readUe();
  if (spsId !== null && cf !== null) {
    chromaFormat = cf & 0x03;
    let ok = true;
    if (cf === 3) ok = br.readBit() !== null;
    if (ok && br.readUe() !== null && br.readUe() !== null) {
      const conf = br.readBit();
      if (conf === 1) {
        ok = br.readUe() !== null && br.readUe() !== null && br.readUe() !== null && br.readUe() !== null;
      } else if (conf === null) {
        ok = false;
      }
      if (ok) {
        const bdl = br.readUe();
        const bdc = br.readUe();
        if (bdl !== null) bitDepthLumaMinus8 = bdl & 0x07;
        if (bdc !== null) bitDepthChromaMinus8 = bdc & 0x07;
      }
    }
  }
  return {
    maxSubLayersMinus1,
    temporalIdNested,
    profileSpace,
    tierFlag,
    profileIdc,
    compatBytes,
    constraintBytes,
    levelIdc,
    chromaFormat,
    bitDepthLumaMinus8,
    bitDepthChromaMinus8,
  };
}

function reverseCompatBitsHex(compatBytes: Uint8Array): string {
  const raw =
    ((compatBytes[0] << 24) | (compatBytes[1] << 16) | (compatBytes[2] << 8) | compatBytes[3]) >>> 0;
  let rev = 0;
  for (let i = 0; i < 32; i++) {
    rev = ((rev << 1) | ((raw >>> i) & 1)) >>> 0;
  }
  return rev.toString(16).toUpperCase();
}

export function hevcCodecStringFromSps(spsNal: Uint8Array, prefix: "hvc1" | "hev1" = "hvc1"): string | null {
  const sps = parseHevcSps(spsNal);
  if (!sps) return null;
  const space = ["", "A", "B", "C"][sps.profileSpace] ?? "";
  const compat = reverseCompatBitsHex(sps.compatBytes);
  const tier = sps.tierFlag ? "H" : "L";
  let lastNonZero = 0;
  for (let i = sps.constraintBytes.length - 1; i >= 0; i--) {
    if (sps.constraintBytes[i] !== 0) {
      lastNonZero = i;
      break;
    }
  }
  const constraints: string[] = [];
  for (let i = 0; i <= lastNonZero; i++) {
    constraints.push(sps.constraintBytes[i].toString(16).toUpperCase());
  }
  return `${prefix}.${space}${sps.profileIdc}.${compat}.${tier}${sps.levelIdc}.${constraints.join(".")}`;
}

export function codecString(
  codec: Codec,
  keyframe: Uint8Array,
  opts?: { prefix?: "hvc1" | "hev1"; preferProbed?: boolean },
): string {
  switch (codec) {
    case "h264": {
      const sps = findNal(keyframe, (h) => (h & 0x1f) === 7);
      if (sps && sps.length >= 4) return `avc1.${hex2(sps[1])}${hex2(sps[2])}${hex2(sps[3])}`;
      return "avc1.640033";
    }
    case "h265": {
      if (!opts?.preferProbed && keyframe.length > 0) {
        const spsNal = splitAnnexB(keyframe).find((nal) => ((nal[0] >> 1) & 0x3f) === 33);
        if (spsNal) {
          const defaultPrefix: "hvc1" | "hev1" =
            decoderFormat("h265") === "hvcc"
              ? "hvc1"
              : matchedProfile.h265?.codec.startsWith("hev1.")
                ? "hev1"
                : "hvc1";
          const derived = hevcCodecStringFromSps(spsNal, opts?.prefix ?? defaultPrefix);
          if (derived) return derived;
        }
      }
      const probed = matchedProfile.h265?.codec ?? "hvc1.1.6.L153.B0";
      if (opts?.prefix) return `${opts.prefix}${probed.slice(4)}`;
      return probed;
    }
    case "riv": throw new Error("RIV must be unpacked before decoding");
    case "av1High": return PROBE_CANDIDATES.av1High[0].codec;
    case "av1":
      return matchedProfile.av1?.codec ?? "av01.0.13M.08";
  }
}

export function decoderOptimizeForLatency(codec: Codec): boolean {
  if (codec === "h265" && hevcNoLatency) return false;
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
  const o = 8 + sps.length;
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

export function hvcC(vps: Uint8Array, sps: Uint8Array, pps: Uint8Array): Uint8Array {
  const info = parseHevcSps(sps);
  const profileSpace = info?.profileSpace ?? 0;
  const tierFlag = info?.tierFlag ?? 0;
  const profileIdc = info?.profileIdc ?? 1;
  const compatBytes = info?.compatBytes ?? new Uint8Array([0x60, 0x00, 0x00, 0x00]);
  const constraintBytes = info?.constraintBytes ?? new Uint8Array([0xb0, 0x00, 0x00, 0x00, 0x00, 0x00]);
  const levelIdc = info?.levelIdc ?? 153;
  const chromaFormat = info?.chromaFormat ?? 1;
  const bitDepthLumaMinus8 = info?.bitDepthLumaMinus8 ?? 0;
  const bitDepthChromaMinus8 = info?.bitDepthChromaMinus8 ?? 0;
  const numTemporalLayers = ((info?.maxSubLayersMinus1 ?? 0) + 1) & 0x07;
  const temporalIdNested = (info?.temporalIdNested ?? 1) & 0x01;

  const arrays: [number, Uint8Array][] = [
    [32, vps],
    [33, sps],
    [34, pps],
  ];
  const totalLen = 23 + arrays.reduce((sum, [, nal]) => sum + 5 + nal.length, 0);
  const out = new Uint8Array(totalLen);
  out[0] = 1;
  out[1] = (profileSpace << 6) | (tierFlag << 5) | (profileIdc & 0x1f);
  out.set(compatBytes, 2);
  out.set(constraintBytes, 6);
  out[12] = levelIdc;
  out[13] = 0xf0;
  out[14] = 0x00;
  out[15] = 0xfc;
  out[16] = 0xfc | (chromaFormat & 0x03);
  out[17] = 0xf8 | (bitDepthLumaMinus8 & 0x07);
  out[18] = 0xf8 | (bitDepthChromaMinus8 & 0x07);
  out[19] = 0x00;
  out[20] = 0x00;
  out[21] = (numTemporalLayers << 3) | (temporalIdNested << 2) | 3;
  out[22] = arrays.length;
  let o = 23;
  for (const [type, nal] of arrays) {
    out[o++] = 0x80 | (type & 0x3f);
    out[o++] = 0;
    out[o++] = 1;
    out[o++] = (nal.length >> 8) & 0xff;
    out[o++] = nal.length & 0xff;
    out.set(nal, o);
    o += nal.length;
  }
  return out;
}

export function annexBToHevc(
  data: Uint8Array,
): { vps?: Uint8Array; sps?: Uint8Array; pps?: Uint8Array; data: Uint8Array } {
  let vps: Uint8Array | undefined;
  let sps: Uint8Array | undefined;
  let pps: Uint8Array | undefined;
  const keep: Uint8Array[] = [];
  for (const nal of splitAnnexB(data)) {
    const type = (nal[0] >> 1) & 0x3f;
    if (type === 32) vps ??= nal;
    else if (type === 33) sps ??= nal;
    else if (type === 34) pps ??= nal;
    else if (type !== 35) keep.push(nal);
  }
  const out = new Uint8Array(keep.reduce((n, k) => n + 4 + k.length, 0));
  let o = 0;
  for (const k of keep) {
    out.set([k.length >>> 24, (k.length >> 16) & 0xff, (k.length >> 8) & 0xff, k.length & 0xff], o);
    out.set(k, o + 4);
    o += 4 + k.length;
  }
  return { vps, sps, pps, data: out };
}

function minimalProbeHvcc(levelIdc: number): Uint8Array {
  const out = new Uint8Array(23);
  out[0] = 1;
  out[1] = 1; // Main profile
  out[2] = 0x60;
  out[6] = 0xb0;
  out[12] = levelIdc;
  out[13] = 0xf0;
  out[15] = 0xfc;
  out[16] = 0xfd;
  out[17] = 0xf8;
  out[18] = 0xf8;
  out[21] = (1 << 3) | (1 << 2) | 3;
  out[22] = 0;
  return out;
}

const ua = typeof navigator === "undefined" ? "" : navigator.userAgent;

export function isWebKitGtkUa(uaRaw: string): boolean {
  return /Linux/.test(uaRaw) && /AppleWebKit/.test(uaRaw) && !/Chrome|Chromium|Edg\//.test(uaRaw);
}

export function isAppleWebKitUa(uaRaw: string): boolean {
  return (
    /(Macintosh|iPhone|iPad|iPod)/.test(uaRaw) &&
    /AppleWebKit/.test(uaRaw) &&
    !/Chrome|Chromium|Edg\/|OPR\/|Firefox\//.test(uaRaw)
  );
}

export function prefersHvccFirst(uaRaw = ua): boolean {
  return isWebKitGtkUa(uaRaw) || isAppleWebKitUa(uaRaw);
}

const isWebKitGtk = isWebKitGtkUa(ua);
let needsAvc = isWebKitGtk;
let needsHvcc = isWebKitGtk;
let hevcNoLatency = false;
let noHwPref = new Set<Codec>();
let hevcStatus = "unprobed";

export function h264NeedsAvc(): boolean {
  return needsAvc;
}

export function markH264NeedsAvc() {
  if (!needsAvc) console.info("Annex-B H.264 isn't supported here, decoding as AVC");
  needsAvc = true;
}

export function h265NeedsHvcc(): boolean {
  return needsHvcc;
}

export function markH265NeedsHvcc() {
  if (!needsHvcc) console.info("Annex-B H.265 isn't supported here, decoding as HVCC");
  needsHvcc = true;
}

export function h265NoLatency(): boolean {
  return hevcNoLatency;
}

export function markH265NoLatency() {
  if (!hevcNoLatency) console.info("Disabling optimizeForLatency for H.265 decoder");
  hevcNoLatency = true;
}

export function decoderHardwareAcceleration(codec: Codec): HardwareAcceleration {
  if (noHwPref.has(codec)) return "no-preference";
  return matchedProfile[codec]?.hardwareAcceleration ?? "no-preference";
}

export function markDecoderNoHwPref(codec: Codec) {
  if (!noHwPref.has(codec)) {
    console.info(`Hardware-only preference failed for ${codec}, falling back to no-preference`);
  }
  noHwPref.add(codec);
}

export function decoderFormat(codec: Codec): "annexb" | "hvcc" {
  if (codec !== "h265") return "annexb";
  return matchedProfile.h265?.format === "hvcc" || needsHvcc ? "hvcc" : "annexb";
}

export function hevcProbeStatus(): string {
  return hevcStatus;
}

export const CODEC_PRIORITY: readonly Codec[] = ["riv", "av1", "h265", "h264"];

export const CODEC_CHOICES: readonly Codec[] = [...CODEC_PRIORITY, "av1High"];

export function codecUsable(c: Codec, decoders: Codec[], hostCodecs?: Codec[]): boolean {
  return (c === "h264" && !decoders.includes("riv")) || (decoders.includes(c) && (hostCodecs?.includes(c) ?? CODEC_PRIORITY.includes(c)));
}

export function bestCodec(decoders: Codec[], hostCodecs?: Codec[]): Codec {
  return CODEC_PRIORITY.find((c) => codecUsable(c, decoders, hostCodecs))
    ?? "h264";
}

export function matchedDecoderProfiles(): DecoderProfiles {
  return { ...matchedProfile };
}

export function applyDecoderProfiles(profiles: DecoderProfiles): void {
  matchedProfile = { ...matchedProfile, ...profiles };
  if (profiles.h265?.format === "hvcc") needsHvcc = true;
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

let webCodecsDecoders = new Set<Codec>();
let probeFinished = false;
let availableNativeDecoders = new Set<Codec>();
let activeNativeDecoders = new Set<Codec>();
let failedNativeDecoders = new Set<Codec>();

const CANONICAL_CODECS: readonly Codec[] = ["h264", "h265", "av1", "av1High", "riv"];

function mergeAvailableDecoders(): Codec[] {
  const out: Codec[] = [];
  for (const c of CANONICAL_CODECS) {
    if (
      (c === "h264" && !webCodecsDecoders.has("riv")) ||
      webCodecsDecoders.has(c) ||
      (availableNativeDecoders.has(c) && !failedNativeDecoders.has(c))
    ) {
      out.push(c);
    }
  }
  return out;
}

export function registerNativeDecoders(codecs: Codec[]): Codec[] {
  for (const c of codecs) {
    if (!failedNativeDecoders.has(c)) {
      availableNativeDecoders.add(c);
      if (probeFinished && !webCodecsDecoders.has(c)) {
        activeNativeDecoders.add(c);
        if (c === "h265") hevcStatus = "native:d3d11va";
      }
    }
  }
  return mergeAvailableDecoders();
}

export function nativeDecodeCodecs(): Codec[] {
  return [...activeNativeDecoders];
}

export function canFallbackToNativeDecoder(codec: Codec): boolean {
  return (
    availableNativeDecoders.has(codec) &&
    !activeNativeDecoders.has(codec) &&
    !failedNativeDecoders.has(codec)
  );
}

export function enableNativeDecoder(codec: Codec, retryFailedOnly = false): boolean {
  if (retryFailedOnly && !failedNativeDecoders.delete(codec)) return false;
  if (!availableNativeDecoders.has(codec) || failedNativeDecoders.has(codec)) return false;
  activeNativeDecoders.add(codec);
  if (codec === "h265") hevcStatus = "native:d3d11va";
  return true;
}

export function disableNativeDecoder(codec: Codec): void {
  activeNativeDecoders.delete(codec);
  failedNativeDecoders.add(codec);
  if (codec === "h265") hevcStatus = "native-failed";
}

let probeCache: Promise<Codec[]> | null = null;

export function resetDecoderProbeForTest() {
  probeCache = null;
  matchedProfile = {};
  needsAvc = isWebKitGtk;
  needsHvcc = isWebKitGtk;
  hevcNoLatency = false;
  noHwPref = new Set();
  hevcStatus = "unprobed";
  webCodecsDecoders = new Set();
  probeFinished = false;
  availableNativeDecoders = new Set();
  activeNativeDecoders = new Set();
  failedNativeDecoders = new Set();
}

export function supportedDecoders(uaRaw = ua): Promise<Codec[]> {
  probeCache ??= (async () => {
    const probed = new Set<Codec>();
    const hvccFirst = prefersHvccFirst(uaRaw);
    for (const c of ["h264", "h265", "av1", "av1High"] as const) {
      const candidates =
        c === "h265"
          ? hvccFirst
            ? [...PROBE_HVCC_H265, ...PROBE_ANNEXB_H265]
            : [...PROBE_ANNEXB_H265, ...PROBE_HVCC_H265]
          : PROBE_CANDIDATES[c];
      for (const cand of candidates) {
        try {
          const r = await VideoDecoder.isConfigSupported({
            codec: cand.codec,
            codedWidth: 1920,
            codedHeight: 1080,
            hardwareAcceleration: cand.hw,
            ...(cand.latency ? { optimizeForLatency: true } : {}),
            ...(cand.format === "hvcc" ? { description: minimalProbeHvcc(cand.level ?? 153) } : {}),
          });
          if (r.supported) {
            matchedProfile[c] ??= {
              codec: cand.codec,
              optimizeForLatency: cand.latency,
              ...(cand.format === "hvcc" ? { format: "hvcc" } : {}),
              ...(cand.hw !== "no-preference" ? { hardwareAcceleration: cand.hw } : {}),
            };
            if (c === "h265") {
              const prof = matchedProfile.h265;
              if (prof?.format === "hvcc") needsHvcc = true;
              if (prof) {
                hevcStatus = `supported:${prof.codec}/${prof.format ?? "annexb"}/${prof.optimizeForLatency ? "ll" : "std"}`;
              }
            }
            probed.add(c);
            break;
          }
        } catch {
        }
      }
      if (c === "h265" && !probed.has("h265")) {
        hevcStatus = "unsupported";
      }
    }
    if (typeof document !== "undefined" && await (await import("./riv-module.ts")).rivBackend) probed.add("riv");
    if (!probed.has("riv") || typeof VideoDecoder !== "undefined") probed.add("h264");
    webCodecsDecoders = probed;
    probeFinished = true;
    for (const c of availableNativeDecoders) {
      if (!failedNativeDecoders.has(c) && !webCodecsDecoders.has(c)) {
        activeNativeDecoders.add(c);
        if (c === "h265") hevcStatus = "native:d3d11va";
      }
    }
    const out = mergeAvailableDecoders();
    console.info("supported video decoders:", out, matchedProfile);
    return out;
  })();
  return probeCache;
}
