import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applyStickDeadzone,
  BUTTONS,
  changed,
  defaultGamepadSettings,
  GamepadHub,
  padEvent,
  readPad,
  sanitizeGamepadSettings,
  STICK_STEP,
  type GamepadTarget,
} from "../src/lib/gamepad.ts";
import type { InputEvent } from "../src/lib/api.ts";

function fakePad(index: number, id = `pad ${index}`) {
  const buttons = Array.from({ length: 17 }, () => ({ pressed: false, value: 0 }));
  const axes = [0, 0, 0, 0];
  const effects: { large: number; small: number }[] = [];
  const pad: any = {
    index, id, connected: true, mapping: "standard", buttons, axes,
    vibrationActuator: {
      playEffect: async (_type: string, p: any) => effects.push({ large: p.strongMagnitude, small: p.weakMagnitude }),
    },
    press(i: number, down = true) { buttons[i] = { pressed: down, value: down ? 1 : 0 }; },
    effects,
  };
  return pad;
}

function target() {
  const got: [InputEvent[], boolean][] = [];
  const t: GamepadTarget & { got: typeof got } = { got, gamepadInput: (e, urgent) => got.push([e, urgent]) };
  return t;
}

test("标准布局按 XInput 读：按钮的位、扳机 0-255、Y 轴反过来", () => {
  const p = fakePad(0);
  p.press(0);
  p.press(5);
  p.press(12);
  p.press(16);
  p.buttons[6] = { pressed: false, value: 0.5 };
  p.buttons[7] = { pressed: true, value: 0 };
  p.axes.splice(0, 4, -1, -1, 1, 1);
  assert.deepEqual(readPad(p), {
    buttons: BUTTONS.a | BUTTONS.rightShoulder | BUTTONS.dpadUp | BUTTONS.guide,
    leftTrigger: 128,
    rightTrigger: 255,
    leftX: -32768,
    leftY: 32767,
    rightX: 32767,
    rightY: -32768,
  });
  assert.deepEqual(readPad({ buttons: [{ pressed: true, value: 1 }], axes: [] }), {
    buttons: BUTTONS.a, leftTrigger: 0, rightTrigger: 0, leftX: 0, leftY: 0, rightX: 0, rightY: 0,
  });
});

test("变了才发：摇杆的小抖动不算，回到正中间算；是 0 的字段不写", () => {
  const rest = readPad(fakePad(0));
  assert.equal(changed(null, rest), true);
  assert.equal(changed(rest, { ...rest, leftX: STICK_STEP - 1 }), true, "离开正中间");
  const off = { ...rest, leftX: 1000 };
  assert.equal(changed(off, { ...off, leftX: 1000 + STICK_STEP - 1 }), false);
  assert.equal(changed(off, { ...off, leftX: 1000 + STICK_STEP }), true);
  assert.equal(changed(off, { ...off, leftTrigger: 1 }), true);
  assert.equal(changed(off, { ...off, buttons: BUTTONS.b }), true);
  assert.deepEqual(padEvent(2, { ...rest, buttons: BUTTONS.x, rightY: -5 }), { type: "gamepad", pad: 2, buttons: BUTTONS.x, rightY: -5 });
});

test("交给正在操作的会话：编号按接上的先后，变了才发，按钮马上发；拔掉了告诉对方；换了会话重新发完整的", () => {
  const pads: any[] = [fakePad(3), fakePad(0)];
  const hub = new GamepadHub({ getGamepads: () => pads });
  const a = target();
  hub.claim(a);
  assert.deepEqual(a.got[0], [[{ type: "gamepadRemoved", pad: 2 }, { type: "gamepadRemoved", pad: 3 }], true]);
  assert.deepEqual(a.got[1], [[{ type: "gamepad", pad: 0 }, { type: "gamepad", pad: 1 }], true]);
  assert.deepEqual(hub.pads.map((p) => [p.pad, p.name]), [[0, "pad 3"], [1, "pad 0"]]);
  hub.poll();
  assert.equal(a.got.length, 2, "没变不发");
  pads[0].axes[0] = 0.5;
  hub.poll();
  assert.deepEqual(a.got[2], [[{ type: "gamepad", pad: 0, leftX: 16384 }], false]);
  pads[1].press(1);
  hub.poll();
  assert.deepEqual(a.got[3], [[{ type: "gamepad", pad: 1, buttons: BUTTONS.b }], true]);
  pads.splice(0, 1);
  hub.poll();
  assert.deepEqual(a.got[4], [[{ type: "gamepadRemoved", pad: 0 }], true]);
  pads.push(fakePad(5));
  hub.poll();
  assert.deepEqual(a.got[5], [[{ type: "gamepad", pad: 0 }], true]);
  const b = target();
  hub.claim(b);
  assert.deepEqual(b.got[0], [[{ type: "gamepadRemoved", pad: 2 }, { type: "gamepadRemoved", pad: 3 }], true]);
  assert.deepEqual(b.got[1], [[{ type: "gamepad", pad: 0 }, { type: "gamepad", pad: 1, buttons: BUTTONS.b }], true]);
  pads[0].press(0);
  hub.poll();
  assert.equal(a.got.length, 7);
  assert.deepEqual(a.got[6], [[{ type: "gamepad", pad: 1 }], true]);
  hub.resync(b);
  hub.poll();
  assert.deepEqual(b.got.at(-1), [[{ type: "gamepad", pad: 0 }, { type: "gamepad", pad: 1, buttons: BUTTONS.a | BUTTONS.b }], true]);
  hub.release(b);
  assert.deepEqual(b.got.at(-1), [[{ type: "gamepad", pad: 1 }], true]);
  pads[0].press(2);
  hub.poll();
  assert.equal(b.got.length, 5, "放开之后不再收");
  hub.claim(a);
  hub.release(a);
  assert.deepEqual(a.got.at(-1), [[{ type: "gamepad", pad: 1 }], true], "按着的放回原位");
});

test("震动：只认正在操作的会话的；震着时定时重新放；换了会话、拔掉时停下", () => {
  const pad = fakePad(0);
  const hub = new GamepadHub({ getGamepads: () => [pad] });
  const a = target();
  const b = target();
  hub.claim(a);
  hub.rumble(b, 0, 255, 0);
  assert.deepEqual(pad.effects, [], "不是在操作的会话");
  hub.rumble(a, 0, 255, 51);
  assert.deepEqual(pad.effects, [{ large: 1, small: 0.2 }]);
  hub.rumble(a, 0, 0, 0);
  assert.deepEqual(pad.effects.at(-1), { large: 0, small: 0 });
  hub.rumble(a, 0, 128, 0);
  hub.claim(b);
  assert.deepEqual(pad.effects.at(-1), { large: 0, small: 0 }, "换了会话：停下");
  hub.release(b);
});

test("标签页隐藏（visibilitychange -> hidden）：归零输入并停止震动，但保持目标会话认领状态", () => {
  const prevDoc = (globalThis as any).document;
  const listeners = new Map<string, () => void>();
  const doc: any = {
    visibilityState: "visible",
    addEventListener(name: string, fn: () => void) { listeners.set(name, fn); },
  };
  (globalThis as any).document = doc;
  const pad = fakePad(0);
  const hub = new GamepadHub({ getGamepads: () => [pad] });
  const a = target();
  try {
    hub.claim(a);
    pad.press(0, true);
    hub.poll();
    assert.deepEqual(a.got.at(-1), [[{ type: "gamepad", pad: 0, buttons: BUTTONS.a }], true]);
    hub.rumble(a, 0, 255, 51);
    assert.deepEqual(pad.effects.at(-1), { large: 1, small: 0.2 });

    const beforeHidden = a.got.length;
    doc.visibilityState = "hidden";
    listeners.get("visibilitychange")?.();
    assert.equal(a.got.length, beforeHidden + 1);
    assert.deepEqual(a.got.at(-1), [[{ type: "gamepad", pad: 0 }], true]);
    assert.equal(pad.effects.at(-1)?.large, 0);
    assert.equal(pad.effects.at(-1)?.small, 0);

    doc.visibilityState = "visible";
    pad.press(1, true);
    hub.poll();
    assert.deepEqual(a.got.at(-1), [[{ type: "gamepad", pad: 0, buttons: BUTTONS.a | BUTTONS.b }], true]);
  } finally {
    hub.release(a);
    if (prevDoc === undefined) delete (globalThis as any).document;
    else (globalThis as any).document = prevDoc;
  }
});

test("sanitizeGamepadSettings 裁剪越界参数与非有限数值", () => {
  assert.deepEqual(defaultGamepadSettings(), { rumbleEnabled: true, rumbleIntensity: 100, deadzone: 0 });
  assert.deepEqual(sanitizeGamepadSettings(null), { rumbleEnabled: true, rumbleIntensity: 100, deadzone: 0 });
  assert.deepEqual(
    sanitizeGamepadSettings({ rumbleEnabled: false, rumbleIntensity: 140.4, deadzone: 99 }),
    { rumbleEnabled: false, rumbleIntensity: 100, deadzone: 25 },
  );
  assert.deepEqual(
    sanitizeGamepadSettings({ rumbleIntensity: -10, deadzone: -3 }),
    { rumbleEnabled: true, rumbleIntensity: 0, deadzone: 0 },
  );
  assert.deepEqual(
    sanitizeGamepadSettings({ rumbleIntensity: Number.NaN, deadzone: Number.POSITIVE_INFINITY }),
    { rumbleEnabled: true, rumbleIntensity: 100, deadzone: 0 },
  );
});

test("径向死区过滤微漂移并平滑重映射有效行程", () => {
  assert.deepEqual(applyStickDeadzone(0.5, -0.5, 0), [16384, -16384]);
  assert.deepEqual(applyStickDeadzone(0.06, 0.06, 10), [0, 0]);
  assert.deepEqual(applyStickDeadzone(0.55, 0, 10), [16384, 0]);

  const diag = applyStickDeadzone(0.6, 0.8, 10);
  assert.equal(diag[0], Math.round(0.6 * 32767));
  assert.equal(diag[1], Math.round(0.8 * 32767));

  const p = fakePad(0);
  p.axes.splice(0, 4, 0.05, -0.05, 0.55, 0);
  const state = readPad(p, 10);
  assert.equal(state.leftX, 0);
  assert.equal(state.leftY, 0);
  assert.equal(state.rightX, 16384);
  assert.equal(state.rightY, 0);
});

test("GamepadHub 设置同步：缩放震动、实时更新/关闭震动、testRumble 与 inspect", () => {
  const pad = fakePad(0);
  const hub = new GamepadHub({ getGamepads: () => [pad] });
  const t = target();
  hub.setSettings({ rumbleEnabled: true, rumbleIntensity: 50, deadzone: 10 });
  hub.claim(t);

  hub.rumble(t, 0, 255, 51);
  assert.deepEqual(pad.effects.at(-1), { large: 0.5, small: 0.1 });

  hub.setSettings({ rumbleEnabled: true, rumbleIntensity: 20, deadzone: 10 });
  assert.ok(Math.abs(pad.effects.at(-1)!.large - 0.2) < 1e-6);
  assert.ok(Math.abs(pad.effects.at(-1)!.small - 0.04) < 1e-6);

  hub.setSettings({ rumbleEnabled: false, rumbleIntensity: 20, deadzone: 10 });
  assert.deepEqual(pad.effects.at(-1), { large: 0, small: 0 });
  assert.equal(hub.testRumble(0), false);

  hub.setSettings({ rumbleEnabled: true, rumbleIntensity: 80, deadzone: 10 });
  assert.ok(Math.abs(pad.effects.at(-1)!.large - 0.8) < 1e-6);
  assert.equal(hub.testRumble(0), true);
  assert.ok(Math.abs(pad.effects.at(-1)!.large - 0.6) < 1e-6);
  assert.ok(Math.abs(pad.effects.at(-1)!.small - 0.4) < 1e-6);

  pad.axes.splice(0, 4, 0.05, -0.05, 0.55, -0.5);
  pad.press(0, true);
  const inspected = hub.inspect();
  assert.equal(inspected.length, 1);
  assert.equal(inspected[0].rawLeftX, 0.05);
  assert.equal(inspected[0].rawLeftY, 0.05);
  assert.equal(inspected[0].state.leftX, 0);
  assert.equal(inspected[0].state.leftY, 0);
  assert.equal(inspected[0].state.buttons, BUTTONS.a);
  assert.ok(inspected[0].state.rightX > 0);
  assert.ok(inspected[0].state.rightY > 0);

  hub.release(t);
});

