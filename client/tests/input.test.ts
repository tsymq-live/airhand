import assert from "node:assert/strict";
import { test } from "node:test";
import { RemoteInput, isLockShortcut, physicalCode } from "../src/lib/input.ts";

function fakeCanvas() {
  const handlers = new Map<string, (e: any) => void>();
  const locks: any[] = [];
  const canvas: any = {
    addEventListener(name: string, fn: (e: any) => void) { handlers.set(name, fn); },
    focus() {},
    setPointerCapture() {},
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 100, height: 100 }),
    requestPointerLock(options?: any) { locks.push(options); return Promise.resolve(); },
  };
  const fire = (name: string, e: any) => handlers.get(name)!({ preventDefault() {}, stopPropagation() {}, ...e });
  return { canvas, fire, locks };
}

function fakeLockDocument(canvas: any) {
  const handlers = new Map<string, () => void>();
  const doc: any = {
    pointerLockElement: null,
    addEventListener(name: string, fn: () => void) { handlers.set(name, fn); },
    exitPointerLock() { doc.pointerLockElement = null; handlers.get("pointerlockchange")?.(); },
  };
  canvas.requestPointerLock = () => {
    doc.pointerLockElement = canvas;
    handlers.get("pointerlockchange")?.();
    return Promise.resolve();
  };
  (globalThis as any).document = doc;
  return () => { delete (globalThis as any).document; };
}

function mkInput(opts: { lockDoc?: any; interactive?: boolean; blank?: boolean } = {}) {
  const batches: any[][] = [];
  const { canvas, fire, locks } = opts.blank
    ? { canvas: { addEventListener() {} } as any, fire: (() => {}) as any, locks: [] as any[] }
    : fakeCanvas();
  opts.lockDoc?.after(fakeLockDocument(canvas));
  const input = new RemoteInput(canvas, () => true, (events) => batches.push(events));
  if (opts.interactive) input.interactive = true;
  return { batches, canvas, fire, locks, input };
}

const ptr = (button: number, buttons: number, clientX = 50, clientY = 50, movementX = 0, movementY = 0) => ({
  button, buttons, clientX, clientY, pointerId: 1, movementX, movementY,
});

test("Ctrl / Command 按左右互换，开关不改变按住的组合或菜单发出的按键", async () => {
  const { canvas, fire } = fakeCanvas();
  const sent: string[] = [];
  const input = new RemoteInput(canvas, () => true, events => {
    for (const e of events) if (e.type === "key") sent.push(`${e.code}${e.down ? "+" : "-"}`);
  });
  input.interactive = true;
  let swap = false;
  input.shouldSwapCtrlCommand = () => swap;
  const down = (code: string, repeat = false) => fire("keydown", { code, repeat });
  const up = (code: string) => fire("keyup", { code });
  down("ControlLeft");
  swap = true;
  down("ControlLeft", true); down("MetaLeft"); up("MetaLeft"); up("ControlLeft");
  await Promise.resolve();
  assert.deepEqual(sent.splice(0), ["ControlLeft+", "ControlLeft+", "MetaLeft+", "MetaLeft-", "ControlLeft-"]);
  for (const side of ["Left", "Right"]) {
    for (const [local, remote] of [["Control", "Meta"], ["Meta", "Control"]]) {
      down(local + side); down("KeyC"); up("KeyC"); up(local + side);
      await Promise.resolve();
      assert.deepEqual(sent.splice(0), [remote + side + "+", "KeyC+", "KeyC-", remote + side + "-"]);
    }
  }
  input.enqueue([{ type: "key", code: "MetaLeft", down: true }, { type: "key", code: "MetaLeft", down: false }], true);
  await Promise.resolve();
  assert.deepEqual(sent, ["MetaLeft+", "MetaLeft-"]);
  input.dispose();
});

test("Caps Lock：状态跟着物理键走，首键、重连、失焦回来都不依赖上一次发送", async () => {
  const { canvas, fire } = fakeCanvas();
  const sent: any[] = [];
  const input = new RemoteInput(canvas, () => true, events => sent.push(...events));
  input.interactive = true;
  input.shouldSyncCapsLock = () => true;
  const key = (code: string, caps: boolean) => ({
    code, getModifierState: (name: string) => name === "CapsLock" && caps,
  });
  // 即使按着 Shift 输出的是小写，也要带 Caps Lock 开着，而不是根据字符反推。
  fire("keydown", { ...key("KeyA", true), shiftKey: true, key: "a" });
  fire("keyup", key("KeyA", true));
  fire("keydown", key("KeyB", true));
  await Promise.resolve();
  assert.deepEqual(sent.splice(0), [
    { type: "key", code: "KeyA", down: true, capsLock: true },
    { type: "key", code: "KeyA", down: false },
    { type: "key", code: "KeyB", down: true, capsLock: true },
  ]);
  fire("keydown", key("CapsLock", true)); // 按下仍报告旧值
  fire("keyup", key("CapsLock", false));
  fire("keydown", key("KeyC", false));
  await Promise.resolve();
  assert.deepEqual(sent.splice(0), [
    { type: "key", code: "CapsLock", down: true, capsLock: true },
    { type: "key", code: "CapsLock", down: false, capsLock: false },
    { type: "key", code: "KeyC", down: true, capsLock: false },
  ]);
  fire("keydown", key("CapsLock", true));
  input.reset();
  fire("keyup", key("CapsLock", true)); // 前一个会话迟到的松开
  fire("keydown", key("KeyA", false));
  fire("blur", {});
  fire("keydown", key("KeyA", true));
  await Promise.resolve();
  assert.deepEqual(sent, [
    { type: "key", code: "KeyA", down: true, capsLock: false },
    { type: "releaseAll" },
    { type: "key", code: "KeyA", down: true, capsLock: true },
  ]);
  input.dispose();
});

test("Caps Lock：不参与同步或取不到状态时保留原按键，不猜测为关", async () => {
  const { canvas, fire } = fakeCanvas();
  const sent: unknown[] = [];
  const input = new RemoteInput(canvas, () => true, events => sent.push(...events));
  input.interactive = true;
  for (const sync of [false, true]) {
    input.shouldSyncCapsLock = () => sync;
    const key = sync ? { code: "CapsLock" } : { code: "CapsLock", getModifierState: () => true };
    fire("keydown", key);
    fire("keyup", key);
    await Promise.resolve();
    assert.deepEqual(sent.splice(0), [
      { type: "key", code: "CapsLock", down: true },
      { type: "key", code: "CapsLock", down: false },
    ]);
  }
  input.dispose();
});

test("Mac 控制端：Caps Lock 开和关各只有一个事件，补全的按键对也带状态", async (t) => {
  t.mock.getter(globalThis, "navigator", () => ({ platform: "MacIntel" } as Navigator));
  const url = new URL("../src/lib/input.ts?mac-caps", import.meta.url);
  const { RemoteInput: MacInput } = await import(url.href) as typeof import("../src/lib/input.ts");
  const { canvas, fire } = fakeCanvas();
  const sent: unknown[] = [];
  const input = new MacInput(canvas, () => true, events => sent.push(...events));
  input.interactive = true;
  input.shouldSyncCapsLock = () => true;
  for (const capsLock of [true, false]) {
    fire(capsLock ? "keydown" : "keyup", { code: "CapsLock", getModifierState: () => capsLock });
    await Promise.resolve();
    assert.deepEqual(sent.splice(0), [
      { type: "key", code: "CapsLock", down: true, capsLock },
      { type: "key", code: "CapsLock", down: false, capsLock },
    ]);
  }
  input.dispose();
});

test("Mac 控制端按本地 Command 清理漏报的 keyup，不跟随远端映射", async (t) => {
  t.mock.getter(globalThis, "navigator", () => ({ platform: "MacIntel" } as Navigator));
  const moduleUrl = new URL("../src/lib/input.ts?mac-controller", import.meta.url);
  const { RemoteInput: MacInput } = await import(moduleUrl.href) as typeof import("../src/lib/input.ts");
  const { canvas, fire } = fakeCanvas();
  const sent: string[] = [];
  const input = new MacInput(canvas, () => true, events => {
    for (const e of events) if (e.type === "key" && !e.down) sent.push(e.code);
  });
  input.interactive = true;
  input.shouldSwapCtrlCommand = () => true;
  fire("keydown", { code: "ControlLeft" }); fire("keydown", { code: "KeyC" });
  fire("keyup", { code: "ControlLeft" });
  await Promise.resolve();
  assert.deepEqual(sent.splice(0), ["MetaLeft"], "本机 Ctrl 不冲刷其他键");
  fire("keyup", { code: "MetaLeft" });
  await Promise.resolve();
  assert.deepEqual(sent, ["KeyC", "ControlLeft"]);
  input.dispose();
});

const LOCK_SHORTCUT = { code: "KeyM", ctrlKey: true, altKey: true, shiftKey: true, metaKey: false, repeat: false };
const ESC = { code: "Escape", repeat: false };

test("pending input cannot leak into a replacement session", async () => {
  const { batches, input } = mkInput({ blank: true });
  input.enqueue([{ type: "key", code: "KeyA", down: true }], true);
  input.reset();
  input.enqueue([{ type: "key", code: "KeyB", down: false }], true);
  await Promise.resolve();
  assert.deepEqual(batches, [[{ type: "key", code: "KeyB", down: false }]]);
  input.dispose();
});

test("mouse moves coalesce, ordered key edges stay in bounded batches", async () => {
  const { batches, input } = mkInput({ blank: true });
  for (let i = 0; i < 1000; i++) input.enqueue([{ type: "mouseMove", x: i / 1000, y: 0 }], false);
  input.enqueue([{ type: "releaseAll" }], true);
  await Promise.resolve();
  assert.equal(batches[0].length, 2);
  for (let i = 0; i < 200; i++) input.enqueue([{ type: "key", code: "KeyA", down: i % 2 === 0 }], true);
  await Promise.resolve();
  assert.ok(batches.every(b => b.length <= 64));
  assert.equal(batches.slice(1).flat().length, 200);
  input.dispose();
});

test("鼠标移动前沿节流：闲着之后的第一下马上发，紧跟着的合并到间隔到了再发", async () => {
  const { batches, input } = mkInput({ blank: true });
  input.enqueue([{ type: "mouseMove", x: 0.1, y: 0 }], false);
  await Promise.resolve();
  assert.deepEqual(batches, [[{ type: "mouseMove", x: 0.1, y: 0 }]]);
  input.enqueue([{ type: "mouseMove", x: 0.2, y: 0 }], false);
  input.enqueue([{ type: "mouseMove", x: 0.3, y: 0 }], false);
  await Promise.resolve();
  assert.equal(batches.length, 1);
  await new Promise((r) => setTimeout(r, 20));
  assert.deepEqual(batches, [[{ type: "mouseMove", x: 0.1, y: 0 }], [{ type: "mouseMove", x: 0.3, y: 0 }]]);
  input.enqueue([{ type: "mouseMove", x: 0.4, y: 0 }], false);
  input.enqueue([{ type: "mouseButton", button: "left", down: true }], true);
  await Promise.resolve();
  assert.deepEqual(batches[2], [{ type: "mouseMove", x: 0.4, y: 0 }, { type: "mouseButton", button: "left", down: true }]);
  input.dispose();
});

test("相对移动加起来，不越过点击", async () => {
  const { batches, input } = mkInput({ blank: true });
  for (let i = 0; i < 10; i++) input.enqueue([{ type: "mouseDelta", dx: 2, dy: -1 }], false);
  input.enqueue([{ type: "mouseButton", button: "right", down: false }], true);
  input.enqueue([{ type: "mouseDelta", dx: 1, dy: 1 }], true);
  await Promise.resolve();
  assert.deepEqual(batches[0], [
    { type: "mouseDelta", dx: 20, dy: -10 },
    { type: "mouseButton", button: "right", down: false },
    { type: "mouseDelta", dx: 1, dy: 1 },
  ]);
  input.dispose();
});

test("被控端光标隐藏时：按着右键就锁定、发相对移动，松开时不带绝对坐标", async () => {
  const { batches, fire, locks, input } = mkInput({ interactive: true });
  let modes = 0;
  input.onModeChange = () => modes++;

  fire("pointerdown", ptr(2, 2, 50, 25));
  await Promise.resolve();
  assert.deepEqual(batches.shift(), [{ type: "mouseMove", x: 0.5, y: 0.25 }, { type: "mouseButton", button: "right", down: true }]);
  assert.equal(input.relative, false);

  input.setRemoteCursorHidden(true);
  assert.equal(input.relative, true);
  assert.deepEqual(locks, [{ unadjustedMovement: true }]);
  assert.equal(modes, 1);

  fire("pointermove", { buttons: 2, movementX: 3.5, movementY: -2, clientX: 99, clientY: 99 });
  fire("pointermove", { buttons: 2, movementX: 0.5, movementY: 0, clientX: 100, clientY: 100 });
  fire("pointermove", { buttons: 3, movementX: 0, movementY: 0, clientX: 100, clientY: 100 });
  fire("pointerup", ptr(2, 1, 100, 100));
  await new Promise((r) => setTimeout(r, 20));
  assert.deepEqual(batches.flat(), [
    { type: "mouseDelta", dx: 4, dy: -2 },
    { type: "mouseButton", button: "left", down: true },
    { type: "mouseButton", button: "right", down: false },
  ]);
  batches.length = 0;

  input.setRemoteCursorHidden(false);
  assert.equal(input.relative, true);
  fire("pointerup", ptr(0, 0, 10, 10, 1, 1));
  assert.equal(input.relative, false);
  assert.equal(modes, 2);
  fire("pointermove", { buttons: 0, movementX: 1, movementY: 1, clientX: 20, clientY: 20 });
  await new Promise((r) => setTimeout(r, 20));
  assert.deepEqual(batches.flat(), [
    { type: "mouseDelta", dx: 1, dy: 1 },
    { type: "mouseButton", button: "left", down: false },
    { type: "mouseMove", x: 0.2, y: 0.2 },
  ]);
  input.dispose();
});

test("按着键时被控端光标来回跳（防御性，见 input.ts 开头）：一直锁定、发相对移动，松开所有键才解除", async (t) => {
  const { batches, canvas, fire, input } = mkInput({ lockDoc: t, interactive: true });
  let lockRequests = 0;
  const request = canvas.requestPointerLock;
  canvas.requestPointerLock = () => { lockRequests++; return request(); };

  fire("pointerdown", ptr(2, 2));
  input.setRemoteCursorHidden(true);
  assert.equal(input.locked, true);
  await Promise.resolve();
  batches.length = 0;

  for (let i = 0; i < 5; i++) {
    input.setRemoteCursorHidden(false);
    assert.equal(input.locked, true);
    assert.equal(input.relative, true);
    fire("pointermove", { buttons: 2, movementX: 2, movementY: 0, clientX: 50, clientY: 50 });
    input.setRemoteCursorHidden(true);
  }
  assert.equal(lockRequests, 1);

  fire("pointerup", ptr(2, 0));
  assert.equal(input.locked, true);
  input.setRemoteCursorHidden(false);
  assert.equal(input.locked, false);

  fire("pointerdown", ptr(2, 2));
  input.setRemoteCursorHidden(true);
  input.setRemoteCursorHidden(false);
  assert.equal(input.locked, true);
  fire("pointerup", ptr(2, 0, 50, 50, 3, 0));
  assert.equal(input.locked, false);
  assert.equal(input.relative, false);
  assert.equal(lockRequests, 2);

  await new Promise((r) => setTimeout(r, 20));
  const sent = batches.flat();
  assert.equal(sent.filter(e => e.type === "mouseDelta").reduce((n, e) => n + e.dx, 0), 13);
  assert.deepEqual(sent.filter(e => e.type !== "mouseDelta"), [
    { type: "mouseButton", button: "right", down: false },
    { type: "mouseMove", x: 0.5, y: 0.5 },
    { type: "mouseButton", button: "right", down: true },
    { type: "mouseButton", button: "right", down: false },
  ]);
  input.dispose();
});

test("锁定时单纯移动的 buttons 是 0（Windows 的 Raw Input）：不当成松开，按键状态只跟着按下 / 松开", async (t) => {
  const { batches, canvas, fire, input } = mkInput({ lockDoc: t, interactive: true });
  let lockRequests = 0;
  const request = canvas.requestPointerLock;
  canvas.requestPointerLock = () => { lockRequests++; return request(); };

  fire("pointerdown", ptr(2, 2));
  fire("pointermove", ptr(-1, 2, 54, 50, 4, 0));
  input.setRemoteCursorHidden(true);
  assert.equal(input.locked, true);
  for (let i = 0; i < 5; i++) {
    fire("pointermove", ptr(-1, 0, 54, 50, 5, 0));
  }
  input.setRemoteCursorHidden(false);
  input.setRemoteCursorHidden(true);
  fire("pointermove", ptr(0, 3, 54, 50));
  fire("pointermove", ptr(-1, 0, 54, 50, 1, 0));
  assert.equal(input.locked, true);
  assert.equal(lockRequests, 1);

  fire("pointermove", ptr(-1, 0, 54, 50));
  fire("pointerup", ptr(0, 2, 54, 50));
  fire("pointerup", ptr(2, 0, 54, 50));
  input.setRemoteCursorHidden(false);
  assert.equal(input.locked, false);

  await new Promise((r) => setTimeout(r, 20));
  const sent = batches.flat();
  assert.deepEqual(sent.filter(e => e.type === "mouseButton"), [
    { type: "mouseButton", button: "right", down: true },
    { type: "mouseButton", button: "left", down: true },
    { type: "mouseButton", button: "left", down: false },
    { type: "mouseButton", button: "right", down: false },
  ]);
  assert.equal(sent.filter(e => e.type === "mouseDelta").reduce((n, e) => n + e.dx, 0), 26);
  input.dispose();
});

test("按着键时失去焦点（全部松开）：按着键期间出现的光标也就算数了", (t) => {
  const { fire, input } = mkInput({ lockDoc: t, interactive: true });
  fire("pointerdown", ptr(2, 2, 0, 0));
  input.setRemoteCursorHidden(true);
  input.setRemoteCursorHidden(false);
  assert.equal(input.locked, true);
  fire("blur", {});
  assert.equal(input.locked, false);
  assert.equal(input.relative, false);
  input.dispose();
});

test("右 Shift 没有 code（Windows 11 + 微软输入法下的 Chromium）：当成 ShiftRight 发，按下、松开都是", async () => {
  const { batches, fire, input } = mkInput({ interactive: true });
  const rshift = { key: "Shift", code: "", location: 0, repeat: false };
  fire("keydown", rshift);
  fire("keydown", { key: "!", code: "Digit1", location: 0, repeat: false });
  fire("keyup", { key: "!", code: "Digit1", location: 0, repeat: false });
  fire("keydown", { ...rshift, repeat: true });
  fire("keyup", rshift);
  fire("keydown", { key: "Unidentified", code: "", location: 0, repeat: false });
  await Promise.resolve();
  assert.deepEqual(batches.flat(), [
    { type: "key", code: "ShiftRight", down: true },
    { type: "key", code: "Digit1", down: true },
    { type: "key", code: "Digit1", down: false },
    { type: "key", code: "ShiftRight", down: true },
    { type: "key", code: "ShiftRight", down: false },
  ]);
  assert.equal(physicalCode({ key: "Shift", code: "", location: 1 } as KeyboardEvent), "ShiftLeft");
  assert.equal(physicalCode({ key: "Shift", code: "ShiftLeft", location: 1 } as KeyboardEvent), "ShiftLeft");
  input.dispose();
});

test("Ctrl+Alt+Shift+M 进入 / 退出游戏模式（退出时回到之前的模式），快捷键不发给被控端", async () => {
  const { batches, fire, locks, input } = mkInput({ interactive: true });
  const modes: string[] = [];
  input.onMouseMode = (m) => modes.push(m);
  assert.equal(input.mode, "auto");
  input.setMode("desktop");
  assert.ok(isLockShortcut(LOCK_SHORTCUT as KeyboardEvent));
  fire("keydown", LOCK_SHORTCUT);
  fire("keyup", LOCK_SHORTCUT);
  await Promise.resolve();
  assert.equal(input.mode, "game");
  assert.deepEqual(locks, [{ unadjustedMovement: true }]);
  assert.equal(input.gamePaused, true);
  assert.deepEqual(batches, []);
  fire("keydown", LOCK_SHORTCUT);
  assert.equal(input.mode, "desktop");
  assert.deepEqual(modes, ["desktop", "game", "desktop"]);
  input.setMode("game", false);
  assert.deepEqual(modes, ["desktop", "game", "desktop"]);
  input.dispose();
});

test("游戏模式：一直锁定、只发移动量，不管对方的光标；放开之后鼠标什么也不发，点一下画面重新锁定（这一下不发）", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { batches, fire, input } = mkInput({ lockDoc: t, interactive: true });
  input.setMode("game");
  assert.equal(input.locked, true);
  assert.equal(input.relative, true);
  input.setRemoteCursorHidden(true);
  input.setRemoteCursorHidden(false);
  assert.equal(input.locked, true);
  fire("pointermove", ptr(-1, 0, 5, 5, 3, -1));
  fire("pointerdown", ptr(0, 1, 5, 5));
  fire("pointerup", ptr(0, 0, 5, 5));

  fire("keydown", ESC);
  t.mock.timers.tick(1000);
  assert.equal(input.locked, false);
  assert.equal(input.gamePaused, true);
  assert.equal(input.mode, "game");
  fire("keyup", ESC);
  fire("pointermove", ptr(-1, 0, 5, 5, 9, 9));
  fire("wheel", { deltaX: 0, deltaY: 100, deltaMode: 0 });
  fire("pointerdown", ptr(0, 1, 5, 5));
  assert.equal(input.locked, true);
  fire("pointerup", ptr(0, 0, 5, 5));
  fire("pointermove", ptr(-1, 0, 5, 5, 2, 0));
  t.mock.timers.tick(20);
  await Promise.resolve();
  assert.deepEqual(batches.flat(), [
    { type: "mouseDelta", dx: 3, dy: -1 },
    { type: "mouseButton", button: "left", down: true },
    { type: "mouseButton", button: "left", down: false },
    { type: "key", code: "Escape", down: true },
    { type: "key", code: "Escape", down: false },
    { type: "mouseDelta", dx: 2, dy: 0 },
  ]);

  input.setMode("desktop");
  assert.equal(input.locked, false);
  assert.equal(input.relative, false);
  input.dispose();
});

test("桌面模式：对方隐藏了光标也发绝对坐标、不锁定；换回自动模式就按对方的光标来", async (t) => {
  const { batches, fire, input } = mkInput({ lockDoc: t, interactive: true });
  input.setMode("desktop");
  input.setRemoteCursorHidden(true);
  fire("pointerdown", ptr(2, 2, 50, 25));
  assert.equal(input.locked, false);
  assert.equal(input.relative, false);
  await Promise.resolve();
  assert.deepEqual(batches.flat(), [{ type: "mouseMove", x: 0.5, y: 0.25 }, { type: "mouseButton", button: "right", down: true }]);
  fire("pointerup", ptr(2, 0, 50, 25));
  input.setMode("auto");
  assert.equal(input.relative, true);
  input.dispose();
});

test("全屏时 Esc 交给了网页：锁定时短按照常发给对方，长按在本地解除，按住时不发自动重复", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { batches, fire, input } = mkInput({ lockDoc: t, interactive: true });
  fire("keydown", LOCK_SHORTCUT);
  fire("keyup", LOCK_SHORTCUT);
  assert.equal(input.mode, "game");
  assert.equal(input.locked, true);
  const escEdges = [{ type: "key", code: "Escape", down: true }, { type: "key", code: "Escape", down: false }];

  fire("keydown", ESC);
  t.mock.timers.tick(500);
  fire("keyup", ESC);
  t.mock.timers.tick(1000);
  await Promise.resolve();
  assert.equal(input.locked, true);
  assert.deepEqual(batches.flat(), escEdges);
  batches.length = 0;

  fire("keydown", ESC);
  fire("keydown", { ...ESC, repeat: true });
  t.mock.timers.tick(999);
  assert.equal(input.locked, true);
  t.mock.timers.tick(1);
  assert.equal(input.locked, false);
  assert.equal(input.relative, false);
  assert.equal(input.gamePaused, true);
  fire("keydown", { ...ESC, repeat: true });
  fire("keyup", ESC);
  await Promise.resolve();
  assert.deepEqual(batches.flat(), escEdges);
  input.dispose();
});

test("长按 Esc 也能放开自动锁定（被控端光标隐藏着），点一下又锁定", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { fire, input } = mkInput({ lockDoc: t, interactive: true });
  input.setRemoteCursorHidden(true);
  fire("pointerdown", ptr(0, 1, 0, 0));
  fire("pointerup", ptr(0, 0, 0, 0));
  assert.equal(input.locked, true);
  assert.equal(input.mode, "auto");

  fire("keydown", ESC);
  t.mock.timers.tick(1000);
  fire("keyup", ESC);
  assert.equal(input.locked, false);
  assert.equal(input.relative, false);

  fire("pointerdown", ptr(0, 1, 0, 0));
  assert.equal(input.locked, true);
  input.dispose();
});

test("resolveKeyMap 与 classifyHotkey 正确拦截本机热键并映射组合键", async () => {
  const { canvas, fire } = fakeCanvas();
  const events: any[] = [];
  let prevented = 0;
  let stopped = 0;
  let consoleCalls = 0;
  let fullscreenCalls = 0;
  const handlers = new Map<string, (e: any) => void>();
  const customCanvas: any = {
    ...canvas,
    addEventListener(name: string, fn: (e: any) => void) {
      handlers.set(name, fn);
      canvas.addEventListener(name, fn);
    },
  };
  const send = (batch: any[]) => events.push(...batch);
  const input = new RemoteInput(customCanvas, () => true, send);
  input.interactive = true;

  let activeMap: ReadonlyMap<string, string> = new Map([
    ["AltLeft", "MetaLeft"],
    ["CapsLock", "ControlLeft"],
  ]);
  input.resolveKeyMap = () => activeMap;
  input.classifyHotkey = (e) => {
    if (e.code === "Tab" && e.altKey) return "local-system";
    if (e.code === "KeyT" && e.ctrlKey) return "local-console";
    if (e.code === "F11") return "local-fullscreen";
    return "passthrough";
  };
  input.onLocalConsoleShortcut = () => { consoleCalls++; };
  input.onLocalFullscreen = () => { fullscreenCalls++; };

  const dispatch = (name: string, e: any) => {
    handlers.get(name)!({
      repeat: false,
      preventDefault() { prevented++; },
      stopPropagation() { stopped++; },
      ...e,
    });
  };

  dispatch("keydown", { code: "CapsLock" });
  activeMap = new Map();
  dispatch("keyup", { code: "CapsLock" });
  await Promise.resolve();
  assert.deepEqual(events.splice(0), [
    { type: "key", code: "ControlLeft", down: true },
    { type: "key", code: "ControlLeft", down: false },
  ]);

  dispatch("keydown", { code: "AltLeft" });
  prevented = 0;
  dispatch("keydown", { code: "Tab", altKey: true });
  dispatch("keyup", { code: "Tab", altKey: true });
  await Promise.resolve();
  assert.equal(prevented, 0);
  assert.ok(events.some((e) => e.type === "releaseAll"));
  assert.equal(events.some((e) => e.code === "Tab"), false);
  events.length = 0;

  prevented = 0;
  dispatch("keydown", { code: "KeyT", ctrlKey: true });
  dispatch("keyup", { code: "KeyT", ctrlKey: true });
  await Promise.resolve();
  assert.equal(prevented, 1);
  assert.equal(consoleCalls, 1);
  assert.ok(events.some((e) => e.type === "releaseAll"));
  events.length = 0;

  prevented = 0;
  dispatch("keydown", { code: "F11" });
  dispatch("keyup", { code: "F11" });
  await Promise.resolve();
  assert.equal(prevented, 1);
  assert.equal(fullscreenCalls, 1);
  assert.ok(events.some((e) => e.type === "releaseAll"));

  input.dispose();
  void fire;
  void stopped;
});

test("locate 返回 null 时丢弃悬空 mouseMove 但保留按键抬起边沿", async () => {
  const batches: any[][] = [];
  const { canvas, fire } = fakeCanvas();
  let loc: { x: number; y: number; stream: number } | null = null;
  const input = new RemoteInput(canvas, () => true, (events) => batches.push(events), () => loc);
  input.interactive = true;

  fire("pointermove", ptr(0, 0, 50, 50));
  await Promise.resolve();
  assert.deepEqual(batches, [], "无命中画布时不落回 (0, 0)");

  loc = { x: 0.5, y: 0.5, stream: 0 };
  fire("pointerdown", ptr(0, 1, 50, 50));
  await Promise.resolve();
  assert.deepEqual(batches.splice(0), [[
    { type: "mouseMove", x: 0.5, y: 0.5 },
    { type: "mouseButton", button: "left", down: true },
  ]]);

  loc = null;
  fire("pointerup", ptr(0, 0, 200, 200));
  await Promise.resolve();
  assert.deepEqual(batches, [[{ type: "mouseButton", button: "left", down: false }]]);
  input.dispose();
});

test("本地热键先 releaseAll 再标记 swallowed，热键本身的 keyup 仍被吞掉不发给远端", async () => {
  const { batches, fire, input } = mkInput({ interactive: true });
  input.classifyHotkey = (e) => (e.code === "KeyT" && e.ctrlKey ? "local-console" : "passthrough");
  let consoleCalls = 0;
  input.onLocalConsoleShortcut = () => { consoleCalls++; };

  fire("keydown", { code: "KeyA", repeat: false });
  fire("keydown", { code: "KeyT", ctrlKey: true, repeat: false });
  fire("keyup", { code: "KeyT", ctrlKey: true });
  await Promise.resolve();

  const flat = batches.flat();
  assert.equal(consoleCalls, 1);
  assert.ok(flat.some((e) => e.type === "releaseAll"));
  assert.equal(flat.some((e) => e.type === "key" && e.code === "KeyT"), false);
  input.dispose();
});

test("keyup、releaseAll 与 reset 都会取消未触发的粘贴按键定时器", async () => {
  const { batches, fire, input } = mkInput({ interactive: true });
  input.onPaste = () => {};

  fire("keydown", { code: "KeyV", ctrlKey: true, repeat: false });
  fire("keyup", { code: "KeyV", ctrlKey: true });
  await new Promise((r) => setTimeout(r, 15));
  assert.deepEqual(batches, []);

  fire("keydown", { code: "KeyV", ctrlKey: true, repeat: false });
  input.releaseAll();
  await new Promise((r) => setTimeout(r, 15));
  assert.deepEqual(batches.splice(0), [[{ type: "releaseAll" }]]);

  fire("keydown", { code: "KeyV", ctrlKey: true, repeat: false });
  input.reset();
  await new Promise((r) => setTimeout(r, 15));
  assert.deepEqual(batches, []);

  input.dispose();
});

test("handleNativeKey 转发 Win+C / Win+V 并跟随 resolveKeyMap，混合组合键正确释放", async () => {
  const { batches, fire, input } = mkInput({ interactive: true });
  let map: ReadonlyMap<string, string> = new Map();
  input.resolveKeyMap = () => map;

  const native = (code: string, down: boolean, mods: Partial<{ ctrlKey: boolean; altKey: boolean; shiftKey: boolean; metaKey: boolean; repeat: boolean }> = {}) =>
    input.handleNativeKey({
      code,
      down,
      repeat: false,
      ctrlKey: false,
      altKey: false,
      shiftKey: false,
      metaKey: false,
      ...mods,
    });

  // 默认映射：Win+C / Win+V -> MetaLeft + KeyC / KeyV（对应 macOS Cmd+C / Cmd+V）
  native("MetaLeft", true, { metaKey: true });
  native("KeyC", true, { metaKey: true });
  native("KeyC", false, { metaKey: true });
  native("KeyV", true, { metaKey: true });
  native("KeyV", false, { metaKey: true });
  native("MetaLeft", false, { metaKey: false });
  await Promise.resolve();
  assert.deepEqual(batches.flat(), [
    { type: "key", code: "MetaLeft", down: true },
    { type: "key", code: "KeyC", down: true },
    { type: "key", code: "KeyC", down: false },
    { type: "key", code: "KeyV", down: true },
    { type: "key", code: "KeyV", down: false },
    { type: "key", code: "MetaLeft", down: false },
  ]);
  batches.length = 0;

  // 自定义映射：MetaLeft -> ControlLeft，松开后重置 chordMap
  map = new Map([["MetaLeft", "ControlLeft"]]);
  native("MetaLeft", true, { metaKey: true });
  map = new Map();
  native("KeyC", true, { metaKey: true });
  native("KeyC", false, { metaKey: true });
  native("MetaLeft", false, { metaKey: false });
  native("MetaLeft", true, { metaKey: true });
  native("MetaLeft", false, { metaKey: false });
  await Promise.resolve();
  assert.deepEqual(batches.flat(), [
    { type: "key", code: "ControlLeft", down: true },
    { type: "key", code: "KeyC", down: true },
    { type: "key", code: "KeyC", down: false },
    { type: "key", code: "ControlLeft", down: false },
    { type: "key", code: "MetaLeft", down: true },
    { type: "key", code: "MetaLeft", down: false },
  ]);
  batches.length = 0;

  // 混合组合键：DOM 按下 ShiftLeft + native 按下 MetaLeft + native 按下 KeyZ
  fire("keydown", { code: "ShiftLeft", repeat: false });
  native("MetaLeft", true, { shiftKey: true, metaKey: true });
  native("KeyZ", true, { shiftKey: true, metaKey: true });
  native("KeyZ", false, { shiftKey: true, metaKey: true });
  native("MetaLeft", false, { shiftKey: true, metaKey: false });
  fire("keyup", { code: "ShiftLeft" });
  await Promise.resolve();
  assert.deepEqual(batches.flat(), [
    { type: "key", code: "ShiftLeft", down: true },
    { type: "key", code: "MetaLeft", down: true },
    { type: "key", code: "KeyZ", down: true },
    { type: "key", code: "KeyZ", down: false },
    { type: "key", code: "MetaLeft", down: false },
    { type: "key", code: "ShiftLeft", down: false },
  ]);

  input.dispose();
});

test("onCaptureChange 跟随 focus/blur、interactive、reset 与窗口 focus/blur 正确武装与解除", async () => {
  const canvasHandlers = new Map<string, (e: any) => void>();
  const winHandlers = new Map<string, (e: any) => void>();
  let hasFocus = true;
  const doc: any = {
    activeElement: null,
    hasFocus: () => hasFocus,
    addEventListener() {},
    defaultView: {
      addEventListener(name: string, fn: (e: any) => void) { winHandlers.set(name, fn); },
    },
  };
  const canvas: any = {
    ownerDocument: doc,
    addEventListener(name: string, fn: (e: any) => void) { canvasHandlers.set(name, fn); },
    focus() {},
    setPointerCapture() {},
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 100, height: 100 }),
  };

  let connected = true;
  const states: boolean[] = [];
  const batches: any[][] = [];
  const input = new RemoteInput(canvas, () => connected, (evs) => batches.push(evs));
  input.onCaptureChange = (active) => states.push(active);

  doc.activeElement = canvas;
  input.interactive = true;
  assert.deepEqual(states, [true]);

  // 长按 Esc 退出接管不一定触发 blur，再次点击后才恢复。
  input.setNativeCaptureAllowed(false);
  input.setNativeCaptureAllowed(false);
  input.setNativeCaptureAllowed(true);
  assert.deepEqual(states.splice(1), [false, true]);

  hasFocus = false;
  winHandlers.get("blur")!({});
  assert.deepEqual(states, [true, false]);

  hasFocus = true;
  winHandlers.get("focus")!({});
  assert.deepEqual(states, [true, false, true]);

  doc.activeElement = null;
  canvasHandlers.get("blur")!({});
  assert.deepEqual(states, [true, false, true, false]);

  doc.activeElement = canvas;
  canvasHandlers.get("focus")!({});
  assert.deepEqual(states, [true, false, true, false, true]);

  input.reset();
  assert.deepEqual(states, [true, false, true, false, true, false]);

  input.interactive = false;
  canvasHandlers.get("focus")!({});
  assert.deepEqual(states, [true, false, true, false, true, false]);

  // 非交互态（如后台标签）窗口失焦时不发送多余的 releaseAll
  await Promise.resolve();
  batches.length = 0;
  winHandlers.get("blur")!({});
  await Promise.resolve();
  assert.deepEqual(batches, []);

  connected = false;
  input.interactive = true;
  assert.deepEqual(states, [true, false, true, false, true, false]);

  input.dispose();
});

test("remote application IME anchors before focus in scaled screen coordinates and ignores hover", () => {
  const { input, canvas, fire } = mkInput({ interactive: true });
  canvas.getBoundingClientRect = () => ({ left: 180, top: 40, width: 800, height: 500 });
  const events: unknown[] = [];
  (input as any).ime = {
    position: (x: number, y: number) => events.push([x, y]),
    field: { focus: () => events.push("focus") },
  };
  fire("pointerdown", ptr(0, 1, 380, 490));
  fire("pointerup", ptr(0, 0, 380, 490));
  fire("pointermove", ptr(-1, 0, 700, 220));
  assert.deepEqual(events, [[0.25, 0.9], "focus"]);
});
