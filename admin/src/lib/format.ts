import type { OAuthProviderName } from "./types.ts";

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let value = bytes / 1024;
  let idx = 0;
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024;
    idx++;
  }
  return `${value >= 100 ? value.toFixed(0) : value.toFixed(1)} ${units[idx]}`;
}

export function formatBitrateBps(bytesPerSec: number): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec <= 0) return "0 bps";
  const bps = bytesPerSec * 8;
  if (bps < 1000) return `${Math.round(bps)} bps`;
  if (bps < 1_000_000) return `${(bps / 1000).toFixed(1)} kbps`;
  if (bps < 1_000_000_000) return `${(bps / 1_000_000).toFixed(2)} Mbps`;
  return `${(bps / 1_000_000_000).toFixed(2)} Gbps`;
}

export function formatUptime(totalSecs: number): string {
  const s = Math.max(0, Math.floor(totalSecs));
  const days = Math.floor(s / 86400);
  const hours = Math.floor((s % 86400) / 3600);
  const mins = Math.floor((s % 3600) / 60);
  const secs = s % 60;
  if (days > 0) return `${days}d ${hours}h ${mins}m`;
  if (hours > 0) return `${hours}h ${mins}m ${secs}s`;
  if (mins > 0) return `${mins}m ${secs}s`;
  return `${secs}s`;
}

export function formatControlCode(code: number | null | undefined): string {
  if (!code || code <= 0) return "—";
  const s = String(code).padStart(6, "0");
  return s.length === 6 ? `${s.slice(0, 3)} ${s.slice(3)}` : s;
}

export function formatTimestamp(unixSecs: number | null | undefined, locale = "zh-CN"): string {
  if (!unixSecs || unixSecs <= 0) return "—";
  try {
    return new Intl.DateTimeFormat(locale, {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false,
    }).format(new Date(unixSecs * 1000));
  } catch {
    return new Date(unixSecs * 1000).toISOString();
  }
}

export function parseMiBInput(raw: string): number | null {
  const n = Number(raw.trim());
  if (!Number.isFinite(n) || n < 0) return null;
  return Math.round(n * 1024 * 1024);
}

export function bytesToMiBString(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes)) return "50";
  const mib = bytes / (1024 * 1024);
  return Number.isInteger(mib) ? String(mib) : mib.toFixed(1);
}

export function buildInviteUrl(origin: string, code: string): string {
  const base = origin.replace(/\/+$/, "");
  return `${base}/register?invite=${encodeURIComponent(code)}`;
}

export function buildOAuthCallbackUrl(
  publicApiUrl: string | null | undefined,
  origin: string,
  provider: OAuthProviderName,
): string {
  const raw = publicApiUrl?.trim() ? publicApiUrl.trim() : origin;
  const base = raw.replace(/\/+$/, "");
  return `${base}/api/auth/oauth/${provider}/callback`;
}
