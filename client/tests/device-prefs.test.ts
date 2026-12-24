import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import type { SavedDevice } from "../src/lib/api.ts";
import {
  DEVICE_PREFS_STORAGE_KEY,
  MAX_LOCAL_DEVICE_PREFS,
  deleteLocalDevicePrefs,
  extractSavedDevicePrefs,
  hasDevicePrefs,
  loadLocalDevicePrefs,
  mergeDevicePrefs,
  patchCloudPrefs,
  sanitizeDevicePrefs,
  sanitizeVirtualResolution,
  saveLocalDevicePrefs,
  toStoredDesktopPrefs,
} from "../src/lib/device-prefs.ts";

function installMockStorage() {
  const store = new Map<string, string>();
  const mock = {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => {
      store.set(k, String(v));
    },
    removeItem: (k: string) => {
      store.delete(k);
    },
    clear: () => {
      store.clear();
    },
  };
  Object.defineProperty(globalThis, "localStorage", {
    value: mock,
    configurable: true,
    writable: true,
  });
  return store;
}

afterEach(() => {
  delete (globalThis as { localStorage?: unknown }).localStorage;
});

test("sanitizeDevicePrefs 清洗非法值并剥离 drawCursor", () => {
  const clean = sanitizeDevicePrefs({
    quality: { fps: 60, bitrateKbps: 8000, maxShort: 1080, adaptive: true, codec: "h265", drawCursor: true },
    mouse: "game",
    swapCtrlCommand: true,
    privacy: true,
    audio: false,
    avSync: true,
    mic: true,
    clipboardSync: false,
    gamepad: false,
    scaleMode: "native",
    zoom: 2.5,
    allDisplays: true,
    displayName: "  DISPLAY2  ",
    updatedAt: 1700000000123.9,
    unknownKey: "ignored",
  });
  assert.deepEqual(clean, {
    quality: { fps: 60, bitrateKbps: 8000, maxShort: 1080, adaptive: true, codec: "h265" },
    mouse: "game",
    swapCtrlCommand: true,
    privacy: true,
    audio: false,
    avSync: true,
    mic: true,
    clipboardSync: false,
    gamepad: false,
    scaleMode: "native",
    zoom: 2.5,
    allDisplays: true,
    displayName: "DISPLAY2",
    updatedAt: 1700000000123,
  });

  const bad = sanitizeDevicePrefs({
    quality: { fps: 999, bitrateKbps: 50, maxShort: 1080, adaptive: true, codec: "vp9" },
    mouse: "warp",
    privacy: "yes",
    scaleMode: "stretch",
    zoom: 9,
    displayName: "   ",
    updatedAt: -10,
  });
  assert.deepEqual(bad, {});
  assert.equal(hasDevicePrefs(bad), false);
});

test("extractSavedDevicePrefs 兼容顶层旧字段并与 toStoredDesktopPrefs 互补", () => {
  const d: SavedDevice = {
    code: "482913",
    alias: null,
    name: "Mac",
    os: "macOS",
    resume: null,
    lastUsed: 1,
    quality: { fps: 60, bitrateKbps: 8000, maxShort: 1080, adaptive: true, codec: "h264" },
    mouse: "desktop",
    swapCtrlCommand: true,
    hostKey: null,
    prefs: { privacy: true, audio: false, updatedAt: 5000 },
  };
  const extracted = extractSavedDevicePrefs(d);
  assert.equal(extracted.privacy, true);
  assert.equal(extracted.audio, false);
  assert.equal(extracted.mouse, "desktop");
  assert.equal(extracted.swapCtrlCommand, true);
  assert.equal(extracted.quality?.fps, 60);

  const stored = toStoredDesktopPrefs(extracted);
  assert.deepEqual(stored, { privacy: true, audio: false, updatedAt: 5000 });
});

test("mergeDevicePrefs 按 updatedAt 合并且不丢失另一端的缺失字段", () => {
  const m1 = mergeDevicePrefs(
    { privacy: false, scaleMode: "native", zoom: 1.5, updatedAt: 1000 },
    { privacy: true, audio: false, updatedAt: 2000 },
  );
  assert.deepEqual(m1, {
    privacy: true,
    audio: false,
    scaleMode: "native",
    zoom: 1.5,
    updatedAt: 2000,
  });

  const m2 = mergeDevicePrefs(
    { privacy: false, audio: true, updatedAt: 3000 },
    { privacy: true, touchMode: "trackpad", displayName: "HDMI-1", updatedAt: 2000 } as any,
  );
  assert.deepEqual(m2, {
    privacy: false,
    audio: true,
    displayName: "HDMI-1",
    updatedAt: 3000,
  });

  const m3 = mergeDevicePrefs({ mouse: "game", swapCtrlCommand: true }, {});
  assert.deepEqual(m3, { mouse: "game", swapCtrlCommand: true });
});

test("patchCloudPrefs 保留移动端字段及未知字段（如 note / touchMode / tvScale）", () => {
  const existing = {
    note: "keep",
    touchMode: "trackpad",
    tvScale: "fill",
    privacy: false,
    displayName: "OLD",
  };
  const next = patchCloudPrefs(existing, {
    privacy: true,
    audio: false,
    displayName: null,
    updatedAt: 9999,
  });
  assert.deepEqual(next, {
    note: "keep",
    touchMode: "trackpad",
    tvScale: "fill",
    privacy: true,
    audio: false,
    updatedAt: 9999,
  });
});

test("localStorage 本地回退存储按控制码完全独立且限制上限为 50 台", () => {
  const rawStore = installMockStorage();
  saveLocalDevicePrefs("111222", { privacy: true, audio: false, updatedAt: 100 });
  saveLocalDevicePrefs("333444", { privacy: false, scaleMode: "native", zoom: 2, updatedAt: 200 });

  assert.equal(loadLocalDevicePrefs("111222")?.privacy, true);
  assert.equal(loadLocalDevicePrefs("111222")?.audio, false);
  assert.equal(loadLocalDevicePrefs("333444")?.privacy, false);
  assert.equal(loadLocalDevicePrefs("333444")?.scaleMode, "native");
  assert.equal(loadLocalDevicePrefs("333444")?.zoom, 2);

  deleteLocalDevicePrefs("111222");
  assert.equal(loadLocalDevicePrefs("111222"), null);
  assert.equal(loadLocalDevicePrefs("333444")?.scaleMode, "native");

  for (let i = 0; i < MAX_LOCAL_DEVICE_PREFS + 5; i++) {
    saveLocalDevicePrefs(String(100000 + i), { privacy: true, updatedAt: 1000 + i });
  }
  const savedMap = JSON.parse(rawStore.get(DEVICE_PREFS_STORAGE_KEY)!);
  assert.equal(Object.keys(savedMap).length, MAX_LOCAL_DEVICE_PREFS);
  assert.equal(loadLocalDevicePrefs("100000"), null);
  assert.equal(loadLocalDevicePrefs(String(100000 + MAX_LOCAL_DEVICE_PREFS + 4))?.privacy, true);
});

test("mutedNotices 过滤无效值、保留显式清空并通过时间戳合并及云端 patch 同步", () => {
  const rawStore = installMockStorage();
  const clean = sanitizeDevicePrefs({
    mutedNotices: ["audioFailed", "bogus", "audioFailed", "awdl", 42],
    updatedAt: 1000,
  });
  assert.deepEqual(clean.mutedNotices, ["audioFailed", "awdl"]);

  const cloud = { mutedNotices: ["audioFailed", "windowsToGo"], updatedAt: 2000 };
  const unmutedLocal = { mutedNotices: [] as ("audioFailed")[], updatedAt: 3000 };
  const merged = mergeDevicePrefs(unmutedLocal, cloud);
  assert.deepEqual(merged.mutedNotices, []);
  assert.equal(merged.updatedAt, 3000);

  const patched = patchCloudPrefs({ note: "keep", mutedNotices: ["audioFailed"] }, unmutedLocal);
  assert.deepEqual(patched, { note: "keep", mutedNotices: [], updatedAt: 3000 });

  saveLocalDevicePrefs("482913", unmutedLocal);
  assert.deepEqual(loadLocalDevicePrefs("482913")?.mutedNotices, []);
  assert.ok(rawStore.get(DEVICE_PREFS_STORAGE_KEY)?.includes("482913"));
});

test("虚拟屏幕与自定义分辨率校验、存储转换与云端清空同步", () => {
  assert.deepEqual(sanitizeVirtualResolution(1921, 1081), { width: 1920, height: 1080 });
  assert.deepEqual(sanitizeVirtualResolution(300, 9999), { width: 640, height: 4320 });
  assert.deepEqual(sanitizeVirtualResolution(0, 1080), {});
  assert.deepEqual(sanitizeVirtualResolution(undefined, undefined), {});

  const clean = sanitizeDevicePrefs({
    virtualDisplay: true,
    virtualWidth: 2561,
    virtualHeight: 1441,
    updatedAt: 100,
  });
  assert.deepEqual(clean, {
    virtualDisplay: true,
    virtualWidth: 2560,
    virtualHeight: 1440,
    updatedAt: 100,
  });

  const autoClean = sanitizeDevicePrefs({
    virtualDisplay: true,
    virtualWidth: 0,
    virtualHeight: 1080,
    updatedAt: 150,
  });
  assert.deepEqual(autoClean, {
    virtualDisplay: true,
    updatedAt: 150,
  });

  assert.equal(hasDevicePrefs({ virtualDisplay: false }), true);
  assert.equal(hasDevicePrefs({ virtualWidth: 1920, virtualHeight: 1080 }), true);

  assert.deepEqual(
    toStoredDesktopPrefs({
      privacy: true,
      virtualDisplay: true,
      virtualWidth: 1920,
      virtualHeight: 1080,
      updatedAt: 500,
    }),
    {
      privacy: true,
      virtualDisplay: true,
      virtualWidth: 1920,
      virtualHeight: 1080,
      updatedAt: 500,
    },
  );

  const patched = patchCloudPrefs(
    { note: "keep", virtualDisplay: true, virtualWidth: 1920, virtualHeight: 1080 },
    { virtualDisplay: true, updatedAt: 9000 },
  );
  assert.deepEqual(patched, {
    note: "keep",
    virtualDisplay: true,
    updatedAt: 9000,
  });

  const mergedAuto = mergeDevicePrefs(
    { virtualDisplay: true, virtualWidth: 1920, virtualHeight: 1080, updatedAt: 100 },
    { virtualDisplay: true, updatedAt: 200 },
  );
  assert.deepEqual(mergedAuto, {
    virtualDisplay: true,
    updatedAt: 200,
  });

  const mergedLegacy = mergeDevicePrefs(
    { virtualDisplay: true, virtualWidth: 1920, virtualHeight: 1080, updatedAt: 100 },
    { audio: false, updatedAt: 200 },
  );
  assert.deepEqual(mergedLegacy, {
    virtualDisplay: true,
    virtualWidth: 1920,
    virtualHeight: 1080,
    audio: false,
    updatedAt: 200,
  });
});

test("single desktop crop and stretch preferences survive sanitizing", () => {
  for (const scaleMode of ["cover", "wide"]) {
    assert.equal(sanitizeDevicePrefs({ scaleMode }).scaleMode, scaleMode);
  }
});
