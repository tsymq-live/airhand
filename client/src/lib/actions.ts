// 跨组件的操作：连接、我的设备、重新打开关闭的会话、关闭控制台（先确认）、全屏、账号与云端设备。
import {
  api,
  toProblem,
  type AccountError,
  type AccountState,
  type AllSettingsSnapshot,
  type BrowserLoginPoll,
  type BrowserLoginStart,
  type CloudDevicesSnapshot,
  type CloudSavedDevice,
  type ConfirmPasswordResetInput,
  type DisplaySettings,
  type HostSettingsAction,
  type LockVerifyResult,
  type LoginOutcome,
  type OwnedDevice,
  type ProxySettingsInput,
  type ProxySettingsView,
  type ProxyTestResult,
  type QualitySettings,
  type RegisterPasswordInput,
  type ResumeToken,
  type SavedDevice,
  type SecuritySettingsPatch,
  type SecuritySettingsView,
  type SendEmailCodeInput,
  type SendEmailCodeResult,
  type ServerAuthInfo,
  type SetupAccountInput,
  type VerifyLoginEmailInput,
} from "./api";
import {
  deleteLocalDevicePrefs,
  extractSavedDevicePrefs,
  hasDevicePrefs,
  loadLocalDevicePrefs,
  mergeDevicePrefs,
  patchCloudPrefs,
  sanitizeDevicePrefs,
  saveLocalDevicePrefs,
  toStoredDesktopPrefs,
  type DevicePrefs,
} from "./device-prefs";
import * as devices from "./devices";
import { defaultKeyboardSettings, keyboardLockCodes, type KeyboardSettings } from "./keyboard-settings";
import { OS } from "./platform";
import { RemoteSession, sessionHotkeys } from "./session";
import { emptyDraft, isDesktop, store, type Session } from "./store";
import type { TerminalSession } from "./terminal";

export { fmtCode } from "./devices";

/** 新建连接标签里正在连的会话（关掉这个标签就放弃） */
let pending: Session | null = null;

/**
 * 怎么连：配对码（对方要求配对时；对方的身份变了、用户确认是重装之后也是重新配对，
 * 配对码认的就是对方，记着的旧公钥不作数，见 airhand_proto::handshake 的"身份"）
 */
export interface OpenOptions {
  pairing?: string | null;
  hostKey?: string | null;
  resume?: ResumeToken | null;
  name?: string;
  os?: string;
  /** 用户在新建连接页手动点选过画质预设：覆盖记住的设备画质并作为本次新偏好 */
  overrideQuality?: boolean;
}

const padNumCode = (n: number) => (n > 0 ? String(n).padStart(6, "0") : "");

function findCloudOwned(
  cloud: CloudDevicesSnapshot | null,
  code: string,
  hostKey?: string | null,
): OwnedDevice | undefined {
  if (!cloud) return undefined;
  const key = hostKey?.trim() || "";
  if (key) {
    const byKey = cloud.ownedDevices.find((d) => d.hostKey && d.hostKey === key);
    if (byKey) return byKey;
  }
  const num = Number(code);
  if (Number.isFinite(num) && num > 0) {
    return cloud.ownedDevices.find((d) => d.code === num || padNumCode(d.code) === code);
  }
  return undefined;
}

function findCloudSaved(
  cloud: CloudDevicesSnapshot | null,
  code: string,
  hostKey?: string | null,
): CloudSavedDevice | undefined {
  if (!cloud) return undefined;
  const key = hostKey?.trim() || "";
  if (key) {
    const byKey = cloud.savedDevices.find((d) => d.hostKey && d.hostKey === key);
    if (byKey) return byKey;
  }
  const num = Number(code);
  if (Number.isFinite(num) && num > 0) {
    return cloud.savedDevices.find((d) => d.code === num || padNumCode(d.code) === code);
  }
  return undefined;
}

function resolveMergedPrefs(
  list: SavedDevice[],
  cloud: CloudDevicesSnapshot | null,
  signedIn: boolean,
  code: string,
  hostKey?: string | null,
): DevicePrefs {
  const existing = list.find((d) => d.code === code);
  const localPrefs = mergeDevicePrefs(extractSavedDevicePrefs(existing), loadLocalDevicePrefs(code));
  if (!signedIn || !cloud) return localPrefs;
  const owned = findCloudOwned(cloud, code, hostKey ?? existing?.hostKey);
  const saved = owned ? undefined : findCloudSaved(cloud, code, hostKey ?? existing?.hostKey);
  const rawCloud = owned?.prefs ?? saved?.prefs;
  if (!rawCloud) return localPrefs;
  return mergeDevicePrefs(localPrefs, sanitizeDevicePrefs(rawCloud));
}

function resolveSavedTarget(
  list: SavedDevice[],
  cloud: CloudDevicesSnapshot | null,
  signedIn: boolean,
  code: string,
  opts: OpenOptions,
): SavedDevice | undefined {
  const existing = list.find((d) => d.code === code);
  const owned = signedIn ? findCloudOwned(cloud, code, opts.hostKey ?? existing?.hostKey) : undefined;
  const cloudSaved = signedIn && !owned ? findCloudSaved(cloud, code, opts.hostKey ?? existing?.hostKey) : undefined;
  const mergedPrefs = resolveMergedPrefs(list, cloud, signedIn, code, opts.hostKey);

  const hostKey = opts.hostKey ?? existing?.hostKey ?? owned?.hostKey ?? cloudSaved?.hostKey ?? null;
  const resume = opts.resume ?? existing?.resume ?? cloudSaved?.resumeToken ?? null;
  const name = existing?.name || opts.name || owned?.liveName || owned?.hostname || cloudSaved?.hostName || "";
  const os = existing?.os || opts.os || owned?.liveOs || owned?.os || cloudSaved?.hostOs || "";

  if (existing) {
    return {
      ...existing,
      name,
      os,
      hostKey: hostKey || null,
      resume,
      quality: mergedPrefs.quality ?? existing.quality,
      mouse: mergedPrefs.mouse ?? existing.mouse,
      swapCtrlCommand: mergedPrefs.swapCtrlCommand ?? existing.swapCtrlCommand,
      prefs: mergedPrefs,
    };
  }
  if (!hostKey && !hasDevicePrefs(mergedPrefs) && !name) return undefined;
  return {
    code,
    name,
    os,
    alias: owned?.alias || cloudSaved?.alias || null,
    resume,
    quality: mergedPrefs.quality ?? null,
    hostKey: hostKey || null,
    mouse: mergedPrefs.mouse ?? null,
    swapCtrlCommand: mergedPrefs.swapCtrlCommand ?? false,
    lastUsed: 0,
    prefs: hasDevicePrefs(mergedPrefs) ? mergedPrefs : null,
  };
}

/**
 * 连接控制码为 `code` 的电脑，在新建连接标签里显示进度和错误，连上后这个标签变成会话标签。
 * 已经有这台电脑的标签：切过去（断开了就重新连接）。
 */
export async function openSession(code: string, settings: QualitySettings, opts: OpenOptions = {}): Promise<void> {
  const st = store.get();
  const dup = st.sessions.filter(isDesktop).find((s) => s.code === code);
  if (dup) {
    if (st.view === "new") store.closeDraft();
    store.setView(dup.id);
    if (dup.state === "closed") {
      if (opts.pairing) dup.pairWith(opts.pairing);
      else dup.reconnect();
    }
    return;
  }
  if (!st.draft) store.newTab();
  if (store.get().draft?.busy) return;
  store.patchDraft({ digits: code.split(""), busy: true, error: null, terminal: false });
  // 我的设备 / 云端设备里有：带着上次的重连凭证和独立连接偏好连，只认记着的对方公钥
  const signedIn = Boolean(st.account?.signedIn);
  const saved = resolveSavedTarget(st.devices, st.cloud, signedIn, code, opts);
  const mergedPrefs = saved?.prefs ?? resolveMergedPrefs(st.devices, st.cloud, signedIn, code, opts.hostKey);
  const effectiveSettings = opts.overrideQuality ? settings : (mergedPrefs.quality ?? settings);
  const initialPrefs: DevicePrefs = opts.overrideQuality
    ? { ...mergedPrefs, quality: settings, updatedAt: Date.now() }
    : mergedPrefs;
  const sessionSaved = saved
    ? { ...saved, prefs: initialPrefs }
    : hasDevicePrefs(initialPrefs) || initialPrefs.updatedAt
      ? {
          resume: null,
          name: opts.name ?? "",
          os: opts.os ?? "",
          hostKey: opts.hostKey ?? null,
          mouse: initialPrefs.mouse ?? null,
          swapCtrlCommand: initialPrefs.swapCtrlCommand ?? false,
          prefs: initialPrefs,
        }
      : undefined;
  const s = new RemoteSession(code, effectiveSettings, sessionSaved, opts.pairing);
  pending = s;
  try {
    await s.open();
    if (pending !== s) {
      // 等待期间关掉了新建连接标签
      s.dispose();
      return;
    }
    store.add(s);
    // 连上了就记进我的设备（在等对方上线的，等连上时再记）；之后每次重连、改偏好也更新
    if (s.sid !== null) rememberSession(s);
    s.onConnected = rememberSession;
    s.onPrefsChange = rememberPrefs;
  } catch (e) {
    s.dispose();
    if (pending === s) store.patchDraft({ busy: false, error: toProblem(e) });
  } finally {
    if (pending === s) pending = null;
  }
}

export const MAX_VIRTUAL_SESSIONS_PER_HOST = 4;

export function countHostDesktopSessions(code: string): number {
  return store.get().sessions.filter((s) => isDesktop(s) && s.code === code).length;
}

/**
 * 基于已有桌面会话，在同一主机上新建一个独立虚拟屏幕会话标签（最多 4 个），不触发同控制码去重。
 */
export async function openVirtualScreen(
  source: RemoteSession,
  resolution?: { width: number; height: number },
): Promise<void> {
  const st = store.get();
  if (st.sessions.filter((x) => isDesktop(x) && x.code === source.code).length >= MAX_VIRTUAL_SESSIONS_PER_HOST) {
    return;
  }
  const signedIn = Boolean(st.account?.signedIn);
  const resolved = resolveSavedTarget(st.devices, st.cloud, signedIn, source.code, {
    hostKey: source.hostKey,
    name: source.hostName,
    os: source.hostOs,
    resume: source.resumeToken,
  });
  const basePrefs = resolved?.prefs ?? {};
  const width = resolution?.width ?? source.virtualWidth;
  const height = resolution?.height ?? source.virtualHeight;
  const mergedPrefs: DevicePrefs = {
    ...basePrefs,
    virtualDisplay: true,
    ...(width > 0 && height > 0 ? { virtualWidth: width, virtualHeight: height } : {}),
  };
  const saved = {
    resume: source.resumeToken ?? resolved?.resume ?? null,
    name: source.hostName || resolved?.name || "",
    os: source.hostOs || resolved?.os || "",
    hostKey: source.hostKey ?? resolved?.hostKey ?? null,
    mouse: source.mouseMode ?? resolved?.mouse ?? null,
    swapCtrlCommand: source.swapCtrlCommand ?? resolved?.swapCtrlCommand ?? false,
    prefs: mergedPrefs,
  };
  const s = new RemoteSession(
    source.code,
    { ...source.settings },
    saved,
    null,
    {
      virtualDisplay: { on: true, width, height },
      forceVirtualDisplay: true,
    },
  );
  s.onConnected = rememberSession;
  s.onPrefsChange = rememberPrefs;
  store.addAfter(source.id, s);
  try {
    await s.open();
    if (!s.isDisposed && s.sid !== null) rememberSession(s);
  } catch (e) {
    if (!s.isDisposed) s.failOpen(toProblem(e));
  }
}

/**
 * 在控制码为 `code` 的电脑上开一个远程终端（不传画面，见 terminal.ts），在新建连接标签里显示进度和错误，连上后这个标签变成终端标签。
 * 同一台电脑可以开好几个终端（每个标签一个）
 */
export async function openTerminal(code: string, opts: OpenOptions = {}): Promise<void> {
  const st = store.get();
  if (!st.draft) store.newTab();
  if (store.get().draft?.busy) return;
  store.patchDraft({ digits: code.split(""), busy: true, error: null, terminal: true });
  // 和桌面会话一样：我的设备里有的带着上次的重连凭证、只认记着的对方公钥
  const saved = resolveSavedTarget(st.devices, st.cloud, Boolean(st.account?.signedIn), code, opts);
  // 终端（xterm.js）用到时才加载：不开终端的不用多下载它
  let s: TerminalSession;
  try {
    const { TerminalSession } = await import("./terminal");
    s = new TerminalSession(code, saved, opts.pairing);
  } catch (e) {
    store.patchDraft({ busy: false, error: toProblem(e) });
    return;
  }
  pending = s;
  try {
    await s.open();
    if (pending !== s) {
      s.dispose();
      return;
    }
    store.add(s);
    if (s.sid !== null) rememberTerminal(s);
    s.onConnected = rememberTerminal;
  } catch (e) {
    s.dispose();
    if (pending === s) store.patchDraft({ busy: false, error: toProblem(e) });
  } finally {
    if (pending === s) pending = null;
  }
}

/** 关闭新建连接标签（正在连接就放弃） */
export function closeDraft() {
  const st = store.get();
  if (!st.draft || st.sessions.length === 0) return;
  pending = null;
  store.closeDraft();
}

/** 关闭标签：会话标签 = 断开连接，新建连接标签 = 放弃输入 */
export function closeTab(view: string) {
  if (view === "new") closeDraft();
  else if (view !== "grid") {
    const closing = store.get().sessions.find((s) => s.id === view);
    if (closing) void flushCloudPrefsSync(closing.code);
    store.remove(view);
  }
}

/** 重新打开最近关闭的会话（Ctrl+Shift+T） */
export function reopenLast() {
  const r = store.get().recent[0];
  if (!r) return;
  store.newTab();
  if (r.settings) void openSession(r.code, r.settings);
  else void openTerminal(r.code);
}

// ── 我的设备 ──

/** 读出保存的设备（打开控制台时） */
export async function loadDevices() {
  const list = await api.loadDevices().catch((e) => {
    console.warn("can't load the saved devices", e);
    return null;
  });
  // 读的时候控制台里可能已经记下了新连上的（很少见）：合在一起
  const now = store.get().devices;
  const merged = list ? devices.sortDevices([...now, ...list.filter((d) => !now.some((x) => x.code === d.code))]) : now;
  store.setDevices(merged.slice(0, devices.MAX_DEVICES), list !== null);
  if (list && now.length > 0) saveDevices();
}

/** 保存：一次只存一份，存的时候取最新的列表（连续几次变化只存最后一次，也不会旧的盖掉新的） */
let saving: Promise<void> = Promise.resolve();
let dirty = false;
/** 还没存完的次数 */
let unsaved = 0;

function saveDevices() {
  if (!store.get().devicesSaved) return;
  dirty = true;
  unsaved++;
  saving = saving.then(async () => {
    try {
      if (!dirty) return;
      dirty = false;
      await api.saveDevices(store.get().devices).catch((e) => console.warn("can't save the devices", e));
    } finally {
      unsaved--;
    }
  });
}

function setDevices(list: SavedDevice[]) {
  if (list === store.get().devices) return;
  store.setDevices(list);
  saveDevices();
}

interface PendingCloudPrefsSync {
  timer: ReturnType<typeof setTimeout>;
  run: () => Promise<void>;
}

const cloudPrefsTimers = new Map<string, PendingCloudPrefsSync>();
const inFlightCloudPrefs = new Set<Promise<void>>();
const CLOUD_PREFS_DEBOUNCE_MS = 400;

function trackCloudSync(p: Promise<void>): Promise<void> {
  inFlightCloudPrefs.add(p);
  return p.finally(() => {
    inFlightCloudPrefs.delete(p);
  });
}

function updateOptimisticCloudPrefs(
  code: string,
  hostKey: string | null | undefined,
  prefs: DevicePrefs,
): { owned?: OwnedDevice; saved?: CloudSavedDevice; patchedPrefs?: Record<string, unknown> } {
  const st = store.get();
  if (!st.account?.signedIn || !st.cloud) return {};
  const owned = findCloudOwned(st.cloud, code, hostKey);
  if (owned) {
    const patchedPrefs = patchCloudPrefs(owned.prefs, prefs);
    store.setCloud({
      ...st.cloud,
      ownedDevices: st.cloud.ownedDevices.map((d) => (d.id === owned.id ? { ...d, prefs: patchedPrefs } : d)),
    });
    return { owned, patchedPrefs };
  }
  const saved = findCloudSaved(st.cloud, code, hostKey);
  if (saved) {
    const patchedPrefs = patchCloudPrefs(saved.prefs, prefs);
    store.setCloud({
      ...st.cloud,
      savedDevices: st.cloud.savedDevices.map((d) => (d.id === saved.id ? { ...d, prefs: patchedPrefs } : d)),
    });
    return { saved, patchedPrefs };
  }
  return {};
}

async function pushCloudDevicePrefsNow(snap: {
  code: string;
  name: string;
  os: string;
  hostKey: string | null;
  resume: ResumeToken | null;
  prefs: DevicePrefs;
}) {
  const accountBackend = api.account;
  if (!accountBackend) return;
  const st = store.get();
  if (!st.account?.signedIn) return;
  const owned = findCloudOwned(st.cloud, snap.code, snap.hostKey);
  if (owned) {
    if (typeof accountBackend.updateOwned !== "function") return;
    const nextPrefs = patchCloudPrefs(owned.prefs, snap.prefs);
    const updated = await accountBackend.updateOwned(owned.id, { prefs: nextPrefs });
    const latest = store.get().cloud;
    if (latest) {
      store.setCloud({
        ...latest,
        ownedDevices: latest.ownedDevices.map((d) => (d.id === owned.id ? { ...d, ...updated } : d)),
      });
    }
    return;
  }
  const saved = findCloudSaved(st.cloud, snap.code, snap.hostKey);
  if (saved && typeof accountBackend.updateSaved === "function") {
    const nextPrefs = patchCloudPrefs(saved.prefs, snap.prefs);
    const updated = await accountBackend.updateSaved(saved.id, { prefs: nextPrefs });
    const latest = store.get().cloud;
    if (latest) {
      store.setCloud({
        ...latest,
        savedDevices: latest.savedDevices.map((d) => (d.id === saved.id ? updated : d)),
      });
    }
    return;
  }
  const num = Number(snap.code);
  if (!Number.isFinite(num) || num <= 0) return;
  const localAlias = st.devices.find((d) => d.code === snap.code)?.alias ?? "";
  await accountBackend.upsertSaved({
    groupId: saved?.groupId ?? undefined,
    code: num,
    alias: localAlias,
    hostName: snap.name,
    hostOs: snap.os,
    hostKey: snap.hostKey ?? "",
    resumeToken: snap.resume ?? undefined,
    prefs: patchCloudPrefs(saved?.prefs, snap.prefs),
  });
  await loadCloudDevices();
}

function scheduleCloudPrefsSync(snap: {
  code: string;
  name: string;
  os: string;
  hostKey: string | null;
  resume: ResumeToken | null;
  prefs: DevicePrefs;
}) {
  const accountBackend = api.account;
  if (!accountBackend || !store.get().account?.signedIn) return;
  updateOptimisticCloudPrefs(snap.code, snap.hostKey, snap.prefs);
  const existing = cloudPrefsTimers.get(snap.code);
  if (existing) clearTimeout(existing.timer);
  const run = () =>
    trackCloudSync(
      pushCloudDevicePrefsNow(snap).catch((e) => console.warn("can't sync device prefs to cloud", e)),
    );
  const timer = setTimeout(() => {
    cloudPrefsTimers.delete(snap.code);
    void run();
  }, CLOUD_PREFS_DEBOUNCE_MS);
  cloudPrefsTimers.set(snap.code, { timer, run });
}

export async function flushCloudPrefsSync(code?: string): Promise<void> {
  const tasks: Promise<void>[] = [];
  if (code) {
    const item = cloudPrefsTimers.get(code);
    if (item) {
      clearTimeout(item.timer);
      cloudPrefsTimers.delete(code);
      tasks.push(item.run());
    }
  } else {
    for (const [k, item] of cloudPrefsTimers.entries()) {
      clearTimeout(item.timer);
      cloudPrefsTimers.delete(k);
      tasks.push(item.run());
    }
  }
  for (const p of inFlightCloudPrefs) tasks.push(p);
  if (tasks.length > 0) await Promise.allSettled(tasks);
}

/** 连上了：记下这台电脑（名字、系统、重连凭证、画质、鼠标模式、连接偏好、时间） */
export function rememberSession(s: RemoteSession) {
  const prefs =
    typeof (s as { exportPrefs?: unknown }).exportPrefs === "function" ? s.exportPrefs() : undefined;
  const desktopPrefs = prefs ? toStoredDesktopPrefs(prefs) : undefined;
  const seen = {
    code: s.code,
    name: s.hostName,
    os: s.hostOs,
    resume: s.resumeToken,
    quality: s.settings,
    hostKey: s.hostKey,
    mouse: s.mouseMode,
    swapCtrlCommand: s.swapCtrlCommand,
    ...(desktopPrefs !== undefined ? { prefs: desktopPrefs } : {}),
  };
  setDevices(devices.remember(store.get().devices, seen, Date.now()));
  if (prefs && !store.get().devicesSaved && (hasDevicePrefs(prefs) || prefs.updatedAt)) {
    saveLocalDevicePrefs(s.code, prefs);
  }
  syncSavedToCloud(seen, prefs);
}

/** 终端连上了：同样记下这台电脑（画质、鼠标模式这些桌面的偏好不动） */
function rememberTerminal(s: TerminalSession) {
  const seen = {
    code: s.code,
    name: s.hostName,
    os: s.hostOs,
    resume: s.resumeToken,
    quality: null,
    hostKey: s.hostKey,
  };
  setDevices(devices.remember(store.get().devices, seen, Date.now()));
  syncSavedToCloud(seen);
}

export function isOwnedCode(cloud: CloudDevicesSnapshot | null, code: string): boolean {
  if (!cloud) return false;
  const num = Number(code);
  return Number.isFinite(num) && num > 0 && cloud.ownedDevices.some((d) => d.code === num);
}

function syncSavedToCloud(
  seen: {
    code: string;
    name: string;
    os: string;
    hostKey: string | null;
    resume: ResumeToken | null;
  },
  prefs?: DevicePrefs,
) {
  const accountBackend = api.account;
  if (!accountBackend) return;
  const st = store.get();
  if (!st.account?.signedIn) return;
  const owned = findCloudOwned(st.cloud, seen.code, seen.hostKey);
  if (owned || isOwnedCode(st.cloud, seen.code)) {
    if (owned && prefs && hasDevicePrefs(prefs)) {
      const cloudPrefs = sanitizeDevicePrefs(owned.prefs);
      const lt = prefs.updatedAt ?? 0;
      const ct = cloudPrefs.updatedAt ?? 0;
      if ((lt > ct || (!hasDevicePrefs(cloudPrefs) && lt >= ct)) && typeof accountBackend.updateOwned === "function") {
        const merged = mergeDevicePrefs(prefs, cloudPrefs);
        updateOptimisticCloudPrefs(seen.code, seen.hostKey, merged);
        void trackCloudSync(
          accountBackend
            .updateOwned(owned.id, { prefs: patchCloudPrefs(owned.prefs, merged) })
            .then((updated) => {
              const latest = store.get().cloud;
              if (latest) {
                store.setCloud({
                  ...latest,
                  ownedDevices: latest.ownedDevices.map((d) => (d.id === owned.id ? { ...d, ...updated } : d)),
                });
              }
            })
            .catch((e) => console.warn("can't sync owned device prefs to cloud", e)),
        );
      }
    }
    return;
  }
  const num = Number(seen.code);
  if (!Number.isFinite(num) || num <= 0) return;
  const localAlias = st.devices.find((d) => d.code === seen.code)?.alias ?? "";
  const existingCloud = findCloudSaved(st.cloud, seen.code, seen.hostKey);
  const prefsPayload = prefs
    ? patchCloudPrefs(existingCloud?.prefs, mergeDevicePrefs(prefs, sanitizeDevicePrefs(existingCloud?.prefs)))
    : existingCloud?.prefs;
  if (prefsPayload && existingCloud) {
    updateOptimisticCloudPrefs(seen.code, seen.hostKey, sanitizeDevicePrefs(prefsPayload));
  }
  void trackCloudSync(
    accountBackend
      .upsertSaved({
        groupId: existingCloud?.groupId ?? undefined,
        code: num,
        alias: localAlias,
        hostName: seen.name,
        hostOs: seen.os,
        hostKey: seen.hostKey ?? "",
        resumeToken: seen.resume ?? undefined,
        prefs: prefsPayload,
      })
      .then(() => loadCloudDevices())
      .then(() => {})
      .catch((e) => console.warn("can't sync saved device to cloud", e)),
  );
}

/** 任意单设备会话偏好变化（防窥、声音、麦克风、缩放、显示器、画质、输入等）：同步到本地与云端 */
export function rememberPrefs(s: RemoteSession) {
  const prefs =
    typeof (s as { exportPrefs?: unknown }).exportPrefs === "function" ? s.exportPrefs() : undefined;
  const desktopPrefs = prefs ? toStoredDesktopPrefs(prefs) : undefined;
  setDevices(
    devices.patchDevice(store.get().devices, s.code, {
      quality: s.settings,
      mouse: s.mouseMode,
      swapCtrlCommand: s.swapCtrlCommand,
      ...(desktopPrefs !== undefined ? { prefs: desktopPrefs } : {}),
    }),
  );
  if (prefs && !store.get().devicesSaved) {
    saveLocalDevicePrefs(s.code, prefs);
  }
  if (prefs) {
    scheduleCloudPrefsSync({
      code: s.code,
      name: s.hostName,
      os: s.hostOs,
      hostKey: s.hostKey,
      resume: s.resumeToken,
      prefs,
    });
  }
}

export const renameDevice = (code: string, name: string) =>
  setDevices(devices.renameDevice(store.get().devices, code, name));
export const forgetDevice = (code: string) => {
  deleteLocalDevicePrefs(code);
  setDevices(devices.forgetDevice(store.get().devices, code));
};
export const restoreDevice = (d: SavedDevice) => {
  if (!store.get().devicesSaved && d.prefs) {
    saveLocalDevicePrefs(d.code, extractSavedDevicePrefs(d));
  }
  setDevices(devices.restoreDevice(store.get().devices, d));
};

/** 设置或清除单台设备的本地自动解锁 PIN（仅保存在控制端本机，绝不同步云端；同步更新已打开的桌面会话） */
export function setDeviceUnlockPin(
  target: { code: string; name?: string; os?: string; hostKey?: string | null },
  pin: string | null,
): boolean {
  if (pin !== null && !devices.isValidUnlockPin(pin)) return false;
  const next = devices.upsertUnlockPin(store.get().devices, target, pin);
  setDevices(next);
  for (const s of store.get().sessions) {
    if (isDesktop(s) && s.code === target.code) {
      s.setUnlockPin(pin);
    }
  }
  return true;
}

/** 等正在保存的存完（关闭控制台之前） */
const devicesSaved = () => Promise.race([saving, new Promise((r) => setTimeout(r, 1500))]);
const cloudPrefsFlushed = () => Promise.race([flushCloudPrefsSync(), new Promise((r) => setTimeout(r, 1500))]);

/** 键盘回到当前会话的远程画面（关掉主菜单之后等） */
export function focusActive() {
  const st = store.get();
  st.sessions.find((s) => s.id === st.view)?.focus();
}

/** 新建连接标签：清空输入 */
export function resetDraft() {
  store.patchDraft(emptyDraft());
}

// ── 关闭控制台 ──

/** 还连着（或者在等、在重连）的会话数：为 0 时关闭控制台不会丢掉什么，不用问 */
const activeSessions = () => store.get().sessions.filter((s) => s.state !== "closed").length;

/**
 * 窗口要关闭了（标题栏的关闭按钮、任务栏、Alt+F4、macOS 的红灯，见 App 里的 onCloseRequested）：
 * 关闭控制台 = 断开所有会话（本机的被控端不受影响，一直运行），有会话时先问一下。返回 true 表示直接关
 */
export function allowClose(): boolean {
  const n = activeSessions();
  if (n > 0) {
    store.setConfirm({ kind: "close", sessions: n });
    return false;
  }
  // 我的设备 / 云端偏好还没存完：存完再关
  if (unsaved > 0 || cloudPrefsTimers.size > 0 || inFlightCloudPrefs.size > 0) {
    void Promise.all([devicesSaved(), cloudPrefsFlushed()]).then(() => api.frame?.destroy());
    return false;
  }
  return true;
}

/** 用户确认之后 */
export async function quit() {
  store.setConfirm(null);
  await Promise.all([devicesSaved(), cloudPrefsFlushed()]);
  await api.frame?.destroy();
}

// ── 全屏 ──

// Keyboard Lock API：全屏时按热键穿透设置锁定对应键位并发送给远端
type KeyboardLock = { lock?: (codes?: string[]) => Promise<void>; unlock?: () => void };
const keyboardApi = () => (navigator as Navigator & { keyboard?: KeyboardLock }).keyboard;

// macOS 桌面版只用窗口全屏：WKWebView 不支持键盘锁定，网页全屏没有用处，
// 而且 WebKit 会把网页挪进它自己的全屏窗口，再加上窗口全屏就成了两个全屏空间
const WEB_FULLSCREEN = !(api.frame && OS === "mac");

export async function syncKeyboardLock(fullscreen: boolean) {
  if (!WEB_FULLSCREEN) return;
  const kb = keyboardApi();
  if (!kb) return;
  if (!fullscreen) {
    kb.unlock?.();
    return;
  }
  const codes = keyboardLockCodes(store.get().settings?.keyboard ?? defaultKeyboardSettings());
  if (codes.length === 0) {
    kb.unlock?.();
    return;
  }
  await kb.lock?.(codes).catch(() => {});
}

/** 进入 / 退出全屏（网页全屏 + 键盘锁定 + 窗口全屏）。可以重复调用 */
export async function applyFullscreen(on: boolean) {
  if (WEB_FULLSCREEN && on) {
    // 先进入网页全屏（Keyboard Lock 的前提），再让窗口全屏
    if (!document.fullscreenElement) await document.documentElement.requestFullscreen?.().catch(() => {});
    await syncKeyboardLock(true);
  } else if (WEB_FULLSCREEN) {
    await syncKeyboardLock(false);
    if (document.fullscreenElement) await document.exitFullscreen().catch(() => {});
  }
  await api.setWindowFullscreen(on).catch(() => {});
}

export async function toggleFullscreen() {
  const next = !store.get().immersive;
  store.setImmersive(next);
  await applyFullscreen(next);
}

/** 处理桌面端控制台标签切换与管理快捷键 */
export function handleConsoleShortcut(e: KeyboardEvent, allowDuringLive = false): boolean {
  if (api.kind !== "desktop" || !e.ctrlKey || e.altKey || e.metaKey) return false;
  const st = store.get();
  if (st.confirm || st.appLocked) return false;
  if (!allowDuringLive && st.sessions.find((s) => s.id === st.view)?.state === "live") return false;
  const key = e.key.toLowerCase();
  if (e.key === "Tab" || e.key === "PageDown" || e.key === "PageUp") {
    store.cycle(e.shiftKey || e.key === "PageUp" ? -1 : 1);
  } else if (key === "t") {
    if (e.shiftKey) reopenLast();
    else store.newTab();
  } else if (key === "w" && !e.shiftKey) {
    closeTab(st.view);
  } else if (/^Digit[1-9]$/.test(e.code) && !e.shiftKey) {
    store.selectTab(Number(e.code.slice(5)));
  } else {
    return false;
  }
  return true;
}

// ── 账号与云端设备 ──

export function toAccountError(e: unknown): AccountError {
  if (typeof e === "object" && e !== null && typeof (e as { code?: unknown }).code === "string") {
    const err = e as { code: string; message?: unknown };
    return { code: err.code, message: typeof err.message === "string" ? err.message : err.code };
  }
  return { code: "unknown", message: e instanceof Error ? e.message : String(e) };
}

export async function loadCloudDevices(): Promise<CloudDevicesSnapshot | null> {
  const accountBackend = api.account;
  if (!accountBackend || !store.get().account?.signedIn) {
    store.setCloud(null);
    return null;
  }
  store.setCloudLoading(true);
  try {
    const snap = await accountBackend.listDevices();
    store.setCloud(snap);
    return snap;
  } catch (e) {
    const err = toAccountError(e);
    if (err.code === "unauthorized") {
      await accountBackend.state(true).then(store.setAccount).catch(() => {});
    } else {
      store.setCloudError(err.message);
    }
    return null;
  } finally {
    store.setCloudLoading(false);
  }
}

export function initAccount(): () => void {
  const unStatus = api.onDeviceStatus((u) => store.applyDeviceStatus(u));
  const accountBackend = api.account;
  if (!accountBackend) return unStatus;
  let lastServer: string | undefined;
  let wasSignedIn = false;
  const applyState = (next: AccountState) => {
    const changedUser =
      next.signedIn !== wasSignedIn ||
      next.server !== lastServer ||
      (next.signedIn && !store.get().cloud && !store.get().cloudLoading);
    wasSignedIn = next.signedIn;
    lastServer = next.server;
    store.setAccount(next);
    if (next.signedIn && changedUser) {
      void loadCloudDevices();
    }
  };
  const unChanged = accountBackend.onChanged(applyState);
  const unMeta = api.onServerMeta(() => {
    void accountBackend.state(false).then(applyState).catch(() => {});
  });
  void accountBackend
    .state(true)
    .then(applyState)
    .catch((e) => console.warn("can't load account state", e));
  return () => {
    unStatus();
    unChanged();
    unMeta();
  };
}

export async function fetchServerAuthInfo(): Promise<ServerAuthInfo> {
  if (!api.account) throw new Error("account backend unavailable");
  return api.account.serverInfo();
}

export async function loginWithPassword(
  username: string,
  password: string,
  lang?: string,
): Promise<LoginOutcome> {
  if (!api.account) throw new Error("account backend unavailable");
  const res = await api.account.loginPassword(username, password, lang);
  if ("requiresEmailVerification" in res) {
    return res;
  }
  store.setAccount(res);
  if (res.signedIn) void loadCloudDevices();
  return res;
}

export async function sendEmailCode(input: SendEmailCodeInput): Promise<SendEmailCodeResult> {
  if (!api.account) throw new Error("account backend unavailable");
  return api.account.sendEmailCode(input);
}

export async function verifyLoginEmail(input: VerifyLoginEmailInput): Promise<AccountState> {
  if (!api.account) throw new Error("account backend unavailable");
  const st = await api.account.verifyLoginEmail(input);
  store.setAccount(st);
  if (st.signedIn) void loadCloudDevices();
  return st;
}

export async function confirmPasswordReset(input: ConfirmPasswordResetInput): Promise<void> {
  if (!api.account) throw new Error("account backend unavailable");
  await api.account.confirmPasswordReset(input);
}

export async function registerWithPassword(input: RegisterPasswordInput): Promise<AccountState> {
  if (!api.account) throw new Error("account backend unavailable");
  const st = await api.account.registerPassword(input);
  store.setAccount(st);
  if (st.signedIn) void loadCloudDevices();
  return st;
}

export async function completeServerSetup(input: SetupAccountInput): Promise<AccountState> {
  if (!api.account) throw new Error("account backend unavailable");
  const st = await api.account.completeSetup(input);
  store.setAccount(st);
  if (st.signedIn) void loadCloudDevices();
  return st;
}

export async function startBrowserLogin(): Promise<BrowserLoginStart> {
  if (!api.account) throw new Error("account backend unavailable");
  return api.account.startBrowserLogin();
}

export async function pollBrowserLogin(): Promise<BrowserLoginPoll> {
  if (!api.account) throw new Error("account backend unavailable");
  const res = await api.account.pollBrowserLogin();
  if (res.state) {
    store.setAccount(res.state);
    if (res.state.signedIn) void loadCloudDevices();
  }
  return res;
}

export async function cancelBrowserLogin(): Promise<void> {
  if (!api.account) return;
  await api.account.cancelBrowserLogin();
}

export async function logoutAccount(): Promise<AccountState> {
  if (!api.account) throw new Error("account backend unavailable");
  const st = await api.account.logout();
  store.setAccount(st);
  return st;
}

export async function openAccountPortal(): Promise<void> {
  if (!api.account) return;
  await api.account.openPortal();
}

export async function bindCurrentHost(alias?: string): Promise<OwnedDevice> {
  if (!api.account?.bindHost) throw new Error("host binding unavailable");
  const dev = await api.account.bindHost(alias);
  await api.account.state(false).then(store.setAccount).catch(() => {});
  await loadCloudDevices();
  return dev;
}

export async function unbindCurrentHost(): Promise<AccountState> {
  if (!api.account?.unbindHost) throw new Error("host binding unavailable");
  const st = await api.account.unbindHost();
  store.setAccount(st);
  if (st.signedIn) await loadCloudDevices();
  return st;
}

export async function renameOwnedDevice(id: string, alias: string): Promise<void> {
  if (!api.account) return;
  const updated = await api.account.updateOwned(id, { alias });
  const cloud = store.get().cloud;
  if (cloud) {
    store.setCloud({
      ...cloud,
      ownedDevices: cloud.ownedDevices.map((d) => (d.id === id ? { ...d, ...updated } : d)),
    });
  }
}

export async function moveOwnedDeviceGroup(id: string, groupId: string | null): Promise<void> {
  if (!api.account) return;
  const updated = await api.account.updateOwned(id, { groupId });
  const cloud = store.get().cloud;
  if (cloud) {
    store.setCloud({
      ...cloud,
      ownedDevices: cloud.ownedDevices.map((d) => (d.id === id ? { ...d, ...updated } : d)),
    });
  }
}

export async function unbindOwnedDevice(id: string): Promise<void> {
  if (!api.account) return;
  await api.account.unbindOwned(id);
  const cloud = store.get().cloud;
  if (cloud) {
    store.setCloud({
      ...cloud,
      ownedDevices: cloud.ownedDevices.filter((d) => d.id !== id),
    });
  }
  await api.account.state(false).then(store.setAccount).catch(() => {});
}

export async function renameCloudSaved(id: string, alias: string): Promise<void> {
  if (!api.account) return;
  const updated = await api.account.updateSaved(id, { alias });
  const cloud = store.get().cloud;
  if (cloud) {
    store.setCloud({
      ...cloud,
      savedDevices: cloud.savedDevices.map((d) => (d.id === id ? updated : d)),
    });
  }
}

export async function moveCloudSavedGroup(id: string, groupId: string | null): Promise<void> {
  if (!api.account) return;
  const updated = await api.account.updateSaved(id, { groupId });
  const cloud = store.get().cloud;
  if (cloud) {
    store.setCloud({
      ...cloud,
      savedDevices: cloud.savedDevices.map((d) => (d.id === id ? updated : d)),
    });
  }
}

export async function removeCloudSaved(id: string): Promise<void> {
  if (!api.account) return;
  await api.account.deleteSaved(id);
  const cloud = store.get().cloud;
  if (cloud) {
    store.setCloud({
      ...cloud,
      savedDevices: cloud.savedDevices.filter((d) => d.id !== id),
    });
  }
}

export async function createCloudGroup(name: string): Promise<void> {
  if (!api.account) return;
  const group = await api.account.createGroup(name);
  const cloud = store.get().cloud;
  if (cloud) {
    store.setCloud({
      ...cloud,
      groups: [...cloud.groups, group],
    });
  } else {
    await loadCloudDevices();
  }
}

export async function renameCloudGroup(id: string, name: string): Promise<void> {
  if (!api.account) return;
  const updated = await api.account.updateGroup(id, name);
  const cloud = store.get().cloud;
  if (cloud) {
    store.setCloud({
      ...cloud,
      groups: cloud.groups.map((g) => (g.id === id ? updated : g)),
    });
  }
}

export async function deleteCloudGroup(id: string): Promise<void> {
  if (!api.account) return;
  await api.account.deleteGroup(id);
  const cloud = store.get().cloud;
  if (cloud) {
    store.setCloud({
      ownedDevices: cloud.ownedDevices.map((d) => (d.groupId === id ? { ...d, groupId: null } : d)),
      savedDevices: cloud.savedDevices.map((d) => (d.groupId === id ? { ...d, groupId: null } : d)),
      groups: cloud.groups.filter((g) => g.id !== id),
    });
  }
}

// ── 客户端统一设置（常规 / 键盘 / 安全 / 锁屏 / 代理） ──

export function initSettings(): () => void {
  sessionHotkeys.onConsoleShortcut = (e) => {
    handleConsoleShortcut(e, true);
  };
  sessionHotkeys.onToggleFullscreen = () => {
    void toggleFullscreen();
  };
  const sb = api.settings;
  if (!sb) return () => {};
  let checkedInitialLock = false;
  const applySnap = (snap: AllSettingsSnapshot) => {
    store.setSettings(snap);
    if (!checkedInitialLock) {
      checkedInitialLock = true;
      if (snap.security.appLockEnabled && snap.security.appLockOnOpen && snap.security.hasLockPassword) {
        store.setAppLocked(true);
      }
    }
    if (!snap.security.allowClipboardSync) {
      for (const s of store.get().sessions.filter(isDesktop)) {
        if (s.clipboardSync) s.setClipboardSync(false);
      }
    }
    if (store.get().immersive) {
      void syncKeyboardLock(true);
    }
  };
  const unChanged = sb.onChanged(applySnap);
  void sb
    .get()
    .then(applySnap)
    .catch((e) => console.warn("can't load client settings", e));
  return unChanged;
}

export async function saveDisplaySettings(display: DisplaySettings): Promise<DisplaySettings | null> {
  if (!api.settings) return null;
  const saved = await api.settings.setDisplay(display);
  const cur = store.get().settings;
  if (cur) store.setSettings({ ...cur, display: saved });
  return saved;
}

export async function saveKeyboardSettings(keyboard: KeyboardSettings): Promise<KeyboardSettings | null> {
  if (!api.settings) return null;
  const saved = await api.settings.setKeyboard(keyboard);
  const cur = store.get().settings;
  if (cur) store.setSettings({ ...cur, keyboard: saved });
  if (store.get().immersive) {
    await syncKeyboardLock(true);
  }
  return saved;
}

export async function saveSecuritySettings(patch: SecuritySettingsPatch): Promise<SecuritySettingsView | null> {
  if (!api.settings?.setSecurity) return null;
  const saved = await api.settings.setSecurity(patch);
  const cur = store.get().settings;
  if (cur) store.setSettings({ ...cur, security: saved });
  if (!saved.allowClipboardSync) {
    for (const s of store.get().sessions.filter(isDesktop)) {
      if (s.clipboardSync) s.setClipboardSync(false);
    }
  }
  return saved;
}

export async function setAppLockPassword(
  currentPassword: string | null,
  newPassword: string | null,
): Promise<SecuritySettingsView> {
  if (!api.settings) throw new Error("settings backend unavailable");
  const saved = await api.settings.setLockPassword(currentPassword, newPassword);
  const cur = store.get().settings;
  if (cur) store.setSettings({ ...cur, security: saved });
  if (!saved.hasLockPassword || !saved.appLockEnabled) {
    store.setAppLocked(false);
  }
  return saved;
}

export async function verifyAppLockPassword(password: string): Promise<LockVerifyResult> {
  if (!api.settings) return { ok: true, retryAfterSecs: 0 };
  const res = await api.settings.verifyLockPassword(password);
  if (res.ok) store.setAppLocked(false);
  return res;
}

export function lockApp() {
  const sec = store.get().settings?.security;
  if (sec?.hasLockPassword) store.setAppLocked(true);
}

export async function saveProxySettings(input: ProxySettingsInput): Promise<ProxySettingsView | null> {
  if (!api.settings?.setProxy) return null;
  const saved = await api.settings.setProxy(input);
  const cur = store.get().settings;
  if (cur) store.setSettings({ ...cur, proxy: saved });
  return saved;
}

export async function testProxySettings(input: ProxySettingsInput): Promise<ProxyTestResult> {
  if (!api.settings?.testProxy) {
    return { ok: false, rttMs: null, udpSupported: null, message: "proxy testing is only available in desktop app" };
  }
  return api.settings.testProxy(input);
}

export async function runHostSettingsAction(
  action: HostSettingsAction,
  value?: boolean,
): Promise<AllSettingsSnapshot | null> {
  if (!api.settings?.hostAction) return null;
  const snap = await api.settings.hostAction(action, value);
  store.setSettings(snap);
  return snap;
}

