import type { FileLimitMode, OAuthProviderName } from "./types.ts";

export function formatPrice(priceCents: number, currency: string, freeLabel = "Free"): string {
  if (!Number.isFinite(priceCents) || priceCents <= 0) return freeLabel;
  const amount = priceCents / 100;
  const numStr = Number.isInteger(amount) ? String(amount) : amount.toFixed(2).replace(/0$/, "").replace(/\.$/, "");
  const c = (currency || "CNY").trim().toUpperCase();
  const sym = c === "CNY" ? "¥" : c === "USD" ? "$" : c === "EUR" ? "€" : c === "GBP" ? "£" : "";
  return sym ? `${sym}${numStr}` : `${numStr} ${c}`;
}

export function formatKbps(kbps: number | null | undefined, unlimitedLabel = "Unlimited"): string {
  if (kbps == null || !Number.isFinite(kbps)) return unlimitedLabel;
  if (kbps >= 1024) {
    const mbps = kbps / 1024;
    const mStr = Number.isInteger(mbps) ? String(mbps) : mbps.toFixed(1).replace(/\.0$/, "");
    return `${mStr} Mbps (${kbps} kbps)`;
  }
  return `${Math.round(kbps)} kbps`;
}

export function formatFileQuota(
  mode: FileLimitMode,
  bytes: number | null | undefined,
  labels: { inherit: string; unlimited: string; disabled: string },
): string {
  if (mode === "inherit") return labels.inherit;
  if (mode === "unlimited") return labels.unlimited;
  if (mode === "disabled") return labels.disabled;
  return formatBytes(bytes);
}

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
  const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60), r = s % 60;
  if (d > 0) return `${d}d ${h}h ${m}m`;
  if (h > 0) return `${h}h ${m}m ${r}s`;
  if (m > 0) return `${m}m ${r}s`;
  return `${r}s`;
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
      year: "numeric", month: "2-digit", day: "2-digit",
      hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false,
    }).format(new Date(unixSecs * 1000));
  } catch {
    return new Date(unixSecs * 1000).toISOString();
  }
}

export function parseMiBInput(raw: string): number | null {
  const n = Number(raw.trim());
  return !Number.isFinite(n) || n < 0 ? null : Math.round(n * 1024 * 1024);
}

export function bytesToMiBString(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes)) return "50";
  const mib = bytes / (1024 * 1024);
  return Number.isInteger(mib) ? String(mib) : mib.toFixed(1);
}

export function buildInviteUrl(origin: string, code: string): string {
  return `${origin.replace(/\/+$/, "")}/manage/register?invite=${encodeURIComponent(code)}`;
}

export function buildOAuthCallbackUrl(
  publicApiUrl: string | null | undefined,
  origin: string,
  provider: OAuthProviderName,
): string {
  const raw = publicApiUrl?.trim() || origin;
  return `${raw.replace(/\/+$/, "")}/api/auth/oauth/${provider}/callback`;
}

export function calcUtilizationPct(current: number, max: number): number | null {
  if (!Number.isFinite(max) || max <= 0) return null;
  return !Number.isFinite(current) || current <= 0 ? 0 : Math.max(0, Math.min(100, Math.round((current / max) * 100)));
}

export async function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard && window.isSecureContext) {
    try { await navigator.clipboard.writeText(text); return true; } catch {   }
  }
  try {
    const ta = Object.assign(document.createElement("textarea"), { value: text });
    Object.assign(ta.style, { position: "fixed", opacity: "0" });
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

export interface RelayDockerParams {
  name?: string;
  controlUrl: string;
  controlCertFp?: string;
  nodeToken: string;
  publicAddr?: string;
  region?: string;
  image?: string;
}

const shellEscape = (val: string) => `'${val.replace(/'/g, "'\"'\"'")}'`;
const cleanSingleLine = (val: string) => val.replace(/[\r\n\0]+/g, " ").trim();
const SAFE_IMAGE_RE = /^[A-Za-z0-9._:/@-]+$/;
const serviceName = (raw?: string) =>
  (raw ?? "airhand-plus-relay").trim().toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "") || "airhand-plus-relay";

function relayEnvVars(p: RelayDockerParams): Array<[string, string]> {
  const env: Array<[string, string]> = [["AIRHAND_MODE", "relay"], ["AIRHAND_CONTROL_URL", cleanSingleLine(p.controlUrl)]];
  if (p.controlCertFp?.trim()) env.push(["AIRHAND_CONTROL_FP", cleanSingleLine(p.controlCertFp)]);
  env.push(["AIRHAND_RELAY_TOKEN", cleanSingleLine(p.nodeToken)]);
  if (p.publicAddr?.trim()) env.push(["AIRHAND_RELAY_PUBLIC_ADDR", cleanSingleLine(p.publicAddr)]);
  if (p.region?.trim()) env.push(["AIRHAND_RELAY_REGION", cleanSingleLine(p.region)]);
  env.push(["AIRHAND_RELAY_CERT", "/data/relay-cert.pem"], ["AIRHAND_RELAY_KEY", "/data/relay-key.pem"]);
  return env;
}

export function buildRelayDockerRun(params: RelayDockerParams): string {
  const image = (params.image || "ghcr.io/tsymq-live/airhand-plus-server:latest").replace(/[\r\n\0]+/g, "").trim()
    || "ghcr.io/tsymq-live/airhand-plus-server:latest";
  const renderedImage = SAFE_IMAGE_RE.test(image) ? image : shellEscape(image);
  return [
    "docker run -d --restart unless-stopped \\",
    `  --name ${serviceName(params.name)} \\`,
    "  -p 4433:4433/udp \\",
    "  -v airhand-plus-relay-data:/data \\",
    ...relayEnvVars(params).map(([k, v]) => `  -e ${k}=${k === "AIRHAND_MODE" || k.endsWith("_CERT") || k.endsWith("_KEY") ? v : shellEscape(v)} \\`),
    `  ${renderedImage}`,
  ].join("\n");
}

export function buildRelayDockerCompose(params: RelayDockerParams): string {
  const image = (params.image || "ghcr.io/tsymq-live/airhand-plus-server:latest").replace(/[\r\n\0]+/g, "").trim()
    || "ghcr.io/tsymq-live/airhand-plus-server:latest";
  const renderedImage = SAFE_IMAGE_RE.test(image) ? image : JSON.stringify(image);
  return [
    "services:",
    `  ${serviceName(params.name)}:`,
    `    image: ${renderedImage}`,
    "    restart: unless-stopped",
    "    ports:",
    '      - "4433:4433/udp"',
    "    volumes:",
    "      - airhand-plus-relay-data:/data",
    "    environment:",
    ...relayEnvVars(params).map(([k, v]) => `      ${k}: ${k === "AIRHAND_MODE" || k.endsWith("_CERT") || k.endsWith("_KEY") ? v : JSON.stringify(v)}`),
    "",
    "volumes:",
    "  airhand-plus-relay-data:",
  ].join("\n");
}
