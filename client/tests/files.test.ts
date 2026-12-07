import assert from "node:assert/strict";
import { test } from "node:test";
import { crc32, download, isPasteKey, LocalFiles, validName, ZipWriter } from "../src/lib/files.ts";

test("粘贴键：Ctrl+V、⌘V、Shift+Insert，别的组合不算", () => {
  const key = (code: string, mods: Partial<KeyboardEvent> = {}) =>
    ({ code, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...mods }) as KeyboardEvent;
  assert.ok(isPasteKey(key("KeyV", { ctrlKey: true })));
  assert.ok(isPasteKey(key("KeyV", { metaKey: true })));
  assert.ok(isPasteKey(key("Insert", { shiftKey: true })));
  assert.ok(!isPasteKey(key("KeyV")));
  assert.ok(!isPasteKey(key("KeyV", { ctrlKey: true, altKey: true })));
  assert.ok(!isPasteKey(key("KeyC", { ctrlKey: true })));
});

test("CRC-32 和标准的一样", () => {
  const enc = new TextEncoder();
  assert.equal(crc32([enc.encode("123456789")]), 0xcbf43926);
  assert.equal(crc32([enc.encode("1234"), enc.encode("56789")]), 0xcbf43926);
  assert.equal(crc32([]), 0);
});

test("ZIP：本地头、中央目录、结尾的偏移和个数对得上，名字是 UTF-8", async () => {
  const zip = new ZipWriter();
  zip.dir("文件夹");
  zip.file("文件夹/a.txt", [new TextEncoder().encode("hello")], Date.UTC(2024, 0, 2, 3, 4, 6));
  const bytes = new Uint8Array(await zip.finish().arrayBuffer());
  const dv = new DataView(bytes.buffer);
  assert.equal(dv.getUint32(0, true), 0x04034b50);
  assert.equal(dv.getUint16(6, true) & 0x0800, 0x0800);
  const end = bytes.length - 22;
  assert.equal(dv.getUint32(end, true), 0x06054b50);
  assert.equal(dv.getUint16(end + 10, true), 2);
  const cdSize = dv.getUint32(end + 12, true);
  const cdOffset = dv.getUint32(end + 16, true);
  assert.equal(cdOffset + cdSize, end);
  assert.equal(dv.getUint32(cdOffset, true), 0x02014b50);
  const nameLen = dv.getUint16(cdOffset + 28, true);
  const second = cdOffset + 46 + nameLen;
  assert.equal(dv.getUint32(second + 16, true), crc32([new TextEncoder().encode("hello")]));
  const local = dv.getUint32(second + 42, true);
  assert.equal(dv.getUint32(local, true), 0x04034b50);
  const n = dv.getUint16(local + 26, true);
  assert.equal(new TextDecoder().decode(bytes.subarray(local + 30, local + 30 + n)), "文件夹/a.txt");
  assert.equal(new TextDecoder().decode(bytes.subarray(local + 30 + n, local + 30 + n + 5)), "hello");
});

test("validName 拒绝路径穿越、分隔符、冒号及控制字符", () => {
  for (const bad of ["", ".", "..", "a/b", "a\\b", "C:a", "bad\0name", "bad\x1fname", "bad\x7fname"]) {
    assert.equal(validName(bad), false, JSON.stringify(bad));
  }
  for (const good of ["a.txt", "文件夹", "hello world (1).bin", ".hidden"]) {
    assert.equal(validName(good), true, good);
  }
});

test("LocalFiles.read 校验偏移与长度参数并将单次读取限制在 CHUNK 内", async () => {
  const sliceCalls: [number, number][] = [];
  const totalSize = 3 * 1024 * 1024;
  const fakeFile: any = {
    name: "big.bin",
    size: totalSize,
    lastModified: 1000,
    slice(start: number, end: number) {
      sliceCalls.push([start, end]);
      return { arrayBuffer: async () => new ArrayBuffer(end - start) };
    },
  };
  const dt: any = {
    items: [{ kind: "file", webkitGetAsEntry: () => null, getAsFile: () => fakeFile }],
  };
  const files = LocalFiles.fromDataTransfer(dt)!;
  assert.ok(files);

  await assert.rejects(files.read(["big.bin"], -1, 10), (e) => e === "invalid");
  await assert.rejects(files.read(["big.bin"], 1.5, 10), (e) => e === "invalid");
  await assert.rejects(files.read(["big.bin"], 0, -5), (e) => e === "invalid");
  assert.equal((await files.read(["big.bin"], totalSize, 10)).length, 0);
  assert.equal((await files.read(["big.bin"], 0, 0)).length, 0);

  const got = await files.read(["big.bin"], 4, 2 * 1024 * 1024);
  assert.equal(got.length, 1 << 20);
  assert.deepEqual(sliceCalls, [[4, 4 + (1 << 20)]]);
});

test("ZipWriter 处理极端时间戳并限制文件名长度与条目数量", async () => {
  const zip = new ZipWriter();
  zip.file("old.txt", [new Uint8Array([1])], Date.UTC(1970, 0, 1));
  zip.file("future.txt", [new Uint8Array([2])], Date.UTC(2150, 5, 1));
  zip.file("nan.txt", [new Uint8Array([3])], Number.NaN);
  zip.file("huge.txt", [new Uint8Array([4])], 1e20);
  const bytes = new Uint8Array(await zip.finish().arrayBuffer());
  const dv = new DataView(bytes.buffer);
  const yr0 = ((dv.getUint16(12, true) >> 9) & 0x7f) + 1980;
  assert.equal(yr0, 1980);

  const longZip = new ZipWriter();
  assert.throws(() => longZip.file("a".repeat(0x10000), [new Uint8Array(0)], null), (e) => e === "invalid");

  const fullZip = new ZipWriter();
  for (let i = 0; i < 0xffff; i++) fullZip.dir(`d${i}`);
  assert.throws(() => fullZip.dir("overflow"), (e) => e === "tooMany");
});

test("download 拒绝路径穿越、重复路径以及超过请求大小的恶意数据块", async () => {
  const prevWin = (globalThis as any).window;
  (globalThis as any).window = {};
  try {
    const mockApi: any = {
      remoteList: async () => [],
      remoteRead: async () => new Uint8Array(16),
      remoteClose() {},
    };
    await assert.rejects(
      download(mockApi, 1, 1, [{ path: ["..", "evil"], kind: "file", size: 4, mtime: null }], () => {}),
      (e) => e === "invalid",
    );
    await assert.rejects(
      download(
        mockApi,
        1,
        1,
        [
          { path: ["dup.txt"], kind: "file", size: 4, mtime: null },
          { path: ["dup.txt"], kind: "file", size: 4, mtime: null },
        ],
        () => {},
      ),
      (e) => e === "invalid",
    );
    await assert.rejects(
      download(mockApi, 1, 1, [{ path: ["ok.txt"], kind: "file", size: 4, mtime: null }], () => {}),
      (e) => e === "changed",
    );
  } finally {
    if (prevWin === undefined) delete (globalThis as any).window;
    else (globalThis as any).window = prevWin;
  }
});
