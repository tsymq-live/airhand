import assert from "node:assert/strict";
import fs from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import vm from "node:vm";

function storeHarness() {
  const lsMap = new Map<string, string>();
  const source = fs
    .readFileSync(new URL("../src/lib/store.ts", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const exports = ["store", "isDesktop", "useStore", "useSessionTitle", "useSessionBadge"];
  const js =
    stripTypeScriptTypes(source)
      .replace(/\bexport\s+/g, "") +
    exports.map((e) => `\nglobalThis.${e} = ${e};`).join("");

  const sandbox: Record<string, unknown> = {
    console,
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
    useSyncExternalStore: (_subscribe: (fn: () => void) => () => void, getSnapshot: () => unknown) => {
      const first = getSnapshot();
      const second = getSnapshot();
      assert.ok(
        Object.is(first, second),
        "useSyncExternalStore getSnapshot() must return an Object.is-stable snapshot across consecutive calls",
      );
      return first;
    },
    fmtCode: (c: string) => (c.length === 6 ? `${c.slice(0, 3)} ${c.slice(3)}` : c),
    ENHANCE_LEVELS: ["off", "low", "medium", "high"],
    SCROLL_STYLES: ["auto", "bar"],
    api: { settings: { setDisplay: async () => {} } },
  };

  vm.runInNewContext(js, sandbox);
  return sandbox as {
    store: {
      get: () => {
        view: string;
        homeTab: string;
        settingsTab: string;
        draft: { fullHome?: boolean } | null;
        sessions: unknown[];
      };
      add: (s: unknown) => void;
      replaceDesktop: (prev: unknown, next: unknown) => boolean;
      remove: (id: string, createDraftIfEmpty?: boolean) => void;
      setDevices: (devices: unknown[], saved?: boolean) => void;
      newTab: () => void;
      openHome: (homeTab?: string) => void;
      openSettings: (tab?: string) => void;
      openAssist: () => void;
      closeDraft: () => void;
    };
    useStore: <T>(select: (s: unknown) => T) => T;
    useSessionTitle: (s: unknown) => string;
    useSessionBadge: (s: unknown) => { index: number; total: number; virtual: boolean } | null;
  };
}

function makeSession(overrides: {
  id: string;
  code: string;
  kind?: "desktop" | "terminal";
  hostName?: string;
  virtualDisplayState?: "starting" | "on" | "failed" | "unavailable" | null;
  initialVirtualDisplay?: boolean;
}) {
  return {
    id: overrides.id,
    code: overrides.code,
    kind: overrides.kind ?? "desktop",
    hostName: overrides.hostName ?? "",
    virtualDisplayState: overrides.virtualDisplayState ?? null,
    initialVirtualDisplay: overrides.initialVirtualDisplay ?? false,
    setVisible() {},
    setForeground() {},
    dispose() {},
  };
}

const plain = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

test("useSessionBadge 快照在单桌面会话与终端会话下保持 Object.is 稳定", () => {
  const h = storeHarness();
  const desktop = makeSession({ id: "s1", code: "123456", kind: "desktop" });
  const terminal = makeSession({ id: "t1", code: "123456", kind: "terminal" });

  h.store.add(desktop);
  assert.equal(h.useSessionBadge(desktop), null);

  h.store.add(terminal);
  assert.equal(h.useSessionBadge(terminal), null);
  assert.equal(h.useSessionBadge(desktop), null);
});

test("useSessionBadge 在单虚拟屏桌面会话（on / starting / initialVirtualDisplay）下保持稳定并返回虚拟屏徽章", () => {
  for (const patch of [
    { virtualDisplayState: "on" as const },
    { virtualDisplayState: "starting" as const },
    { initialVirtualDisplay: true },
  ]) {
    const h = storeHarness();
    const s = makeSession({ id: "s1", code: "123456", kind: "desktop", ...patch });
    h.store.add(s);
    assert.deepEqual(plain(h.useSessionBadge(s)), { index: 1, total: 1, virtual: true });
  }
});

test("useSessionBadge 在同主机多桌面会话混合终端会话及其他主机时返回正确索引且快照稳定", () => {
  const h = storeHarness();
  const d1 = makeSession({ id: "s1", code: "123456", kind: "desktop" });
  const term = makeSession({ id: "t1", code: "123456", kind: "terminal" });
  const d2 = makeSession({ id: "s2", code: "123456", kind: "desktop", virtualDisplayState: "on" });
  const other = makeSession({ id: "s3", code: "654321", kind: "desktop" });

  h.store.add(d1);
  h.store.add(term);
  h.store.add(d2);
  h.store.add(other);

  assert.deepEqual(plain(h.useSessionBadge(d1)), { index: 1, total: 2, virtual: false });
  assert.deepEqual(plain(h.useSessionBadge(d2)), { index: 2, total: 2, virtual: true });
  assert.equal(h.useSessionBadge(term), null);
  assert.equal(h.useSessionBadge(other), null);
});

test("useSessionTitle 在有无别名时都返回稳定快照", () => {
  const h = storeHarness();
  const unnamed = makeSession({ id: "s1", code: "123456", hostName: "" });
  const named = makeSession({ id: "s2", code: "234567", hostName: "Workstation" });

  assert.equal(h.useSessionTitle(unnamed), "123 456");
  assert.equal(h.useSessionTitle(named), "Workstation");

  h.store.setDevices([
    {
      code: "234567",
      alias: "Dev Box",
      name: "Workstation",
      os: "Windows",
      resume: null,
      lastUsed: 0,
      quality: null,
      hostKey: null,
    },
  ]);

  assert.equal(h.useSessionTitle(named), "Dev Box");
  assert.equal(h.useSessionTitle(unnamed), "123 456");
});

test("源码回归检查：useStore selector 不在 getSnapshot 内分配新数组或新默认对象", () => {
  const storeSrc = fs.readFileSync(new URL("../src/lib/store.ts", import.meta.url), "utf8");
  const badgeSection = storeSrc.slice(
    storeSrc.indexOf("export function useSessionBadge"),
    storeSrc.indexOf("export function useSession("),
  );
  assert.ok(badgeSection.length > 0, "未找到 useSessionBadge 定义");
  assert.match(badgeSection, /const\s+sessions\s*=\s*useStore\(\(st\)\s*=>\s*st\.sessions\);/);
  assert.doesNotMatch(badgeSection, /useStore\([^;]*\.filter\(/, "useSessionBadge 不应在 useStore selector 内调用 .filter()");

  const settingsSrc = fs.readFileSync(new URL("../src/components/SettingsPage.tsx", import.meta.url), "utf8");
  assert.doesNotMatch(
    settingsSrc,
    /useStore\([^)]*defaultKeyboardSettings\s*\(/,
    "KeyboardSettingsTab 不应在 useStore selector 内调用 defaultKeyboardSettings()",
  );
  assert.match(
    settingsSrc,
    /const\s+kb\s*=\s*useStore\(\(s\)\s*=>\s*s\.settings\?\.keyboard\)\s*\?\?\s*DEFAULT_KEYBOARD_SETTINGS\b/,
    "KeyboardSettingsTab 应在 useStore 之外回退到模块级常量 DEFAULT_KEYBOARD_SETTINGS",
  );

  const connectViewSrc = fs.readFileSync(new URL("../src/components/ConnectView.tsx", import.meta.url), "utf8");
  assert.doesNotMatch(
    connectViewSrc,
    /groupFilter\s*===\s*"ungrouped"|setGroupFilter\("ungrouped"\)|cloud\.ungrouped/,
    "ConnectView 不应包含默认的未分组筛选标签",
  );
});

test("store.newTab / openHome / openSettings / openAssist 的 fullHome 标记与 remove(id, false) 行为正确", () => {
  const h = storeHarness();
  const s1 = makeSession({ id: "s1", code: "123456" });
  h.store.add(s1);
  assert.equal(h.store.get().draft, null);

  h.store.newTab();
  assert.equal(h.store.get().view, "new");
  assert.equal(Boolean(h.store.get().draft?.fullHome), false);

  h.store.openHome("devices");
  assert.equal(h.store.get().view, "new");
  assert.equal(h.store.get().homeTab, "devices");
  assert.equal(h.store.get().draft?.fullHome, true);

  h.store.newTab();
  assert.equal(h.store.get().view, "new");
  assert.equal(Boolean(h.store.get().draft?.fullHome), false);

  h.store.openSettings("security");
  assert.equal(h.store.get().view, "new");
  assert.equal(h.store.get().homeTab, "settings");
  assert.equal(h.store.get().settingsTab, "security");
  assert.equal(h.store.get().draft?.fullHome, true);

  h.store.openAssist();
  assert.equal(h.store.get().view, "new");
  assert.equal(h.store.get().homeTab, "assist");
  assert.equal(h.store.get().draft?.fullHome, true);

  h.store.closeDraft();
  assert.equal(h.store.get().draft, null);

  h.store.remove("s1", false);
  assert.equal(h.store.get().sessions.length, 0);
  assert.equal(h.store.get().view, "new");
  assert.equal(h.store.get().draft, null);
});


test("切换权限保留标签顺序、当前页面和草稿，过期请求不能替换新会话", () => {
  const { store } = storeHarness();
  const a = makeSession({ id: "s1", code: "123456" });
  const b = makeSession({ id: "s2", code: "234567" });
  const watch = { ...a, viewOnly: true };
  store.add(a);
  store.add(b);
  assert.equal(store.replaceDesktop(a, watch), true);
  assert.equal(store.get().sessions[0], watch);
  assert.equal(store.get().view, b.id);
  assert.equal(store.replaceDesktop(a, b), false);
  store.newTab();
  const draft = store.get().draft;
  assert.equal(store.replaceDesktop(watch, a), true);
  assert.equal(store.get().draft, draft);
  assert.equal(store.get().sessions.length, 2);
  store.remove(a.id);
  assert.equal(store.replaceDesktop(a, watch), false);
});
