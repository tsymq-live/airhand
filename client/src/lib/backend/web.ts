import type {
  AccountBackend,
  AccountError,
  AccountState,
  AllSettingsSnapshot,
  AppInfo,
  Backend,
  BrowserLoginPoll,
  BrowserLoginStart,
  ClientSettingsBackend,
  CloudDevicesSnapshot,
  CloudSavedDevice,
  Command,
  ConfirmPasswordResetInput,
  ConnectOptions,
  CreateTicketInput,
  DeviceGroup,
  DisplaySettings,
  GamepadSettings,
  LockVerifyResult,
  LoginOutcome,
  OwnedDevice,
  Problem,
  ReplyTicketInput,
  SecuritySettingsPatch,
  SecuritySettingsView,
  SendEmailCodeInput,
  SendEmailCodeResult,
  ServerAuthInfo,
  SessionEvent,
  SessionInfo,
  TicketAttachmentData,
  TicketDetail,
  TicketListResponse,
  TicketReadResponse,
  TicketReplyResponse,
  TicketSummary,
  TicketUnreadSummary,
  UpdateDevicePatch,
  UpsertSavedDeviceInput,
  VerifyLoginEmailInput,
} from "../api";
import { ConsoleLink, type MediaView } from "../console";
import { ENHANCE_LEVELS } from "../enhance";
import { sanitizeGamepadSettings } from "../gamepad";
import { getLang } from "../i18n";
import { defaultKeyboardSettings, sanitizeKeyboardSettings, type KeyboardSettings } from "../keyboard-settings";
import { SCROLL_STYLES } from "../scroll-style";

interface Clip {
  sid: number | null;
  enabled: boolean;
  synced: string | null;
}

const MAX_CLIPBOARD = 1 << 20;
const CLIPBOARD_POLL_MS = 1000;

const WEB_DISPLAY_KEY = "airhand.display.v1";
const WEB_KEYBOARD_KEY = "airhand.keyboard.v1";
const WEB_GAMEPAD_KEY = "airhand.gamepad.v1";
const WEB_SECURITY_KEY = "airhand.webSecurity.v1";
const WEB_LOCK_MAX_FAILS = 5;
const WEB_LOCK_COOLDOWN_MS = 30_000;

interface StoredWebSecurity {
  allowClipboardSync: boolean;
  appLockEnabled: boolean;
  autoLockMinutes: number;
  appLockOnOpen: boolean;
  appLockPasswordHash: string | null;
}

function readJsonStorage<T>(key: string): Partial<T> | null {
  try {
    const raw = globalThis.localStorage?.getItem(key);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    return typeof parsed === "object" && parsed !== null ? (parsed as Partial<T>) : null;
  } catch {
    return null;
  }
}

function writeJsonStorage(key: string, value: unknown) {
  try {
    globalThis.localStorage?.setItem(key, JSON.stringify(value));
  } catch {
  }
}

function loadWebDisplay(): DisplaySettings {
  const saved = readJsonStorage<DisplaySettings>(WEB_DISPLAY_KEY);
  let rawEnhance: unknown = saved?.enhance;
  let rawCursor: unknown = saved?.localCursor;
  let rawSystemCursor: unknown = saved?.systemCursor;
  let rawScroll: unknown = saved?.scrollStyle;
  try {
    if (rawEnhance === undefined) rawEnhance = globalThis.localStorage?.getItem("airhand.enhance");
    if (rawCursor === undefined) {
      const legacy = globalThis.localStorage?.getItem("airhand.localCursor");
      if (legacy !== null && legacy !== undefined) rawCursor = legacy !== "0";
    }
    if (rawSystemCursor === undefined) {
      const legacy = globalThis.localStorage?.getItem("airhand.systemCursor");
      if (legacy !== null && legacy !== undefined) rawSystemCursor = legacy === "1";
    }
    if (rawScroll === undefined) rawScroll = globalThis.localStorage?.getItem("airhand.scrollStyle");
  } catch {
  }
  return {
    enhance: ENHANCE_LEVELS.find((l) => l === rawEnhance) ?? "off",
    localCursor: typeof rawCursor === "boolean" ? rawCursor : true,
    playRemoteSound: saved?.playRemoteSound !== false,
    softwareCursor: saved?.softwareCursor === true,
    systemCursor: typeof rawSystemCursor === "boolean" ? rawSystemCursor : false,
    scrollStyle: SCROLL_STYLES.find((s) => s === rawScroll) ?? "auto",
  };
}

function loadWebKeyboard(): KeyboardSettings {
  return sanitizeKeyboardSettings(readJsonStorage<KeyboardSettings>(WEB_KEYBOARD_KEY));
}

function loadWebGamepad(): GamepadSettings {
  return sanitizeGamepadSettings(readJsonStorage<GamepadSettings>(WEB_GAMEPAD_KEY));
}

function loadWebSecurity(): StoredWebSecurity {
  const raw = readJsonStorage<StoredWebSecurity>(WEB_SECURITY_KEY);
  const hash = typeof raw?.appLockPasswordHash === "string" && raw.appLockPasswordHash.trim()
    ? raw.appLockPasswordHash.trim()
    : null;
  return {
    allowClipboardSync: typeof raw?.allowClipboardSync === "boolean" ? raw.allowClipboardSync : true,
    appLockEnabled: Boolean(raw?.appLockEnabled && hash),
    autoLockMinutes:
      typeof raw?.autoLockMinutes === "number" && Number.isFinite(raw.autoLockMinutes)
        ? Math.max(0, Math.min(1440, Math.floor(raw.autoLockMinutes)))
        : 0,
    appLockOnOpen: Boolean(raw?.appLockOnOpen && hash),
    appLockPasswordHash: hash,
  };
}

function toBase64(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
  return btoa(s);
}

function fromBase64(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

async function derivePbkdf2(password: string, salt: Uint8Array, iterations: number): Promise<Uint8Array> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) throw new Error("WebCrypto SubtleCrypto unavailable");
  const key = await subtle.importKey("raw", new TextEncoder().encode(password), "PBKDF2", false, ["deriveBits"]);
  const saltBuf = new Uint8Array(salt.length);
  saltBuf.set(salt);
  const bits = await subtle.deriveBits(
    { name: "PBKDF2", hash: "SHA-256", salt: saltBuf, iterations },
    key,
    256,
  );
  return new Uint8Array(bits);
}

async function hashWebLockPassword(password: string): Promise<string> {
  if ([...password].length < 4) throw new Error("lock password must be at least 4 characters");
  const salt = new Uint8Array(16);
  globalThis.crypto.getRandomValues(salt);
  const dk = await derivePbkdf2(password, salt, 100_000);
  return `pbkdf2-sha256$100000$${toBase64(salt)}$${toBase64(dk)}`;
}

async function verifyWebLockPassword(password: string, encoded: string): Promise<boolean> {
  const parts = encoded.trim().split("$");
  if (parts.length !== 4 || parts[0] !== "pbkdf2-sha256") return false;
  const iters = Number(parts[1]);
  if (!Number.isInteger(iters) || iters <= 0 || iters > 1_000_000) return false;
  try {
    const salt = fromBase64(parts[2]);
    const expected = fromBase64(parts[3]);
    if (expected.length !== 32) return false;
    const actual = await derivePbkdf2(password, salt, iters);
    let diff = 0;
    for (let i = 0; i < 32; i++) diff |= actual[i] ^ expected[i];
    return diff === 0;
  } catch {
    return false;
  }
}

function webSecurityView(sec: StoredWebSecurity): SecuritySettingsView {
  return {
    allowRemoteControl: false,
    pairingRefresh: "never",
    allowClipboardSync: sec.allowClipboardSync,
    dndEnabled: false,
    dndStart: "22:00",
    dndEnd: "08:00",
    dndActive: false,
    appLockEnabled: sec.appLockEnabled,
    autoLockMinutes: sec.autoLockMinutes,
    appLockOnOpen: sec.appLockOnOpen,
    hasLockPassword: sec.appLockPasswordHash !== null,
    lockOnEnd: false,
    remoteTerminal: false,
    privacyMode: false,
    privacyOnStart: false,
    pairingUpdatedAt: 0,
  };
}

function buildWebSnapshot(): AllSettingsSnapshot {
  const sec = loadWebSecurity();
  return {
    display: loadWebDisplay(),
    keyboard: loadWebKeyboard(),
    gamepad: loadWebGamepad(),
    security: webSecurityView(sec),
    proxy: {
      mode: "none",
      host: "",
      port: 0,
      username: "",
      hasPassword: false,
      noProxy: "",
      smartTunRouting: true,
    },
    host: {
      code: null,
      hostKey: null,
      pairing: null,
      pairingLocked: false,
      paired: 0,
      activeControllers: 0,
      controllers: [],
      serviceMode: false,
      serviceConnected: null,
      serviceRunning: null,
      serviceElsewhere: null,
      server: null,
      autostart: null,
      preventSleep: null,
      pauseAwdl: null,
      supportsPrivacyMode: false,
      permissions: null,
      windowsToGo: false,
      canUninstall: false,
      drivers: null,
    },
  };
}

function consoleUrl(): string {
  const url = new URL("ws", location.href);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  url.search = "";
  url.hash = "";
  return url.href;
}

async function accountFetch<T>(path: string, init: RequestInit = {}): Promise<T> {
  const url = new URL(`api/account/${path.replace(/^\/+/, "")}`, location.href);
  const headers: Record<string, string> = {
    Accept: "application/json",
    "X-Airhand-Web": "1",
    ...(init.headers as Record<string, string> | undefined),
  };
  if (init.body !== undefined && !headers["Content-Type"]) {
    headers["Content-Type"] = "application/json";
  }
  const res = await fetch(url.href, {
    ...init,
    credentials: "same-origin",
    headers,
  });
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  let parsed: unknown = null;
  let jsonError = false;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
      jsonError = true;
    }
  }
  if (!res.ok) {
    if (typeof parsed === "object" && parsed !== null && typeof (parsed as { code?: unknown }).code === "string") {
      throw parsed as AccountError;
    }
    throw {
      code: res.status === 401 ? "unauthorized" : "http_error",
      message: `HTTP ${res.status}`,
    } satisfies AccountError;
  }
  if (jsonError) {
    throw {
      code: "http_error",
      message: "invalid JSON response",
    } satisfies AccountError;
  }
  return (parsed ?? {}) as T;
}

class WebConsole extends ConsoleLink implements Backend {
  readonly kind = "web" as const;
  readonly frame = null;

  private clips = new Set<Clip>();
  private clipSeen: string | null = null;
  private clipToWrite: { text: string; revision: number } | null = null;
  private clipRevision = 0;
  private clipWriteTask: Promise<void> | null = null;
  private clipBusy = false;

  private accountListeners = new Set<(s: AccountState) => void>();
  private lastAccountState: AccountState | null = null;
  private accountChannel: BroadcastChannel | null =
    typeof BroadcastChannel === "function" ? new BroadcastChannel("airhand-account") : null;
  private settingsListeners = new Set<(s: AllSettingsSnapshot) => void>();
  private webLockFailures = 0;
  private webLockCooldownUntil = 0;

  private notifySettings() {
    const snap = buildWebSnapshot();
    for (const cb of this.settingsListeners) cb(snap);
  }

  private async verifyStoredWebLock(password: string, hash: string | null): Promise<LockVerifyResult> {
    const now = Date.now();
    if (this.webLockCooldownUntil > now) {
      return { ok: false, retryAfterSecs: Math.max(1, Math.ceil((this.webLockCooldownUntil - now) / 1000)) };
    }
    this.webLockCooldownUntil = 0;
    if (!hash) {
      this.webLockFailures = 0;
      return { ok: true, retryAfterSecs: 0 };
    }
    if (await verifyWebLockPassword(password, hash)) {
      this.webLockFailures = 0;
      return { ok: true, retryAfterSecs: 0 };
    }
    this.webLockFailures += 1;
    if (this.webLockFailures >= WEB_LOCK_MAX_FAILS) {
      this.webLockCooldownUntil = now + WEB_LOCK_COOLDOWN_MS;
      return { ok: false, retryAfterSecs: WEB_LOCK_COOLDOWN_MS / 1000 };
    }
    return { ok: false, retryAfterSecs: 0 };
  }

  readonly settings: ClientSettingsBackend = {
    get: async () => buildWebSnapshot(),
    onChanged: (cb) => {
      this.settingsListeners.add(cb);
      return () => {
        this.settingsListeners.delete(cb);
      };
    },
    setDisplay: async (display) => {
      const clean = {
        enhance: ENHANCE_LEVELS.find((l) => l === display.enhance) ?? "off",
        localCursor: Boolean(display.localCursor),
        playRemoteSound: display.playRemoteSound !== false,
        softwareCursor: Boolean(display.softwareCursor),
        systemCursor: Boolean(display.systemCursor),
        scrollStyle: SCROLL_STYLES.find((s) => s === display.scrollStyle) ?? "auto",
      };
      writeJsonStorage(WEB_DISPLAY_KEY, clean);
      this.notifySettings();
      return clean;
    },
    setKeyboard: async (keyboard) => {
      const clean = sanitizeKeyboardSettings(keyboard ?? defaultKeyboardSettings());
      writeJsonStorage(WEB_KEYBOARD_KEY, clean);
      this.notifySettings();
      return clean;
    },
    setGamepad: async (gamepad) => {
      const clean = sanitizeGamepadSettings(gamepad);
      writeJsonStorage(WEB_GAMEPAD_KEY, clean);
      this.notifySettings();
      return clean;
    },
    setSecurity: async (patch: SecuritySettingsPatch) => {
      const cur = loadWebSecurity();
      const hasHash = cur.appLockPasswordHash !== null;
      const next: StoredWebSecurity = {
        allowClipboardSync: Boolean(patch.allowClipboardSync),
        appLockEnabled: Boolean(patch.appLockEnabled && hasHash),
        autoLockMinutes: Math.max(0, Math.min(1440, Math.floor(patch.autoLockMinutes || 0))),
        appLockOnOpen: Boolean(patch.appLockOnOpen && hasHash),
        appLockPasswordHash: cur.appLockPasswordHash,
      };
      writeJsonStorage(WEB_SECURITY_KEY, next);
      this.notifySettings();
      return webSecurityView(next);
    },
    setLockPassword: async (currentPassword, newPassword) => {
      const cur = loadWebSecurity();
      if (cur.appLockPasswordHash) {
        const res = await this.verifyStoredWebLock(currentPassword ?? "", cur.appLockPasswordHash);
        if (!res.ok) {
          throw new Error(
            res.retryAfterSecs > 0
              ? `too many failed attempts, retry in ${res.retryAfterSecs}s`
              : "current app lock password is incorrect",
          );
        }
      }
      const hadPassword = cur.appLockPasswordHash !== null;
      const nextHash = newPassword === null ? null : await hashWebLockPassword(newPassword);
      const next: StoredWebSecurity = {
        ...cur,
        appLockEnabled: nextHash ? (hadPassword ? cur.appLockEnabled : true) : false,
        appLockOnOpen: nextHash ? cur.appLockOnOpen : false,
        appLockPasswordHash: nextHash,
      };
      writeJsonStorage(WEB_SECURITY_KEY, next);
      this.notifySettings();
      return webSecurityView(next);
    },
    verifyLockPassword: async (password) => {
      const cur = loadWebSecurity();
      return this.verifyStoredWebLock(password, cur.appLockPasswordHash);
    },
  };

  private async authAction(path: string, body?: unknown): Promise<AccountState> {
    const st = await accountFetch<AccountState>(path, {
      method: "POST",
      ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
    });
    this.notifyAccount(st, true);
    return st;
  }

  private accountJson<T>(path: string, method: string, body?: unknown): Promise<T> {
    return accountFetch<T>(path, { method, ...(body !== undefined ? { body: JSON.stringify(body) } : {}) });
  }

  readonly account: AccountBackend = {
    state: async (refresh) => {
      const st = await accountFetch<AccountState>(refresh ? "state?refresh=1" : "state");
      this.notifyAccount(st, false);
      return st;
    },
    onChanged: (cb) => {
      this.accountListeners.add(cb);
      return () => {
        this.accountListeners.delete(cb);
      };
    },
    serverInfo: () => accountFetch<ServerAuthInfo>("server-info"),
    loginPassword: async (username, password, lang) => {
      const res = await this.accountJson<LoginOutcome>("login", "POST", lang ? { username, password, lang } : { username, password });
      if ("requiresEmailVerification" in res) return res;
      this.notifyAccount(res, true);
      return res;
    },
    sendEmailCode: (input: SendEmailCodeInput) => this.accountJson<SendEmailCodeResult>("email/send-code", "POST", input),
    verifyLoginEmail: (input: VerifyLoginEmailInput) => this.authAction("login/verify", input),
    confirmPasswordReset: async (input: ConfirmPasswordResetInput) => {
      await this.accountJson<{ ok: boolean }>("password-reset/confirm", "POST", input);
    },
    registerPassword: (input) => this.authAction("register", input),
    completeSetup: (input) => this.authAction("setup", input),
    startBrowserLogin: async () => {
      const res = await this.accountJson<BrowserLoginStart>("browser-login/start", "POST");
      if (res.loginUrl && /^https?:\/\//i.test(res.loginUrl)) window.open(res.loginUrl, "_blank", "noopener,noreferrer");
      if (this.lastAccountState) this.notifyAccount({ ...this.lastAccountState, pendingTicket: true }, false);
      return res;
    },
    pollBrowserLogin: async () => {
      const res = await this.accountJson<BrowserLoginPoll>("browser-login/poll", "POST");
      if (res.state) this.notifyAccount(res.state, true);
      return res;
    },
    cancelBrowserLogin: async () => {
      await this.accountJson<void>("browser-login/cancel", "POST");
      if (this.lastAccountState) this.notifyAccount({ ...this.lastAccountState, pendingTicket: false }, false);
    },
    logout: () => this.authAction("logout"),
    payment: (action) => this.accountJson("payment", "POST", action),
    openPortal: async (upgrade = false) => {
      const st = this.lastAccountState?.resolvedApiUrl ? this.lastAccountState : await this.account.state(false);
      const url = st.resolvedApiUrl;
      if (!url || !/^https?:\/\//i.test(url)) {
        throw { code: "invalid_server", message: "control-plane API URL unavailable" } satisfies AccountError;
      }
      window.open(`${url.replace(/\/+$/, "")}/manage${upgrade ? "/account/upgrade" : ""}`, "_blank", "noopener,noreferrer");
    },
    listDevices: () => accountFetch<CloudDevicesSnapshot>("devices"),
    wakeOwned: (id) => this.accountJson<import("../api").WakeResult>(`devices/owned/${encodeURIComponent(id)}/wake`, "POST"),
    updateOwned: (id, patch: UpdateDevicePatch) => this.accountJson<OwnedDevice>(`devices/owned/${encodeURIComponent(id)}`, "PATCH", patch),
    unbindOwned: (id) => this.accountJson<void>(`devices/owned/${encodeURIComponent(id)}`, "DELETE"),
    upsertSaved: (input: UpsertSavedDeviceInput) => this.accountJson<CloudSavedDevice>("devices/saved", "POST", input),
    updateSaved: (id, patch: UpdateDevicePatch) => this.accountJson<CloudSavedDevice>(`devices/saved/${encodeURIComponent(id)}`, "PATCH", patch),
    deleteSaved: (id) => this.accountJson<void>(`devices/saved/${encodeURIComponent(id)}`, "DELETE"),
    createGroup: (name, sortOrder) => this.accountJson<DeviceGroup>("devices/groups", "POST", { name, sortOrder }),
    updateGroup: (id, name, sortOrder) => this.accountJson<DeviceGroup>(`devices/groups/${encodeURIComponent(id)}`, "PATCH", { name, sortOrder }),
    deleteGroup: (id) => this.accountJson<void>(`devices/groups/${encodeURIComponent(id)}`, "DELETE"),
    listTickets: (query) => {
      const qs = new URLSearchParams();
      if (query?.status?.trim()) qs.set("status", query.status.trim());
      if (query?.q?.trim()) qs.set("q", query.q.trim());
      if (query?.limit !== undefined) qs.set("limit", String(query.limit));
      if (query?.offset !== undefined) qs.set("offset", String(query.offset));
      const suffix = qs.toString();
      return accountFetch<TicketListResponse>(suffix ? `tickets?${suffix}` : "tickets");
    },
    ticketSummary: () => accountFetch<TicketUnreadSummary>("tickets/summary"),
    createTicket: (input: CreateTicketInput) => this.accountJson<TicketDetail>("tickets", "POST", input),
    getTicket: (id) => accountFetch<TicketDetail>(`tickets/${encodeURIComponent(id)}`),
    replyTicket: (id, input: ReplyTicketInput) =>
      this.accountJson<TicketReplyResponse>(`tickets/${encodeURIComponent(id)}/messages`, "POST", input),
    updateTicketStatus: (id, status) =>
      this.accountJson<TicketSummary>(`tickets/${encodeURIComponent(id)}`, "PATCH", { status }),
    markTicketRead: (id) => this.accountJson<TicketReadResponse>(`tickets/${encodeURIComponent(id)}/read`, "POST", {}),
    getTicketAttachment: (ticketId, attachmentId) =>
      accountFetch<TicketAttachmentData>(
        `tickets/${encodeURIComponent(ticketId)}/attachments/${encodeURIComponent(attachmentId)}`,
      ),
  };

  constructor() {
    super(async () => consoleUrl());
    if (this.accountChannel) {
      this.accountChannel.onmessage = (ev) => {
        if (ev?.data && typeof ev.data === "object") {
          this.notifyAccount(ev.data as AccountState, false);
        }
      };
    }
    setInterval(() => {
      if (document.hasFocus()) void this.syncClipboard(false);
    }, CLIPBOARD_POLL_MS);
    window.addEventListener("focus", () => void this.syncClipboard(false));
  }

  private notifyAccount(state: AccountState, broadcast: boolean) {
    this.lastAccountState = state;
    for (const cb of this.accountListeners) cb(state);
    if (broadcast) this.accountChannel?.postMessage(state);
  }

  override async appInfo(): Promise<AppInfo> {
    return { ...(await super.appInfo()), lang: getLang() };
  }

  override async connect(
    code: string,
    opts: ConnectOptions,
    view: MediaView | null,
    onEvent: (ev: SessionEvent) => void,
    clipboard: boolean,
  ): Promise<SessionInfo> {
    const clip: Clip = { sid: null, enabled: clipboard, synced: this.clipSeen };
    this.clips.add(clip);
    const events = (ev: SessionEvent) => {
      if (ev.type === "clipboard") return this.remoteClipboard(clip, ev.text);
      if (ev.type === "clipboardFiles" && !clip.enabled) return;
      if (ev.type === "closed") this.clips.delete(clip);
      onEvent(ev);
    };
    try {
      const info = await super.connect(code, opts, view, events, clipboard);
      clip.sid = info.sid;
      return info;
    } catch (e) {
      this.clips.delete(clip);
      throw e;
    }
  }

  override command(c: Command): Promise<void> {
    if (c.cmd === "clipboardSync") {
      return this.clipboardSync(c.sid, c.enabled).then(() => super.command(c));
    }
    if (c.cmd === "disconnect") for (const clip of this.clips) if (clip.sid === c.sid) this.clips.delete(clip);
    return super.command(c);
  }

  private async readClipboard(ask: boolean): Promise<string | null> {
    if (!navigator.clipboard?.readText) return null;
    if (!ask) {
      try {
        const p = await navigator.permissions.query({ name: "clipboard-read" as PermissionName });
        if (p.state !== "granted") return null;
      } catch {
        return null;
      }
    }
    try {
      return await navigator.clipboard.readText();
    } catch {
      return null;
    }
  }

  private writeClipboard(text: string): Promise<void> {
    this.clipToWrite = { text, revision: ++this.clipRevision };
    return this.flushClipboard();
  }

  private flushClipboard(): Promise<void> {
    if (this.clipWriteTask) return this.clipWriteTask;
    const drain = async () => {
      while (this.clipToWrite !== null) {
        const update = this.clipToWrite;
        try {
          await navigator.clipboard.writeText(update.text);
        } catch {
          if (this.clipToWrite === update) break;
          continue;
        }
        if (this.clipToWrite === update) {
          this.clipSeen = update.text;
          this.clipToWrite = null;
        }
      }
    };
    this.clipWriteTask = drain().finally(() => {
      this.clipWriteTask = null;
    });
    return this.clipWriteTask;
  }

  private remoteClipboard(clip: Clip, text: string) {
    if (!clip.enabled) return;
    clip.synced = text;
    void this.writeClipboard(text);
  }

  private async syncClipboard(ask: boolean) {
    if (this.clipBusy) return;
    this.clipBusy = true;
    try {
      if (document.hasFocus()) await this.flushClipboard();
      if (this.clipToWrite !== null || this.clipWriteTask !== null) return;
      if (![...this.clips].some((c) => c.enabled && c.sid !== null)) return;
      const revision = this.clipRevision;
      const text = await this.readClipboard(ask);
      if (revision !== this.clipRevision || text === null || text === "" || text.length > MAX_CLIPBOARD) return;
      this.clipSeen = text;
      for (const c of this.clips) {
        if (c.synced === null) {
          c.synced = text;
        } else if (c.sid !== null && c.synced !== text) {
          c.synced = text;
          if (c.enabled) void super.command({ cmd: "clipboard", sid: c.sid, text }).catch(() => {});
        }
      }
    } finally {
      this.clipBusy = false;
    }
  }

  private async clipboardSync(sid: number, enabled: boolean) {
    const clip = [...this.clips].find((c) => c.sid === sid);
    if (!clip) return;
    clip.enabled = enabled;
    if (enabled) {
      const revision = this.clipRevision;
      const text = await this.readClipboard(true);
      if (revision === this.clipRevision && this.clipToWrite === null && text !== null) {
        clip.synced = text;
        this.clipSeen = text;
      }
    }
  }

  async localClipboardText() {
    const text = await this.readClipboard(true);
    if (text === null) throw { kind: "clipboardBlocked" } satisfies Problem;
    return text;
  }

  async setLanguage() {}
  onLangChanged() {
    return () => {};
  }
  async setWindowFullscreen() {}
  onWindowFullscreenExit() {
    return () => {};
  }
  async loadDevices() {
    return null;
  }
  async saveDevices() {}
}

export function webBackend(): Backend {
  return new WebConsole();
}
