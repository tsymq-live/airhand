// 账号状态、实时设备上下线更新（applyDeviceStatus）、外部设备云端自动同步（跳过自有设备）测试。
import assert from "node:assert/strict";
import { test } from "node:test";
import fs from "node:fs";
import vm from "node:vm";
import { stripTypeScriptTypes } from "node:module";

function loadLib(file: string, sandbox: object, exports: string[]) {
  const source = fs
    .readFileSync(new URL(`../src/lib/${file}`, import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "")
    .replace(/^export \{[^}]+\} from "[^"]+";\r?\n/gm, "");
  const js =
    stripTypeScriptTypes(source)
      .replace(/\bexport\s+/g, "")
      .replace(/import\.meta\.env\.DEV/g, "false") +
    exports.map((e) => `\nglobalThis.${e} = ${e};`).join("");
  vm.runInNewContext(js, sandbox);
}

const plain = (v: unknown) => JSON.parse(JSON.stringify(v));
const tick = () => new Promise((r) => setTimeout(r, 0));

function accountHarness() {
  const calls: { method: string; args: unknown[] }[] = [];
  let onChangedCb: ((s: any) => void) | null = null;
  let onDeviceStatusCb: ((u: any) => void) | null = null;
  let onServerMetaCb: ((m: any) => void) | null = null;
  let nextSnapshot: any = {
    ownedDevices: [
      {
        id: "own-1",
        userId: "u1",
        ownerUsername: "alice",
        groupId: null,
        code: 111222,
        hostname: "My-Desktop",
        os: "Linux",
        alias: "Office Box",
        hostKey: "aa".repeat(32),
        prefs: {},
        createdAt: 1,
        lastSeenAt: 1,
        online: false,
        activeSessions: 0,
        liveName: null,
        liveOs: null,
      },
    ],
    savedDevices: [
      {
        id: "sav-1",
        groupId: "grp-1",
        code: 333444,
        alias: "Friend",
        hostName: "Friend-PC",
        hostOs: "Windows",
        hostKey: "bb".repeat(32),
        resumeToken: [1, 2],
        prefs: { note: "keep" },
        createdAt: 1,
        updatedAt: 1,
      },
    ],
    groups: [{ id: "grp-1", name: "Work", sortOrder: 0, createdAt: 1 }],
  };

  const sandbox: any = {
    console,
    JSON,
    Math,
    Number,
    String,
    Boolean,
    Array,
    Object,
    Set,
    Map,
    Date,
    Promise,
    Error,
    setTimeout,
    clearTimeout,
    useCallback: (fn: unknown) => fn,
    useSyncExternalStore: () => null,
    fmtCode: (c: string) => `${c.slice(0, 3)} ${c.slice(3)}`,
    ENHANCE_LEVELS: ["off", "low", "medium", "high"],
    SCROLL_STYLES: ["auto", "edge"],
    DEFAULT_PRESET: "balanced",
    OS: "linux",
    devices: {
      MAX_DEVICES: 50,
      remember: (list: any[], seen: any, now: number) => [{ ...seen, alias: list[0]?.alias ?? null, lastUsed: now }],
      sortDevices: (list: any[]) => list,
      patchDevice: (list: any[]) => list,
      renameDevice: (list: any[]) => list,
      forgetDevice: (list: any[]) => list,
      restoreDevice: (list: any[]) => list,
    },
    api: {
      saveDevices: async () => {},
      onDeviceStatus: (cb: (u: any) => void) => {
        onDeviceStatusCb = cb;
        return () => {
          onDeviceStatusCb = null;
        };
      },
      onServerMeta: (cb: (m: any) => void) => {
        onServerMetaCb = cb;
        return () => {
          onServerMetaCb = null;
        };
      },
      account: {
        state: async (refresh?: boolean) => {
          calls.push({ method: "state", args: [refresh] });
          return {
            server: "relay.example.com:4433",
            apiUrl: "https://relay.example.com:8443",
            resolvedApiUrl: "https://relay.example.com:8443",
            signedIn: true,
            user: { id: "u1", username: "alice", displayName: "Alice", email: "", role: "user" },
            hostBound: null,
            pendingTicket: false,
          };
        },
        onChanged: (cb: (s: any) => void) => {
          onChangedCb = cb;
          return () => {
            onChangedCb = null;
          };
        },
        listDevices: async () => {
          calls.push({ method: "listDevices", args: [] });
          return plain(nextSnapshot);
        },
        upsertSaved: async (input: any) => {
          calls.push({ method: "upsertSaved", args: [input] });
          return { ...input, id: "sav-new", groupId: input.groupId ?? null, createdAt: 2, updatedAt: 2 };
        },
        unbindOwned: async (id: string) => {
          calls.push({ method: "unbindOwned", args: [id] });
        },
        logout: async () => {
          calls.push({ method: "logout", args: [] });
          return {
            server: "relay.example.com:4433",
            apiUrl: null,
            resolvedApiUrl: "https://relay.example.com:8443",
            signedIn: false,
            user: null,
            hostBound: null,
            pendingTicket: false,
          };
        },
      },
    },
    toProblem: (e: unknown) => ({ kind: "failed", detail: String(e) }),
  };

  loadLib("store.ts", sandbox, ["store", "emptyDraft"]);
  loadLib("actions.ts", sandbox, [
    "initAccount",
    "loadCloudDevices",
    "rememberSession",
    "isOwnedCode",
    "unbindOwnedDevice",
    "logoutAccount",
  ]);
  return {
    sandbox,
    calls,
    emitStatus: (u: any) => onDeviceStatusCb?.(u),
    emitChanged: (s: any) => onChangedCb?.(s),
    emitMeta: (m: any) => onServerMetaCb?.(m),
    setSnapshot: (s: any) => {
      nextSnapshot = s;
    },
  };
}

test("applyDeviceStatus 实时更新绑定设备的在线状态、活跃控制码与主机名，并在退出登录后清空云端快照", async () => {
  const h = accountHarness();
  const stop = h.sandbox.initAccount();
  await tick();
  await tick();

  let owned = h.sandbox.store.get().cloud.ownedDevices[0];
  assert.equal(owned.online, false);
  assert.equal(owned.code, 111222);

  h.emitStatus({
    deviceId: "own-1",
    code: 889900,
    online: true,
    name: "My-Desktop-Live",
    os: "Ubuntu 24.04",
  });
  owned = h.sandbox.store.get().cloud.ownedDevices[0];
  assert.equal(owned.online, true);
  assert.equal(owned.code, 889900);
  assert.equal(owned.liveName, "My-Desktop-Live");
  assert.equal(owned.liveOs, "Ubuntu 24.04");

  h.emitStatus({
    deviceId: "own-1",
    code: 0,
    online: false,
    name: "My-Desktop-Live",
    os: "Ubuntu 24.04",
  });
  owned = h.sandbox.store.get().cloud.ownedDevices[0];
  assert.equal(owned.online, false);
  assert.equal(owned.code, 889900);
  assert.equal(owned.liveName, null);
  assert.equal(owned.liveOs, null);

  await h.sandbox.logoutAccount();
  assert.equal(h.sandbox.store.get().account.signedIn, false);
  assert.equal(h.sandbox.store.get().cloud, null);
  stop();
});

test("rememberSession 自动将外部设备同步到云端并保留现有分组，跳过自有已绑定设备", async () => {
  const h = accountHarness();
  const stop = h.sandbox.initAccount();
  await tick();
  await tick();

  // 自有设备（online 时的新 code 为 111222）：不应触发 upsertSaved
  assert.equal(h.sandbox.isOwnedCode(h.sandbox.store.get().cloud, "111222"), true);
  h.sandbox.rememberSession({
    code: "111222",
    hostName: "My-Desktop",
    hostOs: "Linux",
    resumeToken: [9, 8],
    settings: { fps: 60 },
    hostKey: "aa".repeat(32),
    mouseMode: "relative",
    swapCtrlCommand: false,
  });
  await tick();
  assert.equal(
    h.calls.filter((c) => c.method === "upsertSaved").length,
    0,
    "自有已绑定设备不应重复写入收藏外部设备",
  );

  // 已收藏过的外部设备 333444（在 grp-1 分组里）：重连时必须保留 groupId 与 prefs
  assert.equal(h.sandbox.isOwnedCode(h.sandbox.store.get().cloud, "333444"), false);
  h.sandbox.rememberSession({
    code: "333444",
    hostName: "Friend-PC",
    hostOs: "Windows",
    resumeToken: [3, 4],
    settings: { fps: 30 },
    hostKey: "bb".repeat(32),
    mouseMode: "relative",
    swapCtrlCommand: false,
  });
  await tick();
  const upserts = h.calls.filter((c) => c.method === "upsertSaved");
  assert.equal(upserts.length, 1);
  assert.deepEqual(plain(upserts[0].args[0]), {
    groupId: "grp-1",
    code: 333444,
    alias: "",
    hostName: "Friend-PC",
    hostOs: "Windows",
    hostKey: "bb".repeat(32),
    resumeToken: [3, 4],
    prefs: { note: "keep" },
  });
  stop();
});

test("WebConsole account 代理使用同源凭证与 X-Airhand-Web 头并透传 AccountError", async () => {
  const requests: { url: string; method: string; headers: Record<string, string>; body?: string; credentials?: string }[] = [];
  const sampleState = {
    server: "relay.example.com:4433",
    apiUrl: "https://relay.example.com:8443",
    resolvedApiUrl: "https://relay.example.com:8443",
    signedIn: true,
    user: { id: "u1", username: "alice", displayName: "Alice", email: "", role: "user" },
    hostBound: null,
    pendingTicket: false,
  };
  let nextError: { status: number; body: object } | null = null;
  const webSandbox: any = {
    console,
    JSON,
    URL,
    Promise,
    Error,
    setInterval: () => 0,
    setTimeout,
    clearTimeout,
    document: { hasFocus: () => false },
    window: { addEventListener: () => {}, open: () => null },
    location: { href: "https://web.example.com/sub/" },
    getLang: () => "zh",
    ConsoleLink: class {
      constructor() {}
    },
    fetch: async (url: string, init: RequestInit) => {
      requests.push({
        url,
        method: init.method ?? "GET",
        headers: (init.headers as Record<string, string>) ?? {},
        body: typeof init.body === "string" ? init.body : undefined,
        credentials: init.credentials,
      });
      if (nextError) {
        const err = nextError;
        nextError = null;
        return {
          ok: false,
          status: err.status,
          text: async () => JSON.stringify(err.body),
        };
      }
      return {
        ok: true,
        status: 200,
        text: async () =>
          JSON.stringify(
            url.endsWith("devices")
              ? { ownedDevices: [], savedDevices: [], groups: [] }
              : sampleState,
          ),
      };
    },
  };
  loadLib("backend/web.ts", webSandbox, ["webBackend"]);
  const backend = webSandbox.webBackend();
  assert.equal(backend.account.bindHost, undefined);
  assert.equal(backend.account.unbindHost, undefined);

  const st = await backend.account.state(true);
  assert.equal(st.signedIn, true);
  assert.equal(requests[0].url, "https://web.example.com/sub/api/account/state?refresh=1");
  assert.equal(requests[0].credentials, "same-origin");
  assert.equal(requests[0].headers["X-Airhand-Web"], "1");

  const events: any[] = [];
  const off = backend.account.onChanged((s: any) => events.push(s));
  await backend.account.loginPassword("alice", "pw");
  assert.equal(requests[1].method, "POST");
  assert.equal(requests[1].url, "https://web.example.com/sub/api/account/login");
  assert.deepEqual(JSON.parse(requests[1].body!), { username: "alice", password: "pw" });
  assert.equal(events.length, 1);

  await backend.account.listDevices();
  assert.equal(requests[2].url, "https://web.example.com/sub/api/account/devices");

  nextError = { status: 401, body: { code: "unauthorized", message: "expired" } };
  await assert.rejects(() => backend.account.listDevices(), { code: "unauthorized", message: "expired" });
  off();
});
