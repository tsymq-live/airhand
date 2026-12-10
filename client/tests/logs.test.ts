import assert from "node:assert/strict";
import fs from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";
import vm from "node:vm";

interface TapTrigger {
  tap(now?: number): boolean;
  reset(): void;
}

interface LogsHelpers {
  createTapTrigger(threshold?: number, maxGapMs?: number): TapTrigger;
  classifyLogLine(line: string): "info" | "warn" | "error";
  filterLogLines(
    content: string,
    level: "all" | "warn" | "error",
    query: string,
    maxLines?: number,
  ): { lines: string[]; totalMatched: number; clipped: boolean };
  formatBytes(bytes: number): string;
}

function loadLogs(): LogsHelpers {
  const source = fs.readFileSync(new URL("../src/lib/logs.ts", import.meta.url), "utf8");
  const js =
    stripTypeScriptTypes(source).replace(/\bexport\s+/g, "") +
    "\nglobalThis.exports = { createTapTrigger, classifyLogLine, filterLogLines, formatBytes };";
  const sandbox: { exports?: LogsHelpers } = {};
  vm.runInNewContext(js, sandbox);
  return sandbox.exports!;
}

const logs = loadLogs();

test("createTapTrigger fires on 5th rapid tap and resets", () => {
  const trig = logs.createTapTrigger(5, 1500);
  assert.equal(trig.tap(1000), false);
  assert.equal(trig.tap(1300), false);
  assert.equal(trig.tap(1600), false);
  assert.equal(trig.tap(1900), false);
  assert.equal(trig.tap(2200), true);
  // Resets after firing; needs 5 more clicks
  assert.equal(trig.tap(2400), false);
  assert.equal(trig.tap(2600), false);
  assert.equal(trig.tap(2800), false);
  assert.equal(trig.tap(3000), false);
  assert.equal(trig.tap(3200), true);
});

test("createTapTrigger resets counter when tap gap exceeds window", () => {
  const trig = logs.createTapTrigger(5, 1000);
  assert.equal(trig.tap(1000), false);
  assert.equal(trig.tap(1400), false);
  assert.equal(trig.tap(1800), false);
  assert.equal(trig.tap(1900), false);
  // Gap 1900 -> 3500 is > 1000ms, so count restarts at 1
  assert.equal(trig.tap(3500), false);
  assert.equal(trig.tap(3700), false);
  assert.equal(trig.tap(3900), false);
  assert.equal(trig.tap(4100), false);
  assert.equal(trig.tap(4300), true);
});

test("classifyLogLine detects tracing levels and panics accurately", () => {
  assert.equal(logs.classifyLogLine("2026-12-09T01:02:03.000Z  INFO airhand: started"), "info");
  assert.equal(logs.classifyLogLine("2026-12-09T01:02:03.000Z  WARN airhand: fallback"), "warn");
  assert.equal(logs.classifyLogLine("2026-12-09T01:02:03.000Z ERROR airhand: SendInput failed"), "error");
  assert.equal(logs.classifyLogLine("2026-12-09T01:02:03.000Z PANIC [main] src/lib.rs:10: boom"), "error");
  assert.equal(logs.classifyLogLine("2026-12-09T01:02:03.000Z  INFO airhand: no error here"), "info");
});

test("filterLogLines filters by level, substring, and clips oldest beyond maxLines", () => {
  const sample = [
    "2026-12-09T01:00:00Z  INFO a: hello",
    "2026-12-09T01:00:01Z  WARN desktop: OpenInputDesktop failed",
    "2026-12-09T01:00:02Z ERROR input: SendInput failed",
    "2026-12-09T01:00:03Z  WARN encoder: dropped frame",
  ].join("\n");

  const warnPlus = logs.filterLogLines(sample, "warn", "");
  assert.equal(warnPlus.totalMatched, 3);
  assert.equal(warnPlus.clipped, false);

  const errOnly = logs.filterLogLines(sample, "error", "sendinput");
  assert.deepEqual([...errOnly.lines], ["2026-12-09T01:00:02Z ERROR input: SendInput failed"]);

  const clipped = logs.filterLogLines(sample, "all", "", 2);
  assert.equal(clipped.clipped, true);
  assert.equal(clipped.totalMatched, 4);
  assert.equal(clipped.lines.length, 2);
  assert.equal(clipped.lines[1], "2026-12-09T01:00:03Z  WARN encoder: dropped frame");
});

test("formatBytes displays B, KB, and MB cleanly", () => {
  assert.equal(logs.formatBytes(0), "0 B");
  assert.equal(logs.formatBytes(512), "512 B");
  assert.equal(logs.formatBytes(2048), "2.0 KB");
  assert.equal(logs.formatBytes(5 * 1024 * 1024), "5.00 MB");
});
