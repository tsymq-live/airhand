import assert from "node:assert/strict";
import { test } from "node:test";
import { redactDiagnosticsText } from "../src/lib/ticket-images.ts";

test("redactDiagnosticsText masks Bearer tokens, passwords, and secrets", () => {
  const input = [
    "2026-12-15 INFO connecting",
    "Authorization: Bearer super_secret_token_999",
    "password=\"my-pass-123\" token=tok_abc_123 secret='sec_val'",
    "normal line unchanged",
  ].join("\n");

  const out = redactDiagnosticsText(input);
  assert.ok(!out.includes("super_secret_token_999"));
  assert.ok(!out.includes("my-pass-123"));
  assert.ok(!out.includes("tok_abc_123"));
  assert.ok(!out.includes("sec_val"));
  assert.ok(out.includes("[REDACTED]"));
  assert.ok(out.includes("normal line unchanged"));
});

test("redactDiagnosticsText keeps tail within 48 KiB byte cap", () => {
  const line = "诊断日志记录一行测试文本内容0123456789。\n";
  const big = line.repeat(3000);
  const out = redactDiagnosticsText(big);
  const bytes = new TextEncoder().encode(out).length;
  assert.ok(out.startsWith("[truncated]\n"));
  assert.ok(bytes <= 48 * 1024);
  assert.ok(out.endsWith("0123456789。"));
});
