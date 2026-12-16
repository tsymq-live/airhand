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

const plain = (v: unknown) => (v === undefined ? undefined : JSON.parse(JSON.stringify(v)));
const tick = () => new Promise((r) => setTimeout(r, 0));
const mkUser = (id = "u1", username = "alice", extra: Record<string, unknown> = {}) => ({
  id, username, displayName: username, email: "", role: "user", ...extra,
});
const mkAccountState = (over: Record<string, unknown> = {}) => ({
  server: "relay.example.com:4433",
  apiUrl: "https://relay.example.com:8443",
  resolvedApiUrl: "https://relay.example.com:8443",
  signedIn: true,
  user: mkUser("u1", "alice", { displayName: "Alice" }),
  hostBound: null,
  pendingTicket: false,
  ...over,
});

function accountHarness(opts: { signedIn?: boolean; devicesSaved?: boolean } = {}) {
  const calls: { method: string; args: unknown[] }[] = [];
  const lsMap = new Map<string, string>();
  let onChangedCb: ((s: any) => void) | null = null;
  let onDeviceStatusCb: ((u: any) => void) | null = null;
  let onServerMetaCb: ((m: any) => void) | null = null;
  const signedInInitial = opts.signedIn ?? true;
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
        prefs: { privacy: true, audio: false, updatedAt: 2000 },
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

  class FakeRemoteSession {
    kind = "desktop";
    id = "s-test";
    code: string;
    settings: any;
    saved: any;
    pairing: any;
    sid: number | null = 9;
    hostName: string;
    hostOs: string;
    hostKey: string | null;
    resumeToken: any;
    mouseMode: string;
    swapCtrlCommand: boolean;
    state = "live";
    prefs: any;
    onConnected: any = null;
    onPrefsChange: any = null;
    constructor(code: string, settings: any, saved: any, pairing: any) {
      this.code = code;
      this.settings = settings;
      this.saved = saved;
      this.pairing = pairing;
      this.hostName = saved?.name || `Host-${code}`;
      this.hostOs = saved?.os || "Windows 11";
      this.hostKey = saved?.hostKey ?? "cc".repeat(32);
      this.resumeToken = saved?.resume ?? [7, 8];
      this.mouseMode = saved?.prefs?.mouse ?? saved?.mouse ?? "auto";
      this.swapCtrlCommand = saved?.prefs?.swapCtrlCommand ?? saved?.swapCtrlCommand ?? false;
      this.prefs = { ...(saved?.prefs ?? {}), quality: settings };
      calls.push({ method: "newRemoteSession", args: [code, plain(settings), plain(saved)] });
    }
    async open() {}
    setVisible() {}
    setForeground() {}
    focus() {}
    dispose() { this.state = "closed"; }
    exportPrefs() { return { ...this.prefs }; }
    triggerPrefsChange(patch: any) {
      this.prefs = { ...this.prefs, ...patch };
      this.onPrefsChange?.(this);
    }
  }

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
    localStorage: {
      getItem: (k: string) => lsMap.get(k) ?? null,
      setItem: (k: string, v: string) => {
        lsMap.set(k, String(v));
      },
      removeItem: (k: string) => {
        lsMap.delete(k);
      },
    },
    useCallback: (fn: unknown) => fn,
    useSyncExternalStore: () => null,
    fmtCode: (c: string) => `${c.slice(0, 3)} ${c.slice(3)}`,
    ENHANCE_LEVELS: ["off", "low", "medium", "high"],
    SCROLL_STYLES: ["auto", "edge"],
    OS: "linux",
    matchedDecoderProfiles: () => ({}),
    supportedDecoders: async () => ["h264"],
    setKeyboardLockCodes: () => {},
    pageFullscreen: () => ({ setImmersive: async () => {}, relock: () => {} }),
    relockPopouts: () => {},
    RemoteSession: FakeRemoteSession,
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
          return mkAccountState({
            signedIn: signedInInitial,
            user: signedInInitial ? mkUser("u1", "alice", { displayName: "Alice" }) : null,
          });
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
        updateOwned: async (id: string, patch: any) => {
          calls.push({ method: "updateOwned", args: [id, plain(patch)] });
          const target = nextSnapshot.ownedDevices.find((d: any) => d.id === id);
          if (target && patch.prefs !== undefined) target.prefs = plain(patch.prefs);
          return plain(target ?? { id, ...patch });
        },
        updateSaved: async (id: string, patch: any) => {
          calls.push({ method: "updateSaved", args: [id, plain(patch)] });
          const target = nextSnapshot.savedDevices.find((d: any) => d.id === id);
          if (target && patch.prefs !== undefined) target.prefs = plain(patch.prefs);
          return plain(target ?? { id, ...patch });
        },
        upsertSaved: async (input: any) => {
          calls.push({ method: "upsertSaved", args: [plain(input)] });
          return { ...plain(input), id: "sav-new", groupId: input.groupId ?? null, createdAt: 2, updatedAt: 2 };
        },
        unbindOwned: async (id: string) => {
          calls.push({ method: "unbindOwned", args: [id] });
        },
        logout: async () => {
          calls.push({ method: "logout", args: [] });
          return mkAccountState({ apiUrl: null, signedIn: false, user: null });
        },
        loginPassword: async (username: string, password: string, lang?: string) => {
          calls.push({ method: "loginPassword", args: [username, password, lang] });
          if (username === "challenge-user") {
            return {
              requiresEmailVerification: true,
              challengeToken: "chal-1",
              maskedEmail: "c***@example.com",
              needsEmailBinding: false,
              expiresInSecs: 600,
              cooldownSecs: 60,
            };
          }
          return mkAccountState({ user: mkUser("u1", username) });
        },
        sendEmailCode: async (input: any) => {
          calls.push({ method: "sendEmailCode", args: [plain(input)] });
          return { ok: true, expiresInSecs: 600, cooldownSecs: 60 };
        },
        verifyLoginEmail: async (input: any) => {
          calls.push({ method: "verifyLoginEmail", args: [plain(input)] });
          return mkAccountState({
            user: mkUser("u1", "challenge-user", { displayName: "Challenge", email: "c@example.com", emailVerified: true }),
          });
        },
        confirmPasswordReset: async (input: any) => {
          calls.push({ method: "confirmPasswordReset", args: [plain(input)] });
        },
        registerPassword: async (input: any) => {
          calls.push({ method: "registerPassword", args: [plain(input)] });
          return mkAccountState({
            user: mkUser("u2", input.username, {
              displayName: input.displayName ?? input.username,
              email: input.email ?? "",
              emailVerified: Boolean(input.emailCode),
            }),
          });
        },
        completeSetup: async (input: any) => {
          calls.push({ method: "completeSetup", args: [plain(input)] });
          return mkAccountState({
            user: mkUser("u0", input.username, { displayName: input.displayName ?? input.username, role: "admin" }),
          });
        },
      },
    },
    toProblem: (e: unknown) => ({ kind: "failed", detail: String(e) }),
  };

  loadLib("device-prefs.ts", sandbox, [
    "sanitizeDevicePrefs",
    "hasDevicePrefs",
    "extractSavedDevicePrefs",
    "toStoredDesktopPrefs",
    "mergeDevicePrefs",
    "patchCloudPrefs",
    "loadLocalDevicePrefs",
    "saveLocalDevicePrefs",
    "deleteLocalDevicePrefs",
  ]);
  const devicesBox: any = {
    Intl,
    Math,
    Date,
    Number,
    String,
    Boolean,
    Array,
    Object,
    JSON,
  };
  loadLib("devices.ts", devicesBox, [
    "MAX_DEVICES",
    "sortDevices",
    "remember",
    "patchDevice",
    "renameDevice",
    "forgetDevice",
    "restoreDevice",
  ]);
  sandbox.devices = devicesBox;
  loadLib("store.ts", sandbox, ["store", "emptyDraft"]);
  sandbox.store.setDevices([], opts.devicesSaved ?? false);
  loadLib("actions.ts", sandbox, [
    "initAccount",
    "loadCloudDevices",
    "openSession",
    "rememberSession",
    "rememberPrefs",
    "flushCloudPrefsSync",
    "forgetDevice",
    "quit",
    "isOwnedCode",
    "unbindOwnedDevice",
    "logoutAccount",
  ]);
  return {
    sandbox,
    calls,
    lsMap,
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

test("rememberSession 自动将外部设备同步到云端并保留现有分组与 prefs，跳过自有已绑定设备", async () => {
  const h = accountHarness();
  const stop = h.sandbox.initAccount();
  await tick();
  await tick();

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

test("登录状态下不同设备独立恢复并云端同步 prefs（自有设备走 updateOwned，外部设备走 updateSaved 且保留 note）", async () => {
  const h = accountHarness({ devicesSaved: true });
  const stop = h.sandbox.initAccount();
  await tick();
  await tick();

  const fallbackQuality = { fps: 30, bitrateKbps: 4000, maxShort: 1080, adaptive: true, codec: "h264" };

  await h.sandbox.openSession("111222", fallbackQuality);
  const ownedSession = h.sandbox.store.get().sessions.at(-1);
  assert.equal(ownedSession.saved.prefs.privacy, true);
  assert.equal(ownedSession.saved.prefs.audio, false);

  ownedSession.triggerPrefsChange({ privacy: false, scaleMode: "native", zoom: 1.5, updatedAt: 3000 });
  await h.sandbox.flushCloudPrefsSync("111222");
  const ownedUpdates = h.calls.filter((c) => c.method === "updateOwned");
  assert.equal(ownedUpdates.length, 1);
  assert.equal(ownedUpdates[0].args[0], "own-1");
  assert.equal(ownedUpdates[0].args[1].prefs.privacy, false);
  assert.equal(ownedUpdates[0].args[1].prefs.scaleMode, "native");
  assert.equal(h.calls.filter((c) => c.method === "upsertSaved").length, 0);

  h.sandbox.store.newTab();
  await h.sandbox.openSession("333444", fallbackQuality);
  const savedSession = h.sandbox.store.get().sessions.at(-1);
  savedSession.triggerPrefsChange({ privacy: true, avSync: true, updatedAt: 4000 });
  await h.sandbox.flushCloudPrefsSync("333444");
  const savedUpdates = h.calls.filter((c) => c.method === "updateSaved");
  assert.equal(savedUpdates.length, 1);
  assert.equal(savedUpdates[0].args[0], "sav-1");
  assert.equal(savedUpdates[0].args[1].prefs.note, "keep");
  assert.equal(savedUpdates[0].args[1].prefs.privacy, true);
  assert.equal(savedUpdates[0].args[1].prefs.avSync, true);

  assert.equal(h.sandbox.store.get().cloud.ownedDevices[0].prefs.privacy, false);
  stop();
});

test("未登录网页版通过 localStorage 为每台机器独立记忆配置并在重连时恢复", async () => {
  const h = accountHarness({ signedIn: false, devicesSaved: false });
  const stop = h.sandbox.initAccount();
  await tick();

  const fallbackQuality = { fps: 30, bitrateKbps: 4000, maxShort: 1080, adaptive: true, codec: "h264" };
  await h.sandbox.openSession("444555", fallbackQuality);
  const sA = h.sandbox.store.get().sessions.at(-1);
  sA.triggerPrefsChange({ privacy: true, audio: false, updatedAt: 1000 });

  h.sandbox.store.newTab();
  await h.sandbox.openSession("666777", fallbackQuality);
  const sB = h.sandbox.store.get().sessions.at(-1);
  sB.triggerPrefsChange({ privacy: false, scaleMode: "native", zoom: 2, updatedAt: 2000 });

  h.sandbox.store.remove(sA.id);
  h.sandbox.store.remove(sB.id);
  h.sandbox.store.setDevices([], false);
  h.calls.length = 0;

  await h.sandbox.openSession("444555", fallbackQuality);
  await h.sandbox.openSession("666777", fallbackQuality);
  const newCalls = h.calls.filter((c) => c.method === "newRemoteSession");
  assert.equal(newCalls[0].args[2].prefs.privacy, true);
  assert.equal(newCalls[0].args[2].prefs.audio, false);
  assert.equal(newCalls[1].args[2].prefs.privacy, false);
  assert.equal(newCalls[1].args[2].prefs.scaleMode, "native");
  assert.equal(newCalls[1].args[2].prefs.zoom, 2);
  stop();
});

test("WebConsole account 代理使用同源凭证与 X-Airhand-Web 头并透传 AccountError", async () => {
  const requests: { url: string; method: string; headers: Record<string, string>; body?: string; credentials?: string }[] = [];
  const sampleState = mkAccountState();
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
  assert.equal("bindHost" in backend.account, false);
  assert.equal("unbindHost" in backend.account, false);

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

  await backend.account.registerPassword({ username: "bob", password: "password123", inviteCode: "INV-1" });
  assert.equal(requests[3].method, "POST");
  assert.equal(requests[3].url, "https://web.example.com/sub/api/account/register");
  assert.deepEqual(JSON.parse(requests[3].body!), { username: "bob", password: "password123", inviteCode: "INV-1" });
  assert.equal(events.length, 2);

  await backend.account.completeSetup({ username: "admin", password: "password123", displayName: "Admin" });
  assert.equal(requests[4].method, "POST");
  assert.equal(requests[4].url, "https://web.example.com/sub/api/account/setup");
  assert.deepEqual(JSON.parse(requests[4].body!), { username: "admin", password: "password123", displayName: "Admin" });
  assert.equal(events.length, 3);

  nextError = { status: 401, body: { code: "unauthorized", message: "expired" } };
  await assert.rejects(() => backend.account.listDevices(), { code: "unauthorized", message: "expired" });
  off();
});

test("registerWithPassword 与 completeServerSetup 登录后自动关闭 authModal 并加载云端设备", async () => {
  const h = accountHarness({ signedIn: false });
  const stop = h.sandbox.initAccount();
  await tick();

  assert.equal(h.sandbox.store.get().authModal, null);
  h.sandbox.store.openAuth("register");
  assert.equal(h.sandbox.store.get().authModal, "register");

  h.calls.length = 0;
  await h.sandbox.registerWithPassword({ username: "bob", password: "password123", displayName: "Bob", inviteCode: "CODE1" });
  await tick();
  assert.equal(h.sandbox.store.get().account.signedIn, true);
  assert.equal(h.sandbox.store.get().account.user.username, "bob");
  assert.equal(h.sandbox.store.get().authModal, null);
  assert.ok(h.calls.some((c) => c.method === "listDevices"));

  await h.sandbox.logoutAccount();
  h.sandbox.store.openAuth("login");
  assert.equal(h.sandbox.store.get().authModal, "login");
  await h.sandbox.completeServerSetup({ username: "rootadmin", password: "password123", displayName: "Root" });
  await tick();
  assert.equal(h.sandbox.store.get().account.signedIn, true);
  assert.equal(h.sandbox.store.get().account.user.role, "admin");
  assert.equal(h.sandbox.store.get().authModal, null);

  stop();
});

test("邮箱验证码登录挑战、注册验证码与密码重置操作联动正确", async () => {
  const h = accountHarness({ signedIn: false });
  const stop = h.sandbox.initAccount();
  await tick();

  h.sandbox.store.openAuth("login");
  h.calls.length = 0;

  const chal = await h.sandbox.loginWithPassword("challenge-user", "password123", "zh");
  assert.equal(chal.requiresEmailVerification, true);
  assert.equal(h.sandbox.store.get().account.signedIn, false);
  assert.equal(h.sandbox.store.get().authModal, "login");
  assert.ok(!h.calls.some((c) => c.method === "listDevices"));

  await h.sandbox.verifyLoginEmail({ challengeToken: chal.challengeToken, code: "123456" });
  await tick();
  assert.equal(h.sandbox.store.get().account.signedIn, true);
  assert.equal(h.sandbox.store.get().account.user.emailVerified, true);
  assert.equal(h.sandbox.store.get().authModal, null);
  assert.ok(h.calls.some((c) => c.method === "listDevices"));

  const sent = await h.sandbox.sendEmailCode({ purpose: "reset_password", email: "c@example.com", lang: "en" });
  assert.equal(sent.ok, true);
  await h.sandbox.confirmPasswordReset({ email: "c@example.com", code: "654321", newPassword: "newpassword123" });
  assert.ok(h.calls.some((c) => c.method === "confirmPasswordReset"));

  await h.sandbox.logoutAccount();
  await h.sandbox.registerWithPassword({
    username: "carol",
    password: "password123",
    email: "carol@example.com",
    emailCode: "222333",
  });
  await tick();
  assert.equal(h.sandbox.store.get().account.user.email, "carol@example.com");
  assert.equal(h.sandbox.store.get().account.user.emailVerified, true);

  stop();
});

test("登录/注册/验证/初始化自动返回 hostBound，退出登录清空 hostBound，且不再导出手动绑定方法", async () => {
  const h = accountHarness({ signedIn: false });
  h.sandbox.api.account.loginPassword = async (username: string) => {
    h.calls.push({ method: "loginPassword", args: [username] });
    return mkAccountState({
      user: mkUser("u1", username),
      hostBound: { deviceId: "dev-auto-1", userId: "u1", username },
    });
  };
  h.sandbox.api.account.verifyLoginEmail = async () => {
    h.calls.push({ method: "verifyLoginEmail", args: [] });
    return mkAccountState({
      user: mkUser("u2", "verified"),
      hostBound: { deviceId: "dev-auto-2", userId: "u2", username: "verified" },
    });
  };
  h.sandbox.api.account.registerPassword = async (input: any) => {
    h.calls.push({ method: "registerPassword", args: [plain(input)] });
    return mkAccountState({
      user: mkUser("u3", input.username),
      hostBound: { deviceId: "dev-auto-3", userId: "u3", username: input.username },
    });
  };
  h.sandbox.api.account.completeSetup = async (input: any) => {
    h.calls.push({ method: "completeSetup", args: [plain(input)] });
    return mkAccountState({
      user: mkUser("u0", input.username, { role: "admin" }),
      hostBound: { deviceId: "dev-auto-0", userId: "u0", username: input.username },
    });
  };

  const stop = h.sandbox.initAccount();
  await tick();

  assert.equal("bindCurrentHost" in h.sandbox, false);
  assert.equal("unbindCurrentHost" in h.sandbox, false);
  const actionsSrc = fs.readFileSync(new URL("../src/lib/actions.ts", import.meta.url), "utf8");
  assert.doesNotMatch(actionsSrc, /\b(bindCurrentHost|unbindCurrentHost)\b/);

  await h.sandbox.loginWithPassword("alice", "password123");
  await tick();
  assert.deepEqual(plain(h.sandbox.store.get().account.hostBound), {
    deviceId: "dev-auto-1",
    userId: "u1",
    username: "alice",
  });

  await h.sandbox.logoutAccount();
  assert.equal(h.sandbox.store.get().account.signedIn, false);
  assert.equal(h.sandbox.store.get().account.hostBound, null);

  await h.sandbox.verifyLoginEmail({ challengeToken: "chal-2", code: "123456" });
  await tick();
  assert.equal(h.sandbox.store.get().account.hostBound.deviceId, "dev-auto-2");

  await h.sandbox.logoutAccount();
  assert.equal(h.sandbox.store.get().account.hostBound, null);

  await h.sandbox.registerWithPassword({ username: "bob", password: "password123" });
  await tick();
  assert.equal(h.sandbox.store.get().account.hostBound.deviceId, "dev-auto-3");

  await h.sandbox.logoutAccount();
  assert.equal(h.sandbox.store.get().account.hostBound, null);

  await h.sandbox.completeServerSetup({ username: "root", password: "password123" });
  await tick();
  assert.equal(h.sandbox.store.get().account.hostBound.deviceId, "dev-auto-0");

  stop();
});

test("退出登录或切换账号时丢弃过期的 loadCloudDevices 结果，不覆盖 store.cloud", async () => {
  const h = accountHarness({ signedIn: true });
  const stop = h.sandbox.initAccount();
  await tick();

  let resolveOld!: (v: any) => void;
  let callIdx = 0;
  h.sandbox.api.account.listDevices = () => {
    callIdx++;
    if (callIdx === 1) {
      return new Promise((res) => { resolveOld = res; });
    }
    return Promise.resolve({
      ownedDevices: [{
        id: "own-u2", userId: "u2", ownerUsername: "bob", groupId: null,
        code: 999888, hostname: "Bob-Box", os: "Linux", alias: "Bob",
        hostKey: "dd".repeat(32), prefs: {}, createdAt: 1, lastSeenAt: 1,
        online: true, activeSessions: 0, liveName: null, liveOs: null,
      }],
      savedDevices: [],
      groups: [],
    });
  };

  const stalePromise = h.sandbox.loadCloudDevices();
  await h.sandbox.logoutAccount();
  assert.equal(h.sandbox.store.get().cloud, null);

  resolveOld({ ownedDevices: [], savedDevices: [], groups: [{ id: "stale", name: "Stale", sortOrder: 0, createdAt: 1 }] });
  assert.equal(await stalePromise, null);
  assert.equal(h.sandbox.store.get().cloud, null);

  let resolveU1!: (v: any) => void;
  callIdx = 0;
  h.emitChanged(mkAccountState({ user: mkUser("u1", "alice") }));
  resolveU1 = resolveOld;
  h.emitChanged(mkAccountState({ user: mkUser("u2", "bob") }));
  await tick();
  assert.equal(h.sandbox.store.get().cloud.ownedDevices[0].id, "own-u2");

  resolveU1({ ownedDevices: [], savedDevices: [], groups: [{ id: "u1-stale", name: "U1", sortOrder: 0, createdAt: 1 }] });
  await tick();
  assert.equal(h.sandbox.store.get().cloud.ownedDevices[0].id, "own-u2");

  stop();
});

test("logoutAccount 与 forgetDevice 会取消尚未触发的云端偏好防抖同步", async () => {
  const h = accountHarness({ signedIn: true });
  const stop = h.sandbox.initAccount();
  await tick();
  h.calls.length = 0;

  const s1 = new h.sandbox.RemoteSession("555666", { codec: "h264", fps: 60, bitrateKbps: 8000, maxShort: 1080, adaptive: true }, null, null);
  h.sandbox.rememberPrefs(s1);
  await h.sandbox.logoutAccount();
  await new Promise((r) => setTimeout(r, 450));
  assert.equal(
    h.calls.some((c) => c.method === "upsertSaved" || c.method === "updateOwned" || c.method === "updateSaved"),
    false,
  );

  h.emitChanged(mkAccountState({ user: mkUser("u1", "alice") }));
  await tick();
  h.calls.length = 0;
  h.sandbox.rememberPrefs(s1);
  h.sandbox.forgetDevice("555666");
  await new Promise((r) => setTimeout(r, 450));
  assert.equal(
    h.calls.some((c) => c.method === "upsertSaved" || c.method === "updateOwned" || c.method === "updateSaved"),
    false,
  );

  stop();
});

test("quit 在关闭窗口前销毁所有活动会话", async () => {
  const h = accountHarness({ signedIn: false });
  const order: string[] = [];
  h.sandbox.api.frame = {
    destroy: async () => { order.push("destroy"); },
  };
  h.sandbox.store.add({
    id: "sess-1", code: "111111", kind: "desktop",
    setVisible() {}, setForeground() {},
    dispose() { order.push("dispose:1"); },
  });
  h.sandbox.store.add({
    id: "sess-2", code: "222222", kind: "terminal",
    setVisible() {}, setForeground() {},
    dispose() { order.push("dispose:2"); },
  });

  await h.sandbox.quit();
  assert.deepEqual(order, ["dispose:1", "dispose:2", "destroy"]);
});

test("refreshAccountState 拉取最新订阅摘要并更新 store", async () => {
  const h = accountHarness({ signedIn: true });
  const stop = h.sandbox.initAccount();
  await tick();

  h.sandbox.api.account.state = async (refresh?: boolean) => {
    h.calls.push({ method: "state", args: [refresh] });
    return mkAccountState({
      subscription: {
        planId: "vip",
        planName: "VIP",
        planBadge: "PRO",
        status: "active",
        expiresAt: null,
        adminExempt: false,
        maxOwnedDevices: 20,
        boundDevices: 2,
        maxRelayKbps: 20480,
        fileLimitBytes: null,
        maxConcurrentSessions: 5,
        activeSessions: 1,
      },
    });
  };

  h.calls.length = 0;
  const refreshed = await h.sandbox.refreshAccountState();
  assert.deepEqual(
    h.calls.filter((c) => c.method === "state"),
    [{ method: "state", args: [true] }],
  );
  assert.equal(refreshed.subscription.planName, "VIP");
  assert.equal(h.sandbox.store.get().account.subscription.boundDevices, 2);
  assert.equal(h.sandbox.store.get().account.subscription.maxConcurrentSessions, 5);
  stop();
});
