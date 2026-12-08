import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";

function harness(writeText: (text: string) => Promise<void>) {
  const source = fs.readFileSync(new URL("../src/lib/backend/web.ts", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const js =
    stripTypeScriptTypes(source).replace(/\bexport\s+/g, "")
    + "\nglobalThis.WebConsole = WebConsole;\nglobalThis.accountFetch = accountFetch;";
  const commands: any[] = [];
  const link: { events: ((ev: any) => void) | null; reply: Promise<any> } = { events: null, reply: Promise.resolve({ sid: 7 }) };
  let fetchHandler: (url: string, init: any) => Promise<any> = async () => ({ ok: true, status: 200, text: async () => "{}" });
  const sandbox: any = {
    URL,
    location: { href: "https://example.com/" },
    document: { hasFocus: () => true },
    navigator: { clipboard: { writeText } },
    fetch: (url: string, init: any) => fetchHandler(url, init),
    ConsoleLink: class {
      command(c: any) { commands.push(c); return Promise.resolve(); }
      connect(_code: string, _opts: unknown, _view: unknown, events: (ev: any) => void) {
        link.events = events;
        return link.reply;
      }
    },
  };
  vm.runInNewContext(js, sandbox);
  const backend = Object.create(sandbox.WebConsole.prototype);
  Object.assign(backend, {
    clipSeen: null, clipToWrite: null, clipBusy: false, clipRevision: 0, clipWriteTask: null,
    clips: new Set(),
  });
  return {
    backend,
    commands,
    link,
    accountFetch: sandbox.accountFetch,
    setFetch: (fn: typeof fetchHandler) => { fetchHandler = fn; },
  };
}

function deferred() {
  let resolve!: () => void;
  let reject!: (e: Error) => void;
  const promise = new Promise<void>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

test("new clipboard content replaces a failed retry", async () => {
  let clipboard = "";
  let first = true;
  const { backend } = harness(async (text) => {
    if (first) { first = false; throw new Error("not focused"); }
    clipboard = text;
  });
  await backend.writeClipboard("old A");
  await backend.writeClipboard("new B");
  await backend.syncClipboard(false);
  assert.equal(clipboard, "new B");
  assert.equal(backend.clipToWrite, null);
});

test("clipboard writes are serial and keep only the latest pending content", async () => {
  for (const fails of [false, true]) {
    const first = deferred();
    const writes: string[] = [];
    const { backend } = harness(async (text) => {
      writes.push(text);
      if (text === "A") await first.promise;
    });
    const a = backend.writeClipboard("A");
    const b = backend.writeClipboard("B");
    const c = backend.writeClipboard("C");
    assert.deepEqual(writes, ["A"]);
    if (fails) first.reject(new Error("old write failed")); else first.resolve();
    await Promise.all([a, b, c]);
    assert.deepEqual(writes, ["A", "C"]);
    assert.equal(backend.clipSeen, "C");
    assert.equal(backend.clipToWrite, null);
  }
});

test("a failed latest write is retried when clipboard polling resumes", async () => {
  const writes: string[] = [];
  const { backend } = harness(async (text) => {
    writes.push(text);
    if (writes.length === 1) throw new Error("not focused");
  });
  await backend.writeClipboard("A");
  assert.equal(backend.clipToWrite.text, "A");
  await backend.syncClipboard(false);
  assert.deepEqual(writes, ["A", "A"]);
  assert.equal(backend.clipToWrite, null);
});

test("a local read started before a remote update cannot echo stale content", async () => {
  const read = deferred();
  const started = deferred();
  const { backend, commands } = harness(async () => {});
  backend.clips.add({ sid: 7, enabled: true, synced: "initial" });
  backend.readClipboard = async () => { started.resolve(); await read.promise; return "old local text"; };
  const polling = backend.syncClipboard(false);
  await started.promise;
  await backend.writeClipboard("new remote text");
  read.resolve();
  await polling;
  assert.equal(backend.clipSeen, "new remote text");
  assert.deepEqual(commands, [], "stale local read must not be sent");
});

test("the remote clipboard goes to the browser, local changes go to sessions that sync", async () => {
  const writes: string[] = [];
  const { backend, commands, link } = harness(async (text) => { writes.push(text); });
  const events: any[] = [];
  const info = await backend.connect("123456", {}, {}, (ev: any) => events.push(ev), true);
  assert.equal(info.sid, 7);
  link.events!({ type: "clipboard", text: "from host" });
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(writes, ["from host"]);
  assert.deepEqual(events, []);

  backend.readClipboard = async () => "from browser";
  await backend.syncClipboard(false);
  assert.deepEqual(commands.map((c) => JSON.parse(JSON.stringify(c))), [{ cmd: "clipboard", sid: 7, text: "from browser" }]);

  await backend.command({ cmd: "clipboardSync", sid: 7, enabled: false });
  backend.readClipboard = async () => "again";
  await backend.syncClipboard(false);
  assert.equal(commands.length, 2);
  assert.deepEqual(JSON.parse(JSON.stringify(commands[1])), { cmd: "clipboardSync", sid: 7, enabled: false });

  link.events!({ type: "closed", reason: { kind: "hostEnded" }, retry: false });
  assert.equal(events.at(-1).type, "closed");
  assert.equal(backend.clips.size, 0);
});

test("clipboardFiles is forwarded when clipboard sync is enabled and dropped when disabled", async () => {
  const { backend, link } = harness(async () => {});
  const events: any[] = [];
  await backend.connect("123456", {}, {}, (ev: any) => events.push(ev), true);

  link.events!({ type: "clipboardFiles", clip: 1, items: [] });
  assert.equal(events.length, 1);
  assert.equal(events[0].type, "clipboardFiles");

  await backend.command({ cmd: "clipboardSync", sid: 7, enabled: false });
  link.events!({ type: "clipboardFiles", clip: 2, items: [] });
  assert.equal(events.length, 1);

  await backend.command({ cmd: "clipboardSync", sid: 7, enabled: true });
  link.events!({ type: "clipboardFiles", clip: 3, items: [] });
  assert.equal(events.length, 2);
  assert.equal(events[1].clip, 3);
});

test("accountFetch rejects with http_error when HTTP 200 returns malformed non-JSON body", async () => {
  const { accountFetch, setFetch } = harness(async () => {});
  setFetch(async () => ({
    ok: true,
    status: 200,
    text: async () => "<html>not json</html>",
  }));
  await assert.rejects(
    accountFetch("me"),
    (err: any) => err?.code === "http_error" && err?.message === "invalid JSON response",
  );
});

test("WebConsole settings.get().gamepad 与 settings.setGamepad 读写 localStorage 并做边界裁剪", async () => {
  const ls = new Map<string, string>();
  const sandbox: any = {
    URL,
    JSON,
    Math,
    Number,
    String,
    Boolean,
    Array,
    Object,
    Set,
    Map,
    Promise,
    Uint8Array,
    TextEncoder,
    btoa,
    atob,
    location: { href: "https://example.com/" },
    document: { hasFocus: () => true },
    navigator: { clipboard: { writeText: async () => {} } },
    localStorage: {
      getItem: (k: string) => ls.get(k) ?? null,
      setItem: (k: string, v: string) => {
        ls.set(k, String(v));
      },
      removeItem: (k: string) => {
        ls.delete(k);
      },
    },
    fetch: async () => ({ ok: true, status: 200, text: async () => "{}" }),
    window: { addEventListener: () => {} },
    setInterval: () => 0,
    clearInterval: () => {},
    ConsoleLink: class {},
    getLang: () => "zh",
  };
  const load = (file: string, exports: string[]) => {
    const src = fs
      .readFileSync(new URL(`../src/lib/${file}`, import.meta.url), "utf8")
      .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
    const js =
      stripTypeScriptTypes(src).replace(/\bexport\s+/g, "") +
      exports.map((e) => `\nglobalThis.${e} = ${e};`).join("");
    vm.runInNewContext(js, sandbox);
  };
  load("enhance.ts", ["ENHANCE_LEVELS"]);
  load("scroll-style.ts", ["SCROLL_STYLES"]);
  load("keyboard-settings.ts", ["defaultKeyboardSettings", "sanitizeKeyboardSettings"]);
  load("gamepad.ts", ["sanitizeGamepadSettings"]);
  load("backend/web.ts", ["WebConsole"]);

  const plain = <T>(v: T): T => JSON.parse(JSON.stringify(v));
  const web = new sandbox.WebConsole();
  const initial = await web.settings.get();
  assert.deepEqual(plain(initial.gamepad), { rumbleEnabled: true, rumbleIntensity: 100, deadzone: 0 });

  const changed: any[] = [];
  const unsub = web.settings.onChanged((snap: any) => changed.push(snap.gamepad));

  const saved = await web.settings.setGamepad({ rumbleEnabled: false, rumbleIntensity: 150, deadzone: 40 });
  assert.deepEqual(plain(saved), { rumbleEnabled: false, rumbleIntensity: 100, deadzone: 25 });
  assert.deepEqual(plain(changed), [{ rumbleEnabled: false, rumbleIntensity: 100, deadzone: 25 }]);
  assert.equal(ls.get("airhand.gamepad.v1"), JSON.stringify({ rumbleEnabled: false, rumbleIntensity: 100, deadzone: 25 }));

  const reloaded = await web.settings.get();
  assert.deepEqual(plain(reloaded.gamepad), { rumbleEnabled: false, rumbleIntensity: 100, deadzone: 25 });
  unsub();
});

