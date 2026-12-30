import assert from "node:assert/strict";
import { test } from "node:test";
import type { CloudDevicesSnapshot, SavedDevice } from "../src/lib/api.ts";
import {
  buildUnifiedDevices,
  filterAndSortQuickDevices,
  groupByPresence,
  rowSessionOpts,
} from "../src/lib/device-list.ts";

const quality = { fps: 30, bitrateKbps: 4000, maxShort: 1080, adaptive: true, codec: "h264" as const };

function makeCloud(): CloudDevicesSnapshot {
  return {
    groups: [
      { id: "g1", name: "Work", sortOrder: 1, createdAt: 1 },
      { id: "g2", name: "Home", sortOrder: 2, createdAt: 2 },
    ],
    ownedDevices: [
      {
        id: "own-self",
        userId: "u1",
        ownerUsername: "alice",
        groupId: "g1",
        code: 100001,
        hostname: "LOCAL-PC",
        os: "Windows 11",
        alias: "This PC",
        hostKey: "HK-SELF",
        prefs: null,
        createdAt: 1,
        lastSeenAt: 1,
        online: true,
        activeSessions: 0,
        liveName: "LOCAL-PC",
        liveOs: "Windows 11",
      },
      {
        id: "own-online-old",
        userId: "u1",
        ownerUsername: "alice",
        groupId: "g1",
        code: 200002,
        hostname: "BUILD-BOX",
        os: "Linux",
        alias: "Build Server",
        hostKey: "hk-build",
        prefs: null,
        createdAt: 1,
        lastSeenAt: 1,
        online: true,
        activeSessions: 0,
        liveName: "Build Live",
        liveOs: "Ubuntu 24.04",
      },
      {
        id: "own-online-recent",
        userId: "u1",
        ownerUsername: "alice",
        groupId: "g1",
        code: 300003,
        hostname: "DESIGN-MAC",
        os: "macOS",
        alias: "",
        hostKey: "hk-design",
        prefs: null,
        createdAt: 1,
        lastSeenAt: 1,
        online: true,
        activeSessions: 0,
        liveName: null,
        liveOs: null,
      },
      {
        id: "own-offline",
        userId: "u1",
        ownerUsername: "alice",
        groupId: "g2",
        code: 400004,
        hostname: "SLEEPING-PC",
        os: "Windows 10",
        alias: "Bedroom PC",
        hostKey: "hk-sleep",
        prefs: null,
        createdAt: 1,
        lastSeenAt: 1,
        online: false,
        activeSessions: 0,
        liveName: null,
        liveOs: null,
      },
    ],
    savedDevices: [
      {
        id: "sav-dup-hk",
        groupId: "g2",
        code: 999222,
        alias: "Duplicate by hostKey",
        hostName: "BUILD-BOX",
        hostOs: "Linux",
        hostKey: "HK-BUILD",
        resumeToken: [1, 2],
        prefs: null,
        createdAt: 1,
        updatedAt: 1,
      },
      {
        id: "sav-dup-code",
        groupId: "g2",
        code: 300003,
        alias: "Duplicate by code",
        hostName: "DESIGN-MAC",
        hostOs: "macOS",
        hostKey: "other-hk",
        resumeToken: [3, 4],
        prefs: null,
        createdAt: 1,
        updatedAt: 1,
      },
      {
        id: "sav-cloud",
        groupId: "g2",
        code: 500005,
        alias: "Lab Windows",
        hostName: "LAB-WIN",
        hostOs: "Windows 11",
        hostKey: "hk-lab",
        resumeToken: [7, 8, 9],
        prefs: null,
        createdAt: 1,
        updatedAt: 1,
      },
    ],
  };
}

function makeLocalDevices(): SavedDevice[] {
  return [
    {
      code: "200002",
      alias: "Local Override Ignored",
      name: "BUILD-BOX",
      os: "Linux",
      resume: null,
      lastUsed: 1000,
      quality,
      hostKey: "hk-build",
    },
    {
      code: "300003",
      alias: null,
      name: "DESIGN-MAC",
      os: "macOS",
      resume: null,
      lastUsed: 5000,
      quality,
      hostKey: "hk-design",
    },
    {
      code: "600006",
      alias: "Studio Desktop",
      name: "STUDIO",
      os: "Windows 11",
      resume: [5, 6],
      lastUsed: 9000,
      quality,
      hostKey: "hk-studio",
    },
    {
      code: "700007",
      alias: null,
      name: "LOCAL-PC-DUP",
      os: "Windows 11",
      resume: null,
      lastUsed: 9500,
      quality,
      hostKey: "hk-self",
    },
  ];
}

test("buildUnifiedDevices 去重 code 与 hostKey（忽略大小写），排除本机，并保留本地 lastUsed", () => {
  const rows = buildUnifiedDevices({
    signedIn: true,
    cloud: makeCloud(),
    devices: makeLocalDevices(),
    localIdentity: { deviceId: "own-self", code: 100001, hostKey: "hk-self" },
  });

  assert.deepEqual(
    rows.map((r) => ({ key: r.key, code: r.code, title: r.title, lastUsed: r.lastUsed })),
    [
      { key: "owned:own-online-old", code: "200002", title: "Build Server", lastUsed: 1000 },
      { key: "owned:own-online-recent", code: "300003", title: "DESIGN-MAC", lastUsed: 5000 },
      { key: "owned:own-offline", code: "400004", title: "Bedroom PC", lastUsed: null },
      { key: "saved:sav-cloud", code: "500005", title: "Lab Windows", lastUsed: null },
      { key: "local:600006", code: "600006", title: "Studio Desktop", lastUsed: 9000 },
    ],
  );
});

test("rowSessionOpts 为 owned、cloudSaved 和 local 返回正确的会话选项", () => {
  const rows = buildUnifiedDevices({
    signedIn: true,
    cloud: makeCloud(),
    devices: makeLocalDevices(),
    localIdentity: { deviceId: "own-self", code: 100001, hostKey: "hk-self" },
  });

  const owned = rows.find((r) => r.key === "owned:own-online-old")!;
  assert.deepEqual(rowSessionOpts(owned), {
    hostKey: "hk-build",
    name: "Build Live",
    os: "Ubuntu 24.04",
    pairing: null,
  });

  const saved = rows.find((r) => r.key === "saved:sav-cloud")!;
  assert.deepEqual(rowSessionOpts(saved), {
    hostKey: "hk-lab",
    resume: [7, 8, 9],
    name: "LAB-WIN",
    os: "Windows 11",
  });

  const local = rows.find((r) => r.key === "local:600006")!;
  assert.equal(rowSessionOpts(local), undefined);
});

test("filterAndSortQuickDevices 按在线可连 > 已保存 > 已打开 > 离线优先级及最近使用时间排序，并支持分组与格式化控制码搜索", () => {
  const rows = buildUnifiedDevices({
    signedIn: true,
    cloud: makeCloud(),
    devices: makeLocalDevices(),
    localIdentity: { deviceId: "own-self", code: 100001, hostKey: "hk-self" },
  });

  // 300003 已在会话中打开，因此 200002 (online) 排最前，其次 saved/local (600006 lastUsed=9000, 500005 lastUsed=null)，再其次已打开 300003，最后离线 400004
  const sorted = filterAndSortQuickDevices(rows, {
    query: "",
    groupId: "all",
    openCodes: new Set(["300003"]),
    locale: "en",
  });
  assert.deepEqual(
    sorted.map((r) => r.code),
    ["200002", "600006", "500005", "300003", "400004"],
  );

  // 无已打开会话时，在线的两台按 lastUsed 降序排在最前
  const sortedNoOpen = filterAndSortQuickDevices(rows, {
    query: "",
    groupId: "all",
    openCodes: new Set(),
    locale: "en",
  });
  assert.deepEqual(
    sortedNoOpen.map((r) => r.code),
    ["300003", "200002", "600006", "500005", "400004"],
  );

  // 分组筛选
  const groupFiltered = filterAndSortQuickDevices(rows, {
    query: "",
    groupId: "g2",
    openCodes: new Set(),
    locale: "en",
  });
  assert.deepEqual(
    groupFiltered.map((r) => r.code),
    ["500005", "400004"],
  );

  // 带空格的控制码、不带空格的控制码、设备名称/系统搜索
  assert.deepEqual(
    filterAndSortQuickDevices(rows, { query: "600 006", groupId: "all", openCodes: new Set(), locale: "en" }).map((r) => r.code),
    ["600006"],
  );
  assert.deepEqual(
    filterAndSortQuickDevices(rows, { query: "6000", groupId: "all", openCodes: new Set(), locale: "en" }).map((r) => r.code),
    ["600006"],
  );
  assert.deepEqual(
    filterAndSortQuickDevices(rows, { query: "ubuntu", groupId: "all", openCodes: new Set(), locale: "en" }).map((r) => r.code),
    ["200002"],
  );
});

test("presence sections keep saved devices separate and prefer an open desktop", () => {
  const rows = buildUnifiedDevices({ signedIn: true, cloud: makeCloud(), devices: [], localIdentity: {} });
  const offline = rows.find(row => row.online === false)!;
  const normal = groupByPresence(rows, new Map());
  assert.deepEqual(normal.saved, rows.filter(row => row.online === null));
  assert.deepEqual(normal.online, rows.filter(row => row.online === true));
  assert.deepEqual(normal.offline, rows.filter(row => row.online === false));
  const active = groupByPresence(rows, new Map([[offline.code, {}]]));
  assert.ok(active.online.includes(offline));
  assert.ok(!active.offline.includes(offline));
});
