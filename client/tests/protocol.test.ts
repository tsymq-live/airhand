import assert from "node:assert/strict";
import { test } from "node:test";
import fs from "node:fs";
import * as media from "../src/lib/media.ts";
import { padEvent } from "../src/lib/gamepad.ts";
import { contract } from "./protocol-contract.ts";

const fixture = JSON.parse(
  fs.readFileSync(new URL("../../crates/airhand-link/tests/protocol.json", import.meta.url), "utf8"),
);

const bytes = (hex: string) => Uint8Array.from(hex.match(/../g) ?? [], (b) => parseInt(b, 16));
const hex = (b: Uint8Array) => [...b].map((x) => x.toString(16).padStart(2, "0")).join("");

test("媒体包：头和数据按 media.ts 解析，负载从头里写的长度处开始", () => {
  assert.ok(fixture.media.length >= 7);
  assert.ok(fixture.media.some((m: { hex: string }) => bytes(m.hex)[3] > media.HEADER_LEN));
  for (const m of fixture.media) {
    const pkt = bytes(m.hex);
    const dv = new DataView(pkt.buffer);
    assert.equal(media.kind(dv), m.kind, m.name);
    assert.equal(hex(media.payload(pkt, dv)), m.payload, m.name);
    if (m.kind === media.VIDEO) {
      assert.equal(bytes(m.hex)[3], media.VIDEO_HEADER_LEN, m.name);
      const h = media.videoHeader(dv);
      const stream = m.stream ?? 0;
      assert.deepEqual(h, { seq: m.seq, stream, key: m.key, codec: m.codec, width: m.width, height: m.height, captureUs: m.captureUs }, m.name);
      assert.equal(media.videoStream(dv), stream);
      assert.equal(media.videoSeq(dv), m.seq);
    } else if (m.kind === media.AUDIO) {
      assert.deepEqual(media.audioHeader(dv), { seq: m.seq, start: m.start, captureUs: m.captureUs }, m.name);
      assert.equal(media.videoSeq(dv), null);
    } else {
      assert.deepEqual(media.cursorHeader(dv), { visible: m.visible, inFrame: m.inFrame, slot: m.slot, shape: m.shape, cached: m.cached }, m.name);
    }
  }
  assert.equal(media.kind(new DataView(new ArrayBuffer(10))), 0, "不到一个头长");
  for (const m of fixture.media.filter((m: { kind: number; hex: string }) => m.kind === media.AUDIO && bytes(m.hex)[3] === media.HEADER_LEN)) {
    const built = media.audioPacket({ seq: m.seq, start: m.start, captureUs: m.captureUs }, bytes(m.payload));
    assert.equal(hex(built), m.hex, m.name);
  }
  const first = bytes(fixture.media[0].hex);
  first[2] = 3;
  assert.equal(media.videoHeader(new DataView(first.buffer))?.codec, "av1High");
  first[2] = 4;
  assert.equal(media.videoHeader(new DataView(first.buffer))?.codec, "riv");
  // 不认识的编码格式：不猜成 H.264（序号照样读得出来，收到就确认）
  first[2] = 9;
  assert.equal(media.videoHeader(new DataView(first.buffer)), null);
  assert.equal(media.videoSeq(new DataView(first.buffer)), fixture.media[0].seq);
  for (const bad of [23, 27, 200]) {
    const p = bytes(fixture.media[0].hex);
    p[3] = bad;
    assert.equal(media.kind(new DataView(p.buffer)), 0, `头的长度 ${bad}`);
    assert.equal(media.videoSeq(new DataView(p.buffer)), null);
  }
});

test("输入事件、命令和连接选项的 JSON 形状与 Rust 一致", () => {
  assert.deepEqual(contract.input, fixture.input);
  assert.deepEqual(contract.commands, fixture.commands);
  const events = contract.input;
  const commands = contract.commands;
  const kinds = events.map((e) => e.type);
  assert.deepEqual(kinds, [
    "mouseMove", "mouseDelta", "mouseButton", "wheel", "key", "text", "releaseAll", "touch", "system", "gamepad", "gamepadRemoved",
  ]);
  const pad = events.find((e) => e.type === "gamepad");
  const sent = padEvent(1, { buttons: 0x1001, leftTrigger: 0, rightTrigger: 255, leftX: -32768, leftY: 32767, rightX: 0, rightY: -1 });
  assert.deepEqual({ buttons: 0, leftTrigger: 0, rightTrigger: 0, leftX: 0, leftY: 0, rightX: 0, rightY: 0, ...sent }, pad);
  assert.deepEqual(events.find((e) => e.type === "gamepadRemoved"), { type: "gamepadRemoved", pad: 1 });
  const delta = { type: "mouseDelta", dx: -3, dy: 7 };
  assert.deepEqual(events[1], delta);
  const button = { type: "mouseButton", button: "right", down: true };
  assert.deepEqual(events[2], button);
  const cmds = commands.map((c) => c.cmd).sort();
  assert.deepEqual(cmds, [
    "ack",
    "application",
    "audio",
    "camera",
    "clipboard",
    "clipboardCleared",
    "clipboardSync",
    "disconnect",
    "display",
    "hostMute",
    "input",
    "keyframe",
    "mic",
    "privacy",
    "settings",
    "terminalAck",
    "terminalClose",
    "terminalInput",
    "terminalOpen",
    "terminalResize",
    "unlockPin",
    "view",
    "virtualDisplay",
  ]);
  const view = commands.find((c) => c.cmd === "view");
  assert.deepEqual(view, { cmd: "view", sid: 3, streams: [{ display: 1, maxShort: 720 }, { display: 0, maxShort: 0 }] });
  assert.ok(fixture.media.some((m: { stream?: number }) => (m.stream ?? 0) > 0), "有一个不是第 0 路的画面包");
  const settings = commands.find((c) => c.cmd === "settings");
  assert.deepEqual(settings, {
    cmd: "settings",
    sid: 3,
    settings: { fps: 60, bitrateKbps: 8000, maxShort: 1080, adaptive: true, codec: "h265" },
  });
  const opts = contract.connectOptions;
  assert.deepEqual(opts, fixture.connectOptions);
  assert.deepEqual(Object.keys(opts).sort(), ["audio", "hostKey", "pairing", "privacy", "resume", "settings"]);
  assert.equal(opts.settings.codec, "h265");
});
