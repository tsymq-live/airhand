import type { ReleaseAssetInfo } from "./types.ts";

export type PlatformId = "windows" | "macos" | "linux" | "android" | "ios" | "web";

export interface DownloadLink {
  url: string;
  size: number | null;
  direct: boolean;
  filename: string | null;
}

export interface MatchedDownloads {
  windowsSetup: DownloadLink;
  macArm: DownloadLink;
  macX64: DownloadLink;
  linuxX64: DownloadLink;
  linuxArm64: DownloadLink;
  androidApk: DownloadLink;
  iosIpa: DownloadLink;
  serverLinuxX64: DownloadLink;
  serverLinuxArm64: DownloadLink;
  serverWinX64: DownloadLink;
  checksums: DownloadLink;
}

export function resolveWebConsoleUrl(
  loc: { protocol: string; hostname: string },
  port = 8090,
): string {
  const rawHost = (loc.hostname || "localhost").trim();
  const bracketedHost =
    rawHost.includes(":") && !rawHost.startsWith("[") ? `[${rawHost}]` : rawHost;
  const bare = bracketedHost.replace(/^\[|\]$/g, "").toLowerCase();
  const isLocal = bare === "localhost" || bare === "127.0.0.1" || bare === "::1";
  const proto = isLocal && loc.protocol === "http:" ? "http:" : "https:";
  return `${proto}//${bracketedHost}:${port}`;
}

export function detectVisitorPlatform(
  uaRaw: string,
  platformRaw = "",
  maxTouchPoints = 0,
): PlatformId {
  const ua = uaRaw.toLowerCase();
  const plat = platformRaw.toLowerCase();
  if (ua.includes("android")) return "android";
  if (
    ua.includes("iphone") ||
    ua.includes("ipad") ||
    ua.includes("ipod") ||
    ((plat.includes("mac") || ua.includes("macintosh")) && maxTouchPoints > 1)
  ) {
    return "ios";
  }
  if (ua.includes("windows") || plat.includes("win")) return "windows";
  if (ua.includes("mac") || plat.includes("mac")) return "macos";
  if (ua.includes("linux") || plat.includes("linux")) return "linux";
  return "windows";
}

function findAsset(
  assets: ReleaseAssetInfo[],
  fallbackUrl: string,
  predicates: Array<(lowerName: string) => boolean>,
): DownloadLink {
  for (const pred of predicates) {
    const found = assets.find((a) => pred(a.name.toLowerCase()));
    if (found) {
      return {
        url: found.downloadUrl,
        size: found.size > 0 ? found.size : null,
        direct: true,
        filename: found.name,
      };
    }
  }
  return {
    url: fallbackUrl,
    size: null,
    direct: false,
    filename: null,
  };
}

export function matchReleaseDownloads(
  assets: ReleaseAssetInfo[],
  fallbackUrl: string,
): MatchedDownloads {
  return {
    windowsSetup: findAsset(assets, fallbackUrl, [
      (n) => n.includes("windows") && n.endsWith("setup.exe"),
      (n) => n.endsWith(".exe"),
    ]),
    macArm: findAsset(assets, fallbackUrl, [
      (n) => n.includes("macos") && n.includes("arm64") && n.endsWith(".dmg"),
      (n) => n.includes("arm64") && n.endsWith(".dmg"),
    ]),
    macX64: findAsset(assets, fallbackUrl, [
      (n) => n.includes("macos") && (n.includes("x64") || n.includes("x86_64")) && n.endsWith(".dmg"),
      (n) => (n.includes("x64") || n.includes("intel")) && n.endsWith(".dmg"),
    ]),
    linuxX64: findAsset(assets, fallbackUrl, [
      (n) => n.includes("linux") && (n.includes("x64") || n.includes("amd64")) && n.endsWith(".deb"),
      (n) => n.endsWith(".deb") && !n.includes("arm64"),
    ]),
    linuxArm64: findAsset(assets, fallbackUrl, [
      (n) => n.includes("linux") && n.includes("arm64") && n.endsWith(".deb"),
      (n) => n.includes("arm64") && n.endsWith(".deb"),
    ]),
    androidApk: findAsset(assets, fallbackUrl, [
      (n) => n.includes("android") && n.endsWith(".apk"),
      (n) => n.endsWith(".apk"),
    ]),
    iosIpa: findAsset(assets, fallbackUrl, [
      (n) => n.includes("ios") && n.endsWith(".ipa"),
      (n) => n.endsWith(".ipa"),
    ]),
    serverLinuxX64: findAsset(assets, fallbackUrl, [
      (n) => n.includes("server") && n.includes("linux") && (n.includes("x64") || n.includes("amd64")) && n.endsWith(".tar.gz"),
    ]),
    serverLinuxArm64: findAsset(assets, fallbackUrl, [
      (n) => n.includes("server") && n.includes("linux") && n.includes("arm64") && n.endsWith(".tar.gz"),
    ]),
    serverWinX64: findAsset(assets, fallbackUrl, [
      (n) => n.includes("server") && n.includes("windows") && n.endsWith(".zip"),
    ]),
    checksums: findAsset(assets, fallbackUrl, [
      (n) => n === "sha256sums.txt",
      (n) => n.includes("sha256") && n.endsWith(".txt"),
    ]),
  };
}

export function formatPublishedDate(
  iso: string | null | undefined,
  lang: "zh" | "en",
): string | null {
  const raw = iso?.trim();
  if (!raw) return null;
  const ms = Date.parse(raw);
  if (!Number.isFinite(ms)) return null;
  return new Intl.DateTimeFormat(lang === "zh" ? "zh-CN" : "en-US", {
    year: "numeric",
    month: lang === "zh" ? "2-digit" : "short",
    day: lang === "zh" ? "2-digit" : "numeric",
    timeZone: "UTC",
  }).format(ms);
}
