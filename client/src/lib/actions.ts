import {
  api,
  toProblem,
  type AccountError,
  type AccountState,
  type AllSettingsSnapshot,
  type BrowserLoginPoll,
  type CloudDevicesSnapshot,
  type CloudSavedDevice,
  type Codec,
  type ConfirmPasswordResetInput,
  type CreateTicketInput,
  type HostSettingsAction,
  type LockVerifyResult,
  type LoginOutcome,
  type OwnedDevice,
  type Problem,
  type ProxySettingsInput,
  type ProxySettingsView,
  type ProxyTestResult,
  type QualitySettings,
  type RegisterPasswordInput,
  type RemoteOpenRequest,
  type ReplyTicketInput,
  type ResumeToken,
  type SavedDevice,
  type SecuritySettingsPatch,
  type SecuritySettingsView,
  type SendEmailCodeInput,
  type SetupAccountInput,
  type TicketAttachmentData,
  type TicketDetail,
  type TicketListResponse,
  type TicketReadResponse,
  type TicketReplyResponse,
  type TicketSummary,
  type TicketUnreadSummary,
  type UpdateDevicePatch,
  type VerifyLoginEmailInput,
} from "./api";
import { bestCodec, matchedDecoderProfiles, registerNativeDecoders, supportedDecoders } from "./codec";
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
import { gamepads, type GamepadSettings } from "./gamepad";
import { pageFullscreen, setKeyboardLockCodes } from "./keyboard-lock";
import { defaultKeyboardSettings, keyboardLockCodes, type KeyboardSettings } from "./keyboard-settings";
import { OS, IS_REMOTE_WINDOW } from "./platform";
import { relockPopouts } from "./popout";
import { DEFAULT_PRESET, presetSettings } from "./presets";
import { RemoteSession, sessionHotkeys } from "./session";
import { emptyDraft, isDesktop, store, type Session } from "./store";
import type { TerminalSession } from "./terminal";

export { fmtCode } from "./devices";

const isRemoteWindow = () => typeof IS_REMOTE_WINDOW !== "undefined" && IS_REMOTE_WINDOW;

let pending: Session | null = null;
let connectSeq = 0;
let devicesInitPromise: Promise<void> | null = null;

export interface OpenOptions {
  playSound?: boolean;
  tool?: "files" | "ports";
  pairing?: string | null;
  hostKey?: string | null;
  resume?: ResumeToken | null;
  name?: string;
  os?: string;
  overrideQuality?: boolean;
  viewOnly?: boolean;
  application?: boolean;
}

const padNumCode = (n: number) => (n > 0 ? String(n).padStart(6, "0") : "");

function findByKeyOrCode<T extends { code: number; hostKey?: string | null }>(
  list: T[] | undefined,
  code: string,
  hostKey?: string | null,
): T | undefined {
  if (!list) return undefined;
  const key = hostKey?.trim() || "";
  if (key) {
    const byKey = list.find((d) => d.hostKey && d.hostKey === key);
    if (byKey) return byKey;
  }
  const num = Number(code);
  return Number.isFinite(num) && num > 0 ? list.find((d) => d.code === num || padNumCode(d.code) === code) : undefined;
}

const findCloudOwned = (cloud: CloudDevicesSnapshot | null, code: string, hostKey?: string | null) =>
  findByKeyOrCode(cloud?.ownedDevices, code, hostKey);

const findCloudSaved = (cloud: CloudDevicesSnapshot | null, code: string, hostKey?: string | null) =>
  findByKeyOrCode(cloud?.savedDevices, code, hostKey);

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
  const hk = hostKey ?? existing?.hostKey;
  const rawCloud = (findCloudOwned(cloud, code, hk) ?? findCloudSaved(cloud, code, hk))?.prefs;
  return rawCloud ? mergeDevicePrefs(localPrefs, sanitizeDevicePrefs(rawCloud)) : localPrefs;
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

function prepareDesktopSession(code: string, settings: QualitySettings, opts: OpenOptions) {
  const latest = store.get();
  const signedIn = Boolean(latest.account?.signedIn);
  const saved = resolveSavedTarget(latest.devices, latest.cloud, signedIn, code, opts);
  const mergedPrefs = saved?.prefs ?? resolveMergedPrefs(latest.devices, latest.cloud, signedIn, code, opts.hostKey);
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
  return { effectiveSettings, sessionSaved };
}

function waitForServerReady(isDisposed: () => boolean, timeoutMs = 15_000): Promise<Problem | null> {
  const check = (): Problem | null | "pending" => {
    if (isDisposed()) return null;
    const srv = store.get().server;
    if (srv.state === "connected") return null;
    if (srv.state === "disconnected" && srv.reason.kind !== "consoleLost") return srv.reason;
    return "pending";
  };
  const initial = check();
  if (initial !== "pending") return Promise.resolve(initial);
  return new Promise((resolve) => {
    let done = false;
    let unsub: () => void = () => {};
    const finish = (res: Problem | null) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      unsub();
      resolve(res);
    };
    const timer = setTimeout(() => finish(isDisposed() ? null : { kind: "notConnected" }), timeoutMs);
    unsub = store.subscribe(() => {
      const next = check();
      if (next !== "pending") finish(next);
    });
  });
}

let decodersProbePromise: Promise<Codec[]> | null = null;

export function ensureDecodersReady(): Promise<Codec[]> {
  decodersProbePromise ??= Promise.all([
    supportedDecoders(),
    (api.appInfo?.().then((info) => {
      if (info.nativeDecoders?.length) registerNativeDecoders(info.nativeDecoders);
    }) ?? Promise.resolve()).catch(() => {}),
  ])
    .then(() => {
      const decoders = registerNativeDecoders([]);
      store.setDecoders(decoders);
      api.setDecoderProfiles?.(matchedDecoderProfiles());
      return decoders;
    })
    .catch(() => store.get().decoders);
  return decodersProbePromise;
}

export async function openSession(code: string, settings: QualitySettings, opts: OpenOptions = {}): Promise<void> {
  const application = Boolean(opts.application);
  const viewOnly = !application && Boolean(opts.viewOnly);
  const mode = application ? "application" : viewOnly ? "viewOnly" : "desktop";
  if (api.remoteWindow && opts.tool) {
    try {
      await api.remoteWindow.open({ kind: "desktop", code: code.replace(/\s/g, ""), settings, opts });
    } catch (e) {
      store.patchDraft({ busy: false, error: toProblem(e) });
    }
    return;
  }
  if (api.remoteWindow && !isRemoteWindow()) {
    if (store.get().draft?.busy) return;
    store.patchDraft({ busy: true, error: null, mode });
    try {
      await api.remoteWindow.open({ kind: "desktop", code, settings, opts });
      store.patchDraft({ busy: false, error: null });
    } catch (e) {
      store.patchDraft({ busy: false, error: toProblem(e) });
    }
    return;
  }
  const st = store.get();
  // 可以同时打开同一台电脑的不同应用；仅观看绝不能复用能操作的标签。
  const dup = !application && st.sessions.filter(isDesktop).find((s) => !s.application && s.code === code && s.viewOnly === viewOnly);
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
  const seq = ++connectSeq;
  store.patchDraft({ digits: code.split(""), busy: true, error: null, mode });
  if (st.account?.signedIn) {
    await refreshCloudDevicesIfStale(5000);
    if (seq !== connectSeq) return;
  }
  await ensureDecodersReady();
  if (seq !== connectSeq) return;
  const { effectiveSettings, sessionSaved } = prepareDesktopSession(code, settings, opts);
  const s = new RemoteSession(
    code,
    effectiveSettings,
    sessionSaved,
    opts.pairing,
    { application, viewOnly, playSound: opts.playSound },
  );
  pending = s;
  try {
    await s.open();
    if (pending !== s) {
      s.dispose();
      return;
    }
    store.add(s);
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

export async function openVirtualScreen(
  source: RemoteSession,
  resolution?: { width: number; height: number; scale?: number; position?: number },
): Promise<void> {
  if (source.viewOnly || source.application) return;
  const st = store.get();
  if (st.sessions.filter((x) => isDesktop(x) && !x.application && x.code === source.code).length >= MAX_VIRTUAL_SESSIONS_PER_HOST) {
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
      virtualDisplay: { on: true, width, height, scale: resolution?.scale ?? source.virtualScale, position: resolution?.position ?? source.virtualPosition },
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

export async function openTerminal(code: string, opts: OpenOptions = {}): Promise<void> {
  if (api.remoteWindow && !isRemoteWindow()) {
    if (store.get().draft?.busy) return;
    store.patchDraft({ busy: true, error: null, mode: "terminal" });
    try {
      await api.remoteWindow.open({ kind: "terminal", code, opts });
      store.patchDraft({ busy: false, error: null });
    } catch (e) {
      store.patchDraft({ busy: false, error: toProblem(e) });
    }
    return;
  }
  const st = store.get();
  if (!st.draft) store.newTab();
  if (store.get().draft?.busy) return;
  const seq = ++connectSeq;
  store.patchDraft({ digits: code.split(""), busy: true, error: null, mode: "terminal" });
  const saved = resolveSavedTarget(st.devices, st.cloud, Boolean(st.account?.signedIn), code, opts);
  let s: TerminalSession;
  try {
    const { TerminalSession } = await import("./terminal");
    if (seq !== connectSeq) return;
    s = new TerminalSession(code, saved, opts.pairing);
  } catch (e) {
    if (seq === connectSeq) store.patchDraft({ busy: false, error: toProblem(e) });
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

export async function openRemoteRequest(req: RemoteOpenRequest): Promise<void> {
  if (devicesInitPromise) {
    await Promise.race([devicesInitPromise, new Promise<void>((r) => setTimeout(r, 1000))]);
  }
  const opts: OpenOptions = req.opts ?? {};
  if (req.kind === "desktop") {
    const application = Boolean(opts.application);
    const viewOnly = !application && Boolean(opts.viewOnly);
    const st = store.get();
    const shortcutTitle = application && opts.hostKey ? req.opts?.shortcutTitle : undefined;
    if (shortcutTitle) {
      const matches = st.sessions.filter(isDesktop).filter(peer =>
        peer.application && peer.state === "live" && peer.hostKey === opts.hostKey && peer.appWindow?.title === shortcutTitle);
      if (matches.length === 1) {
        const existing = matches[0];
        store.setView(existing.id);
        existing.activateApplication();
        return;
      }
    }
    const dup = !application && st.sessions.filter(isDesktop).find((s) => !s.application && s.code === req.code && s.viewOnly === viewOnly);
    if (dup) {
      store.setView(dup.id);
      if (dup.state === "closed") {
        if (opts.pairing) dup.pairWith(opts.pairing);
        else dup.reconnect();
      }
      return;
    }
    if (st.account?.signedIn) {
      await refreshCloudDevicesIfStale(5000);
    }
    const latest = store.get();
    const fallbackSettings = req.settings ?? presetSettings(DEFAULT_PRESET, bestCodec(latest.decoders));
    const { effectiveSettings, sessionSaved } = prepareDesktopSession(req.code, fallbackSettings, opts);
    const s = new RemoteSession(
      req.code,
      effectiveSettings,
      sessionSaved,
      opts.pairing,
      opts.tool ? { tool: opts.tool } : { application, viewOnly, playSound: opts.playSound },
    );
    if (shortcutTitle && opts.hostKey) s.appShortcut = { title: shortcutTitle, hostKey: opts.hostKey };
    if (!opts.tool) {
      let moveId = req.moveId;
      s.onConnected = connected => {
        rememberSession(connected);
        if (moveId) {
          void api.remoteWindow?.moved?.(moveId);
          moveId = undefined;
        }
      };
      s.onPrefsChange = rememberPrefs;
    }
    store.add(s);
    const serverErr = await waitForServerReady(() => s.isDisposed);
    if (s.isDisposed) return;
    if (serverErr) {
      s.failOpen(serverErr);
      return;
    }
    try {
      await s.open();
      if (!opts.tool && !s.isDisposed && s.sid !== null) rememberSession(s);
    } catch (e) {
      if (!s.isDisposed) s.failOpen(toProblem(e));
    }
    return;
  }
  const st = store.get();
  const saved = resolveSavedTarget(st.devices, st.cloud, Boolean(st.account?.signedIn), req.code, opts);
  let s: TerminalSession;
  try {
    const { TerminalSession } = await import("./terminal");
    s = new TerminalSession(req.code, saved, opts.pairing);
  } catch (e) {
    console.warn("can't load terminal session", e);
    return;
  }
  s.onConnected = rememberTerminal;
  store.add(s);
  const serverErr = await waitForServerReady(() => s.isDisposed);
  if (s.isDisposed) return;
  if (serverErr) {
    s.failOpen(serverErr);
    return;
  }
  try {
    await s.open();
    if (!s.isDisposed && s.sid !== null) rememberTerminal(s);
  } catch (e) {
    if (!s.isDisposed) s.failOpen(toProblem(e));
  }
}

export function cancelConnect() {
  const st = store.get();
  if (!pending && !st.draft?.busy) return;
  connectSeq++;
  const s = pending;
  pending = null;
  s?.dispose();
  store.patchDraft({ busy: false, error: null });
}

export function closeDraft() {
  const st = store.get();
  if (!st.draft) return;
  if (st.sessions.length === 0) {
    if (isRemoteWindow()) {
      cancelConnect();
      void Promise.all([devicesSaved(), cloudPrefsFlushed()]).then(() => api.frame?.destroy());
    }
    return;
  }
  connectSeq++;
  const s = pending;
  pending = null;
  s?.dispose();
  store.closeDraft();
}

export async function switchDesktopMode(s: RemoteSession): Promise<void> {
  const st = store.get();
  if (s.application || s.state !== "live" || s.switchingMode || st.appLocked || !st.sessions.includes(s)) return;
  const opts = { viewOnly: !s.viewOnly, hostKey: s.hostKey, resume: s.resumeToken, overrideQuality: true };
  const { sessionSaved } = prepareDesktopSession(s.code, s.settings, opts);
  const next = new RemoteSession(s.code, s.settings, sessionSaved, null, { viewOnly: opts.viewOnly, tabId: s.id });
  void flushCloudPrefsSync(s.code);
  let installed = false;
  try {
    if (!await s.authorizeMode(next)) return;
    installed = store.replaceDesktop(s, next);
    if (!installed) return;
    next.onConnected = rememberSession;
    next.onPrefsChange = rememberPrefs;
    rememberSession(next);
  } finally {
    if (!installed) next.dispose();
  }
}

export function closeTab(view: string) {
  if (view === "new") closeDraft();
  else if (view !== "grid") {
    const before = store.get();
    const closing = before.sessions.find((s) => s.id === view);
    if (closing) void flushCloudPrefsSync(closing.code);
    const remote = isRemoteWindow();
    const hadDraft = Boolean(before.draft);
    store.remove(view, !remote);
    if (remote && store.get().sessions.length === 0 && !hadDraft) {
      void Promise.all([devicesSaved(), cloudPrefsFlushed()]).then(() => api.frame?.destroy());
    }
  }
}

export function reopenLast() {
  const r = store.get().recent[0];
  if (!r) return;
  const reopenOpts: OpenOptions =
    r.mode === "application" ? { application: true } : r.mode === "viewOnly" ? { viewOnly: true } : {};
  if (isRemoteWindow()) {
    void openRemoteRequest(
      r.settings && r.mode !== "terminal"
        ? {
            kind: "desktop",
            code: r.code,
            settings: r.settings,
            ...(Object.keys(reopenOpts).length ? { opts: reopenOpts } : {}),
          }
        : { kind: "terminal", code: r.code },
    );
    return;
  }
  store.newTab();
  if (r.settings && r.mode !== "terminal") {
    void openSession(r.code, r.settings, reopenOpts);
  } else {
    void openTerminal(r.code);
  }
}

export async function loadDevices() {
  const run = (async () => {
    const list = await api.loadDevices().catch((e) => {
      console.warn("can't load the saved devices", e);
      return null;
    });
    const now = store.get().devices;
    const merged = list ? devices.sortDevices([...now, ...list.filter((d) => !now.some((x) => x.code === d.code))]) : now;
    store.setDevices(merged.slice(0, devices.MAX_DEVICES), list !== null);
    if (list && now.length > 0) saveDevices();
  })();
  devicesInitPromise = run;
  await run;
}

export function applySyncedDevices(list: SavedDevice[]) {
  const sorted = devices.sortDevices(list).slice(0, devices.MAX_DEVICES);
  store.setDevices(sorted, true);
  const pinByCode = new Map(sorted.map((d) => [d.code, d.unlockPin && devices.isValidUnlockPin(d.unlockPin) ? d.unlockPin : null]));
  for (const s of store.get().sessions) {
    if (isDesktop(s) && !s.viewOnly && !s.application && pinByCode.has(s.code)) {
      s.setUnlockPin(pinByCode.get(s.code) ?? null);
    }
  }
}

let saving: Promise<void> = Promise.resolve();
let dirty = false;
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
  gen: number;
  timer: ReturnType<typeof setTimeout>;
  run: () => Promise<void>;
}

interface TrackedCloudSync {
  gen: number;
  promise: Promise<void>;
}

const cloudPrefsTimers = new Map<string, PendingCloudPrefsSync>();
const inFlightCloudPrefs = new Set<TrackedCloudSync>();
const CLOUD_PREFS_DEBOUNCE_MS = 400;

let accountGen = 0;
let cloudLoadSeq = 0;
let lastCloudLoadAt = 0;
let ticketSummarySeq = 0;
let lastTicketSummaryAt = 0;

function accountSessionKey(a: AccountState | null | undefined): string | null {
  if (!a?.signedIn) return null;
  return `${a.server ?? ""}\0${a.user?.id ?? ""}`;
}

function sameAccountSession(a: AccountState | null | undefined, b: AccountState | null | undefined): boolean {
  const ka = accountSessionKey(a);
  return ka !== null && ka === accountSessionKey(b);
}

function cancelCloudPrefsSync(code?: string) {
  if (code !== undefined) {
    const item = cloudPrefsTimers.get(code);
    if (item) {
      clearTimeout(item.timer);
      cloudPrefsTimers.delete(code);
    }
    return;
  }
  for (const [k, item] of cloudPrefsTimers.entries()) {
    clearTimeout(item.timer);
    cloudPrefsTimers.delete(k);
  }
}

function syncAccountGen(next: AccountState | null): boolean {
  const prev = store.get().account;
  if (sameAccountSession(prev, next)) return false;
  accountGen++;
  cloudLoadSeq++;
  lastCloudLoadAt = 0;
  ticketSummarySeq++;
  lastTicketSummaryAt = 0;
  cancelCloudPrefsSync();
  store.setCloudLoading(false);
  if (!next?.signedIn || prev?.signedIn) {
    store.setCloud(null);
    store.setCloudError(null);
    store.setTicketUnreadCount(0);
  }
  return true;
}

function trackCloudSync(p: Promise<void>, gen = accountGen): Promise<void> {
  const entry: TrackedCloudSync = { gen, promise: p };
  inFlightCloudPrefs.add(entry);
  return p.finally(() => {
    inFlightCloudPrefs.delete(entry);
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
    patchCloud((c) => ({ ownedDevices: c.ownedDevices.map((d) => (d.id === owned.id ? { ...d, prefs: patchedPrefs } : d)) }));
    return { owned, patchedPrefs };
  }
  const saved = findCloudSaved(st.cloud, code, hostKey);
  if (saved) {
    const patchedPrefs = patchCloudPrefs(saved.prefs, prefs);
    patchCloud((c) => ({ savedDevices: c.savedDevices.map((d) => (d.id === saved.id ? { ...d, prefs: patchedPrefs } : d)) }));
    return { saved, patchedPrefs };
  }
  return {};
}

function patchCloud(fn: (cloud: CloudDevicesSnapshot) => Partial<CloudDevicesSnapshot>) {
  const cloud = store.get().cloud;
  if (cloud) store.setCloud({ ...cloud, ...fn(cloud) });
}

async function pushCloudDevicePrefsNow(
  snap: {
    code: string;
    name: string;
    os: string;
    hostKey: string | null;
    resume: ResumeToken | null;
    prefs: DevicePrefs;
  },
  gen = accountGen,
) {
  const accountBackend = api.account;
  const st = store.get();
  const startAccount = st.account;
  if (!accountBackend || !startAccount?.signedIn || gen !== accountGen) return;
  const sameSession = () => gen === accountGen && sameAccountSession(store.get().account, startAccount);
  const owned = findCloudOwned(st.cloud, snap.code, snap.hostKey);
  if (owned) {
    if (typeof accountBackend.updateOwned !== "function") return;
    const updated = await accountBackend.updateOwned(owned.id, { prefs: patchCloudPrefs(owned.prefs, snap.prefs) });
    if (!sameSession()) return;
    patchCloud((c) => ({ ownedDevices: c.ownedDevices.map((d) => (d.id === owned.id ? { ...d, ...updated, online: d.online, wakeStatus: d.wakeStatus } : d)) }));
    return;
  }
  const saved = findCloudSaved(st.cloud, snap.code, snap.hostKey);
  if (saved && typeof accountBackend.updateSaved === "function") {
    const updated = await accountBackend.updateSaved(saved.id, { prefs: patchCloudPrefs(saved.prefs, snap.prefs) });
    if (!sameSession()) return;
    patchCloud((c) => ({ savedDevices: c.savedDevices.map((d) => (d.id === saved.id ? updated : d)) }));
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
  if (!sameSession()) return;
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
  const gen = accountGen;
  const run = () =>
    trackCloudSync(
      pushCloudDevicePrefsNow(snap, gen).catch((e) => console.warn("can't sync device prefs to cloud", e)),
      gen,
    );
  const timer = setTimeout(() => {
    cloudPrefsTimers.delete(snap.code);
    void run();
  }, CLOUD_PREFS_DEBOUNCE_MS);
  cloudPrefsTimers.set(snap.code, { gen, timer, run });
}

export async function flushCloudPrefsSync(code?: string): Promise<void> {
  const gen = accountGen;
  const tasks: Promise<void>[] = [];
  if (code) {
    const item = cloudPrefsTimers.get(code);
    if (item) {
      clearTimeout(item.timer);
      cloudPrefsTimers.delete(code);
      if (item.gen === gen) tasks.push(item.run());
    }
  } else {
    for (const [k, item] of cloudPrefsTimers.entries()) {
      clearTimeout(item.timer);
      cloudPrefsTimers.delete(k);
      if (item.gen === gen) tasks.push(item.run());
    }
  }
  for (const entry of inFlightCloudPrefs) {
    if (entry.gen === gen) tasks.push(entry.promise);
  }
  if (tasks.length > 0) await Promise.allSettled(tasks);
}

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
    mouse: s.viewOnly || s.application ? undefined : s.mouseMode,
    swapCtrlCommand: s.swapCtrlCommand,
    ...(desktopPrefs !== undefined ? { prefs: desktopPrefs } : {}),
  };
  setDevices(devices.remember(store.get().devices, seen, Date.now()));
  if (prefs && !store.get().devicesSaved && (hasDevicePrefs(prefs) || prefs.updatedAt)) {
    saveLocalDevicePrefs(s.code, prefs);
  }
  syncSavedToCloud(seen, prefs);
}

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
  const startAccount = st.account;
  if (!startAccount?.signedIn) return;
  const gen = accountGen;
  const sameSession = () => gen === accountGen && sameAccountSession(store.get().account, startAccount);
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
              if (!sameSession()) return;
              const latest = store.get().cloud;
              if (latest) {
                store.setCloud({
                  ...latest,
                  ownedDevices: latest.ownedDevices.map((d) => (d.id === owned.id ? { ...d, ...updated, online: d.online, wakeStatus: d.wakeStatus } : d)),
                });
              }
            })
            .catch((e) => console.warn("can't sync owned device prefs to cloud", e)),
          gen,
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
      .then(() => (sameSession() ? loadCloudDevices() : null))
      .then(() => {})
      .catch((e) => console.warn("can't sync saved device to cloud", e)),
    gen,
  );
}

export function rememberPrefs(s: RemoteSession) {
  const prefs =
    typeof (s as { exportPrefs?: unknown }).exportPrefs === "function" ? s.exportPrefs() : undefined;
  const desktopPrefs = prefs ? toStoredDesktopPrefs(prefs) : undefined;
  setDevices(
    devices.patchDevice(store.get().devices, s.code, {
      quality: s.settings,
      ...(s.viewOnly || s.application ? {} : { mouse: s.mouseMode }),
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
  cancelCloudPrefsSync(code);
  deleteLocalDevicePrefs(code);
  setDevices(devices.forgetDevice(store.get().devices, code));
};
export const restoreDevice = (d: SavedDevice) => {
  if (!store.get().devicesSaved && d.prefs) {
    saveLocalDevicePrefs(d.code, extractSavedDevicePrefs(d));
  }
  setDevices(devices.restoreDevice(store.get().devices, d));
};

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

const devicesSaved = () => Promise.race([saving, new Promise((r) => setTimeout(r, 1500))]);
const cloudPrefsFlushed = () => Promise.race([flushCloudPrefsSync(), new Promise((r) => setTimeout(r, 1500))]);

export function focusActive() {
  const st = store.get();
  st.sessions.find((s) => s.id === st.view)?.focus();
}

export function resetDraft() {
  store.patchDraft(emptyDraft());
}

const activeSessions = () => store.get().sessions.filter((s) => s.state !== "closed").length;

export function allowClose(): boolean {
  const n = activeSessions();
  if (n > 0) {
    store.setConfirm({ kind: "close", sessions: n });
    return false;
  }
  cancelConnect();
  if (unsaved > 0 || cloudPrefsTimers.size > 0 || inFlightCloudPrefs.size > 0) {
    void Promise.all([devicesSaved(), cloudPrefsFlushed()]).then(() => api.frame?.destroy());
    return false;
  }
  return true;
}

export async function quit() {
  store.setConfirm(null);
  cancelConnect();
  for (const s of store.get().sessions) s.dispose();
  await Promise.all([devicesSaved(), cloudPrefsFlushed()]);
  await api.frame?.destroy();
}

// macOS 桌面版只用窗口全屏：WKWebView 不支持键盘锁定，网页全屏没有用处，
const WEB_FULLSCREEN = !(api.frame && OS === "mac");

// 锁哪些键由设置 → 键盘里的透传规则决定（全屏、窗口接管、弹出窗口都一样），见 keyboard-lock.ts
setKeyboardLockCodes(() =>
  keyboardLockCodes(store.get().settings?.keyboard ?? defaultKeyboardSettings(), {
    nativeHook: Boolean(api.keyboardCapture),
  }),
);

/** 键盘设置变了：已经锁着键盘的窗口按新规则重新锁定 */
export function refreshKeyboardLock() {
  if (WEB_FULLSCREEN && typeof document !== "undefined") {
    pageFullscreen(document).relock();
    relockPopouts();
  }
}

const FULLSCREEN_SETTLE_MS = 1000;
let fullscreenBusy = false;
let fullscreenSettledAt = -Infinity;

export const isFullscreenBusy = () => fullscreenBusy;
export const isFullscreenTransitioning = () =>
  fullscreenBusy || performance.now() - fullscreenSettledAt < FULLSCREEN_SETTLE_MS;

export async function applyFullscreen(on: boolean) {
  fullscreenBusy = true;
  fullscreenSettledAt = performance.now();
  try {
    if (WEB_FULLSCREEN) await pageFullscreen(document).setImmersive(on);
    await api.setWindowFullscreen(on).catch(() => {});
  } finally {
    fullscreenSettledAt = performance.now();
    fullscreenBusy = false;
  }
}

export async function toggleFullscreen() {
  const next = !store.get().immersive;
  store.setImmersive(next);
  await applyFullscreen(next);
}

export function handleConsoleShortcut(e: KeyboardEvent, allowDuringLive = false): boolean {
  if (api.kind !== "desktop" || !e.ctrlKey || e.altKey || e.metaKey) return false;
  const st = store.get();
  if (st.confirm || st.appLocked) return false;
  const active = st.sessions.find((s) => s.id === st.view);
  if (!allowDuringLive && active?.state === "live" && !(isDesktop(active) && (active.viewOnly || (active.application && !active.appInteractive)))) return false;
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

export function toAccountError(e: unknown): AccountError {
  if (typeof e === "object" && e !== null && typeof (e as { code?: unknown }).code === "string") {
    const err = e as { code: string; message?: unknown };
    return { code: err.code, message: typeof err.message === "string" ? err.message : err.code };
  }
  return { code: "unknown", message: e instanceof Error ? e.message : String(e) };
}

export async function loadCloudDevices(): Promise<CloudDevicesSnapshot | null> {
  const accountBackend = api.account;
  const startAccount = store.get().account;
  if (!accountBackend || !startAccount?.signedIn) {
    store.setCloud(null);
    return null;
  }
  const seq = ++cloudLoadSeq;
  const gen = accountGen;
  const sameSession = () =>
    seq === cloudLoadSeq && gen === accountGen && sameAccountSession(store.get().account, startAccount);
  store.setCloudLoading(true);
  try {
    const snap = await accountBackend.listDevices();
    if (!sameSession()) return null;
    store.setCloud(snap);
    lastCloudLoadAt = Date.now();
    return snap;
  } catch (e) {
    if (!sameSession()) return null;
    const err = toAccountError(e);
    if (err.code === "unauthorized") {
      await accountBackend
        .state(true)
        .then((next) => {
          if (gen !== accountGen) return;
          syncAccountGen(next);
          store.setAccount(next);
        })
        .catch(() => {});
    } else {
      store.setCloudError(err);
    }
    return null;
  } finally {
    if (seq === cloudLoadSeq && gen === accountGen) {
      store.setCloudLoading(false);
    }
  }
}

export async function refreshCloudDevicesIfStale(maxAgeMs = 5000): Promise<void> {
  if (!api.account || !store.get().account?.signedIn) return;
  if (store.get().cloud && Date.now() - lastCloudLoadAt < maxAgeMs) return;
  await Promise.race([
    loadCloudDevices(),
    new Promise<null>((r) => setTimeout(() => r(null), 800)),
  ]);
}

export function initAccount(): () => void {
  let disposed = false;
  let wakeRefresh: ReturnType<typeof setTimeout> | undefined;
  const unStatus = api.onDeviceStatus((u) => {
    store.applyDeviceStatus(u);
    // Give a newly connected helper time to report its network adapters.
    if (!store.get().cloud?.ownedDevices.some(d => !d.online && d.wakeStatus)) return;
    clearTimeout(wakeRefresh);
    wakeRefresh = setTimeout(() => { if (!disposed) void loadCloudDevices(); }, u.online ? 6000 : 500);
  });
  const accountBackend = api.account;
  if (!accountBackend) return unStatus;
  const applyState = (next: AccountState) => {
    if (disposed) return;
    const changedSession = syncAccountGen(next);
    const needCloud = next.signedIn && (changedSession || (!store.get().cloud && !store.get().cloudLoading));
    const needTicketUnread = next.signedIn && (changedSession || lastTicketSummaryAt === 0);
    store.setAccount(next);
    if (needCloud) {
      void loadCloudDevices();
    }
    if (needTicketUnread) {
      void refreshTicketUnreadCount();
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
    disposed = true;
    clearTimeout(wakeRefresh);
    unStatus();
    unChanged();
    unMeta();
  };
}

function reqAccount() {
  if (!api.account) throw new Error("account backend unavailable");
  return api.account;
}

function commitAccount(st: AccountState): AccountState {
  syncAccountGen(st);
  store.setAccount(st);
  if (st.signedIn) {
    void loadCloudDevices();
    void refreshTicketUnreadCount();
  }
  return st;
}

export async function refreshTicketUnreadCount(): Promise<TicketUnreadSummary | null> {
  const accountBackend = api.account;
  const startAccount = store.get().account;
  if (!accountBackend || !startAccount?.signedIn) {
    store.setTicketUnreadCount(0);
    return null;
  }
  const seq = ++ticketSummarySeq;
  const gen = accountGen;
  try {
    const summary = await accountBackend.ticketSummary();
    if (seq !== ticketSummarySeq || gen !== accountGen || !sameAccountSession(store.get().account, startAccount)) {
      return null;
    }
    store.setTicketUnreadCount(summary.unreadCount);
    lastTicketSummaryAt = Date.now();
    return summary;
  } catch {
    return null;
  }
}

export async function refreshTicketUnreadIfStale(maxAgeMs = 15_000): Promise<void> {
  if (!api.account || !store.get().account?.signedIn) return;
  if (lastTicketSummaryAt > 0 && Date.now() - lastTicketSummaryAt < maxAgeMs) return;
  await refreshTicketUnreadCount();
}

export async function listTickets(query?: {
  status?: string;
  q?: string;
  limit?: number;
  offset?: number;
}): Promise<TicketListResponse> {
  const res = await reqAccount().listTickets(query);
  store.setTicketUnreadCount(res.unreadCount);
  lastTicketSummaryAt = Date.now();
  return res;
}

export async function createTicket(input: CreateTicketInput): Promise<TicketDetail> {
  const detail = await reqAccount().createTicket(input);
  void refreshTicketUnreadCount();
  return detail;
}

export async function getTicket(id: string): Promise<TicketDetail> {
  return reqAccount().getTicket(id);
}

export async function replyTicket(id: string, input: ReplyTicketInput): Promise<TicketReplyResponse> {
  return reqAccount().replyTicket(id, input);
}

export async function updateTicketStatus(id: string, status: "resolved" | "open"): Promise<TicketSummary> {
  return reqAccount().updateTicketStatus(id, status);
}

export async function markTicketRead(id: string): Promise<TicketReadResponse> {
  const res = await reqAccount().markTicketRead(id);
  store.setTicketUnreadCount(res.unreadCount);
  lastTicketSummaryAt = Date.now();
  return res;
}

export async function getTicketAttachment(ticketId: string, attachmentId: string): Promise<TicketAttachmentData> {
  return reqAccount().getTicketAttachment(ticketId, attachmentId);
}

export function fetchServerAuthInfo() { return reqAccount().serverInfo(); }

export async function loginWithPassword(username: string, password: string, lang?: string): Promise<LoginOutcome> {
  const res = await reqAccount().loginPassword(username, password, lang);
  return "requiresEmailVerification" in res ? res : commitAccount(res);
}

export function sendEmailCode(input: SendEmailCodeInput) { return reqAccount().sendEmailCode(input); }
export async function verifyLoginEmail(input: VerifyLoginEmailInput) { return commitAccount(await reqAccount().verifyLoginEmail(input)); }
export async function confirmPasswordReset(input: ConfirmPasswordResetInput) { await reqAccount().confirmPasswordReset(input); }
export async function registerWithPassword(input: RegisterPasswordInput) { return commitAccount(await reqAccount().registerPassword(input)); }
export async function completeServerSetup(input: SetupAccountInput) { return commitAccount(await reqAccount().completeSetup(input)); }
export function startBrowserLogin() { return reqAccount().startBrowserLogin(); }

export async function pollBrowserLogin(): Promise<BrowserLoginPoll> {
  const res = await reqAccount().pollBrowserLogin();
  if (res.state) commitAccount(res.state);
  return res;
}

export async function cancelBrowserLogin() { await api.account?.cancelBrowserLogin(); }

export async function logoutAccount(): Promise<AccountState> {
  cancelCloudPrefsSync();
  const st = await reqAccount().logout();
  syncAccountGen(st);
  store.setAccount(st);
  return st;
}

export async function openAccountPortal(upgrade = false) { await api.account?.openPortal(upgrade); }

export async function refreshAccountState(): Promise<AccountState | null> {
  const accountBackend = api.account;
  if (!accountBackend || !store.get().account?.signedIn) return null;
  const gen = accountGen;
  const st = await accountBackend.state(true);
  if (gen !== accountGen) return st;
  syncAccountGen(st);
  store.setAccount(st);
  return st;
}

async function updateOwnedField(id: string, patch: UpdateDevicePatch) {
  if (!api.account) return;
  const updated = await api.account.updateOwned(id, patch);
  patchCloud((c) => ({ ownedDevices: c.ownedDevices.map((d) => (d.id === id ? { ...d, ...updated, online: d.online, wakeStatus: d.wakeStatus } : d)) }));
}

async function updateSavedField(id: string, patch: UpdateDevicePatch) {
  if (!api.account) return;
  const updated = await api.account.updateSaved(id, patch);
  patchCloud((c) => ({ savedDevices: c.savedDevices.map((d) => (d.id === id ? updated : d)) }));
}

export function renameOwnedDevice(id: string, alias: string) { return updateOwnedField(id, { alias }); }
export function moveOwnedDeviceGroup(id: string, groupId: string | null) { return updateOwnedField(id, { groupId }); }

export async function unbindOwnedDevice(id: string): Promise<void> {
  if (!api.account) return;
  await api.account.unbindOwned(id);
  patchCloud((c) => ({ ownedDevices: c.ownedDevices.filter((d) => d.id !== id) }));
  await api.account.state(false).then(store.setAccount).catch(() => {});
}

export function renameCloudSaved(id: string, alias: string) { return updateSavedField(id, { alias }); }
export function moveCloudSavedGroup(id: string, groupId: string | null) { return updateSavedField(id, { groupId }); }

export async function removeCloudSaved(id: string): Promise<void> {
  if (!api.account) return;
  await api.account.deleteSaved(id);
  patchCloud((c) => ({ savedDevices: c.savedDevices.filter((d) => d.id !== id) }));
}

export async function createCloudGroup(name: string): Promise<void> {
  if (!api.account) return;
  const group = await api.account.createGroup(name);
  if (store.get().cloud) patchCloud((c) => ({ groups: [...c.groups, group] }));
  else await loadCloudDevices();
}

export async function renameCloudGroup(id: string, name: string): Promise<void> {
  if (!api.account) return;
  const updated = await api.account.updateGroup(id, name);
  patchCloud((c) => ({ groups: c.groups.map((g) => (g.id === id ? updated : g)) }));
}

export async function deleteCloudGroup(id: string): Promise<void> {
  if (!api.account) return;
  await api.account.deleteGroup(id);
  patchCloud((c) => ({
    ownedDevices: c.ownedDevices.map((d) => (d.groupId === id ? { ...d, groupId: null } : d)),
    savedDevices: c.savedDevices.map((d) => (d.groupId === id ? { ...d, groupId: null } : d)),
    groups: c.groups.filter((g) => g.id !== id),
  }));
}

function patchSettingsSlice<K extends keyof AllSettingsSnapshot>(key: K, value: AllSettingsSnapshot[K]) {
  const cur = store.get().settings;
  if (cur) store.setSettings({ ...cur, [key]: value });
  return value;
}

function disableClipboardSyncIfDisallowed(sec: SecuritySettingsView) {
  if (sec.allowClipboardSync) return;
  for (const s of store.get().sessions.filter(isDesktop)) {
    if (s.clipboardSync) s.setClipboardSync(false);
  }
}

let settingsEventSeq = 0;

function applySettingsSnapshot(snap: AllSettingsSnapshot) {
  store.setSettings(snap);
  if (snap.gamepad) gamepads.setSettings(snap.gamepad);
  disableClipboardSyncIfDisallowed(snap.security);
  if (!snap.security.hasLockPassword || !snap.security.appLockEnabled) store.setAppLocked(false);
  refreshKeyboardLock();
}

export function initSettings(): () => void {
  sessionHotkeys.onConsoleShortcut = (e) => handleConsoleShortcut(e, true);
  sessionHotkeys.onToggleFullscreen = () => { void toggleFullscreen(); };
  const sb = api.settings;
  if (!sb) return () => {};
  let checkedInitialLock = false;
  const applySnap = (snap: AllSettingsSnapshot) => {
    applySettingsSnapshot(snap);
    if (!checkedInitialLock) {
      checkedInitialLock = true;
      if (!isRemoteWindow() && snap.security.appLockEnabled && snap.security.appLockOnOpen && snap.security.hasLockPassword) {
        store.setAppLocked(true);
      }
    }
  };
  const unChanged = sb.onChanged((snap) => {
    settingsEventSeq += 1;
    applySnap(snap);
  });
  const seq = settingsEventSeq;
  void sb.get()
    .then((snap) => {
      if (seq === settingsEventSeq) applySnap(snap);
    })
    .catch((e) => console.warn("can't load client settings", e));
  return unChanged;
}

export async function refreshSettings(): Promise<AllSettingsSnapshot | null> {
  const sb = api.settings;
  if (!sb) return null;
  const seq = settingsEventSeq;
  try {
    const snap = await sb.get();
    if (seq === settingsEventSeq) applySettingsSnapshot(snap);
    return snap;
  } catch {
    return null;
  }
}

export async function saveKeyboardSettings(keyboard: KeyboardSettings): Promise<KeyboardSettings | null> {
  if (!api.settings) return null;
  const saved = patchSettingsSlice("keyboard", await api.settings.setKeyboard(keyboard));
  refreshKeyboardLock();
  return saved;
}

export async function saveGamepadSettings(gamepad: GamepadSettings): Promise<GamepadSettings | null> {
  if (!api.settings) return null;
  const saved = patchSettingsSlice("gamepad", await api.settings.setGamepad(gamepad));
  gamepads.setSettings(saved);
  return saved;
}

export async function saveSecuritySettings(patch: SecuritySettingsPatch): Promise<SecuritySettingsView | null> {
  if (!api.settings?.setSecurity) return null;
  const saved = patchSettingsSlice("security", await api.settings.setSecurity(patch));
  disableClipboardSyncIfDisallowed(saved);
  if (!saved.hasLockPassword || !saved.appLockEnabled) store.setAppLocked(false);
  return saved;
}

export async function setAppLockPassword(
  currentPassword: string | null,
  newPassword: string | null,
): Promise<SecuritySettingsView> {
  if (!api.settings) throw new Error("settings backend unavailable");
  const saved = patchSettingsSlice("security", await api.settings.setLockPassword(currentPassword, newPassword));
  if (!saved.hasLockPassword || !saved.appLockEnabled) store.setAppLocked(false);
  return saved;
}

export async function verifyAppLockPassword(password: string): Promise<LockVerifyResult> {
  if (!api.settings) return { ok: true, retryAfterSecs: 0 };
  const res = await api.settings.verifyLockPassword(password);
  if (res.ok) {
    store.setAppLocked(false);
    api.setConsoleSuspended?.(false);
    void loadDevices();
    void refreshSettings();
    void api.account?.state(false).then(store.setAccount).catch(() => {});
  }
  return res;
}

export function lockApp() {
  const sec = store.get().settings?.security;
  if (sec?.appLockEnabled && sec.hasLockPassword) {
    store.setAppLocked(true);
    void api.settings?.lockApp?.().catch(() => {});
  }
}

export async function saveProxySettings(input: ProxySettingsInput): Promise<ProxySettingsView | null> {
  if (!api.settings?.setProxy) return null;
  return patchSettingsSlice("proxy", await api.settings.setProxy(input));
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
