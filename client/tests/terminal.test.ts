import assert from "node:assert/strict";
import { test } from "node:test";
import { chunks, cut } from "../src/lib/term-text.ts";

test("切开的位置不在代理对中间", () => {
  const s = "ab🙂cd";
  assert.equal(cut(s, 3), 2);
  assert.equal(cut(s, 2), 2);
  assert.equal(cut(s, 4), 4);
  assert.equal(cut(s, 99), s.length);
  assert.equal(cut(s, 0), 0);
});

test("长的输入切成几条，拼起来和原来一样，每条都是完整的字符", () => {
  const s = "命令🙂".repeat(1000) + "\r";
  for (const max of [1, 2, 3, 7, 64, 4096]) {
    const parts = chunks(s, max);
    assert.equal(parts.join(""), s, `max ${max}`);
    for (const p of parts) {
      assert.ok(p.length <= Math.max(max, 2), `max ${max}: ${p.length}`);
      assert.doesNotThrow(() => encodeURIComponent(p), `max ${max}`);
    }
  }
  assert.deepEqual(chunks("", 10), []);
});
