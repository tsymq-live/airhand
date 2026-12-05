// 桌面版：控制台是 Tauri 窗口，控制端服务在同一个进程里（client/src-tauri）。
//
// 会话和网页版一样走 WebSocket（console.ts）：连的是本程序只监听 127.0.0.1 的服务，地址由 `console_url` 命令给出，
// 带着随机令牌（见 src-tauri/src/console.rs）。窗口、语言、我的设备这些还是 Tauri 的命令和事件。
// 剪贴板由 Rust 同步这台电脑的。
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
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
  DeviceGroup,
  DisplaySettings,
  GpuSettings,
  GpuStatus,
  LockVerifyResult,
  LoginOutcome,
  OwnedDevice,
  PopoutFrames,
  ProxySettingsView,
  ProxyTestResult,
  SavedDevice,
  SecuritySettingsView,
  SendEmailCodeInput,
  SendEmailCodeResult,
  ServerAuthInfo,
  ServerConfig,
  ServerSettings,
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

/** 把异步注册的监听变成同步返回的取消函数 */
function unlistenLater(p: Promise<UnlistenFn>): () => void {
  return () => void p.then((f) => f());
}

function windowFrame(): WindowFrame {
  const w = getCurrentWindow();
  return {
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
          // 例如在任务栏上关闭最小化的窗口：先把窗口拿出来，用户才看得到询问
          void w.unminimize().then(() => w.setFocus());
        }),
      ),
  };
}

/** 弹出窗口（见 lib/popout.ts、src-tauri/src/popout.rs） */
const popoutFrames: PopoutFrames = {
  setFullscreen: (label, on) => invoke<void>("popout_set_fullscreen", { label, on }),
  isFullscreen: (label) => invoke<boolean>("popout_fullscreen", { label }),
  focus: (label) => invoke<void>("popout_focus", { label }),
  close: (label) => invoke<void>("popout_close", { label }),
};

/** 自动更新（见 src-tauri/src/update/）：状态由 Rust 维护，托盘菜单里的操作也会发 update-changed */
const updates: Updates = {
  status: () => invoke<UpdateStatus>("update_status"),
  onChanged: (cb) => unlistenLater(listen<UpdateStatus>("update-changed", (e) => cb(e.payload))),
  check: () => invoke<void>("update_check"),
  install: () => invoke<void>("update_install"),
  openPage: () => invoke<void>("update_open_page"),
  setChannel: (channel) => invoke<void>("update_set_channel", { channel }),
  setAutoCheck: (on) => invoke<void>("update_set_auto_check", { on }),
};

/** 中转服务器的设置（见 src-tauri/src/config.rs 的 set_server）：保存后本机的被控端和控制台用新的设置重新连接 */
const serverSettings: ServerSettings = {
  get: () => invoke<ServerConfig>("server_config"),
  set: (server, fingerprint) => invoke<ServerConfig>("set_server_config", { server, fingerprint }),
};

const clientSettings: ClientSettingsBackend = {
  get: () => invoke<AllSettingsSnapshot>("settings_get"),
  onChanged: (cb) => unlistenLater(listen<AllSettingsSnapshot>("settings-changed", (e) => cb(e.payload))),
  setDisplay: (display) => invoke<DisplaySettings>("settings_set_display", { display }),
  setKeyboard: (keyboard) => invoke<KeyboardSettings>("settings_set_keyboard", { keyboard }),
  setSecurity: (patch) => invoke<SecuritySettingsView>("settings_set_security", { patch }),
  setLockPassword: (currentPassword, newPassword) =>
    invoke<SecuritySettingsView>("settings_set_lock_password", { currentPassword, newPassword }),
  verifyLockPassword: (password) => invoke<LockVerifyResult>("settings_verify_lock_password", { password }),
  setProxy: (input) => invoke<ProxySettingsView>("settings_set_proxy", { input }),
  testProxy: (input) => invoke<ProxyTestResult>("settings_test_proxy", { input }),
  hostAction: (action, value) => invoke<AllSettingsSnapshot>("settings_host_action", { action, value }),
};

/** 编码显卡选择（见 src-tauri/src/host/gpu.rs）：状态由 Rust 维护，托盘菜单的操作也会发 gpu-changed */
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
  openPortal: () => invoke<void>("account_open_portal"),
  bindHost: (alias) => invoke<OwnedDevice>("host_bind_account", alias !== undefined ? { alias } : {}),
  unbindHost: () => invoke<AccountState>("host_unbind_account"),
  listDevices: () => invoke<CloudDevicesSnapshot>("cloud_list_devices"),
  updateOwned: (id, patch) => invoke<OwnedDevice>("cloud_update_owned", { id, patch }),
  unbindOwned: (id) => invoke<void>("cloud_unbind_owned", { id }),
  upsertSaved: (input: UpsertSavedDeviceInput) => invoke<CloudSavedDevice>("cloud_upsert_saved", { input }),
  updateSaved: (id, patch: UpdateDevicePatch) => invoke<CloudSavedDevice>("cloud_update_saved", { id, patch }),
  deleteSaved: (id) => invoke<void>("cloud_delete_saved", { id }),
  createGroup: (name, sortOrder) => invoke<DeviceGroup>("cloud_create_group", { name, sortOrder }),
  updateGroup: (id, name, sortOrder) => invoke<DeviceGroup>("cloud_update_group", { id, name, sortOrder }),
  deleteGroup: (id) => invoke<void>("cloud_delete_group", { id }),
};

class DesktopConsole extends ConsoleLink implements Backend {
  readonly kind = "desktop" as const;
  readonly frame = windowFrame();
  readonly popouts = popoutFrames;
  readonly updates = updates;
  readonly serverSettings = serverSettings;
  readonly gpuSettings = gpuSettings;
  readonly account = account;
  readonly settings = clientSettings;

  constructor() {
    super(() => invoke<string>("console_url"));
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

  // 换成物理像素交给 Rust：各系统怎么移、移不了时报错，见 src-tauri/src/pointer.rs
  readonly warpPointer = (x: number, y: number) => {
    const dpr = devicePixelRatio || 1;
    return invoke<void>("warp_pointer", { x: Math.round(x * dpr), y: Math.round(y * dpr) });
  };

  // 不直接用 setFullscreen：无边框窗口全屏时还要停用拖动边缘改大小（见 src-tauri/src/fullscreen.rs）
  setWindowFullscreen(on: boolean) {
    return invoke<void>("set_fullscreen", { on });
  }

  // 不用 isFullscreen：macOS 上的全屏是自己把窗口铺满屏幕（见 src-tauri/src/fullscreen.rs），它不知道，进全屏时窗口一变大就会被当成退出了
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
