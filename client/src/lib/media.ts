import type { Codec } from "./api";

export const HEADER_LEN = 24;
export const VIDEO = 1;
export const CURSOR = 2;
export const AUDIO = 3;

const CODECS: Codec[] = ["h264", "h265", "av1"];

export interface VideoHeader {
  seq: number;
  stream: number;
  key: boolean;
  codec: Codec;
  width: number;
  height: number;
  captureUs: number;
}

export interface AudioHeader {
  seq: number;
  start: boolean;
  captureUs: number;
}

export interface CursorHeader {
  visible: boolean;
  inFrame: boolean;
  slot: number;
  shape: { width: number; height: number; hotX: number; hotY: number } | null;
  cached: boolean;
}

export function headerLen(dv: DataView): number {
  if (dv.byteLength < HEADER_LEN) return 0;
  const n = dv.getUint8(3);
  return n >= HEADER_LEN && n <= dv.byteLength ? n : 0;
}

export function kind(dv: DataView): number {
  return headerLen(dv) === 0 ? 0 : dv.getUint8(0);
}

export function payload(pkt: Uint8Array, dv: DataView): Uint8Array {
  return pkt.subarray(headerLen(dv) || pkt.byteLength);
}

export function videoHeader(dv: DataView): VideoHeader | null {
  const codec = CODECS[dv.getUint8(2)];
  if (codec === undefined) return null;
  return {
    seq: dv.getUint32(4, true),
    stream: videoStream(dv),
    key: (dv.getUint8(1) & 1) !== 0,
    codec,
    width: dv.getUint16(8, true),
    height: dv.getUint16(10, true),
    captureUs: Number(dv.getBigUint64(16, true)),
  };
}

export function audioHeader(dv: DataView): AudioHeader {
  return {
    seq: dv.getUint32(4, true),
    start: (dv.getUint8(1) & 1) !== 0,
    captureUs: Number(dv.getBigUint64(16, true)),
  };
}

export function cursorHeader(dv: DataView): CursorHeader {
  const flags = dv.getUint8(1);
  return {
    visible: (flags & 1) !== 0,
    inFrame: (flags & 8) !== 0,
    slot: dv.getUint8(2),
    shape: flags & 2
      ? { width: dv.getUint16(8, true), height: dv.getUint16(10, true), hotX: dv.getUint16(12, true), hotY: dv.getUint16(14, true) }
      : null,
    cached: (flags & 4) !== 0,
  };
}

export function videoStream(dv: DataView): number {
  return dv.getUint8(12);
}

export function videoSeq(dv: DataView): number | null {
  return kind(dv) === VIDEO ? dv.getUint32(4, true) : null;
}

export function audioPacket(h: AudioHeader, opus: Uint8Array): Uint8Array {
  const pkt = new Uint8Array(HEADER_LEN + opus.byteLength);
  const dv = new DataView(pkt.buffer);
  dv.setUint8(0, AUDIO);
  dv.setUint8(1, h.start ? 1 : 0);
  dv.setUint8(3, HEADER_LEN);
  dv.setUint32(4, h.seq >>> 0, true);
  dv.setBigUint64(16, BigInt(Math.max(0, Math.round(h.captureUs))), true);
  pkt.set(opus, HEADER_LEN);
  return pkt;
}

export function micMessage(sid: number, packet: Uint8Array): ArrayBuffer {
  const buf = new ArrayBuffer(5 + packet.byteLength);
  const dv = new DataView(buf);
  dv.setUint8(0, 2);
  dv.setUint32(1, sid, true);
  new Uint8Array(buf, 5).set(packet);
  return buf;
}
