import assert from "node:assert/strict";
import fs from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import vm from "node:vm";

function loadLib(
  file: string,
  sandbox: object,
  exports: string[],
  transform: (src: string) => string = (s) => s,
) {
  const source = transform(
    fs
      .readFileSync(new URL(`../src/lib/${file}`, import.meta.url), "utf8")
      .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "")
      .replace(/^export \{[^}]+\} from "[^"]+";\r?\n/gm, ""),
  );
  const js =
    stripTypeScriptTypes(source)
      .replace(/\bexport\s+/g, "")
      .replace(/import\.meta\.env\.DEV/g, "false") +
    exports.map((e) => `\nglobalThis.${e} = ${e};`).join("");
  vm.runInNewContext(js, sandbox);
}

const tick = () => new Promise((r) => setTimeout(r, 0));

function mkSettingsSnap(overSecurity: Record<string, unknown> = {}) {
  return {
    display: { enhance: "off", localCursor: true, systemCursor: false, scrollStyle: "auto" },
    keyboard: {},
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
      ...overSecurity,
    },
    proxy: { mode: "none", host: "", port: 0, username: "", hasPassword: false, noProxy: "" },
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
    },
  };
}

function remoteWindowHarness(opts: { isRemoteWindow: boolean }) {
  const lsMap = new Map<string, string>();
  const remoteOpenCalls: unknown[] = [];
  const focusMainCalls: Array<string | undefined> = [];
  const fullscreenCalls: boolean[] = [];
  let destroyCalls = 0;
  let nextSeq = 1;
  const createdDesktops: any[] = [];
  const createdTerminals: any[] = [];
  let nextDesktopOpenImpl: (s: any) => Promise<void> = async (s) => {
    s.sid = 101;
    s.state = "live";
  };
  let nextTerminalOpenImpl: (s: any) => Promise<void> = async (s) => {
    s.sid = 202;
    s.state = "live";
  };
  let settingsSnap = mkSettingsSnap();

  class FakeRemoteSession {
    kind = "desktop" as const;
    id = `s${nextSeq++}`;
    code: string;
    settings: unknown;
    saved: unknown;
    pairing: string | null;
    state = "connecting";
    closedReason: unknown = null;
    sid: number | null = null;
    hostName = "RemotePC";
    hostOs = "Windows 11";
    hostKey: string | null = "hk-1";
    resumeToken = [1, 2, 3];
    mouseMode = "auto";
    swapCtrlCommand = false;
    unlockPin: string | null = null;
    viewOnly: boolean;
    disposed = false;
    openCalls = 0;
    reconnectCalls = 0;
    pairCalls: string[] = [];
    onConnected: ((s: any) => void) | null = null;
    onPrefsChange: ((s: any) => void) | null = null;

    constructor(code: string, settings: unknown, saved?: unknown, pairing?: string | null, extra?: { viewOnly?: boolean }) {
      this.code = code;
      this.settings = settings;
      this.saved = saved;
      this.pairing = pairing ?? null;
      this.viewOnly = Boolean(extra?.viewOnly);
      createdDesktops.push(this);
    }

    get isDisposed() {
      return this.disposed;
    }

    async open() {
      this.openCalls++;
      await nextDesktopOpenImpl(this);
    }

    failOpen(problem: unknown) {
      if (this.disposed) return;
      this.state = "closed";
      this.closedReason = problem;
    }

    reconnect() {
      this.reconnectCalls++;
    }

    pairWith(p: string) {
      this.pairCalls.push(p);
    }

    setUnlockPin(pin: string | null) {
      this.unlockPin = pin;
    }

    exportPrefs() {
      return { updatedAt: 100 };
    }

    setVisible() {}
    setForeground() {}
    serverConnected() {}
    hostOnline() {}
    dispose() {
      this.disposed = true;
      this.state = "closed";
    }
  }

  class FakeTerminalSession {
    kind = "terminal" as const;
    id = `t${nextSeq++}`;
    code: string;
    saved: unknown;
    pairing: string | null;
    state = "connecting";
    closedReason: unknown = null;
    sid: number | null = null;
    hostName = "TermHost";
    hostOs = "Linux";
    hostKey: string | null = "hk-term";
    resumeToken = [9];
    disposed = false;
    openCalls = 0;
    onConnected: ((s: any) => void) | null = null;

    constructor(code: string, saved?: unknown, pairing?: string | null) {
      this.code = code;
      this.saved = saved;
      this.pairing = pairing ?? null;
      createdTerminals.push(this);
    }

    get isDisposed() {
      return this.disposed;
    }

    async open() {
      this.openCalls++;
      await nextTerminalOpenImpl(this);
    }

    failOpen(problem: unknown) {
      if (this.disposed) return;
      this.state = "closed";
      this.closedReason = problem;
    }

    setVisible() {}
    setForeground() {}
    serverConnected() {}
    hostOnline() {}
    dispose() {
      this.disposed = true;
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
    performance,
    setTimeout,
    clearTimeout,
    localStorage: {
      getItem: (k: string) => lsMap.get(k) ?? null,
      setItem: (k: string, v: string) => lsMap.set(k, String(v)),
      removeItem: (k: string) => lsMap.delete(k),
    },
    document: {
      fullscreenElement: null as unknown,
      documentElement: {
        requestFullscreen: async () => {},
      },
      exitFullscreen: async () => {},
    },
    navigator: {
      keyboard: {
        lock: async () => {},
        unlock: () => {},
      },
    },
    useCallback: (fn: unknown) => fn,
    useSyncExternalStore: () => null,
    fmtCode: (c: string) => `${c.slice(0, 3)} ${c.slice(3)}`,
    ENHANCE_LEVELS: ["off", "low", "medium", "high"],
    SCROLL_STYLES: ["auto", "bar"],
    OS: "windows",
    __AIRHAND_WINDOW__: opts.isRemoteWindow ? "remote" : "main",
    IS_REMOTE_WINDOW: opts.isRemoteWindow,
    DEFAULT_PRESET: "balanced",
    presetSettings: (_p: string, codec: string) => ({
      fps: 60,
      bitrateKbps: 10000,
      maxShort: 1080,
      adaptive: true,
      codec,
    }),
    bestCodec: () => "h264",
    matchedDecoderProfiles: () => ({}),
    supportedDecoders: async () => ["h264"],
    defaultKeyboardSettings: () => ({}),
    keyboardLockCodes: () => [],
    setKeyboardLockCodes: () => {},
    pageFullscreen: () => ({ setImmersive: async () => {}, relock: () => {} }),
    relockPopouts: () => {},
    sessionHotkeys: {},
    RemoteSession: FakeRemoteSession,
    FakeTerminalSession,
    api: {
      kind: "desktop",
      loadDevices: async () => [],
      saveDevices: async () => {},
      setWindowFullscreen: async (on: boolean) => {
        fullscreenCalls.push(on);
      },
      frame: {
        minimize: async () => {},
        toggleMaximize: async () => {},
        isMaximized: async () => false,
        onResized: () => () => {},
        close: async () => {},
        destroy: async () => {
          destroyCalls++;
        },
        onCloseRequested: () => () => true,
      },
      remoteWindow: {
        open: async (req: unknown) => {
          remoteOpenCalls.push(req);
        },
        ready: async () => [],
        onOpen: () => () => {},
        focusMain: async (tab?: string) => {
          focusMainCalls.push(tab);
        },
        takeMainTab: async () => null,
        onMainNavigate: () => () => {},
        onDevicesChanged: () => () => {},
      },
      settings: {
        get: async () => settingsSnap,
        onChanged: () => () => {},
      },
    },
    toProblem: (e: unknown) =>
      typeof e === "object" && e !== null && "kind" in e ? e : { kind: "failed", detail: String(e) },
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
    "isValidUnlockPin",
  ]);
  sandbox.devices = devicesBox;
  loadLib("store.ts", sandbox, ["store", "emptyDraft", "isDesktop"]);
  sandbox.store.setDevices([], true);
  loadLib(
    "actions.ts",
    sandbox,
    [
      "openSession",
      "openTerminal",
      "openRemoteRequest",
      "closeDraft",
      "cancelConnect",
      "closeTab",
      "initSettings",
      "applyFullscreen",
      "isFullscreenBusy",
      "isFullscreenTransitioning",
      "applySyncedDevices",
      "handleConsoleShortcut",
    ],
    (src) => src.replace(/await import\("\.\/terminal"\)/g, "({ TerminalSession: FakeTerminalSession })"),
  );

  return {
    sandbox,
    remoteOpenCalls,
    focusMainCalls,
    fullscreenCalls,
    getDestroyCalls: () => destroyCalls,
    createdDesktops,
    createdTerminals,
    setNextDesktopOpenImpl: (fn: (s: any) => Promise<void>) => {
      nextDesktopOpenImpl = fn;
    },
    setNextTerminalOpenImpl: (fn: (s: any) => Promise<void>) => {
      nextTerminalOpenImpl = fn;
    },
    setSettingsSnap: (snap: any) => {
      settingsSnap = snap;
    },
  };
}

test("主窗口 openSession 与 openTerminal 委托给独立远控窗口，不在主窗口打开会话", async () => {
  const h = remoteWindowHarness({ isRemoteWindow: false });
  const quality = { fps: 60, bitrateKbps: 10000, maxShort: 1080, adaptive: true, codec: "h264" };

  await h.sandbox.openSession("123456", quality, { name: "Office" });
  await h.sandbox.openTerminal("654321", { pairing: "112233" });

  assert.equal(h.remoteOpenCalls.length, 2);
  assert.equal((h.remoteOpenCalls[0] as any).kind, "desktop");
  assert.equal((h.remoteOpenCalls[0] as any).code, "123456");
  assert.equal((h.remoteOpenCalls[1] as any).kind, "terminal");
  assert.equal((h.remoteOpenCalls[1] as any).code, "654321");
  assert.equal(h.sandbox.store.get().sessions.length, 0);
  assert.equal(h.createdDesktops.length, 0);
  assert.equal(h.createdTerminals.length, 0);
});

test("独立远控窗口 openRemoteRequest 先挂起等待服务器连上再发起连接，并支持同主机聚焦与重连", async () => {
  const h = remoteWindowHarness({ isRemoteWindow: true });
  assert.equal(h.sandbox.store.get().draft, null);

  const openPromise = h.sandbox.openRemoteRequest({ kind: "desktop", code: "123456" });
  await tick();

  assert.equal(h.sandbox.store.get().sessions.length, 1);
  assert.equal(h.createdDesktops.length, 1);
  assert.equal(h.createdDesktops[0].openCalls, 0);

  h.sandbox.store.setServer({ state: "connected" });
  await openPromise;

  assert.equal(h.createdDesktops[0].openCalls, 1);
  assert.equal(h.createdDesktops[0].state, "live");
  assert.equal(h.sandbox.store.get().devices.some((d: any) => d.code === "123456"), true);

  // 重复打开同一主机时切换到已有标签页；若已断开则自动重连
  h.createdDesktops[0].state = "closed";
  await h.sandbox.openRemoteRequest({ kind: "desktop", code: "123456", opts: { pairing: "998877" } });
  assert.equal(h.createdDesktops.length, 1);
  assert.deepEqual([...h.createdDesktops[0].pairCalls], ["998877"]);
  assert.equal(h.sandbox.store.get().view, h.createdDesktops[0].id);

  await h.sandbox.openRemoteRequest({ kind: "desktop", code: "123456", opts: { viewOnly: true } });
  assert.equal(h.createdDesktops.length, 2);
  assert.equal(h.createdDesktops[1].viewOnly, true);
  assert.equal(h.sandbox.store.get().view, h.createdDesktops[1].id);
});

test("独立远控窗口 openRemoteRequest 打开终端在连接失败时正确调用 failOpen 并保留在错误态", async () => {
  const h = remoteWindowHarness({ isRemoteWindow: true });
  h.setNextTerminalOpenImpl(async () => {
    throw { kind: "pairingRequired" };
  });

  const p = h.sandbox.openRemoteRequest({ kind: "terminal", code: "654321" });
  await tick();
  assert.equal(h.createdTerminals.length, 1);
  assert.equal(h.createdTerminals[0].openCalls, 0);

  h.sandbox.store.setServer({ state: "connected" });
  await p;

  assert.equal(h.createdTerminals[0].openCalls, 1);
  assert.equal(h.createdTerminals[0].state, "closed");
  assert.equal(h.createdTerminals[0].closedReason.kind, "pairingRequired");
});

test("独立远控窗口按 Ctrl+T 打开窗口内新建标签引导页，关闭无草稿的最后一个会话立即销毁窗口，有草稿时保留并可在关闭草稿后销毁", async () => {
  // 1. 无草稿标签时关闭最后一个会话 -> 不创建草稿并销毁窗口
  {
    const h = remoteWindowHarness({ isRemoteWindow: true });
    h.sandbox.store.setServer({ state: "connected" });
    await h.sandbox.openRemoteRequest({ kind: "desktop", code: "123456" });
    const id = h.createdDesktops[0].id;

    h.sandbox.closeTab(id);
    await tick();
    assert.equal(h.sandbox.store.get().sessions.length, 0);
    assert.equal(h.sandbox.store.get().draft, null);
    assert.equal(h.getDestroyCalls(), 1);
  }

  // 2. 按 Ctrl+T 在当前远控窗口内创建新建连接标签，不唤起主窗口
  {
    const h = remoteWindowHarness({ isRemoteWindow: true });
    h.sandbox.store.setServer({ state: "connected" });
    await h.sandbox.openRemoteRequest({ kind: "desktop", code: "123456" });
    const id = h.createdDesktops[0].id;

    assert.equal(
      h.sandbox.handleConsoleShortcut(
        {
          ctrlKey: true,
          altKey: false,
          metaKey: false,
          shiftKey: false,
          key: "t",
          code: "KeyT",
        },
        true,
      ),
      true,
    );
    assert.deepEqual(h.focusMainCalls, []);
    assert.equal(h.sandbox.store.get().view, "new");
    assert.ok(h.sandbox.store.get().draft);

    // 关闭最后一个会话标签时因为已有新建标签，窗口留在新建标签页不销毁
    h.sandbox.closeTab(id);
    await tick();
    assert.equal(h.sandbox.store.get().sessions.length, 0);
    assert.equal(h.sandbox.store.get().view, "new");
    assert.ok(h.sandbox.store.get().draft);
    assert.equal(h.getDestroyCalls(), 0);

    // 再关闭仅剩的新建标签 -> 销毁远控窗口
    h.sandbox.closeTab("new");
    await tick();
    assert.equal(h.getDestroyCalls(), 1);
  }
});

test("独立远控窗口内通过 openSession 与 openTerminal 直接建连，不走 remoteWindow.open 且失败时保留 draft 错误", async () => {
  const h = remoteWindowHarness({ isRemoteWindow: true });
  h.sandbox.store.setServer({ state: "connected" });
  const quality = { fps: 60, bitrateKbps: 10000, maxShort: 1080, adaptive: true, codec: "h264" };

  h.sandbox.store.newTab();
  await h.sandbox.openSession("222333", quality);
  assert.equal(h.remoteOpenCalls.length, 0);
  assert.equal(h.createdDesktops.length, 1);
  assert.equal(h.sandbox.store.get().draft, null);
  assert.equal(h.sandbox.store.get().view, h.createdDesktops[0].id);

  // 终端连接失败时停留在新建标签并保留错误信息
  h.setNextTerminalOpenImpl(async () => {
    throw { kind: "codeNotFound" };
  });
  h.sandbox.store.newTab();
  await h.sandbox.openTerminal("444555");
  assert.equal(h.remoteOpenCalls.length, 0);
  assert.equal(h.createdTerminals.length, 1);
  assert.equal(h.sandbox.store.get().view, "new");
  assert.equal(h.sandbox.store.get().draft.busy, false);
  assert.equal(h.sandbox.store.get().draft.error.kind, "codeNotFound");
});

test("initSettings 仅在主窗口触发 appLockOnOpen，独立远控窗口不重复锁屏", async () => {
  const lockSnap = mkSettingsSnap({ appLockEnabled: true, appLockOnOpen: true, hasLockPassword: true });

  const mainH = remoteWindowHarness({ isRemoteWindow: false });
  mainH.setSettingsSnap(lockSnap);
  mainH.sandbox.initSettings();
  await tick();
  assert.equal(mainH.sandbox.store.get().appLocked, true);

  const remoteH = remoteWindowHarness({ isRemoteWindow: true });
  remoteH.setSettingsSnap(lockSnap);
  remoteH.sandbox.initSettings();
  await tick();
  assert.equal(remoteH.sandbox.store.get().appLocked, false);
});

test("applyFullscreen 在切换窗口全屏期间保持 isFullscreenTransitioning 状态", async () => {
  const h = remoteWindowHarness({ isRemoteWindow: true });
  let busyInsideCall = false;
  h.sandbox.api.setWindowFullscreen = async () => {
    busyInsideCall = h.sandbox.isFullscreenBusy();
  };

  assert.equal(h.sandbox.isFullscreenTransitioning(), false);
  await h.sandbox.applyFullscreen(true);
  assert.equal(busyInsideCall, true);
  assert.equal(h.sandbox.isFullscreenBusy(), false);
  assert.equal(h.sandbox.isFullscreenTransitioning(), true);
});

test("applySyncedDevices 更新设备列表并同步活动会话的 unlockPin", async () => {
  const h = remoteWindowHarness({ isRemoteWindow: true });
  h.sandbox.store.setServer({ state: "connected" });
  await h.sandbox.openRemoteRequest({ kind: "desktop", code: "123456" });

  h.sandbox.applySyncedDevices([
    {
      code: "123456",
      alias: "Work PC",
      name: "RemotePC",
      os: "Windows 11",
      resume: null,
      lastUsed: 999,
      quality: null,
      hostKey: "hk-1",
      unlockPin: "246810",
    },
  ]);

  assert.equal(h.sandbox.store.get().devices[0].alias, "Work PC");
  assert.equal(h.createdDesktops[0].unlockPin, "246810");
});

test("loadLockOnOpen 在无本地存储时也识别 __AIRHAND_LOCKED__", () => {
  const createBox = (injected: unknown, stored?: string) => {
    const box: any = {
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
      __AIRHAND_LOCKED__: injected,
      localStorage: {
        getItem: (k: string) => (k === "airhand.lockOnOpen" && stored !== undefined ? stored : null),
        setItem: () => {},
      },
      useCallback: (fn: unknown) => fn,
      useSyncExternalStore: () => null,
      fmtCode: (c: string) => c,
      ENHANCE_LEVELS: ["off"],
      SCROLL_STYLES: ["auto"],
    };
    loadLib("store.ts", box, ["loadLockOnOpen", "store"]);
    return box;
  };

  const injectedBox = createBox(true);
  assert.equal(injectedBox.loadLockOnOpen(), true);
  assert.equal(injectedBox.store.get().appLocked, true);

  const fallbackBox = createBox(false, "1");
  assert.equal(fallbackBox.loadLockOnOpen(), true);

  const unlockedBox = createBox(false);
  assert.equal(unlockedBox.loadLockOnOpen(), false);
});

test("能力配置不全局禁用 internal-toggle-maximize，远控窗口支持标题栏双击最大化/还原且账号弹层禁止拖拽", () => {
  const capDir = new URL("../src-tauri/capabilities/", import.meta.url);
  const files = fs.readdirSync(capDir).filter((f) => f.endsWith(".json"));
  assert.equal(files.includes("default.json"), true);
  assert.equal(files.includes("remote.json"), true);

  const parsed = new Map<string, { windows?: string[]; permissions?: string[] }>();
  for (const file of files) {
    const cap = JSON.parse(fs.readFileSync(new URL(file, capDir), "utf8")) as {
      windows?: string[];
      permissions?: string[];
    };
    const perms = cap.permissions ?? [];
    assert.equal(
      perms.includes("core:window:deny-internal-toggle-maximize"),
      false,
      `${file} must not contain global deny core:window:deny-internal-toggle-maximize`,
    );
    parsed.set(file, cap);
  }

  const mainCap = parsed.get("default.json")!;
  assert.deepEqual(mainCap.windows, ["main"]);
  const mainPerms = mainCap.permissions ?? [];
  assert.equal(mainPerms.includes("core:default"), false);
  assert.equal(mainPerms.includes("core:window:default"), false);
  assert.equal(mainPerms.includes("core:window:allow-internal-toggle-maximize"), false);
  assert.equal(mainPerms.includes("core:window:allow-toggle-maximize"), false);
  assert.equal(mainPerms.includes("core:event:default"), true);
  assert.equal(mainPerms.includes("core:window:allow-start-dragging"), true);

  const remoteCap = parsed.get("remote.json")!;
  assert.deepEqual(remoteCap.windows, ["remote", "session-tool-*"]);
  const remotePerms = remoteCap.permissions ?? [];
  assert.equal(remotePerms.includes("core:window:allow-start-dragging"), true);
  assert.equal(remotePerms.includes("core:window:allow-toggle-maximize"), true);
  assert.equal(remotePerms.includes("core:window:allow-internal-toggle-maximize"), true);

  const accountMenuSrc = fs.readFileSync(
    new URL("../src/components/AccountMenu.tsx", import.meta.url),
    "utf8",
  );
  assert.match(
    accountMenuSrc,
    /<div\s+className="popover app-menu account-menu"[^>]*data-tauri-drag-region="false"/,
  );
});

test("源码回归检查：TitleBar + 按钮与 GridView 添加卡片打开窗口内引导页，且 App 在远控窗口渲染 NewTabView", () => {
  const titleBarSrc = fs.readFileSync(
    new URL("../src/components/TitleBar.tsx", import.meta.url),
    "utf8",
  );
  const addIdx = titleBarSrc.indexOf('className="tab-add"');
  assert.ok(addIdx > 0, "TitleBar.tsx 应包含 .tab-add 按钮");
  const addSection = titleBarSrc.slice(addIdx, addIdx + 240);
  assert.match(addSection, /onClick=\{\(\)\s*=>\s*store\.newTab\(\)\}/);
  assert.doesNotMatch(addSection, /focusMain/);
  assert.match(
    titleBarSrc,
    /\(sessions\.length\s*>\s*0\s*\|\|\s*IS_REMOTE_WINDOW\)\s*&&\s*<CloseButton view="new"/,
  );

  const gridSrc = fs.readFileSync(
    new URL("../src/components/GridView.tsx", import.meta.url),
    "utf8",
  );
  const tileAddIdx = gridSrc.indexOf('className="tile add"');
  assert.ok(tileAddIdx > 0, "GridView.tsx 应包含 .tile.add 按钮");
  const tileAddSection = gridSrc.slice(tileAddIdx, tileAddIdx + 160);
  assert.match(tileAddSection, /onClick=\{\(\)\s*=>\s*store\.newTab\(\)\}/);
  assert.doesNotMatch(tileAddSection, /focusMain/);

  const appSrc = fs.readFileSync(new URL("../src/App.tsx", import.meta.url), "utf8");
  const remoteSection = appSrc.slice(
    appSrc.indexOf("if (IS_REMOTE_WINDOW)"),
    appSrc.indexOf("const homeOnly ="),
  );
  assert.match(remoteSection, /view === "new" && draft \? \(\s*<NewTabView \/>/);
  assert.match(remoteSection, /<AuthDialog \/>/);
  assert.match(appSrc, /queued\.length === 0 && store\.get\(\)\.sessions\.length === 0/);
});
