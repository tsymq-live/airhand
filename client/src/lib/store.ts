import { useCallback, useSyncExternalStore } from "react";
import {
  api,
  type AccountError,
  type AccountState,
  type AllSettingsSnapshot,
  type AppInfo,
  type CloudDevicesSnapshot,
  type Codec,
  type DeviceStatusUpdate,
  type GpuStatus,
  type Problem,
  type QualitySettings,
  type SavedDevice,
  type ServerState,
  type UpdateStatus,
} from "./api";
import { fmtCode } from "./devices";
import { ENHANCE_LEVELS, type EnhanceLevel } from "./enhance";
import { SCROLL_STYLES, type ScrollStyle } from "./scroll-style";
import type { RemoteSession } from "./session";
import type { TerminalSession } from "./terminal";
import { TOOLBAR_EDGES, type ToolbarEdge, type ToolbarPreferences } from "./toolbar";

export type Session = RemoteSession | TerminalSession;

export const isDesktop = (s: Session): s is RemoteSession => s.kind === "desktop";

export type View = "new" | "grid" | string;

export type HomeTab = "devices" | "assist" | "support" | "settings";
export type SettingsTab = "general" | "keyboard" | "gamepad" | "security" | "proxy" | "about";

export type DraftMode = "desktop" | "application" | "viewOnly" | "terminal";

export interface Draft {
  digits: string[];
  pairing: string;
  mode: DraftMode;
  busy: boolean;
  error: Problem | null;
  fullHome?: boolean;
}

export interface Recent {
  code: string;
  name: string;
  settings: QualitySettings | null;
  mode: DraftMode;
}

const sessionMode = (s: Session): DraftMode =>
  s.kind === "terminal" ? "terminal" : s.application ? "application" : s.viewOnly ? "viewOnly" : "desktop";

export type Confirm =
  | null
  | { kind: "close"; sessions: number }
  | { kind: "newCode" }
  | { kind: "forgetPaired"; n: number }
  | { kind: "uninstall" };

export type AuthModalMode = "login" | "register" | "forgot";

interface State {
  sessions: Session[];
  view: View;
  consoleHidden: boolean;
  homeTab: HomeTab;
  settingsTab: SettingsTab;
  draft: Draft | null;
  recent: Recent[];
  devices: SavedDevice[];
  devicesSaved: boolean;
  confirm: Confirm;
  authModal: AuthModalMode | null;
  server: ServerState;
  serverProblem: Problem | null;
  switchingServer: boolean;
  app: AppInfo | null;
  update: UpdateStatus | null;
  gpu: GpuStatus | null;
  decoders: Codec[];
  immersive: boolean;
  toolbar: ToolbarPreferences;
  toolbarSaveFailed: boolean;
  enhance: EnhanceLevel;
  localCursor: boolean;
  systemCursor: boolean;
  softwareCursor: boolean;
  playRemoteSound: boolean;
  scrollStyle: ScrollStyle;
  settings: AllSettingsSnapshot | null;
  appLocked: boolean;
  account: AccountState | null;
  cloud: CloudDevicesSnapshot | null;
  cloudLoading: boolean;
  cloudError: AccountError | null;
  logViewerOpen: boolean;
  ticketUnreadCount: number;
}

const MAX_RECENT = 8;
const ENHANCE_KEY = "airhand.enhance";
const LOCAL_CURSOR_KEY = "airhand.localCursor";
const SYSTEM_CURSOR_KEY = "airhand.systemCursor";
const SOUND_KEY = "airhand.playRemoteSound";
const SOFTWARE_CURSOR_KEY = "airhand.softwareCursor";
const SCROLL_STYLE_KEY = "airhand.scrollStyle";
const LOCK_ON_OPEN_KEY = "airhand.lockOnOpen";
const TOOLBAR_EDGE_KEY = "airhand.toolbarEdge";
const TOOLBAR_PINNED_KEY = "airhand.toolbarPinned";

function loadToolbarEdge(): ToolbarEdge {
  try {
    const v = globalThis.localStorage?.getItem(TOOLBAR_EDGE_KEY);
    return TOOLBAR_EDGES.find((edge) => edge === v) ?? "top";
  } catch {
    return "top";
  }
}

function loadToolbar(): ToolbarPreferences {
  return {
    edge: loadToolbarEdge(),
    pinned: (() => {
      try { return globalThis.localStorage?.getItem(TOOLBAR_PINNED_KEY) === "1"; } catch { return false; }
    })(),
  };
}

export function loadEnhance(): EnhanceLevel {
  try {
    const v = globalThis.localStorage?.getItem(ENHANCE_KEY);
    return ENHANCE_LEVELS.find((l) => l === v) ?? "off";
  } catch {
    return "off";
  }
}

export function loadLocalCursor(): boolean {
  try {
    return globalThis.localStorage?.getItem(LOCAL_CURSOR_KEY) !== "0";
  } catch {
    return true;
  }
}

export function loadSystemCursor(): boolean {
  try {
    return globalThis.localStorage?.getItem(SYSTEM_CURSOR_KEY) === "1";
  } catch {
    return false;
  }
}
export function loadSoftwareCursor(): boolean {
  try {
    return globalThis.localStorage?.getItem(SOFTWARE_CURSOR_KEY) === "1";
  } catch {
    return false;
  }
}

export function loadScrollStyle(): ScrollStyle {
  try {
    const v = globalThis.localStorage?.getItem(SCROLL_STYLE_KEY);
    return SCROLL_STYLES.find((m) => m === v) ?? "auto";
  } catch {
    return "auto";
  }
}

export function loadLockOnOpen(): boolean {
  if ((globalThis as { __AIRHAND_LOCKED__?: unknown }).__AIRHAND_LOCKED__ === true) {
    return true;
  }
  try {
    return globalThis.localStorage?.getItem(LOCK_ON_OPEN_KEY) === "1";
  } catch {
    return false;
  }
}

function saveLocal(key: string, value: string) {
  try {
    globalThis.localStorage?.setItem(key, value);
  } catch {
  }
}

function isInitialRemoteWindow(): boolean {
  return (globalThis as { __AIRHAND_WINDOW__?: unknown }).__AIRHAND_WINDOW__ === "remote";
}

export const emptyDraft = (): Draft => ({
  digits: Array(6).fill(""),
  pairing: "",
  mode: "desktop",
  busy: false,
  error: null,
});

let state: State = {
  sessions: [],
  view: "new",
  consoleHidden: false,
  homeTab: "devices",
  settingsTab: "general",
  draft: isInitialRemoteWindow() ? null : emptyDraft(),
  recent: [],
  devices: [],
  devicesSaved: false,
  confirm: null,
  authModal: null,
  server: { state: "connecting" },
  serverProblem: null,
  switchingServer: false,
  app: null,
  update: null,
  gpu: null,
  decoders: ["h264"],
  immersive: false,
  toolbar: loadToolbar(),
  toolbarSaveFailed: false,
  enhance: loadEnhance(),
  localCursor: loadLocalCursor(),
  systemCursor: loadSystemCursor(),
  softwareCursor: loadSoftwareCursor(),
  playRemoteSound: (() => {
    try { return globalThis.localStorage?.getItem(SOUND_KEY) !== "0"; } catch { return true; }
  })(),
  scrollStyle: loadScrollStyle(),
  settings: null,
  appLocked: loadLockOnOpen(),
  account: null,
  cloud: null,
  cloudLoading: false,
  cloudError: null,
  logViewerOpen: false,
  ticketUnreadCount: 0,
};

const listeners = new Set<() => void>();

const SWITCHING_MS = 15_000;
let switchingTimer: ReturnType<typeof setTimeout> | undefined;

function set(patch: Partial<State>) {
  state = { ...state, ...patch };
  syncVisibility();
  for (const l of listeners) l();
}

function syncVisibility() {
  for (const s of state.sessions) {
    if (isDesktop(s)) s.setVisible(state.view === "grid" || state.view === s.id, state.consoleHidden);
    s.setForeground(state.view === s.id);
  }
}

export const showGrid = (st: State) => {
  const n = st.sessions.filter(isDesktop).length;
  return n >= 2 || (st.view === "grid" && n > 0);
};

export type ServerStatus = "connected" | "connecting" | "offline";
export const serverStatus = (st: State): ServerStatus =>
  st.server.state === "connected" ? "connected" : st.serverProblem ? "offline" : "connecting";

export function tabOrder(st: State = state): View[] {
  return [...(showGrid(st) ? ["grid"] : []), ...st.sessions.map((s) => s.id), ...(st.draft ? ["new"] : [])];
}

function updateDisplay(
  patch:
    | Pick<State, "enhance">
    | Pick<State, "localCursor">
    | Pick<State, "systemCursor">
    | Pick<State, "playRemoteSound">
    | Pick<State, "softwareCursor">
    | Pick<State, "scrollStyle">,
  key: string,
  raw: string,
  sync?: "refreshLayout" | "refreshCursor",
) {
  saveLocal(key, raw);
  const nextDisplay = {
    enhance: state.enhance,
    localCursor: state.localCursor,
    systemCursor: state.systemCursor,
    softwareCursor: state.softwareCursor,
    playRemoteSound: state.playRemoteSound,
    scrollStyle: state.scrollStyle,
    ...patch,
  };
  set({ ...patch, ...(state.settings ? { settings: { ...state.settings, display: nextDisplay } } : {}) });
  if (sync) for (const s of state.sessions.filter(isDesktop)) s[sync]();
  void api.settings?.setDisplay(nextDisplay).catch(() => {});
}

export const store = {
  get: () => state,
  subscribe: (fn: () => void) => {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  setServer: (server: ServerState) => {
    const was = state.server.state;
    const lost = server.state === "disconnected" && server.reason.kind === "consoleLost";
    const switchingServer = state.switchingServer && (server.state === "connecting" || lost);
    const serverProblem =
      server.state === "disconnected"
        ? switchingServer
          ? null
          : server.reason
        : server.state === "connected"
          ? null
          : state.serverProblem;
    set({ server, serverProblem, switchingServer });
    if (server.state === "connected" && was !== "connected") for (const s of state.sessions) s.serverConnected();
  },
  serverSwitched: () => {
    clearTimeout(switchingTimer);
    switchingTimer = setTimeout(() => {
      if (state.switchingServer) set({ switchingServer: false });
    }, SWITCHING_MS);
    set({ switchingServer: true, serverProblem: null });
  },
  hostOnline: (code: number) => {
    for (const s of state.sessions) s.hostOnline(code);
  },
  setApp: (app: AppInfo) => set({ app }),
  setUpdate: (update: UpdateStatus) => set({ update }),
  setGpu: (gpu: GpuStatus | null) => set({ gpu }),
  setDecoders: (decoders: Codec[]) => set({ decoders }),
  setConsoleHidden: (consoleHidden: boolean) => {
    if (consoleHidden !== state.consoleHidden) set({ consoleHidden });
  },
  setView: (view: View) => {
    if (view === "new" && !state.draft) return store.newTab();
    set({ view, immersive: view === "new" || view === "grid" ? false : state.immersive });
  },
  setImmersive: (immersive: boolean) => set({ immersive }),
  setToolbar: async (change: Partial<ToolbarPreferences>) => {
    const toolbar = { ...state.toolbar, ...change };
    if (toolbar.edge === state.toolbar.edge && toolbar.pinned === state.toolbar.pinned) return;
    saveLocal(TOOLBAR_EDGE_KEY, toolbar.edge);
    saveLocal(TOOLBAR_PINNED_KEY, toolbar.pinned ? "1" : "0");
    set({ toolbar, toolbarSaveFailed: false });
  },
  setEnhance: (enhance: EnhanceLevel) => {
    if (enhance !== state.enhance) updateDisplay({ enhance }, ENHANCE_KEY, enhance, "refreshLayout");
  },
  setLocalCursor: (localCursor: boolean) => {
    if (localCursor !== state.localCursor) updateDisplay({ localCursor }, LOCAL_CURSOR_KEY, localCursor ? "1" : "0", "refreshCursor");
  },
  setSystemCursor: (systemCursor: boolean) => {
    if (systemCursor !== state.systemCursor) updateDisplay({ systemCursor }, SYSTEM_CURSOR_KEY, systemCursor ? "1" : "0", "refreshCursor");
  },
  setPlayRemoteSound: (playRemoteSound: boolean) => {
    updateDisplay({ playRemoteSound }, SOUND_KEY, playRemoteSound ? "1" : "0");
  },
  setSoftwareCursor: (softwareCursor: boolean) => {
    if (softwareCursor !== state.softwareCursor) updateDisplay({ softwareCursor }, SOFTWARE_CURSOR_KEY, softwareCursor ? "1" : "0", "refreshCursor");
  },
  setScrollStyle: (scrollStyle: ScrollStyle) => {
    if (scrollStyle !== state.scrollStyle) updateDisplay({ scrollStyle }, SCROLL_STYLE_KEY, scrollStyle);
  },
  setSettings: (settings: AllSettingsSnapshot) => {
    const prev = state;
    const { enhance, localCursor, scrollStyle } = settings.display;
    const systemCursor = Boolean(settings.display.systemCursor);
    const playRemoteSound = settings.display.playRemoteSound !== false;
    saveLocal(SOUND_KEY, playRemoteSound ? "1" : "0");
    const softwareCursor = Boolean(settings.display.softwareCursor);
    saveLocal(ENHANCE_KEY, enhance);
    saveLocal(LOCAL_CURSOR_KEY, localCursor ? "1" : "0");
    saveLocal(SYSTEM_CURSOR_KEY, systemCursor ? "1" : "0");
    saveLocal(SOFTWARE_CURSOR_KEY, softwareCursor ? "1" : "0");
    saveLocal(SCROLL_STYLE_KEY, scrollStyle);
    saveLocal(
      LOCK_ON_OPEN_KEY,
      settings.security.appLockEnabled && settings.security.appLockOnOpen && settings.security.hasLockPassword ? "1" : "0",
    );
    set({ settings, enhance, localCursor, systemCursor, softwareCursor, playRemoteSound, scrollStyle });
    if (enhance !== prev.enhance) for (const s of state.sessions.filter(isDesktop)) s.refreshLayout();
    if (localCursor !== prev.localCursor || systemCursor !== prev.systemCursor || softwareCursor !== prev.softwareCursor) for (const s of state.sessions.filter(isDesktop)) s.refreshCursor();
  },
  setAppLocked: (appLocked: boolean) => {
    set({ appLocked, ...(appLocked ? { logViewerOpen: false } : {}) });
    for (const s of state.sessions) {
      if (typeof (s as { setAppLocked?: unknown }).setAppLocked === "function") {
        (s as { setAppLocked: (locked: boolean) => void }).setAppLocked(appLocked);
      }
    }
  },
  setHomeTab: (homeTab: HomeTab) => set({ homeTab }),
  setSettingsTab: (settingsTab: SettingsTab) => set({ settingsTab }),
  openHome: (homeTab: HomeTab = "devices") =>
    set({
      homeTab,
      draft: { ...(state.draft ?? emptyDraft()), fullHome: true },
      view: "new",
      immersive: false,
    }),
  openSettings: (tab?: SettingsTab) =>
    set({
      homeTab: "settings",
      ...(tab ? { settingsTab: tab } : {}),
      draft: { ...(state.draft ?? emptyDraft()), fullHome: true },
      view: "new",
      immersive: false,
    }),
  openAssist: () =>
    set({
      homeTab: "assist",
      draft: { ...(state.draft ?? emptyDraft()), fullHome: true },
      view: "new",
      immersive: false,
    }),
  openSupport: () =>
    set({
      homeTab: "support",
      draft: { ...(state.draft ?? emptyDraft()), fullHome: true },
      view: "new",
      immersive: false,
    }),

  newTab: () =>
    set({
      draft: state.draft ? { ...state.draft, fullHome: false } : emptyDraft(),
      view: "new",
      immersive: false,
    }),
  patchDraft: (patch: Partial<Draft>) => {
    if (state.draft) set({ draft: { ...state.draft, ...patch } });
  },
  closeDraft: () => {
    if (!state.draft || state.sessions.length === 0) return;
    const view = state.view === "new" ? state.sessions[state.sessions.length - 1].id : state.view;
    set({ draft: null, view });
  },
  add: (s: Session) => {
    if (typeof (s as { setAppLocked?: unknown }).setAppLocked === "function") {
      (s as { setAppLocked: (locked: boolean) => void }).setAppLocked(state.appLocked);
    }
    const mode = sessionMode(s);
    set({
      sessions: [...state.sessions, s],
      view: s.id,
      draft: null,
      recent: state.recent.filter((r) => r.code !== s.code || r.mode !== mode),
    });
  },
  replaceDesktop: (previous: RemoteSession, next: RemoteSession) => {
    if (previous.id !== next.id || !state.sessions.includes(previous) || state.appLocked) return false;
    const sessions = state.sessions.map((s) => s === previous ? next : s);
    previous.dispose();
    set({ sessions });
    return true;
  },
  addAfter: (afterId: string, s: Session) => {
    if (typeof (s as { setAppLocked?: unknown }).setAppLocked === "function") {
      (s as { setAppLocked: (locked: boolean) => void }).setAppLocked(state.appLocked);
    }
    const idx = state.sessions.findIndex((x) => x.id === afterId);
    const sessions = [...state.sessions];
    if (idx >= 0) sessions.splice(idx + 1, 0, s);
    else sessions.push(s);
    const mode = sessionMode(s);
    set({
      sessions,
      view: s.id,
      recent: state.recent.filter((r) => r.code !== s.code || r.mode !== mode),
    });
  },
  remove: (id: string, createDraftIfEmpty = true) => {
    const idx = state.sessions.findIndex((s) => s.id === id);
    if (idx < 0) return;
    const s = state.sessions[idx];
    s.dispose();
    const sessions = state.sessions.filter((x) => x.id !== id);
    const settings = isDesktop(s) ? s.settings : null;
    const mode = sessionMode(s);
    const recent = [
      { code: s.code, name: s.hostName, settings, mode },
      ...state.recent.filter((r) => r.code !== s.code || r.mode !== mode),
    ].slice(0, MAX_RECENT);
    let { view, draft } = state;
    if (sessions.length === 0) {
      if (createDraftIfEmpty) draft = draft ?? emptyDraft();
      view = "new";
    } else if (view === id) {
      view = sessions[idx]?.id ?? (draft ? "new" : sessions[idx - 1].id);
    }
    set({ sessions, view, draft, recent, immersive: view === state.view ? state.immersive : false });
  },
  move: (id: string, to: number) => {
    const from = state.sessions.findIndex((s) => s.id === id);
    if (from < 0 || from === to || to < 0 || to >= state.sessions.length) return;
    const sessions = [...state.sessions];
    const [s] = sessions.splice(from, 1);
    sessions.splice(to, 0, s);
    set({ sessions });
  },
  cycle: (delta: number) => {
    const tabs = tabOrder();
    const i = tabs.indexOf(state.view);
    store.setView(tabs[(i + delta + tabs.length) % tabs.length]);
  },
  selectTab: (n: number) => {
    const tabs = tabOrder();
    const v = n >= 9 ? tabs[tabs.length - 1] : tabs[n - 1];
    if (v) store.setView(v);
  },
  setDevices: (devices: SavedDevice[], saved = state.devicesSaved) => set({ devices, devicesSaved: saved }),

  setConfirm: (confirm: Confirm) => set({ confirm }),
  openAuth: (mode: AuthModalMode = "login") => set({ authModal: mode }),
  closeAuth: () => set({ authModal: null }),
  openLogViewer: () => set({ logViewerOpen: true }),
  closeLogViewer: () => set({ logViewerOpen: false }),

  setAccount: (account: AccountState | null) =>
    set(
      account?.signedIn
        ? { account, authModal: null }
        : { account, cloud: null, cloudLoading: false, cloudError: null, ticketUnreadCount: 0 },
    ),
  setTicketUnreadCount: (ticketUnreadCount: number) =>
    set({ ticketUnreadCount: Math.max(0, Math.floor(ticketUnreadCount || 0)) }),
  setCloud: (cloud: CloudDevicesSnapshot | null) => set({ cloud, cloudError: null }),
  setCloudLoading: (cloudLoading: boolean) => set({ cloudLoading }),
  setCloudError: (cloudError: AccountError | null) => set({ cloudError }),
  applyDeviceStatus: (u: DeviceStatusUpdate) => {
    const cloud = state.cloud;
    if (!cloud) return;
    let changed = false;
    const ownedDevices = cloud.ownedDevices.map((d) => {
      if (d.id !== u.deviceId) return d;
      changed = true;
      return {
        ...d,
        online: u.online,
        code: u.code > 0 ? u.code : d.code,
        liveName: u.online ? u.name : null,
        liveOs: u.online ? u.os : null,
        activeSessions: u.online ? d.activeSessions : 0,
      };
    });
    if (changed) set({ cloud: { ...cloud, ownedDevices } });
  },
};

export function useStore<T>(select: (s: State) => T): T {
  return useSyncExternalStore(store.subscribe, () => select(state));
}

export function useSessionTitle(s: Session): string {
  const alias = useStore((st) => st.devices.find((d) => d.code === s.code)?.alias ?? null);
  return alias || s.hostName || fmtCode(s.code);
}

export function useSessionBadge(s: Session): { index: number; total: number; virtual: boolean } | null {
  const sessions = useStore((st) => st.sessions);
  if (!isDesktop(s) || s.application) return null;
  const siblings = sessions.filter((x) => isDesktop(x) && !x.application && x.code === s.code);
  const virtual =
    s.virtualDisplayState === "on" ||
    s.virtualDisplayState === "starting" ||
    s.initialVirtualDisplay;
  if (siblings.length <= 1 && !virtual) return null;
  const idx = siblings.findIndex((x) => x.id === s.id);
  return {
    index: idx >= 0 ? idx + 1 : 1,
    total: siblings.length,
    virtual,
  };
}

export function useSession(s: Session | undefined): number {
  const sub = useCallback(
    (fn: () => void) => {
      if (!s) return () => {};
      const off = s.subscribe(fn);
      return () => void off();
    },
    [s],
  );
  const get = useCallback(() => (s ? s.getVersion() : 0), [s]);
  return useSyncExternalStore(sub, get);
}
