import assert from "node:assert/strict";
import { test } from "node:test";
import type { SavedDevice } from "../src/lib/api.ts";
import {
  MAX_DEVICES,
  ROW_INTERACTIVE_SELECTOR,
  canQuickConnectFromRowEvent,
  deviceTitle,
  forgetDevice,
  isLocalDevice,
  isValidUnlockPin,
  matchDevice,
  normalizeDeviceCode,
  patchDevice,
  relativeTime,
  remember,
  renameDevice,
  restoreDevice,
  upsertUnlockPin,
} from "../src/lib/devices.ts";

const q = { fps: 30, bitrateKbps: 4000, maxShort: 1080, adaptive: true, codec: "h264" as const };
const seen = (code: string, name = `PC-${code}`) => ({ code, name, os: "Windows 11", resume: [1, 2, 3], quality: q });

test("连上就记下，最近的在前面，再连一次只是更新", () => {
  let list: SavedDevice[] = [];
  list = remember(list, seen("482913"), 1000);
  list = remember(list, seen("731205"), 2000);
  assert.deepEqual(
    list.map((d) => d.code),
    ["731205", "482913"],
  );
  list = remember(list, { ...seen("482913", "DESIGN-WS"), resume: null, quality: null }, 3000);
  assert.equal(list.length, 2);
  assert.equal(list[0].code, "482913");
  assert.equal(list[0].name, "DESIGN-WS");
  assert.equal(list[0].lastUsed, 3000);
  assert.deepEqual(list[0].resume, [1, 2, 3]);
  assert.deepEqual(list[0].quality, q);
});

test("鼠标模式按设备记住：连上时记下、换了就更新，这次没说就沿用上次的", () => {
  let list: SavedDevice[] = remember([], seen("482913"), 1);
  assert.equal(list[0].mouse, null, "auto by default");
  list = remember(list, { ...seen("482913"), mouse: "game" }, 2);
  assert.equal(list[0].mouse, "game");
  list = remember(list, seen("482913"), 3);
  assert.equal(list[0].mouse, "game");
  list = patchDevice(list, "482913", { mouse: "desktop" });
  assert.equal(list[0].mouse, "desktop");
  assert.equal(patchDevice(list, "111111", { mouse: "game" }), list);
});

test("Ctrl / Command 互换只记在选中的设备，重连保留，也能关掉", () => {
  let list = remember([], seen("482913"), 1);
  list = remember(list, seen("731205"), 2);
  list = patchDevice(list, "482913", { swapCtrlCommand: true });
  list = remember(list, seen("482913"), 3);
  assert.deepEqual(list.map(d => [d.code, d.swapCtrlCommand]), [["482913", true], ["731205", false]]);
  assert.equal(remember(list, { ...seen("482913"), swapCtrlCommand: false }, 4)[0].swapCtrlCommand, false);
});

test("隐私屏、声音、缩放、显示器等连接偏好按台独立保存且终端重连不丢失", () => {
  let list = remember([], { ...seen("482913"), prefs: { privacy: true, audio: false, updatedAt: 100 } }, 1);
  list = remember(list, { ...seen("731205"), prefs: { privacy: false, scaleMode: "native", zoom: 2, updatedAt: 200 } }, 2);
  list = remember(list, { code: "482913", name: "PC-482913", os: "Windows 11", resume: null, quality: null }, 3);
  const d1 = list.find((d) => d.code === "482913")!;
  const d2 = list.find((d) => d.code === "731205")!;
  assert.deepEqual(d1.prefs, { privacy: true, audio: false, updatedAt: 100 });
  assert.deepEqual(d2.prefs, { privacy: false, scaleMode: "native", zoom: 2, updatedAt: 200 });

  list = patchDevice(list, "482913", { prefs: { privacy: false, allDisplays: true, displayName: "DISP2", updatedAt: 300 } });
  assert.deepEqual(list.find((d) => d.code === "482913")!.prefs, {
    privacy: false,
    allDisplays: true,
    displayName: "DISP2",
    updatedAt: 300,
  });
  assert.deepEqual(list.find((d) => d.code === "731205")!.prefs, {
    privacy: false,
    scaleMode: "native",
    zoom: 2,
    updatedAt: 200,
  });
});

test("自己起的名字：重连后保留；改回对方的名字或清空就是不另起名字", () => {
  let list = remember([], seen("482913"), 1);
  list = renameDevice(list, "482913", "  书房  ");
  assert.equal(list[0].alias, "书房");
  assert.equal(deviceTitle(list[0]), "书房");
  list = remember(list, seen("482913", "NEW-NAME"), 2);
  assert.equal(list[0].alias, "书房");
  assert.equal(list[0].name, "NEW-NAME");
  assert.equal(renameDevice(list, "482913", "NEW-NAME")[0].alias, null);
  assert.equal(renameDevice(list, "482913", " ")[0].alias, null);
  assert.equal(deviceTitle({ ...list[0], alias: null, name: "" }), "482 913");
});

test("移除后撤销：回到原来的位置", () => {
  let list: SavedDevice[] = [];
  for (const [i, c] of ["111111", "222222", "333333"].entries()) list = remember(list, seen(c), i);
  const removed = list[1];
  list = forgetDevice(list, removed.code);
  assert.deepEqual(
    list.map((d) => d.code),
    ["333333", "111111"],
  );
  list = restoreDevice(list, removed);
  assert.deepEqual(
    list.map((d) => d.code),
    ["333333", "222222", "111111"],
  );
});

test(`最多 ${MAX_DEVICES} 台，最久没用的先去掉`, () => {
  let list: SavedDevice[] = [];
  for (let i = 0; i < MAX_DEVICES + 5; i++) list = remember(list, seen(String(100000 + i)), i);
  assert.equal(list.length, MAX_DEVICES);
  assert.equal(list[0].code, String(100000 + MAX_DEVICES + 4));
  assert.ok(!list.some((d) => d.code === "100000"));
});

test("搜索名字或控制码", () => {
  const d = renameDevice(remember([], seen("482913", "DESIGN-WS"), 1), "482913", "书房")[0];
  assert.ok(matchDevice(d, "书"));
  assert.ok(matchDevice(d, "design"));
  assert.ok(matchDevice(d, "482 9"));
  assert.ok(matchDevice(d, "  "));
  assert.ok(!matchDevice(d, "999"));
  assert.ok(!matchDevice(d, "mac"));
});

test("多久以前", () => {
  const now = Date.UTC(2026, 10, 8, 12);
  assert.equal(relativeTime(now - 5_000, now, "en"), "now");
  assert.equal(relativeTime(now - 5 * 60_000, now, "en"), "5 minutes ago");
  assert.equal(relativeTime(now - 26 * 3600_000, now, "en"), "yesterday");
  assert.equal(relativeTime(now - 3 * 86400_000, now, "zh-CN"), "3天前");
  assert.equal(relativeTime(0, now, "en"), "");
});

test("Windows 自动解锁 PIN：校验 4~64 位纯数字、本地写入/更新/清除，且重连时保留", () => {
  assert.equal(isValidUnlockPin("1234"), true);
  assert.equal(isValidUnlockPin("000011112222"), true);
  assert.equal(isValidUnlockPin("9".repeat(64)), true);
  assert.equal(isValidUnlockPin(""), false);
  assert.equal(isValidUnlockPin("123"), false);
  assert.equal(isValidUnlockPin("1234a"), false);
  assert.equal(isValidUnlockPin("12 34"), false);
  assert.equal(isValidUnlockPin("1".repeat(65)), false);

  let list = upsertUnlockPin([], { code: "482913", name: "Win11-PC", os: "Windows 11", hostKey: "aa".repeat(32) }, "258099", 500);
  assert.equal(list.length, 1);
  assert.equal(list[0].code, "482913");
  assert.equal(list[0].unlockPin, "258099");

  list = remember(list, seen("482913", "Win11-PC-Renamed"), 1000);
  assert.equal(list[0].name, "Win11-PC-Renamed");
  assert.equal(list[0].unlockPin, "258099");

  assert.equal(upsertUnlockPin(list, { code: "482913" }, "12a"), list);
  list = upsertUnlockPin(list, { code: "482913" }, null);
  assert.equal(list.length, 1);
  assert.equal(list[0].unlockPin, null);
});

test("本机排除匹配：按 deviceId、hostKey（忽略大小写）与 6 位控制码识别，忽略无效值", () => {
  assert.equal(normalizeDeviceCode(482913), "482913");
  assert.equal(normalizeDeviceCode(12345), "012345");
  assert.equal(normalizeDeviceCode(" 482913 "), "482913");
  assert.equal(normalizeDeviceCode(0), "");
  assert.equal(normalizeDeviceCode("000000"), "");
  assert.equal(normalizeDeviceCode("12345"), "");

  const local = { deviceId: "dev-self", code: 482913, hostKey: "AA11BB22" };

  // Matches owned device by deviceId even when code is 0 or changed
  assert.equal(isLocalDevice({ id: "dev-self", code: 0, hostKey: null }, local), true);
  assert.equal(isLocalDevice({ id: "dev-self", code: "999999", hostKey: "other" }, local), true);

  // Matches by hostKey case-insensitively
  assert.equal(isLocalDevice({ id: "other", code: 999999, hostKey: "aa11bb22" }, local), true);

  // Matches by 6-digit code (number or string)
  assert.equal(isLocalDevice({ code: "482913", hostKey: "cc33" }, local), true);
  assert.equal(isLocalDevice({ code: 482913, hostKey: "cc33" }, local), true);

  // Does not match unrelated devices
  assert.equal(isLocalDevice({ id: "other", code: "123456", hostKey: "cc33" }, local), false);

  // cloudSaved / local rows omit id so they cannot accidentally match deviceId
  assert.equal(isLocalDevice({ code: "123456", hostKey: "cc33" }, local), false);

  // Ignores empty strings, 0, "000000"
  const emptyLocal = { deviceId: " ", code: 0, hostKey: "" };
  assert.equal(isLocalDevice({ id: "", code: "000000", hostKey: "" }, emptyLocal), false);
  assert.equal(isLocalDevice({ id: "dev-self", code: "482913", hostKey: "aa11bb22" }, emptyLocal), false);
});

test("remember 按 hostKey（忽略大小写）去重并保留别名、解锁 PIN 与偏好设置", () => {
  const key = "aa11bb22".repeat(8);
  let list = remember(
    [],
    {
      ...seen("482913", "Studio-PC"),
      hostKey: key,
      prefs: { privacy: true },
    },
    1000,
  );
  list = upsertUnlockPin(list, { code: "482913", hostKey: key }, "258099", 1100);
  list = [
    { ...list[0], alias: "工作室主力机" },
    seen("111222", "Other-PC"),
  ];

  // Same host reconnects / reinstalls with a new control code and uppercase hostKey
  list = remember(
    list,
    {
      ...seen("654321", "Studio-PC-New"),
      hostKey: key.toUpperCase(),
    },
    2000,
  );

  assert.equal(list.length, 2);
  const studio = list.find((d) => d.code === "654321");
  assert.ok(studio);
  assert.equal(list.some((d) => d.code === "482913"), false);
  assert.equal(studio.alias, "工作室主力机");
  assert.equal(studio.unlockPin, "258099");
  assert.deepEqual(studio.prefs, { privacy: true });
});

test("canQuickConnectFromRowEvent 仅在可连接、非编辑、非展开菜单且非交互子元素上允许双击连接", () => {
  const mkNode = (matched: boolean) => ({
    closest(selector: string) {
      assert.equal(selector, ROW_INTERACTIVE_SELECTOR);
      return matched ? {} : null;
    },
  });
  const ok = { canConnect: true, editing: false, menuOpen: false };

  // 可连接行本身或非交互子元素、文本节点允许双击连接
  assert.equal(canQuickConnectFromRowEvent(mkNode(false) as unknown as EventTarget, ok), true);
  assert.equal(
    canQuickConnectFromRowEvent({ parentElement: mkNode(false) } as unknown as EventTarget, ok),
    true,
  );
  assert.equal(canQuickConnectFromRowEvent(null, ok), true);

  // 不可连接 / 重命名中 / 菜单打开时一律禁止
  assert.equal(
    canQuickConnectFromRowEvent(mkNode(false) as unknown as EventTarget, { ...ok, canConnect: false }),
    false,
  );
  assert.equal(
    canQuickConnectFromRowEvent(mkNode(false) as unknown as EventTarget, { ...ok, editing: true }),
    false,
  );
  assert.equal(
    canQuickConnectFromRowEvent(mkNode(false) as unknown as EventTarget, { ...ok, menuOpen: true }),
    false,
  );

  // 点在按钮、输入框、菜单锚点、弹窗或其内部文本节点上不触发整行双击
  assert.equal(canQuickConnectFromRowEvent(mkNode(true) as unknown as EventTarget, ok), false);
  assert.equal(
    canQuickConnectFromRowEvent({ parentElement: mkNode(true) } as unknown as EventTarget, ok),
    false,
  );
});

