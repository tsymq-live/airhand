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
  formatTimestamp,
  formatUptime,
  parseMiBInput,
} from "../src/lib/format.ts";
import { apiErrorMessage } from "../src/lib/i18n.ts";
import {
  defaultLandingPath,
  getTicketParam,
  isAdminPath,
  normalizePath,
  parseLocation,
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
    "https://relay.example.com/register?invite=INV-123"
  );
  assert.equal(
    buildOAuthCallbackUrl(
      "https://api.example.com:8443/",
      "http://localhost:5173",
      "github"
    ),
    "https://api.example.com:8443/api/auth/oauth/github/callback"
  );
  assert.equal(
    buildOAuthCallbackUrl(null, "https://fallback.example.com/", "google"),
    "https://fallback.example.com/api/auth/oauth/google/callback"
  );
});

test("router helpers normalize paths and detect admin/ticket routes", () => {
  assert.equal(normalizePath("/"), "/");
  assert.equal(normalizePath("/admin///"), "/admin");

  const loc = parseLocation("/login/", "?ticket=tk-99&redirect=%2Fadmin");
  assert.equal(loc.path, "/login");
  assert.equal(getTicketParam(loc.params), "tk-99");
  assert.equal(getTicketParam(new URLSearchParams("ticketId=tk-22")), "tk-22");
  assert.equal(getTicketParam(new URLSearchParams("")), null);

  assert.equal(isAdminPath("/admin"), true);
  assert.equal(isAdminPath("/admin/users"), true);
  assert.equal(isAdminPath("/account/devices"), false);

  assert.equal(defaultLandingPath("admin"), "/admin");
  assert.equal(defaultLandingPath("user"), "/account/devices");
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
    controlUrl: "https://ctrl.example.com:8443",
    controlCertFp: "aabbcc",
    nodeToken: "ahn_secret",
    publicAddr: "hk.example.com:4433",
    region: "ap-east",
  });
  assert.ok(runCmd.includes("--name hk-edge-01"));
  assert.ok(runCmd.includes("-p 4433:4433/udp"));
  assert.ok(runCmd.includes("AIRHAND_MODE=relay"));
  assert.ok(runCmd.includes("AIRHAND_CONTROL_URL='https://ctrl.example.com:8443'"));
  assert.ok(runCmd.includes("AIRHAND_CONTROL_FP='aabbcc'"));
  assert.ok(runCmd.includes("AIRHAND_RELAY_TOKEN='ahn_secret'"));
  assert.ok(runCmd.includes("AIRHAND_RELAY_PUBLIC_ADDR='hk.example.com:4433'"));
  assert.ok(runCmd.includes("AIRHAND_RELAY_REGION='ap-east'"));

  const compose = buildRelayDockerCompose({
    name: "US West",
    controlUrl: "https://ctrl.example.com:8443",
    nodeToken: "ahn_secret2",
  });
  assert.ok(compose.includes("us-west:"));
  assert.ok(compose.includes("AIRHAND_MODE: relay"));
  assert.ok(compose.includes('AIRHAND_RELAY_TOKEN: "ahn_secret2"'));
  assert.ok(!compose.includes("AIRHAND_CONTROL_FP"));
});
