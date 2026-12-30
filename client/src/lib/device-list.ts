import type { CloudDevicesSnapshot, CloudSavedDevice, OwnedDevice, ResumeToken, SavedDevice } from "./api.ts";
import { deviceTitle, fmtCode, isLocalDevice, type LocalDeviceIdentity } from "./devices.ts";

export interface UnifiedDevice {
  key: string;
  source: "owned" | "cloudSaved" | "local";
  id: string;
  code: string;
  title: string;
  hostname: string;
  os: string;
  groupId: string | null;
  online: boolean | null;
  lastUsed: number | null;
  owned?: OwnedDevice;
  cloudSaved?: CloudSavedDevice;
  local?: SavedDevice;
}

export const padCode = (n: number): string => (n > 0 ? String(n).padStart(6, "0") : "");

export const ownedTitle = (d: OwnedDevice): string =>
  d.alias.trim() || d.liveName?.trim() || d.hostname || (d.code > 0 ? fmtCode(padCode(d.code)) : d.id);

export const cloudSavedTitle = (d: CloudSavedDevice): string =>
  d.alias.trim() || d.hostName || fmtCode(padCode(d.code));

export function rowSessionOpts(row: UnifiedDevice):
  | {
      hostKey: string | null;
      name: string;
      os: string;
      pairing?: string | null;
      resume?: ResumeToken | null;
    }
  | undefined {
  if (row.source === "owned" && row.owned) {
    const d = row.owned;
    return { hostKey: d.hostKey || null, name: d.liveName || d.hostname, os: d.liveOs || d.os, pairing: null };
  }
  if (row.source === "cloudSaved" && row.cloudSaved) {
    const d = row.cloudSaved;
    return { hostKey: d.hostKey || null, resume: d.resumeToken, name: d.hostName, os: d.hostOs };
  }
  return undefined;
}

export function buildUnifiedDevices({
  signedIn,
  cloud,
  devices,
  localIdentity,
}: {
  signedIn: boolean;
  cloud: CloudDevicesSnapshot | null;
  devices: SavedDevice[];
  localIdentity: LocalDeviceIdentity;
}): UnifiedDevice[] {
  const normKey = (k?: string | null) => k?.trim().toLowerCase() || "";
  const localByCode = new Map(devices.map((d) => [d.code, d]));
  const seen = new Set<string>();
  const seenHostKeys = new Set<string>();
  const list: UnifiedDevice[] = [];
  if (signedIn && cloud) {
    for (const d of cloud.ownedDevices) {
      const code = padCode(d.code);
      const hk = normKey(d.hostKey);
      if (code) seen.add(code);
      if (hk) seenHostKeys.add(hk);
      if (isLocalDevice({ id: d.id, code, hostKey: d.hostKey }, localIdentity)) continue;
      const local = code ? localByCode.get(code) : undefined;
      list.push({
        key: `owned:${d.id}`,
        source: "owned",
        id: d.id,
        code,
        title: ownedTitle(d),
        hostname: d.liveName || d.hostname,
        os: d.liveOs || d.os,
        groupId: d.groupId,
        online: d.online,
        lastUsed: local?.lastUsed ?? null,
        owned: d,
        local,
      });
    }
    for (const d of cloud.savedDevices) {
      const code = padCode(d.code);
      const hk = normKey(d.hostKey);
      if (isLocalDevice({ code, hostKey: d.hostKey }, localIdentity)) {
        if (code) seen.add(code);
        if (hk) seenHostKeys.add(hk);
        continue;
      }
      if ((code && seen.has(code)) || (hk && seenHostKeys.has(hk))) continue;
      if (code) seen.add(code);
      if (hk) seenHostKeys.add(hk);
      const local = code ? localByCode.get(code) : undefined;
      list.push({
        key: `saved:${d.id}`,
        source: "cloudSaved",
        id: d.id,
        code,
        title: cloudSavedTitle(d),
        hostname: d.hostName,
        os: d.hostOs,
        groupId: d.groupId,
        online: null,
        lastUsed: local?.lastUsed ?? null,
        cloudSaved: d,
        local,
      });
    }
  }
  for (const d of devices) {
    const hk = normKey(d.hostKey);
    if (
      seen.has(d.code) ||
      (hk && seenHostKeys.has(hk)) ||
      isLocalDevice({ code: d.code, hostKey: d.hostKey }, localIdentity)
    ) {
      continue;
    }
    seen.add(d.code);
    if (hk) seenHostKeys.add(hk);
    list.push({
      key: `local:${d.code}`,
      source: "local",
      id: d.code,
      code: d.code,
      title: deviceTitle(d),
      hostname: d.name,
      os: d.os,
      groupId: null,
      online: null,
      lastUsed: d.lastUsed,
      local: d,
    });
  }
  return list;
}

export function filterAndSortQuickDevices(
  rows: UnifiedDevice[],
  {
    query,
    groupId,
    openCodes,
    locale,
  }: {
    query: string;
    groupId: string;
    openCodes: ReadonlySet<string>;
    locale: string;
  },
): UnifiedDevice[] {
  const q = query.trim().toLowerCase();
  const qDigits = q.replace(/\s+/g, "");
  const hasDigitQuery = qDigits.length > 0 && /^\d+$/.test(qDigits);

  const out = rows.filter((r) => {
    if (groupId !== "all" && r.groupId !== groupId) return false;
    if (!q) return true;
    if ([r.title, r.hostname, r.os, r.code, fmtCode(r.code)].some((v) => v.toLowerCase().includes(q))) {
      return true;
    }
    return hasDigitQuery && r.code.includes(qDigits);
  });

  const rank = (r: UnifiedDevice) => {
    const isOpen = Boolean(r.code && openCodes.has(r.code));
    if (r.online === true && !isOpen) return 0;
    if (r.online === null && !isOpen) return 1;
    if (isOpen) return 2;
    return 3;
  };

  out.sort((a, b) => {
    const diff = rank(a) - rank(b);
    if (diff !== 0) return diff;
    const recentDiff = (b.lastUsed ?? 0) - (a.lastUsed ?? 0);
    if (recentDiff !== 0) return recentDiff;
    return a.title.localeCompare(b.title, locale);
  });

  return out;
}

export const deviceSections = ["online", "saved", "offline"] as const;
export type DeviceSection = typeof deviceSections[number];

export function groupByPresence(rows: UnifiedDevice[], sessions: ReadonlyMap<string, unknown>) {
  const sections: Record<DeviceSection, UnifiedDevice[]> = { online: [], saved: [], offline: [] };
  for (const row of rows) {
    if (row.online || sessions.has(row.code)) sections.online.push(row);
    else if (row.online === false) sections.offline.push(row);
    else sections.saved.push(row);
  }
  return sections;
}
