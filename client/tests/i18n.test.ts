import assert from "node:assert/strict";
import { test } from "node:test";
import { getLang, langFromTag, setLang, t, type MsgKey } from "../src/lib/i18n.ts";
import zh from "../src/locales/zh.ts";

test("语言标签：中文用中文，其它一律英文", () => {
  for (const tag of ["zh", "zh-CN", "zh-Hans-CN", "zh-TW", "zh_CN.UTF-8", "ZH-cn", " zh-SG "]) {
    assert.equal(langFromTag(tag), "zh", tag);
  }
  for (const tag of ["en", "en-US", "fr-FR", "ja", "zhx", "", undefined, null]) {
    assert.equal(langFromTag(tag), "en", String(tag));
  }
});

test("中英文词条的参数一致", async () => {
  const keys = Object.keys(zh) as MsgKey[];
  assert.ok(keys.length > 50, "没有读到词条");

  const params = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
  const before = getLang();
  try {
    for (const key of keys) {
      setLang("zh");
      const zhRaw = t(key);
      const names = params(zhRaw);
      const args = Object.fromEntries(names.map((n) => [n, `<${n}>`]));
      for (const lang of ["zh", "en"] as const) {
        setLang(lang);
        const out = t(key, { ...args, n: 2 });
        assert.doesNotMatch(out, /\{\w+\}/, `${lang} ${key} 有未替换的参数: ${out}`);
        for (const n of names) {
          if (n !== "n") assert.ok(out.includes(`<${n}>`), `${lang} ${key} 没有用到参数 {${n}}: ${out}`);
        }
        assert.ok(out.trim().length > 0, `${lang} ${key} 为空`);
      }
    }
  } finally {
    setLang(before);
  }
});

test("参数替换与单复数", () => {
  const before = getLang();
  try {
    setLang("en");
    assert.equal(t("session.display", { n: 2 }), "Display 2");
    assert.equal(t("session.typed", { n: 1 }), "Typed 1 character");
    assert.equal(t("session.typed", { n: 5 }), "Typed 5 characters");
    assert.equal(t("grid.summary", { n: 1 }), "1 device · Click a screen to take control");
    setLang("zh");
    assert.equal(t("session.display", { n: 2 }), "显示器 2");
    assert.equal(t("session.typed", { n: 5 }), "已键入 5 个字符");
  } finally {
    setLang(before);
  }
});

async function rustVariants(file: string, enumName: string): Promise<string[]> {
  const fs = await import("node:fs/promises");
  const src = await fs.readFile(new URL(file, import.meta.url), "utf8");
  const body = src.split(`pub enum ${enumName} {`)[1]?.split("\n}")[0];
  assert.ok(body, `${file} 里没有找到 enum ${enumName}`);
  return [...body.matchAll(/^ {4}([A-Z]\w*)/gm)].map((m) => m[1][0].toLowerCase() + m[1].slice(1));
}

test("Rust 的 Problem / NoticeView 在两种语言里都有词条", async () => {
  const problems = await rustVariants("../../crates/airhand-link/src/problem.rs", "Problem");
  const notices = await rustVariants("../../crates/airhand-link/src/controller/session.rs", "NoticeView");
  for (const k of notices.filter((k) => k.endsWith("Recovered"))) {
    assert.ok(notices.includes(k.replace(/Recovered$/, "Failed")), `${k} 没有对应的 Failed 提示`);
  }
  assert.ok(problems.length >= 15 && problems.includes("certMismatch"), `解析结果不对: ${problems}`);
  assert.deepEqual(notices, [
    "noDisplays",
    "wayland",
    "captureFailed",
    "captureRecovered",
    "audioFailed",
    "audioRecovered",
    "missingPermissions",
    "awdl",
    "windowsToGo",
  ]);
  const before = getLang();
  try {
    for (const lang of ["zh", "en"] as const) {
      setLang(lang);
      const shown = notices.filter((k) => !k.endsWith("Recovered"));
      for (const key of [...problems.map((k) => `problem.${k}`), ...shown.map((k) => `notice.${k}`)]) {
        const text = t(key as MsgKey, { detail: "D", server: 3, client: 2 });
        assert.notEqual(text, key, `${lang} 缺少词条 ${key}`);
      }
    }
  } finally {
    setLang(before);
  }
});

test("Rust 的 UpdateProblem 在两种语言里都有词条", async () => {
  const kinds = await rustVariants("../src-tauri/src/update/mod.rs", "UpdateProblem");
  assert.deepEqual(kinds, ["network", "corrupted", "declined", "noPermission", "install"]);
  const before = getLang();
  try {
    for (const lang of ["zh", "en"] as const) {
      setLang(lang);
      for (const k of kinds) {
        const key = `update.problem.${k}` as MsgKey;
        const text = t(key, { detail: "D" });
        assert.notEqual(text, key, `${lang} 缺少词条 ${key}`);
        if (k === "network" || k === "install") assert.ok(text.includes("D"), `${lang} ${key} 没有附上技术信息`);
      }
      assert.notEqual(t("update.channel.prerelease"), t("update.channel.stable"));
    }
  } finally {
    setLang(before);
  }
});

async function rustOpenEnumNames(file: string, enumName: string): Promise<string[]> {
  const fs = await import("node:fs/promises");
  const src = await fs.readFile(new URL(file, import.meta.url), "utf8");
  const body = src.split(`pub enum ${enumName} {`)[1]?.split("\n    }")[0];
  assert.ok(body, `${file} 里没有找到 enum ${enumName}`);
  return [...body.matchAll(/^\s+[A-Z]\w* = \d+ => "(\w+)",/gm)].map((m) => m[1]);
}

test("Rust 的 SystemAction 在两种语言里都有词条", async () => {
  const actions = await rustOpenEnumNames("../../crates/airhand-proto/src/session.rs", "SystemAction");
  assert.ok(actions.includes("back") && actions.includes("quickSettings") && actions.length >= 10, `解析结果不对: ${actions}`);
  const before = getLang();
  try {
    for (const lang of ["zh", "en"] as const) {
      setLang(lang);
      for (const a of actions) {
        const key = `action.${a}` as MsgKey;
        assert.notEqual(t(key), key, `${lang} 缺少词条 ${key}`);
      }
    }
  } finally {
    setLang(before);
  }
});

test("问题文字：版本不兼容按版本号提示更新哪一方，技术信息原样附在后面", () => {
  const before = getLang();
  try {
    setLang("zh");
    assert.match(t("problem.incompatible", { server: 3, client: 2 }), /请更新 Airhand Plus/);
    assert.match(t("problem.incompatible", { server: 1, client: 2 }), /请更新服务器/);
    assert.equal(t("notice.captureFailed", { detail: "AcquireNextFrame: 0x887A0026" }), "对方电脑的屏幕采集失败，正在重试：AcquireNextFrame: 0x887A0026");
    setLang("en");
    assert.match(t("problem.incompatible", { server: 3, client: 2 }), /please update Airhand Plus/);
    assert.match(t("problem.incompatible", { server: 1, client: 2 }), /please update the server/);
    assert.equal(t("problem.kicked"), "The remote user disconnected you");
  } finally {
    setLang(before);
  }
});

test("对方 Mac 缺少权限：按缺少的是哪一项说明", () => {
  const before = getLang();
  try {
    for (const lang of ["zh", "en"] as const) {
      setLang(lang);
      const both = t("notice.missingPermissions", { screen: true, input: true });
      const screen = t("notice.missingPermissions", { screen: true, input: false });
      const input = t("notice.missingPermissions", { screen: false, input: true });
      assert.equal(new Set([both, screen, input]).size, 3, `${lang}: 三种情况应各不相同`);
      const [rec, acc, reopen] = lang === "zh" ? ["屏幕与系统录音", "辅助功能", "重新打开"] : ["Screen & System Audio Recording", "Accessibility", "reopen"];
      assert.ok(both.includes(rec) && both.includes(acc) && both.includes(reopen), both);
      assert.ok(screen.includes(rec) && !screen.includes(acc) && screen.includes(reopen), screen);
      assert.ok(input.includes(acc) && !input.includes(rec) && !input.includes(reopen), input);
      assert.notEqual(t("notice.waylandWaiting"), "notice.waylandWaiting");
      assert.notEqual(t("notice.waylandInput"), "notice.waylandInput");
      assert.notEqual(t("notice.waylandWaiting"), t("notice.waylandInput"));
    }
  } finally {
    setLang(before);
  }
});

test("客户端错误与账号提示不暴露服务端地址并保留非地址技术信息", async () => {
  const fs = await import("node:fs");
  const { stripTypeScriptTypes } = await import("node:module");
  const vm = await import("node:vm");
  const source = fs
    .readFileSync(new URL("../src/lib/messages.ts", import.meta.url), "utf8")
    .replace(/^import[\s\S]*?from "[^"]+";\r?\n/gm, "");
  const js =
    stripTypeScriptTypes(source).replace(/\bexport\s+/g, "") +
    "\nglobalThis.problemText = problemText;\nglobalThis.accountErrorText = accountErrorText;\nglobalThis.sanitizeServerAddress = sanitizeServerAddress;";
  const sandbox: Record<string, unknown> = {
    t,
    toProblem: (e: unknown) => ({ kind: "failed", detail: String(e) }),
    Set,
    RegExp,
    Error,
    String,
    Math,
  };
  vm.runInNewContext(js, sandbox);
  const { problemText, accountErrorText, sanitizeServerAddress } = sandbox as {
    problemText: (p: { kind: string; detail?: string }) => string;
    accountErrorText: (e: unknown) => string;
    sanitizeServerAddress: (s: string) => string;
  };

  const secrets = [
    "airhand.rw2.cc:4433",
    "1.2.3.4:4433",
    "1.2.3.4",
    "[2001:db8::1]:4433",
    "localhost:8091",
    "https://airhand.rw2.cc:8091/api/health",
    "wss://relay.example.com:8091/ws",
  ];
  const before = getLang();
  try {
    for (const lang of ["zh", "en"] as const) {
      setLang(lang);
      for (const secret of secrets) {
        for (const p of [
          { kind: "serverUnreachable", detail: `can't connect to ${secret}: timed out` },
          { kind: "serverLost", detail: `lost connection to ${secret}` },
          { kind: "failed", detail: `dial ${secret} failed` },
        ]) {
          const out = problemText(p);
          assert.ok(!out.includes(secret), `${lang} ${p.kind} leaked ${secret}: ${out}`);
        }
        for (const code of [
          "network_error",
          "tls_error",
          "invalid_server",
          "invalid_url",
          "proxy_error",
          "http_error",
          "decode_error",
          "redirect_blocked",
          "open_browser_failed",
          "internal_error",
          "config_error",
        ]) {
          const out = accountErrorText({ code, message: `failed talking to ${secret}` });
          assert.ok(!out.includes(secret), `${lang} ${code} leaked ${secret}: ${out}`);
          assert.ok(out.trim().length > 0);
        }
        const unknownOut = accountErrorText({ code: "some_future_error", message: `failed on ${secret}` });
        assert.ok(!unknownOut.includes(secret), `${lang} fallback leaked ${secret}: ${unknownOut}`);
      }
      assert.equal(sanitizeServerAddress("AcquireNextFrame: 0x887A0026"), "AcquireNextFrame: 0x887A0026");
      assert.equal(sanitizeServerAddress("v0.5.0"), "v0.5.0");
    }
  } finally {
    setLang(before);
  }
});
