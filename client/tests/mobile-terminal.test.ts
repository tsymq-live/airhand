import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

type Mods = { ctrl?: boolean; alt?: boolean; shift?: boolean };
type Keys = {
  key(name: string, mods?: Mods, appCursor?: boolean): string | null;
  text(s: string, mods?: Mods): string;
};

function load(): Keys {
  const ctx: { globalThis?: unknown; AirhandKeys?: Keys } = {};
  ctx.globalThis = ctx;
  runInNewContext(readFileSync(new URL("../mobile-terminal/keys.js", import.meta.url), "utf8"), ctx);
  return ctx.AirhandKeys!;
}

const keys = load();

test("方向键跟着应用光标键模式，带修饰键时是 CSI 1;m", () => {
  assert.equal(keys.key("ArrowUp"), "\x1b[A");
  assert.equal(keys.key("ArrowUp", {}, true), "\x1bOA");
  assert.equal(keys.key("ArrowLeft", { ctrl: true }), "\x1b[1;5D");
  assert.equal(keys.key("ArrowRight", { shift: true, alt: true }, true), "\x1b[1;4C");
  assert.equal(keys.key("Home"), "\x1b[H");
  assert.equal(keys.key("End", {}, true), "\x1bOF");
});

test("编辑键、翻页键、功能键", () => {
  assert.equal(keys.key("Delete"), "\x1b[3~");
  assert.equal(keys.key("PageUp", { ctrl: true }), "\x1b[5;5~");
  assert.equal(keys.key("F1"), "\x1bOP");
  assert.equal(keys.key("F4", { shift: true }), "\x1b[1;2S");
  assert.equal(keys.key("F5"), "\x1b[15~");
  assert.equal(keys.key("F12"), "\x1b[24~");
  assert.equal(keys.key("Nope"), null);
});

test("Esc、Tab、回车、退格", () => {
  assert.equal(keys.key("Escape"), "\x1b");
  assert.equal(keys.key("Tab"), "\t");
  assert.equal(keys.key("Tab", { shift: true }), "\x1b[Z");
  assert.equal(keys.key("Enter"), "\r");
  assert.equal(keys.key("Enter", { alt: true }), "\x1b\r");
  assert.equal(keys.key("Backspace"), "\x7f");
  assert.equal(keys.key("Backspace", { ctrl: true }), "\b");
  assert.equal(keys.key("Backspace", { alt: true }), "\x1b\x7f");
});

test("打的字：换行变成回车，Ctrl 换成控制字符，Alt 前面加 ESC", () => {
  assert.equal(keys.text("ls -la\n"), "ls -la\r");
  assert.equal(keys.text("你好🙂"), "你好🙂");
  assert.equal(keys.text("c", { ctrl: true }), "\x03");
  assert.equal(keys.text("C", { ctrl: true }), "\x03");
  assert.equal(keys.text("[", { ctrl: true }), "\x1b");
  assert.equal(keys.text(" ", { ctrl: true }), "\x00");
  assert.equal(keys.text("?", { ctrl: true }), "\x7f");
  assert.equal(keys.text("b", { alt: true }), "\x1bb");
  assert.equal(keys.text("x", { ctrl: true, alt: true }), "\x1b\x18");
  assert.equal(keys.text("好", { ctrl: true }), "好");
  assert.equal(keys.text("A", { shift: true }), "A");
});

function loadTerminal(android = true) {
  const active = { type: "normal", baseY: 4, viewportY: 4, cursorX: 0, cursorY: 0 };
  const messages: unknown[] = [];
  const events: string[] = [];
  const writes: string[] = [];
  let cursorBlink = false;
  const noop = () => {};
  class Terminal {
    constructor(options: { cursorBlink: boolean }) {
      cursorBlink = options.cursorBlink;
    }
    textarea = { setAttribute: noop, dispatchEvent: (e: Event) => events.push(e.type) };
    unicode = {};
    element = { querySelector: noop };
    buffer = { active };
    loadAddon = noop;
    open = noop;
    reset = noop;
    write = (s: string) => writes.push(s);
    onBell = noop;
    onCursorMove = noop;
    onScroll = noop;
    onResize = noop;
    onData = noop;
  }
  type Bridge = { begin(id: number, offset: number): void; reset(): void };
  const window = {
    addEventListener: noop,
    AirhandAndroid: android ? { post: (s: string) => messages.push(JSON.parse(s)) } : undefined,
    airhand: undefined as Bridge | undefined,
  };
  runInNewContext(readFileSync(new URL("../mobile-terminal/terminal.js", import.meta.url), "utf8"), {
    Terminal,
    Unicode11Addon: { Unicode11Addon: class {} },
    ResizeObserver: class { observe = noop; },
    window,
    URLSearchParams,
    FocusEvent: Event,
    location: { search: "" },
    document: { getElementById: () => ({ addEventListener: noop }) },
    setTimeout: noop,
    clearTimeout: noop,
  });
  return { messages, bridge: window.airhand!, cursorBlink, events, writes };
}

test("Android：不抢键盘焦点也启动闪烁光标，接回会话时保留远端的光标模式", () => {
  const { bridge, cursorBlink, events, writes } = loadTerminal();
  assert.equal(cursorBlink, true);
  assert.deepEqual(events, ["focus"]);
  bridge.begin(1, 0);
  bridge.begin(2, 42);
  assert.deepEqual(writes, []);
  bridge.reset();
  assert.deepEqual(writes, ["\x1b[?12;25h"]);

  const ios = loadTerminal(false);
  ios.bridge.reset();
  assert.equal(ios.cursorBlink, false);
  assert.deepEqual(ios.events, []);
  assert.deepEqual(ios.writes, []);
});
