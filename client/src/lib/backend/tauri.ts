import { invoke } from "@tauri-apps/api/core";
import { emit, listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow, Window as TauriWindow } from "@tauri-apps/api/window";
import type {
  AccountBackend,
  AccountState,
  AllSettingsSnapshot,
  Backend,
  BrowserLoginPoll,
  BrowserLoginStart,
  ClientSettingsBackend,
  CloudDevicesSnapshot,
  CloudSavedDevice,
  ConfirmPasswordResetInput,
  CreateTicketInput,
  DeviceGroup,
  DisplaySettings,
  GamepadSettings,
  GpuSettings,
  GpuStatus,
  KeyboardCaptureBackend,
  LockVerifyResult,
  LoginOutcome,
  LogsBackend,
  LogsExportResult,
  LogSourceId,
  LogsSnapshot,
  MainNavTab,
  NativeKeyEvent,
  OwnedDevice,
  PopoutFrames,
  ProxySettingsView,
  ProxyTestResult,
  RemoteOpenRequest,
  RemoteWindowBridge,
  ReplyTicketInput,
  SavedDevice,
  SecuritySettingsView,
  SendEmailCodeInput,
  SendEmailCodeResult,
  ServerAuthInfo,
  ServerConfig,
  ServerSettings,
  TicketAttachmentData,
  TicketDetail,
  TicketListResponse,
  TicketReadResponse,
  TicketReplyResponse,
  TicketSummary,
  TicketUnreadSummary,
  UpdateDevicePatch,
  UpdateStatus,
  Updates,
  UpsertSavedDeviceInput,
  VerifyLoginEmailInput,
  WindowFrame,
} from "../api";
import { ConsoleLink } from "../console";
import type { Lang } from "../i18n";
import type { KeyboardSettings } from "../keyboard-settings";

const IS_WINDOWS =
  typeof navigator !== "undefined" && /Win/.test(navigator.platform || navigator.userAgent);

function unlistenLater(p: Promise<UnlistenFn>): () => void {
  return () => void p.then((f) => f());
}

function windowFrame(): WindowFrame {
  const w = getCurrentWindow();
  return {
    visibilityWindow: async (label) => (label ? TauriWindow.getByLabel(label) : w),
    minimize: () => w.minimize(),
    toggleMaximize: () => w.toggleMaximize(),
    isMaximized: () => w.isMaximized(),
    onResized: (cb) => unlistenLater(w.onResized(() => cb())),
    close: () => w.close(),
    destroy: () => w.destroy(),
    onCloseRequested: (cb) =>
      unlistenLater(
        w.onCloseRequested((e) => {
          if (cb()) return;
          e.preventDefault();
          void w.unminimize().then(() => w.setFocus());
        }),
      ),
  };
}

const popoutFrames: PopoutFrames = {
  app: (label, action) => invoke<void>("popout_app", { label, action }),
  setFullscreen: (label, on) => invoke<void>("popout_set_fullscreen", { label, on }),
  isFullscreen: (label) => invoke<boolean>("popout_fullscreen", { label }),
  setAppMinimized: (label, minimized) => invoke<boolean>("popout_app_minimized", { label, minimized }),
  focus: (label) => invoke<void>("popout_focus", { label }),
  close: (label) => invoke<void>("popout_close", { label }),
};

const keyboardCapture: KeyboardCaptureBackend = {
  set: (active, windowLabel) =>
    invoke<void>("set_keyboard_capture", {
      active,
      ...(windowLabel ? { windowLabel } : {}),
    }),
  onKey: (cb) => unlistenLater(listen<NativeKeyEvent>("native-key", (e) => cb(e.payload))),
};

const updates: Updates = {
  status: () => invoke<UpdateStatus>("update_status"),
  onChanged: (cb) => unlistenLater(listen<UpdateStatus>("update-changed", (e) => cb(e.payload))),
  check: () => invoke<void>("update_check"),
  install: () => invoke<void>("update_install"),
  openPage: () => invoke<void>("update_open_page"),
  setProxy: (proxy) => invoke<boolean>("update_set_proxy", { proxy }),
  setChannel: (channel) => invoke<void>("update_set_channel", { channel }),
  setAutoCheck: (on) => invoke<void>("update_set_auto_check", { on }),
};

const serverSettings: ServerSettings = {
  get: () => invoke<ServerConfig>("server_config"),
  set: (server, fingerprint) => invoke<ServerConfig>("set_server_config", { server, fingerprint }),
};

const clientSettings: ClientSettingsBackend = {
  get: () => invoke<AllSettingsSnapshot>("settings_get"),
  onChanged: (cb) => unlistenLater(listen<AllSettingsSnapshot>("settings-changed", (e) => cb(e.payload))),
  setDisplay: (display) => invoke<DisplaySettings>("settings_set_display", { display }),
  setKeyboard: (keyboard) => invoke<KeyboardSettings>("settings_set_keyboard", { keyboard }),
  setGamepad: (gamepad) => invoke<GamepadSettings>("settings_set_gamepad", { gamepad }),
  setSecurity: (patch) => invoke<SecuritySettingsView>("settings_set_security", { patch }),
  setPrivacyMethod: (change) => invoke<void>("settings_set_privacy_method", { change }),
  setLockPassword: (currentPassword, newPassword) =>
    invoke<SecuritySettingsView>("settings_set_lock_password", { currentPassword, newPassword }),
  verifyLockPassword: (password) => invoke<LockVerifyResult>("settings_verify_lock_password", { password }),
  lockApp: () => invoke<boolean>("settings_lock_app"),
  setProxy: (input) => invoke<ProxySettingsView>("settings_set_proxy", { input }),
  testProxy: (input) => invoke<ProxyTestResult>("settings_test_proxy", { input }),
  hostAction: (action, value) => invoke<AllSettingsSnapshot>("settings_host_action", { action, value }),
};

const gpuSettings: GpuSettings = {
  status: () => invoke<GpuStatus>("gpu_status"),
  setPreference: (preference) => invoke<GpuStatus>("set_gpu_preference", { preference }),
  refresh: () => invoke<GpuStatus>("refresh_gpus"),
  onChange: (cb) => unlistenLater(listen<GpuStatus>("gpu-changed", (e) => cb(e.payload))),
};

const account: AccountBackend = {
  state: (refresh) => invoke<AccountState>("account_state", refresh !== undefined ? { refresh } : {}),
  onChanged: (cb) => unlistenLater(listen<AccountState>("account-changed", (e) => cb(e.payload))),
  serverInfo: () => invoke<ServerAuthInfo>("account_server_info"),
  loginPassword: (username, password, lang) =>
    invoke<LoginOutcome>("account_login_password", { username, password, lang }),
  sendEmailCode: (input: SendEmailCodeInput) =>
    invoke<SendEmailCodeResult>("account_send_email_code", {
      purpose: input.purpose,
      email: input.email,
      challengeToken: input.challengeToken,
      lang: input.lang,
    }),
  verifyLoginEmail: (input: VerifyLoginEmailInput) =>
    invoke<AccountState>("account_verify_login_email", {
      challengeToken: input.challengeToken,
      code: input.code,
      email: input.email,
    }),
  confirmPasswordReset: (input: ConfirmPasswordResetInput) =>
    invoke<void>("account_confirm_password_reset", {
      email: input.email,
      code: input.code,
      newPassword: input.newPassword,
    }),
  registerPassword: (input) =>
    invoke<AccountState>("account_register_password", {
      username: input.username,
      password: input.password,
      displayName: input.displayName,
      inviteCode: input.inviteCode,
      email: input.email,
      emailCode: input.emailCode,
    }),
  completeSetup: (input) =>
    invoke<AccountState>("account_complete_setup", {
      username: input.username,
      password: input.password,
      displayName: input.displayName,
    }),
  startBrowserLogin: () => invoke<BrowserLoginStart>("account_start_browser_login"),
  pollBrowserLogin: () => invoke<BrowserLoginPoll>("account_poll_browser_login"),
  cancelBrowserLogin: () => invoke<void>("account_cancel_browser_login"),
  logout: () => invoke<AccountState>("account_logout"),
  payment: (action) => invoke("account_payment", { action }),
  openPortal: (upgrade = false) => invoke<void>("account_open_portal", { upgrade }),
  listDevices: () => invoke<CloudDevicesSnapshot>("cloud_list_devices"),
  wakeOwned: (id) => invoke<import("../api").WakeResult>("cloud_wake_owned", { id }),
  updateOwned: (id, patch) => invoke<OwnedDevice>("cloud_update_owned", { id, patch }),
  unbindOwned: (id) => invoke<void>("cloud_unbind_owned", { id }),
  upsertSaved: (input: UpsertSavedDeviceInput) => invoke<CloudSavedDevice>("cloud_upsert_saved", { input }),
  updateSaved: (id, patch: UpdateDevicePatch) => invoke<CloudSavedDevice>("cloud_update_saved", { id, patch }),
  deleteSaved: (id) => invoke<void>("cloud_delete_saved", { id }),
  createGroup: (name, sortOrder) => invoke<DeviceGroup>("cloud_create_group", { name, sortOrder }),
  updateGroup: (id, name, sortOrder) => invoke<DeviceGroup>("cloud_update_group", { id, name, sortOrder }),
  deleteGroup: (id) => invoke<void>("cloud_delete_group", { id }),
  listTickets: (query) =>
    invoke<TicketListResponse>("ticket_list", {
      ...(query?.status !== undefined ? { status: query.status } : {}),
      ...(query?.q !== undefined ? { q: query.q } : {}),
      ...(query?.limit !== undefined ? { limit: query.limit } : {}),
      ...(query?.offset !== undefined ? { offset: query.offset } : {}),
    }),
  ticketSummary: () => invoke<TicketUnreadSummary>("ticket_summary"),
  createTicket: (input: CreateTicketInput) => invoke<TicketDetail>("ticket_create", { input }),
  getTicket: (id) => invoke<TicketDetail>("ticket_get", { id }),
  replyTicket: (id, input: ReplyTicketInput) => invoke<TicketReplyResponse>("ticket_reply", { id, input }),
  updateTicketStatus: (id, status) => invoke<TicketSummary>("ticket_update_status", { id, status }),
  markTicketRead: (id) => invoke<TicketReadResponse>("ticket_mark_read", { id }),
  getTicketAttachment: (ticketId, attachmentId) =>
    invoke<TicketAttachmentData>("ticket_get_attachment", { ticketId, attachmentId }),
};

const remoteWindow: RemoteWindowBridge = {
  moved: id => emit("session-moved-" + id),
  async move(request) {
    const moveId = crypto.randomUUID();
    let done!: (ok: boolean) => void;
    const result = new Promise<boolean>(resolve => { done = resolve; });
    const off = await listen("session-moved-" + moveId, () => done(true));
    const timeout = setTimeout(() => done(false), 60000);
    try {
      await invoke("open_session_tool", { request: { ...request, moveId } });
      return await result;
    } finally {
      clearTimeout(timeout);
      off();
    }
  },
  createAppShortcut: (code, hostKey, title) => invoke<void>("create_app_shortcut", { code, hostKey, title }),
  open: (request) => invoke<void>(request.opts?.tool ? "open_session_tool" : "open_remote_session", { request }),
  ready: () => invoke<RemoteOpenRequest[]>("remote_window_ready"),
  onOpen: (cb) => unlistenLater(listen<RemoteOpenRequest>("remote-open-session", (e) => cb(e.payload))),
  mainReady: () => invoke<void>("main_window_ready"),
  onMainVisibility: (cb) => unlistenLater(listen<boolean>("main-visibility", (e) => cb(e.payload))),
  focusMain: (tab) => invoke<void>("focus_main_window", tab !== undefined ? { tab } : {}),
  takeMainTab: () => invoke<MainNavTab | null>("main_window_take_tab"),
  onMainNavigate: (cb) => unlistenLater(listen<MainNavTab>("main-navigate", (e) => cb(e.payload))),
  onDevicesChanged: (cb) => unlistenLater(listen<SavedDevice[]>("devices-changed", (e) => cb(e.payload))),
};

const logs: LogsBackend = {
  read: (source?: LogSourceId, maxBytes?: number) =>
    invoke<LogsSnapshot>("logs_read", {
      ...(source !== undefined ? { source } : {}),
      ...(maxBytes !== undefined ? { maxBytes } : {}),
    }),
  export: (source?: LogSourceId) =>
    invoke<LogsExportResult>("logs_export", {
      ...(source !== undefined ? { source } : {}),
    }),
  clear: () => invoke<LogsSnapshot>("logs_clear"),
  reveal: (target) => invoke<void>("logs_reveal", { target }),
};

class DesktopConsole extends ConsoleLink implements Backend {
  readonly kind = "desktop" as const;
  readonly frame = windowFrame();
  readonly remoteWindow = remoteWindow;
  readonly popouts = popoutFrames;
  readonly keyboardCapture = IS_WINDOWS ? keyboardCapture : undefined;
  readonly updates = updates;
  readonly serverSettings = serverSettings;
  readonly gpuSettings = gpuSettings;
  readonly account = account;
  readonly settings = clientSettings;
  readonly logs = logs;

  constructor() {
    super(() => invoke<string>("console_url"));
  }

  setConsoleSuspended(suspended: boolean) {
    this.setSuspended(suspended);
  }

  localClipboardText() {
    return invoke<string>("clipboard_text");
  }

  loadDevices() {
    return invoke<SavedDevice[]>("devices_load");
  }

  saveDevices(devices: SavedDevice[]) {
    return invoke<void>("devices_save", { devices });
  }

  setLanguage(lang: Lang) {
    return invoke<void>("set_language", { lang });
  }

  onLangChanged(cb: (lang: Lang) => void) {
    return unlistenLater(listen<Lang>("lang-changed", (e) => cb(e.payload)));
  }

  readonly warpPointer = (x: number, y: number) => {
    const dpr = devicePixelRatio || 1;
    return invoke<void>("warp_pointer", { x: Math.round(x * dpr), y: Math.round(y * dpr) });
  };

  setWindowFullscreen(on: boolean) {
    return invoke<void>("set_fullscreen", { on });
  }

  onWindowFullscreenExit(cb: () => void) {
    return unlistenLater(
      getCurrentWindow().onResized(async () => {
        if (!(await invoke<boolean>("window_fullscreen"))) cb();
      }),
    );
  }
}

export function tauriBackend(): Backend {
  return new DesktopConsole();
}
