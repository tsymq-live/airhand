import assert from "node:assert/strict";
import fs from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import vm from "node:vm";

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

const tick = () => new Promise((r) => setTimeout(r, 0));

function mkSnapshot(
  hostOver: Record<string, unknown> = {},
  securityOver: Record<string, unknown> = {},
  gamepadOver: Record<string, unknown> = {},
) {
  return {
    display: { enhance: "off", localCursor: true, systemCursor: false, scrollStyle: "auto" },
    keyboard: {},
    gamepad: { rumbleEnabled: true, rumbleIntensity: 100, deadzone: 0, ...gamepadOver },
    security: {
      allowRemoteControl: true,
      pairingRefresh: "never",
      allowClipboardSync: true,
      dndEnabled: false,
      dndStart: "23:00",
      dndEnd: "07:00",
      dndActive: false,
      appLockEnabled: false,
      autoLockMinutes: 0,
      appLockOnOpen: false,
      hasLockPassword: false,
      lockOnEnd: false,
      remoteTerminal: true,
      privacyMode: false,
      privacyOnStart: false,
      pairingUpdatedAt: 0,
      ...securityOver,
    },
    proxy: {
      mode: "none",
      host: "",
      port: 0,
      username: "",
      hasPassword: false,
      noProxy: "",
      smartTunRouting: true,
    },
    host: {
      code: null,
      hostKey: null,
      pairing: null,
      pairingLocked: false,
      paired: 0,
      activeControllers: 0,
      controllers: [],
      serviceMode: false,
      serviceConnected: null,
      serviceRunning: null,
      serviceElsewhere: null,
      server: null,
      autostart: null,
      preventSleep: null,
      pauseAwdl: null,
      supportsPrivacyMode: false,
      permissions: null,
      windowsToGo: false,
      canUninstall: false,
      drivers: null,
      ...hostOver,
    },
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function settingsHarness() {
  const lsMap = new Map<string, string>();
  const hostActionCalls: { action: string; value?: boolean }[] = [];
  const gamepadCalls: any[] = [];
  const displayCalls: any[] = [];
  const setGamepadSynced: any[] = [];
  let onChangedCb: ((s: any) => void) | null = null;
  let getImpl: () => Promise<any> = async () => mkSnapshot({ code: 123456, pairing: "654321" });
  let hostActionImpl: (action: string, value?: boolean) => Promise<any> = async (action) =>
    mkSnapshot({
      code: action === "newCode" ? 234567 : 123456,
      pairing: action === "newPairingCode" ? "998877" : "654321",
    });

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
    OS: "windows",
    matchedDecoderProfiles: () => ({}),
    supportedDecoders: async () => ["h264"],
    setKeyboardLockCodes: () => {},
    pageFullscreen: () => ({ setImmersive: async () => {}, relock: () => {} }),
    relockPopouts: () => {},
    sessionHotkeys: {},
    devices: {},
    gamepads: {
      setSettings: (g: any) => {
        setGamepadSynced.push(g);
      },
    },
    api: {
      kind: "desktop",
      settings: {
        get: () => getImpl(),
        onChanged: (cb: (s: any) => void) => {
          onChangedCb = cb;
          return () => {
            onChangedCb = null;
          };
        },
        setDisplay: async (d: any) => {
          displayCalls.push(d);
          return d;
        },
        setGamepad: (g: any) => {
          gamepadCalls.push(g);
          return setGamepadImpl(g);
        },
        setSecurity: (patch: any) => setSecurityImpl(patch),
        setLockPassword: (cur: string | null, next: string | null) => setLockPasswordImpl(cur, next),
        hostAction: (action: string, value?: boolean) => {
          hostActionCalls.push({ action, value });
          return hostActionImpl(action, value);
        },
      },
    },
    toProblem: (e: unknown) => ({ kind: "failed", detail: String(e) }),
  };

  let setGamepadImpl: (g: any) => Promise<any> = async (g) => ({ ...g });
  let setSecurityImpl: (patch: any) => Promise<any> = async (patch) => mkSnapshot({}, patch).security;
  let setLockPasswordImpl: (cur: string | null, next: string | null) => Promise<any> = async (_cur, next) =>
    mkSnapshot({}, {
      hasLockPassword: next !== null,
      appLockEnabled: next !== null,
    }).security;

  loadLib("store.ts", sandbox, ["store", "emptyDraft", "isDesktop"]);
  loadLib("actions.ts", sandbox, [
    "initSettings",
    "refreshSettings",
    "runHostSettingsAction",
    "lockApp",
    "saveGamepadSettings",
    "saveSecuritySettings",
    "setAppLockPassword",
  ]);

  return {
    sandbox,
    lsMap,
    hostActionCalls,
    gamepadCalls,
    displayCalls,
    setGamepadSynced,
    emitChanged: (snap: any) => onChangedCb?.(snap),
    setGetImpl: (fn: () => Promise<any>) => {
      getImpl = fn;
    },
    setHostActionImpl: (fn: (action: string, value?: boolean) => Promise<any>) => {
      hostActionImpl = fn;
    },
    setSetGamepadImpl: (fn: (g: any) => Promise<any>) => {
      setGamepadImpl = fn;
    },
    setSecurityImpl: (fn: (patch: any) => Promise<any>) => {
      setSecurityImpl = fn;
    },
    setLockPasswordImpl: (fn: (cur: string | null, next: string | null) => Promise<any>) => {
      setLockPasswordImpl = fn;
    },
  };
}

test("initSettings 加载并同步本机控制码与配对码", async () => {
  const h = settingsHarness();
  const unlisten = h.sandbox.initSettings();
  await tick();

  assert.equal(h.sandbox.store.get().settings.host.code, 123456);
  assert.equal(h.sandbox.store.get().settings.host.pairing, "654321");

  h.emitChanged(mkSnapshot({ code: 778899, pairing: "112233" }));
  assert.equal(h.sandbox.store.get().settings.host.code, 778899);
  assert.equal(h.sandbox.store.get().settings.host.pairing, "112233");

  unlisten();
});

test("initSettings 中较晚返回的初始 get() 不会覆盖已收到的 settings-changed 控制码", async () => {
  const h = settingsHarness();
  const initialGet = deferred<any>();
  h.setGetImpl(() => initialGet.promise);

  const unlisten = h.sandbox.initSettings();
  h.emitChanged(mkSnapshot({ code: 654321, pairing: "246810" }));
  assert.equal(h.sandbox.store.get().settings.host.code, 654321);

  initialGet.resolve(mkSnapshot({ code: null, pairing: null }));
  await tick();

  assert.equal(h.sandbox.store.get().settings.host.code, 654321);
  assert.equal(h.sandbox.store.get().settings.host.pairing, "246810");

  unlisten();
});

test("refreshSettings 获取最新控制码并在并发 settings-changed 时避免被旧结果覆盖", async () => {
  const h = settingsHarness();
  h.setGetImpl(async () => mkSnapshot({ code: null, pairing: null }));

  const unlisten = h.sandbox.initSettings();
  await tick();
  assert.equal(h.sandbox.store.get().settings.host.code, null);

  h.setGetImpl(async () => mkSnapshot({ code: 345678, pairing: "135790" }));
  const refreshed = await h.sandbox.refreshSettings();
  assert.equal(refreshed.host.code, 345678);
  assert.equal(h.sandbox.store.get().settings.host.code, 345678);
  assert.equal(h.sandbox.store.get().settings.host.pairing, "135790");

  const staleRefresh = deferred<any>();
  h.setGetImpl(() => staleRefresh.promise);
  const refreshPromise = h.sandbox.refreshSettings();
  h.emitChanged(mkSnapshot({ code: 888999, pairing: "000111" }));
  staleRefresh.resolve(mkSnapshot({ code: 111222, pairing: "222333" }));
  await refreshPromise;

  assert.equal(h.sandbox.store.get().settings.host.code, 888999);
  assert.equal(h.sandbox.store.get().settings.host.pairing, "000111");

  unlisten();
});

test("runHostSettingsAction 调用 hostAction 更换控制码与配对码并更新 store", async () => {
  const h = settingsHarness();
  const unlisten = h.sandbox.initSettings();
  await tick();

  const afterCode = await h.sandbox.runHostSettingsAction("newCode");
  assert.equal(afterCode.host.code, 234567);
  assert.equal(h.sandbox.store.get().settings.host.code, 234567);

  const afterPairing = await h.sandbox.runHostSettingsAction("newPairingCode");
  assert.equal(afterPairing.host.pairing, "998877");
  assert.equal(h.sandbox.store.get().settings.host.pairing, "998877");

  assert.deepEqual(h.hostActionCalls, [
    { action: "newCode", value: undefined },
    { action: "newPairingCode", value: undefined },
  ]);

  unlisten();
});

test("HostRuntimeView 同步 hostKey、Windows 服务状态，并支持 startService 动作", async () => {
  const h = settingsHarness();
  h.setGetImpl(async () =>
    mkSnapshot({
      code: null,
      hostKey: "deadbeef",
      serviceMode: true,
      serviceConnected: false,
      serviceRunning: false,
      serviceElsewhere: false,
      server: { state: "connecting" },
    }),
  );
  h.setHostActionImpl(async () =>
    mkSnapshot({
      code: 456789,
      hostKey: "deadbeef",
      serviceMode: true,
      serviceConnected: true,
      serviceRunning: true,
      serviceElsewhere: false,
      server: { state: "connected" },
    }),
  );

  const unlisten = h.sandbox.initSettings();
  await tick();

  const initialHost = h.sandbox.store.get().settings.host;
  assert.equal(initialHost.hostKey, "deadbeef");
  assert.equal(initialHost.serviceMode, true);
  assert.equal(initialHost.serviceConnected, false);
  assert.equal(initialHost.serviceRunning, false);
  assert.equal(initialHost.serviceElsewhere, false);
  assert.deepEqual(initialHost.server, { state: "connecting" });

  const afterStart = await h.sandbox.runHostSettingsAction("startService");
  assert.equal(afterStart.host.serviceConnected, true);
  assert.equal(afterStart.host.serviceRunning, true);
  assert.equal(afterStart.host.code, 456789);
  assert.deepEqual(h.hostActionCalls, [{ action: "startService", value: undefined }]);

  unlisten();
});

test("HostRuntimeView.drivers 同步健康与异常状态，并支持 refreshDrivers 动作", async () => {
  const healthyDrivers = {
    virtualDisplay: {
      name: "MttVDD",
      installState: "installed",
      runState: "standby",
      version: "1.0.0",
      detail: "Virtual Display",
      errorCode: null,
      error: null,
      needsReboot: false,
      activeCount: 0,
    },
    usbip: {
      name: "usbip-win2",
      installState: "installed",
      runState: "running",
      version: "0.9.5",
      detail: "USB/IP UDE",
      errorCode: null,
      error: null,
      needsReboot: false,
      activeCount: 1,
    },
  };
  const erroredDrivers = {
    virtualDisplay: {
      name: "MttVDD",
      installState: "notInstalled",
      runState: "error",
      version: null,
      detail: null,
      errorCode: "deviceMissing",
      error: "Virtual display device node missing",
      needsReboot: true,
      activeCount: 0,
    },
    usbip: {
      name: "usbip-win2",
      installState: "installed",
      runState: "error",
      version: "0.9.5",
      detail: "USB/IP UDE",
      errorCode: "CM_PROB_FAILED_START (Code 10)",
      error: "Device cannot start",
      needsReboot: false,
      activeCount: 0,
    },
  };

  const h = settingsHarness();
  h.setGetImpl(async () => mkSnapshot({ drivers: healthyDrivers }));
  h.setHostActionImpl(async () => mkSnapshot({ drivers: erroredDrivers }));

  const unlisten = h.sandbox.initSettings();
  await tick();

  assert.deepEqual(h.sandbox.store.get().settings.host.drivers, healthyDrivers);

  const afterRefresh = await h.sandbox.runHostSettingsAction("refreshDrivers");
  assert.deepEqual(afterRefresh.host.drivers, erroredDrivers);
  assert.deepEqual(h.sandbox.store.get().settings.host.drivers, erroredDrivers);
  assert.deepEqual(h.hostActionCalls, [{ action: "refreshDrivers", value: undefined }]);

  unlisten();
});

test("HostRuntimeView 同步控制端明细、权限与环境标记，以及 openAssist / Confirm 状态", async () => {
  const controllers = [
    { id: 1, name: "Workstation", ip: "192.168.1.20", safety: "AB12", terminal: false },
    { id: 2, name: "", ip: "10.0.0.8", safety: null, terminal: true },
  ];
  const h = settingsHarness();
  h.setGetImpl(async () =>
    mkSnapshot({
      activeControllers: 2,
      controllers,
      permissions: { screen: true, input: false },
      windowsToGo: true,
      canUninstall: true,
    }),
  );

  const unlisten = h.sandbox.initSettings();
  await tick();

  let host = h.sandbox.store.get().settings.host;
  assert.equal(host.activeControllers, 2);
  assert.deepEqual(host.controllers, controllers);
  assert.deepEqual(host.permissions, { screen: true, input: false });
  assert.equal(host.windowsToGo, true);
  assert.equal(host.canUninstall, true);

  h.emitChanged(
    mkSnapshot({
      activeControllers: 0,
      controllers: [],
      permissions: null,
      windowsToGo: false,
      canUninstall: false,
    }),
  );
  host = h.sandbox.store.get().settings.host;
  assert.equal(host.activeControllers, 0);
  assert.deepEqual(host.controllers, []);
  assert.equal(host.permissions, null);
  assert.equal(host.windowsToGo, false);
  assert.equal(host.canUninstall, false);

  h.sandbox.store.setView("grid");
  h.sandbox.store.setImmersive(true);
  h.sandbox.store.closeDraft();
  h.sandbox.store.openAssist();
  assert.equal(h.sandbox.store.get().view, "new");
  assert.equal(h.sandbox.store.get().homeTab, "assist");
  assert.equal(h.sandbox.store.get().immersive, false);
  assert.ok(h.sandbox.store.get().draft);

  h.sandbox.store.setConfirm({ kind: "close", sessions: 2 });
  assert.deepEqual(h.sandbox.store.get().confirm, { kind: "close", sessions: 2 });
  h.sandbox.store.setConfirm({ kind: "newCode" });
  assert.deepEqual(h.sandbox.store.get().confirm, { kind: "newCode" });
  h.sandbox.store.setConfirm({ kind: "forgetPaired", n: 3 });
  assert.deepEqual(h.sandbox.store.get().confirm, { kind: "forgetPaired", n: 3 });
  h.sandbox.store.setConfirm(null);
  assert.equal(h.sandbox.store.get().confirm, null);

  unlisten();
});

function connectCancelHarness() {
  const lsMap = new Map<string, string>();
  const createdSessions: any[] = [];
  let listDevicesImpl: () => Promise<any> = async () => ({ ownedDevices: [], savedDevices: [], groups: [] });
  let nextOpenImpl: () => Promise<void> = async () => {};

  class FakeRemoteSession {
    kind = "desktop";
    id = `s-${createdSessions.length + 1}`;
    code: string;
    settings: any;
    saved: any;
    pairing: any;
    sid: number | null = 1;
    hostName = "Remote-Host";
    hostOs = "Windows";
    hostKey: string | null = null;
    resumeToken: any = null;
    mouseMode = "auto";
    swapCtrlCommand = false;
    state = "connecting";
    disposed = false;
    disposeCount = 0;
    rawDisposeCount = 0;
    onConnected: any = null;
    onPrefsChange: any = null;
    private openFn: () => Promise<void>;

    constructor(code: string, settings: any, saved: any, pairing: any) {
      this.code = code;
      this.settings = settings;
      this.saved = saved;
      this.pairing = pairing;
      this.openFn = nextOpenImpl;
      createdSessions.push(this);
    }
    async open() {
      await this.openFn();
    }
    setVisible() {}
    setForeground() {}
    focus() {}
    dispose() {
      this.rawDisposeCount += 1;
      if (this.disposed) return;
      this.disposed = true;
      this.disposeCount += 1;
      this.state = "closed";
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
    sessionHotkeys: {},
    gamepads: { setSettings: () => {} },
    RemoteSession: FakeRemoteSession,
    api: {
      kind: "desktop",
      saveDevices: async () => {},
      account: {
        listDevices: () => listDevicesImpl(),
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
  loadLib("store.ts", sandbox, ["store", "emptyDraft", "isDesktop"]);
  sandbox.store.setDevices([], true);
  loadLib("actions.ts", sandbox, ["openSession", "cancelConnect"]);

  return {
    sandbox,
    createdSessions,
    setListDevicesImpl: (fn: () => Promise<any>) => {
      listDevicesImpl = fn;
    },
    setNextOpenImpl: (fn: () => Promise<void>) => {
      nextOpenImpl = fn;
    },
  };
}

test("cancelConnect 取消正在进行的连接（云端设备刷新阶段与 session.open 阶段）", async () => {
  const quality = { codec: "h264", fps: 60, maxLongSide: 1920, maxKbps: 8000 };

  // 1. pre-pending 阶段（refreshCloudDevicesIfStale 等待中）
  {
    const h = connectCancelHarness();
    const listGate = deferred<any>();
    h.setListDevicesImpl(() => listGate.promise);
    h.sandbox.store.setAccount({
      signedIn: true,
      server: "s",
      apiUrl: "https://s",
      user: { id: "u1", username: "alice", displayName: "Alice", role: "user" },
      hostBound: null,
    });

    const p1 = h.sandbox.openSession("123456", quality);
    assert.equal(h.sandbox.store.get().draft.busy, true);
    assert.equal(h.createdSessions.length, 0);

    h.sandbox.cancelConnect();
    assert.equal(h.sandbox.store.get().draft.busy, false);
    assert.equal(h.sandbox.store.get().draft.error, null);

    listGate.resolve({ ownedDevices: [], savedDevices: [], groups: [] });
    await p1;

    assert.equal(h.createdSessions.length, 0);
    assert.equal(h.sandbox.store.get().sessions.length, 0);
    assert.equal(h.sandbox.store.get().draft.busy, false);
    assert.equal(h.sandbox.store.get().draft.error, null);
  }

  // 2. post-pending 阶段（s.open() 挂起时取消，且后续 reject 不覆盖 error 且 dispose 幂等）
  {
    const h = connectCancelHarness();
    const openGate = deferred<void>();
    h.setNextOpenImpl(() => openGate.promise);

    const p2 = h.sandbox.openSession("234567", quality);
    await tick();
    assert.equal(h.createdSessions.length, 1);
    assert.equal(h.sandbox.store.get().draft.busy, true);

    h.sandbox.cancelConnect();
    assert.equal(h.createdSessions[0].disposeCount, 1);
    assert.equal(h.sandbox.store.get().draft.busy, false);
    assert.equal(h.sandbox.store.get().draft.error, null);

    openGate.reject(new Error("aborted after cancel"));
    await p2;

    assert.equal(h.createdSessions[0].disposeCount, 1);
    assert.equal(h.createdSessions[0].rawDisposeCount, 2);
    assert.equal(h.sandbox.store.get().sessions.length, 0);
    assert.equal(h.sandbox.store.get().draft.busy, false);
    assert.equal(h.sandbox.store.get().draft.error, null);
  }

  // 3. post-pending 阶段（s.open() 挂起时取消，且后续 resolve 不加入 sessions 且 dispose 幂等）
  {
    const h = connectCancelHarness();
    const openGate = deferred<void>();
    h.setNextOpenImpl(() => openGate.promise);

    const p3 = h.sandbox.openSession("345678", quality);
    await tick();
    assert.equal(h.createdSessions.length, 1);

    h.sandbox.cancelConnect();
    assert.equal(h.createdSessions[0].disposeCount, 1);

    openGate.resolve();
    await p3;

    assert.equal(h.createdSessions[0].disposeCount, 1);
    assert.equal(h.createdSessions[0].rawDisposeCount, 2);
    assert.equal(h.sandbox.store.get().sessions.length, 0);
    assert.equal(h.sandbox.store.get().draft.busy, false);
  }
});

test("软件锁屏：lockApp 与禁用/清除密码时 appLocked 状态一致性", async () => {
  const h = settingsHarness();
  h.setGetImpl(async () => mkSnapshot({}, { hasLockPassword: true, appLockEnabled: false }));
  const unlisten = h.sandbox.initSettings();
  await tick();

  // 1. 有密码但未启用时，lockApp() 不会锁屏
  h.sandbox.lockApp();
  assert.equal(h.sandbox.store.get().appLocked, false);

  // 2. 启用后，lockApp() 会锁屏
  h.setSecurityImpl(async (patch) => ({ ...mkSnapshot({}, patch).security, hasLockPassword: true }));
  await h.sandbox.saveSecuritySettings({
    allowRemoteControl: true,
    pairingRefresh: "never",
    allowClipboardSync: true,
    dndEnabled: false,
    dndStart: "23:00",
    dndEnd: "07:00",
    appLockEnabled: true,
    autoLockMinutes: 0,
    appLockOnOpen: false,
    lockOnEnd: false,
    remoteTerminal: true,
    privacyMode: false,
    privacyOnStart: false,
  });
  h.sandbox.lockApp();
  assert.equal(h.sandbox.store.get().appLocked, true);

  // 3. saveSecuritySettings 关闭 appLockEnabled 时会清理 appLocked
  await h.sandbox.saveSecuritySettings({
    allowRemoteControl: true,
    pairingRefresh: "never",
    allowClipboardSync: true,
    dndEnabled: false,
    dndStart: "23:00",
    dndEnd: "07:00",
    appLockEnabled: false,
    autoLockMinutes: 0,
    appLockOnOpen: false,
    lockOnEnd: false,
    remoteTerminal: true,
    privacyMode: false,
    privacyOnStart: false,
  });
  assert.equal(h.sandbox.store.get().appLocked, false);

  // 4. 首次设置密码自动启用后锁定，再清除密码会清理 appLocked
  await h.sandbox.setAppLockPassword(null, "1234");
  assert.equal(h.sandbox.store.get().settings.security.appLockEnabled, true);
  h.sandbox.lockApp();
  assert.equal(h.sandbox.store.get().appLocked, true);
  await h.sandbox.setAppLockPassword("1234", null);
  assert.equal(h.sandbox.store.get().settings.security.hasLockPassword, false);
  assert.equal(h.sandbox.store.get().appLocked, false);

  unlisten();
});

test("saveGamepadSettings、settings-changed 与 installUsbip hostAction 同步工作", async () => {
  const h = settingsHarness();
  h.setGetImpl(async () => mkSnapshot({}, {}, { rumbleEnabled: true, rumbleIntensity: 85, deadzone: 5 }));
  const unlisten = h.sandbox.initSettings();
  await tick();

  assert.deepEqual(h.setGamepadSynced.at(-1), { rumbleEnabled: true, rumbleIntensity: 85, deadzone: 5 });

  h.emitChanged(mkSnapshot({}, {}, { rumbleEnabled: false, rumbleIntensity: 40, deadzone: 12 }));
  assert.deepEqual(h.sandbox.store.get().settings.gamepad, { rumbleEnabled: false, rumbleIntensity: 40, deadzone: 12 });
  assert.deepEqual(h.setGamepadSynced.at(-1), { rumbleEnabled: false, rumbleIntensity: 40, deadzone: 12 });

  h.setSetGamepadImpl(async (g) => ({ ...g, rumbleIntensity: Math.min(100, g.rumbleIntensity) }));
  const saved = await h.sandbox.saveGamepadSettings({ rumbleEnabled: true, rumbleIntensity: 120, deadzone: 8 });
  assert.deepEqual(saved, { rumbleEnabled: true, rumbleIntensity: 100, deadzone: 8 });
  assert.deepEqual(h.gamepadCalls, [{ rumbleEnabled: true, rumbleIntensity: 120, deadzone: 8 }]);
  assert.deepEqual(h.sandbox.store.get().settings.gamepad, { rumbleEnabled: true, rumbleIntensity: 100, deadzone: 8 });
  assert.deepEqual(h.setGamepadSynced.at(-1), { rumbleEnabled: true, rumbleIntensity: 100, deadzone: 8 });

  h.setHostActionImpl(async (action) =>
    mkSnapshot({
      drivers: action === "installUsbip"
        ? {
            virtualDisplay: { name: "MttVDD", installState: "notInstalled", runState: "unavailable", needsReboot: false, activeCount: 0 },
            usbip: { name: "usbip-win2", installState: "installed", runState: "running", needsReboot: false, activeCount: 0 },
          }
        : null,
    }),
  );
  const afterInstall = await h.sandbox.runHostSettingsAction("installUsbip");
  assert.equal(afterInstall.host.drivers.usbip.installState, "installed");
  assert.equal(h.hostActionCalls.at(-1)?.action, "installUsbip");

  unlisten();
});

test("setSystemCursor 同步保存显示设置、持久化 localStorage 并刷新桌面会话光标", async () => {
  const h = settingsHarness();
  const unlisten = h.sandbox.initSettings();
  await tick();

  assert.equal(h.sandbox.store.get().systemCursor, false);

  let refreshed = 0;
  h.sandbox.store.add({
    id: "s1",
    code: "123456",
    kind: "desktop",
    refreshLayout() {},
    refreshCursor() { refreshed += 1; },
    setVisible() {},
    setForeground() {},
    serverConnected() {},
    hostOnline() {},
  });

  h.sandbox.store.setSystemCursor(true);
  assert.equal(h.sandbox.store.get().systemCursor, true);
  assert.equal(h.lsMap.get("airhand.systemCursor"), "1");
  assert.equal(refreshed, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(h.displayCalls.at(-1))), {
    enhance: "off",
    localCursor: true,
    systemCursor: true,
    softwareCursor: false,
    playRemoteSound: true,
    scrollStyle: "auto",
  });

  const changedSnap = mkSnapshot();
  changedSnap.display.systemCursor = false;
  h.emitChanged(changedSnap);
  assert.equal(h.sandbox.store.get().systemCursor, false);
  assert.equal(h.lsMap.get("airhand.systemCursor"), "0");
  assert.equal(refreshed, 2);

  unlisten();
});
