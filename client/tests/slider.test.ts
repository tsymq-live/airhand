import assert from "node:assert/strict";
import { test } from "node:test";
import { MAX_DEADZONE } from "../src/lib/gamepad.ts";
import { sliderPct, sliderStyle } from "../src/lib/slider.ts";

test("sliderPct 计算 0..100 与 0..MAX_DEADZONE 区间百分比", () => {
  assert.equal(sliderPct(0, 0, 100), 0);
  assert.equal(sliderPct(80, 0, 100), 80);
  assert.equal(sliderPct(100, 0, 100), 100);

  assert.equal(sliderPct(0, 0, MAX_DEADZONE), 0);
  assert.equal(sliderPct(5, 0, MAX_DEADZONE), 20);
  assert.equal(sliderPct(10, 0, MAX_DEADZONE), 40);
  assert.equal(sliderPct(25, 0, MAX_DEADZONE), 100);
});

test("sliderPct 支持非零起点并裁剪越界与非法输入", () => {
  assert.equal(sliderPct(30, 10, 50), 50);
  assert.equal(sliderPct(-5, 0, 100), 0);
  assert.equal(sliderPct(5, 10, 50), 0);
  assert.equal(sliderPct(150, 0, 100), 100);
  assert.equal(sliderPct(60, 10, 50), 100);

  assert.equal(sliderPct(10, 20, 20), 0);
  assert.equal(sliderPct(10, 30, 20), 0);
  assert.equal(sliderPct(Number.NaN, 0, 100), 0);
  assert.equal(sliderPct(Number.POSITIVE_INFINITY, 0, 100), 0);
  assert.equal(sliderPct(Number.NEGATIVE_INFINITY, 0, 100), 0);
  assert.equal(sliderPct(50, Number.NaN, 100), 0);
  assert.equal(sliderPct(50, 0, Number.POSITIVE_INFINITY), 0);
});

test("sliderStyle 输出准确的 --slider-pct 自定义属性", () => {
  assert.deepEqual(sliderStyle(80, 0, 100), { "--slider-pct": "80%" });
  assert.deepEqual(sliderStyle(0, 0, 100), { "--slider-pct": "0%" });
  assert.deepEqual(sliderStyle(10, 0, MAX_DEADZONE), { "--slider-pct": "40%" });
});
