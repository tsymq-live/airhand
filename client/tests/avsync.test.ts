import assert from "node:assert/strict";
import { test } from "node:test";
import { AvSync, DISPLAY_MS, MAX_VIDEO_DELAY_MS } from "../src/lib/avsync.ts";

const CLOCK = -123_456.789;
const DECODE_MS = 5;

interface Scenario {
  seconds: number;
  audioMs: number;
  videoMs: (t: number) => number;
  enabled: boolean;
  startMs?: number;
}

function run(sc: Scenario, sync = new AvSync()) {
  sync.enabled = sc.enabled;
  let applied = sync.extraMs;
  const residuals: { t: number; ms: number }[] = [];
  const delays: number[] = [];
  const start = sc.startMs ?? 0;
  for (let t = start; t < start + sc.seconds * 1000; t += 1) {
    const local = t + CLOCK;
    if (t % 100 === 0) {
      applied += Math.max(-20, Math.min(20, sync.extraMs - applied));
      const hostHeard = t - sc.audioMs - applied;
      sync.onAudioClock(hostHeard * 1000, local, applied);
      sync.update(local);
    }
    if (t % 16 === 0) {
      const host = t - sc.videoMs(t);
      const due = sync.onVideo(host * 1000, local, DECODE_MS);
      assert.ok(due >= local - 1e-6, "不能早于到达时刻");
      const shown = due + DECODE_MS + DISPLAY_MS;
      const heard = host + CLOCK + sc.audioMs + applied;
      residuals.push({ t, ms: shown - heard });
      delays.push(due - local);
    }
  }
  return { sync, residuals, delays, applied };
}

const tail = (r: { t: number; ms: number }[], fromMs: number) => r.filter((x) => x.t >= fromMs).map((x) => x.ms);
const maxAbs = (v: number[]) => Math.max(...v.map(Math.abs));

test("关闭同步：画面立即显示，统计出声音比画面晚多少", () => {
  const { residuals, delays, sync } = run({ seconds: 5, audioMs: 95, videoMs: () => 20, enabled: false });
  assert.ok(delays.every((d) => d === 0));
  const r = tail(residuals, 1000);
  assert.ok(r.every((x) => Math.abs(x - (33 - 95)) < 1e-6));
  assert.ok(Math.abs(sync.stats().skewMs! - 62) < 1, `skew ${sync.stats().skewMs}`);
});

test("打开同步：画面推迟到与声音对齐，与两台电脑的时钟差无关", () => {
  const { residuals, sync } = run({ seconds: 5, audioMs: 95, videoMs: () => 20, enabled: true });
  const r = tail(residuals, 500);
  assert.ok(maxAbs(r) < 1, `残差 ${maxAbs(r)} ms`);
  assert.equal(sync.extraMs, 0, "画面更快时声音不需要等");
  assert.ok(Math.abs(sync.stats().videoDelayMs - 62) < 2);
});

test("网络抖动：画面到达时间忽快忽慢，同步后残差仍很小", () => {
  let seed = 3;
  const rand = () => ((seed = (seed * 1103515245 + 12345) % 2 ** 31) / 2 ** 31);
  const { residuals, sync } = run({ seconds: 10, audioMs: 120, videoMs: () => 15 + rand() * 40, enabled: true });
  const r = tail(residuals, 1000);
  assert.ok(maxAbs(r) < 1, `残差 ${maxAbs(r)} ms`);
  assert.equal(sync.extraMs, 0);
});

test("画面比声音还慢：声音额外等画面，而且不来回抖动", () => {
  const { residuals, sync } = run({ seconds: 20, audioMs: 80, videoMs: () => 200, enabled: true });
  assert.ok(sync.extraMs >= 133 && sync.extraMs <= 150, `extra ${sync.extraMs}`);
  const r = tail(residuals, 10_000);
  assert.ok(r.every((x) => x <= 1 && x > -25), `残差范围 ${Math.min(...r)} ~ ${Math.max(...r)}`);
});

test("画面变慢后又恢复：声音的额外延迟跟着撤掉", () => {
  const sync = new AvSync();
  const slow = run({ seconds: 15, audioMs: 80, videoMs: () => 200, enabled: true }, sync);
  assert.ok(slow.sync.extraMs > 100);
  const fast = run({ seconds: 15, audioMs: 80, videoMs: () => 20, enabled: true, startMs: 15_000 }, sync);
  assert.equal(fast.sync.extraMs, 0);
  assert.ok(maxAbs(tail(fast.residuals, 23_000)) < 1);
});

test("偶尔一帧特别慢（例如大关键帧）不会让声音跟着等", () => {
  const { sync } = run({ seconds: 20, audioMs: 90, videoMs: (t) => (t % 2000 < 16 ? 300 : 20), enabled: true });
  assert.equal(sync.extraMs, 0);
});

test("声音缓冲异常大时，画面最多推迟 MAX_VIDEO_DELAY_MS", () => {
  const { delays } = run({ seconds: 3, audioMs: 2000, videoMs: () => 20, enabled: true });
  assert.ok(Math.max(...delays) <= MAX_VIDEO_DELAY_MS + 1e-6);
});

test("关闭同步：声音的额外延迟立即归零", () => {
  const sync = new AvSync();
  run({ seconds: 10, audioMs: 80, videoMs: () => 200, enabled: true }, sync);
  assert.ok(sync.extraMs > 0);
  sync.enabled = false;
  assert.equal(sync.update(0), 0);
  assert.equal(sync.extraMs, 0);
});

test("还没有声音时不推迟画面", () => {
  const sync = new AvSync();
  sync.enabled = true;
  assert.equal(sync.onVideo(1_000_000, 5000, 5), 5000);
  assert.equal(sync.stats().skewMs, null);
});

test("非有限时间戳不会污染同步状态，reset() 会清零 extraMs 并重置更新节流", () => {
  const sync = new AvSync();
  const { applied } = run({ seconds: 10, audioMs: 80, videoMs: () => 200, enabled: true }, sync);
  assert.ok(sync.extraMs > 0);

  sync.onAudioClock(NaN, 20_000, applied);
  sync.onAudioClock(1_000_000, Infinity, applied);
  sync.onAudioClock(1_000_000, 20_000, NaN);
  assert.equal(sync.onVideo(NaN, 20_000, 5), 20_000);
  assert.equal(sync.onVideo(1_000_000, Infinity, 5), 0);
  const dueBadDecode = sync.onVideo(20_000_000, 20_050, NaN);
  assert.ok(Number.isFinite(dueBadDecode) && dueBadDecode >= 20_050);

  sync.reset();
  assert.equal(sync.extraMs, 0);
  assert.equal(sync.stats().extraMs, 0);
  assert.equal(sync.stats().videoDelayMs, 0);
  assert.equal(sync.stats().skewMs, null);

  sync.onAudioClock(-80_000, 100, 0);
  for (let i = 0; i < 10; i++) sync.onVideo(-200_000 + i * 1000, 10 + i * 10, 5);
  assert.ok((sync.update(100) ?? 0) > 0, "reset() 后应重置 lastUpdate，允许较小时间戳立即触发更新");
  assert.ok(sync.extraMs > 0);
  assert.notEqual(sync.stats().skewMs, null);
});
