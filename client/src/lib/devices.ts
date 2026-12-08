import type { MouseMode, QualitySettings, ResumeToken, SavedDevice } from "./api";
import type { DevicePrefs } from "./device-prefs";

export const MAX_DEVICES = 50;

export const fmtCode = (code: string) => (code.length === 6 ? `${code.slice(0, 3)} ${code.slice(3)}` : code);

export const deviceTitle = (d: SavedDevice) => d.alias?.trim() || d.name.trim() || fmtCode(d.code);

export const sortDevices = (list: SavedDevice[]) => [...list].sort((a, b) => b.lastUsed - a.lastUsed);

export function remember(
  list: SavedDevice[],
  seen: {
    code: string;
    name: string;
    os: string;
    resume: ResumeToken | null;
    quality: QualitySettings | null;
    hostKey?: string | null;
    mouse?: MouseMode | null;
    swapCtrlCommand?: boolean;
    prefs?: DevicePrefs | null;
  },
  now: number,
): SavedDevice[] {
  const seenKey = seen.hostKey?.trim().toLowerCase() || "";
  const old =
    list.find((d) => d.code === seen.code) ??
    (seenKey ? list.find((d) => (d.hostKey?.trim().toLowerCase() || "") === seenKey) : undefined);
  const d: SavedDevice = {
    code: seen.code,
    alias: old?.alias ?? null,
    name: seen.name.trim() || old?.name || "",
    os: seen.os.trim() || old?.os || "",
    resume: seen.resume ?? old?.resume ?? null,
    lastUsed: now,
    quality: seen.quality ?? old?.quality ?? null,
    mouse: seen.mouse ?? old?.mouse ?? null,
    swapCtrlCommand: seen.swapCtrlCommand ?? old?.swapCtrlCommand ?? false,
    hostKey: seen.hostKey ?? old?.hostKey ?? null,
    prefs: seen.prefs !== undefined ? seen.prefs : (old?.prefs ?? null),
    unlockPin: old?.unlockPin ?? null,
  };
  return sortDevices([
    d,
    ...list.filter(
      (x) => x.code !== seen.code && (!seenKey || (x.hostKey?.trim().toLowerCase() || "") !== seenKey),
    ),
  ]).slice(0, MAX_DEVICES);
}

export const UNLOCK_PIN_MIN_LEN = 4;
export const UNLOCK_PIN_MAX_LEN = 64;

export function isValidUnlockPin(pin: string): boolean {
  if (pin.length < UNLOCK_PIN_MIN_LEN || pin.length > UNLOCK_PIN_MAX_LEN) return false;
  for (let i = 0; i < pin.length; i++) {
    const c = pin.charCodeAt(i);
    if (c < 48 || c > 57) return false;
  }
  return true;
}

export function upsertUnlockPin(
  list: SavedDevice[],
  target: { code: string; name?: string; os?: string; hostKey?: string | null },
  pin: string | null,
  now = Date.now(),
): SavedDevice[] {
  if (pin !== null && !isValidUnlockPin(pin)) return list;
  const existing = list.find((d) => d.code === target.code);
  if (existing) {
    return list.map((d) => (d.code === target.code ? { ...d, unlockPin: pin } : d));
  }
  if (pin === null) return list;
  const created: SavedDevice = {
    code: target.code,
    alias: null,
    name: (target.name ?? "").trim(),
    os: (target.os ?? "").trim(),
    resume: null,
    lastUsed: now,
    quality: null,
    hostKey: target.hostKey ?? null,
    unlockPin: pin,
  };
  return sortDevices([...list, created]).slice(0, MAX_DEVICES);
}

export function patchDevice(
  list: SavedDevice[],
  code: string,
  patch: Partial<Pick<SavedDevice, "alias" | "quality" | "mouse" | "swapCtrlCommand" | "prefs" | "unlockPin">>,
) {
  if (!list.some((d) => d.code === code)) return list;
  return list.map((d) => (d.code === code ? { ...d, ...patch } : d));
}

export function renameDevice(list: SavedDevice[], code: string, name: string) {
  const d = list.find((x) => x.code === code);
  if (!d) return list;
  const n = name.trim();
  return patchDevice(list, code, { alias: n && n !== d.name ? n : null });
}

export const forgetDevice = (list: SavedDevice[], code: string) => list.filter((d) => d.code !== code);

export const restoreDevice = (list: SavedDevice[], d: SavedDevice) =>
  sortDevices([d, ...list.filter((x) => x.code !== d.code)]).slice(0, MAX_DEVICES);

export function matchDevice(d: SavedDevice, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const digits = q.replace(/\s/g, "");
  return (
    deviceTitle(d).toLowerCase().includes(q) ||
    d.name.toLowerCase().includes(q) ||
    (/^\d+$/.test(digits) && d.code.includes(digits))
  );
}

export function relativeTime(ms: number, now: number, locale: string): string {
  if (!ms) return "";
  const s = Math.max(0, (now - ms) / 1000);
  const rtf = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  if (s < 60) return rtf.format(0, "second");
  if (s < 3600) return rtf.format(-Math.floor(s / 60), "minute");
  if (s < 86400) return rtf.format(-Math.floor(s / 3600), "hour");
  if (s < 86400 * 30) return rtf.format(-Math.floor(s / 86400), "day");
  return new Date(ms).toLocaleDateString(locale);
}

export interface LocalDeviceIdentity {
  deviceId?: string | null;
  code?: string | number | null;
  hostKey?: string | null;
}

export function normalizeDeviceCode(code: string | number | null | undefined): string {
  if (typeof code === "number") {
    return Number.isFinite(code) && code > 0 ? String(Math.trunc(code)).padStart(6, "0") : "";
  }
  if (typeof code !== "string") return "";
  const trimmed = code.trim();
  return /^\d{6}$/.test(trimmed) && trimmed !== "000000" ? trimmed : "";
}

export function isLocalDevice(
  candidate: { id?: string | null; code?: string | number | null; hostKey?: string | null },
  local: LocalDeviceIdentity,
): boolean {
  const localId = local.deviceId?.trim() || "";
  const candId = candidate.id?.trim() || "";
  if (localId && candId && candId === localId) return true;

  const localKey = local.hostKey?.trim().toLowerCase() || "";
  const candKey = candidate.hostKey?.trim().toLowerCase() || "";
  if (localKey && candKey && candKey === localKey) return true;

  const localCode = normalizeDeviceCode(local.code);
  const candCode = normalizeDeviceCode(candidate.code);
  if (localCode && candCode && candCode === localCode) return true;

  return false;
}

export const ROW_INTERACTIVE_SELECTOR =
  'button, input, a, select, textarea, [role="menu"], [role="menuitem"], .popover, .menu-anchor';

export function canQuickConnectFromRowEvent(
  target: EventTarget | null,
  state: { canConnect: boolean; editing: boolean; menuOpen: boolean },
): boolean {
  if (!state.canConnect || state.editing || state.menuOpen) return false;
  const el =
    target && typeof (target as { closest?: unknown }).closest === "function"
      ? (target as Element)
      : ((target as { parentElement?: Element | null } | null)?.parentElement ?? null);
  if (el && typeof el.closest === "function") {
    return !el.closest(ROW_INTERACTIVE_SELECTOR);
  }
  return true;
}

