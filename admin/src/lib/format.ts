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

export function calcUtilizationPct(current: number, max: number): number | null {
  if (!Number.isFinite(max) || max <= 0) return null;
  if (!Number.isFinite(current) || current <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((current / max) * 100)));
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

function shellEscape(val: string): string {
  return `'${val.replace(/'/g, "'\"'\"'")}'`;
}

function sanitizeServiceName(raw: string | undefined): string {
  const clean = (raw ?? "airhand-plus-relay")
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return clean || "airhand-plus-relay";
}

export function buildRelayDockerRun(params: RelayDockerParams): string {
  const image = (params.image || "ghcr.io/tsymq-live/airhand-plus-server:latest").trim();
  const containerName = sanitizeServiceName(params.name);
  const lines = [
    "docker run -d --restart unless-stopped \\",
    `  --name ${containerName} \\`,
    "  -p 4433:4433/udp \\",
    "  -v airhand-plus-relay-data:/data \\",
    "  -e AIRHAND_MODE=relay \\",
    `  -e AIRHAND_CONTROL_URL=${shellEscape(params.controlUrl.trim())} \\`,
  ];
  if (params.controlCertFp?.trim()) {
    lines.push(`  -e AIRHAND_CONTROL_FP=${shellEscape(params.controlCertFp.trim())} \\`);
  }
  lines.push(`  -e AIRHAND_RELAY_TOKEN=${shellEscape(params.nodeToken.trim())} \\`);
  if (params.publicAddr?.trim()) {
    lines.push(`  -e AIRHAND_RELAY_PUBLIC_ADDR=${shellEscape(params.publicAddr.trim())} \\`);
  }
  if (params.region?.trim()) {
    lines.push(`  -e AIRHAND_RELAY_REGION=${shellEscape(params.region.trim())} \\`);
  }
  lines.push(
    "  -e AIRHAND_RELAY_CERT=/data/relay-cert.pem \\",
    "  -e AIRHAND_RELAY_KEY=/data/relay-key.pem \\",
    `  ${image}`,
  );
  return lines.join("\n");
}

export function buildRelayDockerCompose(params: RelayDockerParams): string {
  const image = (params.image || "ghcr.io/tsymq-live/airhand-plus-server:latest").trim();
  const serviceName = sanitizeServiceName(params.name);
  const lines = [
    "services:",
    `  ${serviceName}:`,
    `    image: ${image}`,
    "    restart: unless-stopped",
    "    ports:",
    '      - "4433:4433/udp"',
    "    volumes:",
    "      - airhand-plus-relay-data:/data",
    "    environment:",
    "      AIRHAND_MODE: relay",
    `      AIRHAND_CONTROL_URL: ${JSON.stringify(params.controlUrl.trim())}`,
  ];
  if (params.controlCertFp?.trim()) {
    lines.push(`      AIRHAND_CONTROL_FP: ${JSON.stringify(params.controlCertFp.trim())}`);
  }
  lines.push(`      AIRHAND_RELAY_TOKEN: ${JSON.stringify(params.nodeToken.trim())}`);
  if (params.publicAddr?.trim()) {
    lines.push(`      AIRHAND_RELAY_PUBLIC_ADDR: ${JSON.stringify(params.publicAddr.trim())}`);
  }
  if (params.region?.trim()) {
    lines.push(`      AIRHAND_RELAY_REGION: ${JSON.stringify(params.region.trim())}`);
  }
  lines.push(
    "      AIRHAND_RELAY_CERT: /data/relay-cert.pem",
    "      AIRHAND_RELAY_KEY: /data/relay-key.pem",
    "",
    "volumes:",
    "  airhand-plus-relay-data:",
  );
  return lines.join("\n");
}
