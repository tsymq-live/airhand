// 网页版：浏览器打开 airhand-web 的端口，控制端服务跑在那台机器上（web/src/console.rs）。
//
// 会话和桌面版一样走 WebSocket（console.ts），连的是同一个端口的 `/ws`。网页版自己的：
// * 剪贴板在浏览器里同步（navigator.clipboard），规则与桌面版相同：只同步连接之后的变化，并抑制回声；
// * 账号与云端设备经同源 `/api/account/*` 与服务端 `web/src/account.rs` 通信（浏览器不持有原始凭证）；
// * 没有被控端、托盘和窗口；未登录时的本地连接历史仅存内存，登录后由云端设备列表管理。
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
  DeviceGroup,
  DisplaySettings,
  LockVerifyResult,
  LoginOutcome,
  OwnedDevice,
  Problem,
  SecuritySettingsPatch,
  SecuritySettingsView,
  SendEmailCodeInput,
  SendEmailCodeResult,
  ServerAuthInfo,
  SessionEvent,
  SessionInfo,
  UpdateDevicePatch,
  UpsertSavedDeviceInput,
  VerifyLoginEmailInput,
} from "../api";
import { ConsoleLink, type MediaView } from "../console";
import { ENHANCE_LEVELS } from "../enhance";
import { getLang } from "../i18n";
import { defaultKeyboardSettings, sanitizeKeyboardSettings, type KeyboardSettings } from "../keyboard-settings";
import { SCROLL_STYLES } from "../scroll-style";

/** 一个会话的剪贴板同步 */
interface Clip {
  /** connect 返回之后才知道 */
  sid: number | null;
  /** 是否同步 */
  enabled: boolean;
  /** 双方已经一致的剪贴板文本；null 表示还没读到过本机剪贴板（第一次读到的内容不发送） */
  synced: string | null;
}

/** 与 airhand_proto::session::MAX_CLIPBOARD_TEXT 相同（按字符数粗略限制，服务端还会按字节检查） */
const MAX_CLIPBOARD = 1 << 20;
const CLIPBOARD_POLL_MS = 1000;

const WEB_DISPLAY_KEY = "airhand.display.v1";
const WEB_KEYBOARD_KEY = "airhand.keyboard.v1";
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
    // 忽略浏览器存储受限时的写入失败
  }
}

function loadWebDisplay(): DisplaySettings {
  const saved = readJsonStorage<DisplaySettings>(WEB_DISPLAY_KEY);
  let rawEnhance: unknown = saved?.enhance;
  let rawCursor: unknown = saved?.localCursor;
  let rawScroll: unknown = saved?.scrollStyle;
  try {
    if (rawEnhance === undefined) rawEnhance = globalThis.localStorage?.getItem("airhand.enhance");
    if (rawCursor === undefined) {
      const legacy = globalThis.localStorage?.getItem("airhand.localCursor");
      if (legacy !== null && legacy !== undefined) rawCursor = legacy !== "0";
    }
    if (rawScroll === undefined) rawScroll = globalThis.localStorage?.getItem("airhand.scrollStyle");
  } catch {
    // 忽略读取异常
  }
  return {
    enhance: ENHANCE_LEVELS.find((l) => l === rawEnhance) ?? "off",
    localCursor: typeof rawCursor === "boolean" ? rawCursor : true,
    scrollStyle: SCROLL_STYLES.find((s) => s === rawScroll) ?? "auto",
  };
}

function loadWebKeyboard(): KeyboardSettings {
  return sanitizeKeyboardSettings(readJsonStorage<KeyboardSettings>(WEB_KEYBOARD_KEY));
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
    pairingUpdatedAt: 0,
  };
}

function buildWebSnapshot(): AllSettingsSnapshot {
  const sec = loadWebSecurity();
  return {
    display: loadWebDisplay(),
    keyboard: loadWebKeyboard(),
    security: webSecurityView(sec),
    proxy: {
      mode: "none",
      host: "",
      port: 0,
      username: "",
      hasPassword: false,
      noProxy: "",
    },
    host: {
      code: null,
      pairing: null,
      pairingLocked: false,
      paired: 0,
      activeControllers: 0,
      serviceMode: false,
      autostart: null,
      preventSleep: null,
      pauseAwdl: null,
      supportsPrivacyMode: false,
    },
  };
}

/** 同一个地址（也可能在反向代理的子路径下）的 `ws` */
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
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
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
  return (parsed ?? {}) as T;
}

class WebConsole extends ConsoleLink implements Backend {
  readonly kind = "web" as const;
  /** 在浏览器的标签页里，没有自己的窗口 */
  readonly frame = null;

  private clips = new Set<Clip>();
  /** 最近一次读到 / 写入的本机剪贴板文本 */
  private clipSeen: string | null = null;
  /** 页面没有焦点时浏览器不让写剪贴板：先记下，回到页面时再写 */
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
      const nextHash = newPassword === null ? null : await hashWebLockPassword(newPassword);
      const next: StoredWebSecurity = {
        ...cur,
        appLockEnabled: nextHash ? cur.appLockEnabled : false,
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

  readonly account: AccountBackend = {
    state: async (refresh) => {
      const q = refresh ? "state?refresh=1" : "state";
      const st = await accountFetch<AccountState>(q);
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
      const payload = lang ? { username, password, lang } : { username, password };
      const res = await accountFetch<LoginOutcome>("login", {
        method: "POST",
        body: JSON.stringify(payload),
      });
      if ("requiresEmailVerification" in res) {
        return res;
      }
      this.notifyAccount(res, true);
      return res;
    },
    sendEmailCode: (input: SendEmailCodeInput) =>
      accountFetch<SendEmailCodeResult>("email/send-code", {
        method: "POST",
        body: JSON.stringify(input),
      }),
    verifyLoginEmail: async (input: VerifyLoginEmailInput) => {
      const st = await accountFetch<AccountState>("login/verify", {
        method: "POST",
        body: JSON.stringify(input),
      });
      this.notifyAccount(st, true);
      return st;
    },
    confirmPasswordReset: async (input: ConfirmPasswordResetInput) => {
      await accountFetch<{ ok: boolean }>("password-reset/confirm", {
        method: "POST",
        body: JSON.stringify(input),
      });
    },
    registerPassword: async (input) => {
      const st = await accountFetch<AccountState>("register", {
        method: "POST",
        body: JSON.stringify(input),
      });
      this.notifyAccount(st, true);
      return st;
    },
    completeSetup: async (input) => {
      const st = await accountFetch<AccountState>("setup", {
        method: "POST",
        body: JSON.stringify(input),
      });
      this.notifyAccount(st, true);
      return st;
    },
    startBrowserLogin: async () => {
      const res = await accountFetch<BrowserLoginStart>("browser-login/start", { method: "POST" });
      if (res.loginUrl) {
        window.open(res.loginUrl, "_blank", "noopener,noreferrer");
      }
      if (this.lastAccountState) {
        this.notifyAccount({ ...this.lastAccountState, pendingTicket: true }, false);
      }
      return res;
    },
    pollBrowserLogin: async () => {
      const res = await accountFetch<BrowserLoginPoll>("browser-login/poll", { method: "POST" });
      if (res.state) this.notifyAccount(res.state, true);
      return res;
    },
    cancelBrowserLogin: async () => {
      await accountFetch<void>("browser-login/cancel", { method: "POST" });
      if (this.lastAccountState) {
        this.notifyAccount({ ...this.lastAccountState, pendingTicket: false }, false);
      }
    },
    logout: async () => {
      const st = await accountFetch<AccountState>("logout", { method: "POST" });
      this.notifyAccount(st, true);
      return st;
    },
    openPortal: async () => {
      const st = this.lastAccountState?.resolvedApiUrl ? this.lastAccountState : await this.account.state(false);
      const url = st.resolvedApiUrl;
      if (!url) throw { code: "invalid_server", message: "control-plane API URL unavailable" } satisfies AccountError;
      window.open(`${url.replace(/\/+$/, "")}/`, "_blank", "noopener,noreferrer");
    },
    listDevices: () => accountFetch<CloudDevicesSnapshot>("devices"),
    updateOwned: (id, patch: UpdateDevicePatch) =>
      accountFetch<OwnedDevice>(`devices/owned/${encodeURIComponent(id)}`, {
        method: "PATCH",
        body: JSON.stringify(patch),
      }),
    unbindOwned: (id) => accountFetch<void>(`devices/owned/${encodeURIComponent(id)}`, { method: "DELETE" }),
    upsertSaved: (input: UpsertSavedDeviceInput) =>
      accountFetch<CloudSavedDevice>("devices/saved", {
        method: "POST",
        body: JSON.stringify(input),
      }),
    updateSaved: (id, patch: UpdateDevicePatch) =>
      accountFetch<CloudSavedDevice>(`devices/saved/${encodeURIComponent(id)}`, {
        method: "PATCH",
        body: JSON.stringify(patch),
      }),
    deleteSaved: (id) => accountFetch<void>(`devices/saved/${encodeURIComponent(id)}`, { method: "DELETE" }),
    createGroup: (name, sortOrder) =>
      accountFetch<DeviceGroup>("devices/groups", {
        method: "POST",
        body: JSON.stringify({ name, sortOrder }),
      }),
    updateGroup: (id, name, sortOrder) =>
      accountFetch<DeviceGroup>(`devices/groups/${encodeURIComponent(id)}`, {
        method: "PATCH",
        body: JSON.stringify({ name, sortOrder }),
      }),
    deleteGroup: (id) => accountFetch<void>(`devices/groups/${encodeURIComponent(id)}`, { method: "DELETE" }),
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
    // 在别的程序里复制完切回来：马上同步
    window.addEventListener("focus", () => void this.syncClipboard(false));
  }

  private notifyAccount(state: AccountState, broadcast: boolean) {
    this.lastAccountState = state;
    for (const cb of this.accountListeners) cb(state);
    if (broadcast) this.accountChannel?.postMessage(state);
  }

  override async appInfo(): Promise<AppInfo> {
    // 界面语言由浏览器决定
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

  /** 剪贴板同步的开关在浏览器里 */
  override command(c: Command): Promise<void> {
    if (c.cmd === "clipboardSync") return this.clipboardSync(c.sid, c.enabled);
    if (c.cmd === "disconnect") for (const clip of this.clips) if (clip.sid === c.sid) this.clips.delete(clip);
    return super.command(c);
  }

  // ───────────────────────── 剪贴板 ─────────────────────────

  /** `ask`：没有权限时请求权限（只在用户操作时这样做，浏览器会弹出询问） */
  private async readClipboard(ask: boolean): Promise<string | null> {
    if (!navigator.clipboard?.readText) return null;
    if (!ask) {
      try {
        const p = await navigator.permissions.query({ name: "clipboard-read" as PermissionName });
        if (p.state !== "granted") return null;
      } catch {
        // 不支持查询这个权限（例如 Firefox）：只在用户操作时读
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

  /** 串行写入，只保留最新待执行值；旧调用的失败不能恢复已经被替换的重试。 */
  private flushClipboard(): Promise<void> {
    if (this.clipWriteTask) return this.clipWriteTask;
    const drain = async () => {
      while (this.clipToWrite !== null) {
        const update = this.clipToWrite;
        try {
          await navigator.clipboard.writeText(update.text);
        } catch {
          if (this.clipToWrite === update) break; // 等下次获得焦点再试
          continue; // 已有更新的值，继续写最新的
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

  /** 被控端复制了文本 */
  private remoteClipboard(clip: Clip, text: string) {
    if (!clip.enabled) return;
    clip.synced = text;
    void this.writeClipboard(text);
  }

  /**
   * 本机剪贴板有变化就发给打开了同步的会话。
   *
   * 读到空的时候不发 clipboardCleared：网页版的文件是粘贴时才公告的（见 Session.offerFiles），
   * 浏览器剪贴板里是文件时 readText 也是空的，发了会把刚粘贴的文件撤回。换成文字时 Rust 那边会撤回
   */
  private async syncClipboard(ask: boolean) {
    if (this.clipBusy) return;
    this.clipBusy = true;
    try {
      if (document.hasFocus()) await this.flushClipboard();
      if (this.clipToWrite !== null || this.clipWriteTask !== null) return;
      if (![...this.clips].some((c) => c.enabled && c.sid !== null)) return;
      const revision = this.clipRevision;
      const text = await this.readClipboard(ask);
      // 读取期间收到远端更新：这个读结果属于更早的状态，不能回传。
      if (revision !== this.clipRevision || text === null || text === "" || text.length > MAX_CLIPBOARD) return;
      this.clipSeen = text;
      for (const c of this.clips) {
        if (c.synced === null) {
          c.synced = text;
        } else if (c.sid !== null && c.synced !== text) {
          // 关闭同步的会话也要记下，否则重新打开时会把旧内容发过去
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
      // 用户刚打开同步：这时可以请求读剪贴板的权限。现有内容不发送，只同步之后的变化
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

  // 网页版没有托盘和窗口
  async setLanguage() {}
  onLangChanged() {
    return () => {};
  }
  async setWindowFullscreen() {}
  onWindowFullscreenExit() {
    return () => {};
  }
  // 网页版不保存"我的设备"（不写浏览器的存储）：只在本页面的内存里，刷新后清空
  async loadDevices() {
    return null;
  }
  async saveDevices() {}
}

export function webBackend(): Backend {
  return new WebConsole();
}
