import assert from "node:assert/strict";
import { test } from "node:test";
import {
  ApiRequestError,
  buildRequestHeaders,
  isMutationMethod,
  oauthStartUrl,
} from "../src/lib/api.ts";
import {
  buildInviteUrl,
  buildOAuthCallbackUrl,
  bytesToMiBString,
  formatBitrateBps,
  formatBytes,
  formatControlCode,
  formatFileQuota,
  formatKbps,
  formatPrice,
  formatTimestamp,
  formatUptime,
  parseMiBInput,
} from "../src/lib/format.ts";
import { apiErrorMessage } from "../src/lib/i18n.ts";
import {
  MACOS_SETUP_COMMAND,
  detectVisitorPlatform,
  formatPublishedDate,
  matchReleaseDownloads,
  resolveWebConsoleUrl,
} from "../src/lib/home.ts";
import {
  defaultLandingPath,
  getTicketParam,
  isAdminPath,
  isManagePath,
  isSitePath,
  legacyToManagePath,
  normalizePath,
  parseLocation,
  safeRedirectTarget,
} from "../src/lib/router.ts";
import { en } from "../src/locales/en.ts";
import { zh } from "../src/locales/zh.ts";

function collectLeafKeys(obj: Record<string, unknown>, prefix = ""): string[] {
  const keys: string[] = [];
  for (const key of Object.keys(obj).sort()) {
    const val = obj[key];
    const path = prefix ? `${prefix}.${key}` : key;
    if (val && typeof val === "object" && !Array.isArray(val)) {
      keys.push(...collectLeafKeys(val as Record<string, unknown>, path));
    } else {
      keys.push(path);
      assert.equal(typeof val, "string", `Locale value at ${path} should be string`);
      assert.ok((val as string).trim().length > 0, `Locale value at ${path} is empty`);
    }
  }
  return keys;
}

test("zh and en locale dictionaries have full key parity", () => {
  const zhKeys = collectLeafKeys(zh);
  const enKeys = collectLeafKeys(en);
  assert.deepEqual(enKeys, zhKeys);
});

test("format helpers format sizes, throughput, durations, codes, and URLs", () => {
  assert.match(formatBytes(0), /0/);
  assert.match(formatBytes(1536), /1\.5/);
  assert.match(formatBytes(1048576), /1(\.0+)?\s*M/i);

  assert.match(formatBitrateBps(0), /0/);
  assert.ok(formatBitrateBps(250_000).length > 2);

  assert.ok(formatUptime(45).includes("45"));
  assert.ok(formatUptime(3661).length > 3);

  assert.equal(formatControlCode(123456), "123 456");
  assert.equal(formatControlCode(42), "000 042");

  const tsText = formatTimestamp(1_700_000_000, "en-US");
  assert.ok(tsText.includes("2023") || tsText.includes("202"));

  assert.equal(parseMiBInput("50"), 50 * 1024 * 1024);
  assert.equal(parseMiBInput("1.5"), Math.round(1.5 * 1024 * 1024));
  assert.equal(parseMiBInput("0"), 0);
  assert.equal(parseMiBInput("-5"), null);
  assert.equal(parseMiBInput("abc"), null);

  assert.equal(bytesToMiBString(null), "50");
  assert.equal(bytesToMiBString(64 * 1024 * 1024), "64");

  assert.equal(
    buildInviteUrl("https://relay.example.com/", "INV-123"),
    "https://relay.example.com/manage/register?invite=INV-123"
  );
  assert.equal(
    buildOAuthCallbackUrl(
      "https://api.example.com:8091/",
      "http://localhost:5173",
      "github"
    ),
    "https://api.example.com:8091/api/auth/oauth/github/callback"
  );
  assert.equal(
    buildOAuthCallbackUrl(null, "https://fallback.example.com/", "google"),
    "https://fallback.example.com/api/auth/oauth/google/callback"
  );
});

test("router helpers normalize paths, map legacy routes, and detect /manage routes", () => {
  assert.equal(normalizePath("/"), "/");
  assert.equal(normalizePath("/manage/admin///"), "/manage/admin");

  const loc = parseLocation("/manage/login/", "?ticket=tk-99&redirect=%2Fmanage%2Fadmin");
  assert.equal(loc.path, "/manage/login");
  assert.equal(getTicketParam(loc.params), "tk-99");
  assert.equal(getTicketParam(new URLSearchParams("ticketId=tk-22")), "tk-22");
  assert.equal(getTicketParam(new URLSearchParams("")), null);

  assert.equal(isManagePath("/"), false);
  assert.equal(isManagePath("/manage"), true);
  assert.equal(isManagePath("/manage/admin/users"), true);
  assert.equal(isManagePath("/management"), false);

  assert.equal(isSitePath("/"), true);
  assert.equal(isSitePath("/features"), true);
  assert.equal(isSitePath("/download"), true);
  assert.equal(isSitePath("/manage"), false);
  assert.equal(isSitePath("/unknown"), false);

  assert.equal(legacyToManagePath("/login"), "/manage/login");
  assert.equal(legacyToManagePath("/register"), "/manage/register");
  assert.equal(legacyToManagePath("/forgot-password"), "/manage/forgot-password");
  assert.equal(legacyToManagePath("/setup"), "/manage/setup");
  assert.equal(legacyToManagePath("/admin/users"), "/manage/admin/users");
  assert.equal(legacyToManagePath("/account/devices"), "/manage/account/devices");
  assert.equal(legacyToManagePath("/"), null);
  assert.equal(legacyToManagePath("/manage/admin"), null);

  assert.equal(isAdminPath("/manage/admin"), true);
  assert.equal(isAdminPath("/manage/admin/users"), true);
  assert.equal(isAdminPath("/manage/account/devices"), false);
  assert.equal(isAdminPath("/admin"), false);

  assert.equal(defaultLandingPath("admin"), "/manage/admin");
  assert.equal(defaultLandingPath("user"), "/manage/account/devices");

  assert.equal(safeRedirectTarget("/manage/admin/nodes?x=1"), "/manage/admin/nodes?x=1");
  assert.equal(safeRedirectTarget("/admin/users?tab=1"), "/manage/admin/users?tab=1");
  assert.equal(safeRedirectTarget("/manage/login"), null);
  assert.equal(safeRedirectTarget("/login"), null);
  assert.equal(safeRedirectTarget("/"), null);
  assert.equal(safeRedirectTarget("//evil.example"), null);
});

test("api client helpers map errors, OAuth URLs, and CSRF headers", () => {
  const known = new ApiRequestError(400, "invalid_credentials", "raw msg");
  assert.equal(apiErrorMessage(known, zh), zh.errors.invalid_credentials);
  assert.equal(apiErrorMessage(known, en), en.errors.invalid_credentials);

  const unknown = new ApiRequestError(500, "unexpected_code", "server oops");
  assert.equal(
    apiErrorMessage(unknown, en),
    en.errors.generic.replace("{msg}", "server oops")
  );
  assert.equal(
    apiErrorMessage(new Error("boom"), en),
    en.errors.generic.replace("{msg}", "boom")
  );

  assert.equal(isMutationMethod("GET"), false);
  assert.equal(isMutationMethod("POST"), true);
  assert.equal(isMutationMethod("patch"), true);
  assert.equal(isMutationMethod("DELETE"), true);

  assert.deepEqual(buildRequestHeaders("GET", false), {});
  assert.deepEqual(buildRequestHeaders("POST", true), {
    "Content-Type": "application/json",
    "X-Requested-With": "AirhandAdmin",
  });
  assert.deepEqual(buildRequestHeaders("DELETE", false), {
    "X-Requested-With": "AirhandAdmin",
  });

  const url = oauthStartUrl("wechat", {
    mode: "link",
    ticketId: "t1",
    inviteCode: "inv",
    redirect: "/account/security",
  });
  assert.equal(
    url,
    "/api/auth/oauth/wechat/start?mode=link&ticketId=t1&inviteCode=inv&redirect=%2Faccount%2Fsecurity"
  );
});

test("buildQueryString and adminExportLogsUrl omit blank params and target export routes", async () => {
  const { buildQueryString, adminExportLogsUrl } = await import("../src/lib/api.ts");

  assert.equal(buildQueryString({ a: "  ", b: undefined, c: null, d: "alice", limit: 25 }), "?d=alice&limit=25");
  assert.equal(buildQueryString({ empty: "" }), "");

  assert.equal(
    adminExportLogsUrl(
      "audit",
      { q: "login", actor: "admin", limit: 50, offset: 100 },
      "csv"
    ),
    "/api/admin/logs/audit/export?q=login&actor=admin&format=csv"
  );
  assert.equal(
    adminExportLogsUrl(
      "connections",
      { hostCode: 123456, endReason: "admin_kick", limit: 50, offset: 0 },
      "json"
    ),
    "/api/admin/logs/connections/export?hostCode=123456&endReason=admin_kick&format=json"
  );
  assert.equal(
    adminExportLogsUrl(
      "email",
      { q: "alice", purpose: "register", status: "sent", limit: 50, offset: 0 },
      "csv"
    ),
    "/api/admin/logs/email/export?q=alice&purpose=register&status=sent&format=csv"
  );
});

test("relay docker command builders and utilization helper format accurately", async () => {
  const { buildRelayDockerRun, buildRelayDockerCompose, calcUtilizationPct } = await import(
    "../src/lib/format.ts"
  );

  assert.equal(calcUtilizationPct(0, 0), null);
  assert.equal(calcUtilizationPct(250, 500), 50);
  assert.equal(calcUtilizationPct(900, 500), 100);

  const runCmd = buildRelayDockerRun({
    name: "HK Edge 01",
    controlUrl: "https://ctrl.example.com:8091",
    controlCertFp: "aabbcc",
    nodeToken: "ahn_secret",
    publicAddr: "hk.example.com:4433",
    region: "ap-east",
  });
  assert.ok(runCmd.includes("--name hk-edge-01"));
  assert.ok(runCmd.includes("-p 4433:4433/udp"));
  assert.ok(runCmd.includes("AIRHAND_MODE=relay"));
  assert.ok(runCmd.includes("AIRHAND_CONTROL_URL='https://ctrl.example.com:8091'"));
  assert.ok(runCmd.includes("AIRHAND_CONTROL_FP='aabbcc'"));
  assert.ok(runCmd.includes("AIRHAND_RELAY_TOKEN='ahn_secret'"));
  assert.ok(runCmd.includes("AIRHAND_RELAY_PUBLIC_ADDR='hk.example.com:4433'"));
  assert.ok(runCmd.includes("AIRHAND_RELAY_REGION='ap-east'"));

  const compose = buildRelayDockerCompose({
    name: "US West",
    controlUrl: "https://ctrl.example.com:8091",
    nodeToken: "ahn_secret2",
  });
  assert.ok(compose.includes("us-west:"));
  assert.ok(compose.includes("AIRHAND_MODE: relay"));
  assert.ok(compose.includes('AIRHAND_RELAY_TOKEN: "ahn_secret2"'));
  assert.ok(!compose.includes("AIRHAND_CONTROL_FP"));
});

test("home helpers resolve web console URLs, visitor platforms, and release downloads", () => {
  assert.equal(
    resolveWebConsoleUrl({ protocol: "http:", hostname: "localhost" }),
    "http://localhost:8090"
  );
  assert.equal(
    resolveWebConsoleUrl({ protocol: "http:", hostname: "127.0.0.1" }),
    "http://127.0.0.1:8090"
  );
  assert.equal(
    resolveWebConsoleUrl({ protocol: "http:", hostname: "relay.example.com" }),
    "https://relay.example.com:8090"
  );
  assert.equal(
    resolveWebConsoleUrl({ protocol: "https:", hostname: "::1" }),
    "https://[::1]:8090"
  );

  assert.equal(detectVisitorPlatform("Mozilla/5.0 (Windows NT 10.0; Win64; x64)"), "windows");
  assert.equal(detectVisitorPlatform("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)"), "macos");
  assert.equal(detectVisitorPlatform("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15)", "MacIntel", 5), "ios");
  assert.equal(detectVisitorPlatform("Mozilla/5.0 (Linux; Android 14; Pixel 8)"), "android");
  assert.equal(detectVisitorPlatform("Mozilla/5.0 (X11; Linux x86_64)"), "linux");

  const fallback = "https://github.com/tsymq-live/airhand/releases";
  const matched = matchReleaseDownloads(
    [
      { name: "AirhandPlus_0.4.7_windows-x64-setup.exe", size: 5797275, downloadUrl: "https://dl.example/win.exe" },
      { name: "AirhandPlus_0.4.7_macos-arm64.dmg", size: 7808210, downloadUrl: "https://dl.example/mac-arm.dmg" },
      { name: "AirhandPlus_0.4.7_macos-x64.dmg", size: 8574717, downloadUrl: "https://dl.example/mac-x64.dmg" },
      { name: "AirhandPlus_0.4.7_linux-x64.deb", size: 8300364, downloadUrl: "https://dl.example/linux-x64.deb" },
      { name: "AirhandPlus_0.4.7_linux-arm64.deb", size: 7906282, downloadUrl: "https://dl.example/linux-arm64.deb" },
      { name: "AirhandPlus_0.4.7_android.apk", size: 13954303, downloadUrl: "https://dl.example/app.apk" },
      { name: "AirhandPlus_0.4.7_ios-unsigned.ipa", size: 9727247, downloadUrl: "https://dl.example/app.ipa" },
      { name: "airhand-plus-server_0.4.7_linux-x64.tar.gz", size: 5269502, downloadUrl: "https://dl.example/srv-linux-x64.tar.gz" },
      { name: "airhand-plus-server_0.4.7_linux-arm64.tar.gz", size: 5009857, downloadUrl: "https://dl.example/srv-linux-arm64.tar.gz" },
      { name: "airhand-plus-server_0.4.7_windows-x64.zip", size: 4703229, downloadUrl: "https://dl.example/srv-win-x64.zip" },
      { name: "SHA256SUMS.txt", size: 1027, downloadUrl: "https://dl.example/SHA256SUMS.txt" },
    ],
    fallback
  );
  assert.deepEqual(Object.keys(matched).sort(), [
    "androidApk",
    "iosIpa",
    "linuxArm64",
    "linuxX64",
    "macArm",
    "macX64",
    "windowsSetup",
  ]);
  assert.equal(matched.windowsSetup.url, "https://dl.example/win.exe");
  assert.equal(matched.windowsSetup.direct, true);
  assert.equal(matched.macArm.url, "https://dl.example/mac-arm.dmg");
  assert.equal(matched.macX64.url, "https://dl.example/mac-x64.dmg");
  assert.equal(matched.linuxX64.url, "https://dl.example/linux-x64.deb");
  assert.equal(matched.linuxArm64.url, "https://dl.example/linux-arm64.deb");
  assert.equal(matched.androidApk.url, "https://dl.example/app.apk");
  assert.equal(matched.iosIpa.url, "https://dl.example/app.ipa");

  const empty = matchReleaseDownloads([], fallback);
  assert.equal(empty.windowsSetup.url, fallback);
  assert.equal(empty.windowsSetup.direct, false);
  assert.equal(empty.windowsSetup.size, null);

  const enDate = formatPublishedDate("2026-12-07T01:39:27Z", "en");
  const zhDate = formatPublishedDate("2026-12-07T01:39:27Z", "zh");
  assert.ok(enDate && enDate.includes("2026") && enDate.includes("Dec") && enDate.includes("7"));
  assert.ok(zhDate && zhDate.includes("2026") && zhDate.includes("12") && zhDate.includes("07"));
  assert.equal(formatPublishedDate(null, "en"), null);
  assert.equal(formatPublishedDate("not-a-date", "zh"), null);

  assert.ok(MACOS_SETUP_COMMAND.includes("xattr -dr com.apple.quarantine"));
  assert.ok(MACOS_SETUP_COMMAND.includes('"/Applications/Airhand Plus.app"'));
  assert.ok(MACOS_SETUP_COMMAND.includes('open "/Applications/Airhand Plus.app"'));
});


import { test as wave5aTest } from "node:test";
import wave5aAssert from "node:assert/strict";
import { api as wave5aApi, ApiRequestError as Wave5aApiRequestError, isAbortError as wave5aIsAbortError, onUnauthorized as wave5aOnUnauthorized } from "../src/lib/api.ts";
import { buildRelayDockerCompose as wave5aBuildRelayDockerCompose, buildRelayDockerRun as wave5aBuildRelayDockerRun } from "../src/lib/format.ts";
import { safeRedirectTarget as wave5aSafeRedirectTarget } from "../src/lib/router.ts";

wave5aTest("safeRedirectTarget rejects backslash and ASCII control characters", () => {
  wave5aAssert.equal(wave5aSafeRedirectTarget("/\\evil"), null);
  wave5aAssert.equal(wave5aSafeRedirectTarget("/\n/manage/admin"), null);
  wave5aAssert.equal(wave5aSafeRedirectTarget("/manage/admin?tab=1"), "/manage/admin?tab=1");
});

wave5aTest("buildRelayDockerRun and buildRelayDockerCompose sanitize env newlines and unsafe image values", () => {
  const dirty = {
    name: "relay\n#injected",
    controlUrl: "https://ctrl.example.com\nEVIL=1",
    nodeToken: "tok\r\nBAD=2",
    controlCertFp: "sha256:abc\0\nZ=3",
    publicAddr: "1.2.3.4:4433\nPWN=1",
    region: "us-west\nX=9",
    image: "ghcr.io/evil/img:latest\ncommand: id; echo pwn",
  };
  const runCmd = wave5aBuildRelayDockerRun(dirty);
  const compose = wave5aBuildRelayDockerCompose(dirty);
  wave5aAssert.equal(runCmd.includes("\r") || runCmd.includes("\0"), false);
  wave5aAssert.equal(compose.includes("\r") || compose.includes("\0"), false);
  wave5aAssert.equal(runCmd.includes("-e AIRHAND_CONTROL_URL='https://ctrl.example.com EVIL=1'"), true);
  wave5aAssert.equal(runCmd.includes("-e AIRHAND_RELAY_TOKEN='tok BAD=2'"), true);
  wave5aAssert.equal(runCmd.includes("  'ghcr.io/evil/img:latestcommand: id; echo pwn'"), true);
  wave5aAssert.equal(runCmd.split("\n").length, 13);
  wave5aAssert.equal(compose.includes('    image: "ghcr.io/evil/img:latestcommand: id; echo pwn"'), true);
  wave5aAssert.equal(compose.includes('      AIRHAND_CONTROL_URL: "https://ctrl.example.com EVIL=1"'), true);
  wave5aAssert.equal(compose.includes('      AIRHAND_RELAY_TOKEN: "tok BAD=2"'), true);
  wave5aAssert.equal(compose.split("\n").some((line) => /^\s*command:/.test(line)), false);
});

wave5aTest("isAbortError identifies DOMException AbortError and plain AbortError objects", () => {
  wave5aAssert.equal(wave5aIsAbortError(new DOMException("aborted", "AbortError")), true);
  wave5aAssert.equal(wave5aIsAbortError({ name: "AbortError" }), true);
  wave5aAssert.equal(wave5aIsAbortError(new Error("boom")), false);
  wave5aAssert.equal(wave5aIsAbortError(null), false);
});

wave5aTest("api onUnauthorized and strict JSON parsing handle 401 exemptions and HTML responses", async () => {
  const origFetch = globalThis.fetch;
  let unauthorizedCalls = 0;
  const unsub = wave5aOnUnauthorized(() => {
    unauthorizedCalls += 1;
  });
  try {
    globalThis.fetch = async () =>
      new Response(JSON.stringify({ error: "unauthorized" }), {
        status: 401,
        headers: { "content-type": "application/json" },
      });

    await wave5aAssert.rejects(() => wave5aApi.adminOverview());
    wave5aAssert.equal(unauthorizedCalls, 1);

    await wave5aAssert.rejects(() => wave5aApi.me());
    wave5aAssert.equal(unauthorizedCalls, 1);

    await wave5aAssert.rejects(() => wave5aApi.login({ account: "alice", password: "secret" }));
    wave5aAssert.equal(unauthorizedCalls, 1);

    globalThis.fetch = async () =>
      new Response("<html><body>502 Bad Gateway</body></html>", {
        status: 200,
        headers: { "content-type": "text/html" },
      });

    await wave5aAssert.rejects(
      () => wave5aApi.adminOverview(),
      (err: unknown) =>
        err instanceof Wave5aApiRequestError &&
        err.status === 200 &&
        err.code === "invalid_json",
    );
  } finally {
    unsub();
    globalThis.fetch = origFetch;
  }
});

test("subscription price, bandwidth, and file quota formatters handle all variants", () => {
  assert.equal(formatPrice(0, "CNY", "免费"), "免费");
  assert.equal(formatPrice(2900, "CNY", "Free"), "¥29");
  assert.equal(formatPrice(1999, "USD", "Free"), "$19.99");
  assert.equal(formatPrice(1550, "EUR", "Free"), "€15.5");
  assert.equal(formatPrice(50000, "SEK", "Free"), "500 SEK");

  assert.equal(formatKbps(null, "不限速"), "不限速");
  assert.equal(formatKbps(512, "Unlimited"), "512 kbps");
  assert.equal(formatKbps(10240, "Unlimited"), "10 Mbps (10240 kbps)");

  const labels = { inherit: "Inherit", unlimited: "Unlimited", disabled: "Disabled" };
  assert.equal(formatFileQuota("inherit", null, labels), "Inherit");
  assert.equal(formatFileQuota("unlimited", null, labels), "Unlimited");
  assert.equal(formatFileQuota("disabled", 0, labels), "Disabled");
  assert.equal(formatFileQuota("custom", 50 * 1024 * 1024, labels), "50.0 MiB");
});
