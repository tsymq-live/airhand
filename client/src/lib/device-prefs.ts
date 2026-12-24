import type { Codec, MouseMode, QualitySettings, SavedDevice } from "./api";

export const VIRTUAL_SCALES = [0, 100, 125, 150, 175, 200];

export type ScaleModePref = "fit" | "localFit" | "native" | "cover" | "wide";

export const MUTABLE_NOTICE_KINDS = [
  "audioFailed",
  "noOpus",
  "gamepadUnavailable",
  "awdl",
  "windowsToGo",
  "wayland",
  "iosViewOnly",
  "androidNoInput",
] as const;

export type MutableNoticeKind = (typeof MUTABLE_NOTICE_KINDS)[number];
const VALID_MUTED_NOTICES = new Set<string>(MUTABLE_NOTICE_KINDS);

export function isMutableNoticeKind(kind: string): kind is MutableNoticeKind {
  return VALID_MUTED_NOTICES.has(kind);
}

export interface DevicePrefs {
  quality?: QualitySettings;
  mouse?: MouseMode;
  swapCtrlCommand?: boolean;
  privacy?: boolean;
  autoPrivacy?: boolean;
  autoHostMute?: boolean;
  virtualDisplay?: boolean;
  virtualWidth?: number;
  virtualHeight?: number;
  virtualScale?: number;
  audio?: boolean;
  avSync?: boolean;
  mic?: boolean;
  clipboardSync?: boolean;
  gamepad?: boolean;
  scaleMode?: ScaleModePref;
  zoom?: number;
  allDisplays?: boolean;
  displayName?: string | null;
  mutedNotices?: MutableNoticeKind[];
  updatedAt?: number;
}

export const VIRTUAL_MIN_WIDTH = 640;
export const VIRTUAL_MAX_WIDTH = 7680;
export const VIRTUAL_MIN_HEIGHT = 480;
export const VIRTUAL_MAX_HEIGHT = 4320;

export function sanitizeVirtualResolution(
  width: unknown,
  height: unknown,
): { width?: number; height?: number } {
  if (
    typeof width !== "number" ||
    typeof height !== "number" ||
    !Number.isFinite(width) ||
    !Number.isFinite(height) ||
    width <= 0 ||
    height <= 0
  ) {
    return {};
  }
  const w = Math.max(VIRTUAL_MIN_WIDTH, Math.min(VIRTUAL_MAX_WIDTH, Math.round(width))) & ~1;
  const h = Math.max(VIRTUAL_MIN_HEIGHT, Math.min(VIRTUAL_MAX_HEIGHT, Math.round(height))) & ~1;
  return { width: w, height: h };
}

export const MAX_LOCAL_DEVICE_PREFS = 50;
export const DEVICE_PREFS_STORAGE_KEY = "airhand.devicePrefs";

const VALID_CODECS = new Set<Codec>(["h264", "h265", "av1", "av1High", "riv"]);
const VALID_MOUSE = new Set<MouseMode>(["auto", "desktop", "game"]);
const VALID_SCALE = new Set<ScaleModePref>(["fit", "localFit", "native", "cover", "wide"]);
const VALID_CODE = /^[1-9]\d{5}$/;

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

export function sanitizeQuality(raw: unknown): QualitySettings | undefined {
  if (!isPlainObject(raw)) return undefined;
  const { fps, bitrateKbps, maxShort, adaptive, codec } = raw;
  if (typeof fps !== "number" || !Number.isInteger(fps) || fps < 1 || fps > 120) return undefined;
  if (typeof bitrateKbps !== "number" || !Number.isInteger(bitrateKbps) || bitrateKbps < 100 || bitrateKbps > 100_000) {
    return undefined;
  }
  if (typeof maxShort !== "number" || !Number.isInteger(maxShort) || maxShort < 0 || maxShort > 8640) return undefined;
  if (typeof adaptive !== "boolean") return undefined;
  if (typeof codec !== "string" || !VALID_CODECS.has(codec as Codec)) return undefined;
  return {
    fps,
    bitrateKbps,
    maxShort,
    adaptive,
    codec: codec as Codec,
  };
}

export function sanitizeDevicePrefs(raw: unknown): DevicePrefs {
  if (!isPlainObject(raw)) return {};
  const out: DevicePrefs = {};
  const q = sanitizeQuality(raw.quality);
  if (q) out.quality = q;
  if (typeof raw.mouse === "string" && VALID_MOUSE.has(raw.mouse as MouseMode)) {
    out.mouse = raw.mouse as MouseMode;
  }
  if (typeof raw.swapCtrlCommand === "boolean") out.swapCtrlCommand = raw.swapCtrlCommand;
  if (typeof raw.autoPrivacy === "boolean") out.autoPrivacy = raw.autoPrivacy;
  if (typeof raw.autoHostMute === "boolean") out.autoHostMute = raw.autoHostMute;
  if (typeof raw.privacy === "boolean") out.privacy = raw.privacy;
  if (typeof raw.virtualDisplay === "boolean") out.virtualDisplay = raw.virtualDisplay;
  if (typeof raw.virtualScale === "number" && VIRTUAL_SCALES.includes(raw.virtualScale)) out.virtualScale = raw.virtualScale;
  const vr = sanitizeVirtualResolution(raw.virtualWidth, raw.virtualHeight);
  if (vr.width !== undefined && vr.height !== undefined) {
    out.virtualWidth = vr.width;
    out.virtualHeight = vr.height;
  }
  if (typeof raw.audio === "boolean") out.audio = raw.audio;
  if (typeof raw.avSync === "boolean") out.avSync = raw.avSync;
  if (typeof raw.mic === "boolean") out.mic = raw.mic;
  if (typeof raw.clipboardSync === "boolean") out.clipboardSync = raw.clipboardSync;
  if (typeof raw.gamepad === "boolean") out.gamepad = raw.gamepad;
  if (typeof raw.scaleMode === "string" && VALID_SCALE.has(raw.scaleMode as ScaleModePref)) {
    out.scaleMode = raw.scaleMode as ScaleModePref;
  }
  if (typeof raw.zoom === "number" && Number.isFinite(raw.zoom) && raw.zoom >= 0.5 && raw.zoom <= 4) {
    out.zoom = raw.zoom;
  }
  if (typeof raw.allDisplays === "boolean") out.allDisplays = raw.allDisplays;
  if (raw.displayName === null) {
    out.displayName = null;
  } else if (typeof raw.displayName === "string") {
    const trimmed = raw.displayName.trim().slice(0, 200);
    if (trimmed) out.displayName = trimmed;
  }
  if (Array.isArray(raw.mutedNotices)) {
    const seen = new Set<MutableNoticeKind>();
    for (const item of raw.mutedNotices) {
      if (typeof item === "string" && isMutableNoticeKind(item)) seen.add(item);
    }
    out.mutedNotices = [...seen];
  }
  if (typeof raw.updatedAt === "number" && Number.isFinite(raw.updatedAt) && raw.updatedAt > 0) {
    out.updatedAt = Math.floor(raw.updatedAt);
  }
  return out;
}

export function hasDevicePrefs(p?: DevicePrefs | null): boolean {
  if (!p) return false;
  return (
    p.quality !== undefined ||
    p.mouse !== undefined ||
    p.swapCtrlCommand !== undefined ||
    p.privacy !== undefined ||
    p.autoPrivacy !== undefined ||
    p.autoHostMute !== undefined ||
    p.virtualDisplay !== undefined ||
    p.virtualScale !== undefined ||
    (typeof p.virtualWidth === "number" && p.virtualWidth > 0 && typeof p.virtualHeight === "number" && p.virtualHeight > 0) ||
    p.audio !== undefined ||
    p.avSync !== undefined ||
    p.mic !== undefined ||
    p.clipboardSync !== undefined ||
    p.gamepad !== undefined ||
    p.scaleMode !== undefined ||
    p.zoom !== undefined ||
    p.allDisplays !== undefined ||
    (typeof p.displayName === "string" && p.displayName.trim().length > 0) ||
    (Array.isArray(p.mutedNotices) && p.mutedNotices.length > 0)
  );
}

export function extractSavedDevicePrefs(d?: SavedDevice | null): DevicePrefs {
  if (!d) return {};
  const p = sanitizeDevicePrefs(d.prefs);
  if (p.quality === undefined && d.quality) {
    const q = sanitizeQuality(d.quality);
    if (q) p.quality = q;
  }
  if (p.mouse === undefined && d.mouse && VALID_MOUSE.has(d.mouse)) {
    p.mouse = d.mouse;
  }
  if (p.swapCtrlCommand === undefined && d.swapCtrlCommand === true) {
    p.swapCtrlCommand = true;
  }
  return p;
}

export function toStoredDesktopPrefs(p?: DevicePrefs | null): DevicePrefs | null {
  if (!p) return null;
  const s = sanitizeDevicePrefs(p);
  const out: DevicePrefs = {};
  if (s.autoPrivacy !== undefined) out.autoPrivacy = s.autoPrivacy;
  if (s.autoHostMute !== undefined) out.autoHostMute = s.autoHostMute;
  if (s.privacy !== undefined) out.privacy = s.privacy;
  if (s.virtualScale !== undefined) out.virtualScale = s.virtualScale;
  if (s.virtualDisplay !== undefined) out.virtualDisplay = s.virtualDisplay;
  if (s.virtualWidth !== undefined && s.virtualHeight !== undefined) {
    out.virtualWidth = s.virtualWidth;
    out.virtualHeight = s.virtualHeight;
  }
  if (s.audio !== undefined) out.audio = s.audio;
  if (s.avSync !== undefined) out.avSync = s.avSync;
  if (s.mic !== undefined) out.mic = s.mic;
  if (s.clipboardSync !== undefined) out.clipboardSync = s.clipboardSync;
  if (s.gamepad !== undefined) out.gamepad = s.gamepad;
  if (s.scaleMode !== undefined) out.scaleMode = s.scaleMode;
  if (s.zoom !== undefined) out.zoom = s.zoom;
  if (s.allDisplays !== undefined) out.allDisplays = s.allDisplays;
  if (typeof s.displayName === "string" && s.displayName) out.displayName = s.displayName;
  if (s.mutedNotices !== undefined) out.mutedNotices = s.mutedNotices;
  if (s.updatedAt !== undefined) out.updatedAt = s.updatedAt;
  return Object.keys(out).length > 0 ? out : null;
}

export function mergeDevicePrefs(local?: DevicePrefs | null, cloud?: DevicePrefs | null): DevicePrefs {
  const l = sanitizeDevicePrefs(local);
  const c = sanitizeDevicePrefs(cloud);
  const lt = l.updatedAt ?? 0;
  const ct = c.updatedAt ?? 0;
  const lHas = hasDevicePrefs(l) || l.mutedNotices !== undefined;
  const cHas = hasDevicePrefs(c) || c.mutedNotices !== undefined;
  if (!lHas && !cHas) {
    const maxTs = Math.max(lt, ct);
    return maxTs > 0 ? { updatedAt: maxTs } : {};
  }
  let primary: DevicePrefs;
  let fallback: DevicePrefs;
  if (ct > lt) {
    primary = c;
    fallback = l;
  } else if (lt > ct) {
    primary = l;
    fallback = c;
  } else if (cHas) {
    primary = c;
    fallback = l;
  } else {
    primary = l;
    fallback = c;
  }
  const merged: DevicePrefs = { ...fallback, ...primary };
  if (
    primary.virtualDisplay !== undefined &&
    (primary.virtualWidth === undefined || primary.virtualHeight === undefined)
  ) {
    delete merged.virtualWidth;
    delete merged.virtualHeight;
  }
  const maxTs = Math.max(lt, ct);
  if (maxTs > 0) merged.updatedAt = maxTs;
  else delete merged.updatedAt;
  return merged;
}

export function patchCloudPrefs(existingRaw: unknown, nextPrefs: DevicePrefs): Record<string, unknown> {
  const base: Record<string, unknown> = isPlainObject(existingRaw) ? { ...existingRaw } : {};
  const clean = sanitizeDevicePrefs(nextPrefs);
  for (const [k, v] of Object.entries(clean)) {
    if (k === "displayName" && v === null) {
      delete base.displayName;
    } else if (v !== undefined) {
      base[k] = v;
    }
  }
  if (nextPrefs.virtualDisplay !== undefined && (!clean.virtualWidth || !clean.virtualHeight)) {
    delete base.virtualWidth;
    delete base.virtualHeight;
  }
  return base;
}

function readPrefsMap(): Record<string, DevicePrefs> {
  try {
    const raw = globalThis.localStorage?.getItem(DEVICE_PREFS_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!isPlainObject(parsed)) return {};
    const out: Record<string, DevicePrefs> = {};
    for (const [code, v] of Object.entries(parsed)) {
      if (!VALID_CODE.test(code)) continue;
      const clean = sanitizeDevicePrefs(v);
      if (hasDevicePrefs(clean) || clean.updatedAt) out[code] = clean;
    }
    return out;
  } catch {
    return {};
  }
}

function writePrefsMap(map: Record<string, DevicePrefs>) {
  try {
    globalThis.localStorage?.setItem(DEVICE_PREFS_STORAGE_KEY, JSON.stringify(map));
  } catch {
  }
}

export function loadLocalDevicePrefs(code: string): DevicePrefs | null {
  if (!VALID_CODE.test(code)) return null;
  const map = readPrefsMap();
  return map[code] ?? null;
}

export function saveLocalDevicePrefs(code: string, prefs: DevicePrefs): void {
  if (!VALID_CODE.test(code)) return;
  const clean = sanitizeDevicePrefs(prefs);
  if (!hasDevicePrefs(clean) && !clean.updatedAt) return;
  const map = readPrefsMap();
  delete map[code];
  map[code] = clean;
  const keys = Object.keys(map);
  if (keys.length > MAX_LOCAL_DEVICE_PREFS) {
    const ranked = keys
      .map((k, idx) => ({ k, ts: map[k].updatedAt ?? 0, idx }))
      .sort((a, b) => (a.ts !== b.ts ? a.ts - b.ts : a.idx - b.idx));
    for (let i = 0; i < keys.length - MAX_LOCAL_DEVICE_PREFS; i++) {
      delete map[ranked[i].k];
    }
  }
  writePrefsMap(map);
}

export function deleteLocalDevicePrefs(code: string): void {
  if (!VALID_CODE.test(code)) return;
  const map = readPrefsMap();
  if (!(code in map)) return;
  delete map[code];
  writePrefsMap(map);
}
