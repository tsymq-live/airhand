import { isTauri } from "@tauri-apps/api/core";
import { tauriBackend } from "./backend/tauri";
import { webBackend } from "./backend/web";
import type { DecoderProfiles } from "./codec";
import type { MediaView, ViewOutput } from "./console";
import type { DevicePrefs } from "./device-prefs";
import type { EnhanceLevel } from "./enhance";
import type { LocalFiles } from "./files";
import type { GamepadSettings } from "./gamepad";
import type { GpuInfo, GpuPreference, GpuStatus } from "./gpu";
import type { Lang } from "./i18n";
import type { KeyboardSettings } from "./keyboard-settings";
import type { ScrollStyle } from "./scroll-style";
import type { VisibilityWindow } from "./visibility";

export type { GamepadSettings, GpuInfo, GpuPreference, GpuStatus };
export type Codec = "h264" | "h265" | "av1" | "av1High" | "riv";

export interface QualitySettings {
  fps: number;
  bitrateKbps: number;
  maxShort: number;
  adaptive: boolean;
  codec: Codec;
  drawCursor?: boolean;
  /** 仅本次视频订阅；旧被控端忽略，按同一条设置里的低帧率和低码率发送。 */
  videoPaused?: boolean;
  rivVideoMask?: number;
}

export type MouseMode = "auto" | "desktop" | "game";
export const MOUSE_MODES: MouseMode[] = ["auto", "desktop", "game"];

export interface DisplayInfo {
  index: number;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  primary: boolean;
}

export interface AppWindow {
  id: number;
  title: string;
  width: number;
  height: number;
  /** 只有选中后的新被控端报告，坐标相对窗口左上角，不含桌面位置。 */
  frame?: {
    resizable: boolean;
    maximized: boolean;
    captionHeight: number;
    drag: [number, number][];
  };
}

export type ApplicationState = "choose" | "closed" | "locked" | "active" | "inactive" | "minimized" | "failed";

export interface StreamView {
  display: number;
  maxShort: number;
}

export type ServerState =
  | { state: "connecting" }
  | { state: "connected" }
  | { state: "disconnected"; reason: Problem };

export type Problem =
  | { kind: "serverUnreachable"; detail: string }
  | { kind: "certMismatch" }
  | { kind: "incompatible"; server: number; client: number }
  | { kind: "serverLost"; detail: string }
  | { kind: "notConnected" }
  | { kind: "invalidCode" }
  | { kind: "codeNotFound" }
  | { kind: "rateLimited" }
  | { kind: "hostBusy" }
  | { kind: "serverTimeout" }
  | { kind: "hostOffline" }
  | { kind: "guestRelayDisabled" }
  | { kind: "remoteControlDisabled" }
  | { kind: "doNotDisturb" }
  | { kind: "sessionLimitReached" }
  | { kind: "hostKeyChanged" }
  | { kind: "pairingRequired" }
  | { kind: "pairingFailed" }
  | { kind: "pairingUnavailable" }
  | { kind: "peerIncompatible"; peer: number; ours: number }
  | { kind: "terminalUnavailable" }
  | { kind: "applicationUnavailable" }
  | { kind: "hostEnded" }
  | { kind: "hostUnresponsive" }
  | { kind: "kicked" }
  | { kind: "codeChanged" }
  | { kind: "sessionEnded" }
  | { kind: "noSession" }
  | { kind: "noClipboardText" }
  | { kind: "failed"; detail: string }
  | { kind: "consoleLost" }
  | { kind: "clipboardBlocked" };

export type RemoteNotice =
  | { kind: "noDisplays" }
  | { kind: "wayland" }
  | { kind: "captureFailed"; detail: string }
  | { kind: "captureRecovered" }
  | { kind: "audioFailed"; detail: string }
  | { kind: "audioRecovered" }
  | { kind: "missingPermissions"; screen: boolean; input: boolean }
  | { kind: "awdl"; active: boolean }
  | { kind: "windowsToGo" };

export interface AppInfo {
  version: string;
  server: string;
  pinned: boolean;
  hostname: string;
  lang: Lang;
  configPath?: string | null;
  nativeDecoders?: Codec[];
}

export interface ServerConfig {
  server: string;
  fingerprint: string;
  remembered: string | null;
  defaultServer: string;
  defaultFingerprint: string;
}

export interface ServerSettings {
  get(): Promise<ServerConfig>;
  set(server: string, fingerprint: string): Promise<ServerConfig>;
}

export type UpdateChannel = "stable" | "prerelease";

export interface UpdateRelease {
  version: string;
  prerelease: boolean;
  page: string;
}

export type UpdateProblem =
  | { kind: "network"; detail: string }
  | { kind: "corrupted" }
  | { kind: "declined" }
  | { kind: "noPermission" }
  | { kind: "install"; detail: string };

export type UpdateStatus = {
  enabled: boolean;
  current: string;
  channel: UpdateChannel;
  autoCheck: boolean;
  proxy?: string | null;
  canInstall: boolean;
} & (
  | { state: "idle" | "checking" | "upToDate" }
  | { state: "available"; release: UpdateRelease }
  | { state: "downloading"; release: UpdateRelease; received: number; total: number }
  | { state: "installing"; release: UpdateRelease }
  | { state: "failed"; problem: UpdateProblem; release: UpdateRelease | null }
);

export interface Updates {
  status(): Promise<UpdateStatus>;
  onChanged(cb: (s: UpdateStatus) => void): () => void;
  check(): Promise<void>;
  install(): Promise<void>;
  openPage(): Promise<void>;
  setProxy(proxy: string): Promise<boolean>;
  setChannel(channel: UpdateChannel): Promise<void>;
  setAutoCheck(on: boolean): Promise<void>;
}

export interface SavedDevice {
  code: string;
  alias: string | null;
  name: string;
  os: string;
  resume: ResumeToken | null;
  lastUsed: number;
  quality: QualitySettings | null;
  mouse?: MouseMode | null;
  swapCtrlCommand?: boolean;
  hostKey: string | null;
  prefs?: DevicePrefs | null;
  unlockPin?: string | null;
}

export type ResumeToken = number[];

export interface SessionInfo {
  sid: number;
  code: string;
  hostName: string;
  hostOs: string;
  resume: ResumeToken;
  hostKey: string;
  safety: string;
  guestThrottled?: boolean;
}

export interface ConnectOptions {
  filePanel?: boolean;
  resume: ResumeToken | null;
  hostKey: string | null;
  pairing: string | null;
  settings: QualitySettings;
  audio: boolean;
  view?: StreamView[];
  privacy?: boolean;
  terminal?: boolean;
  application?: boolean;
  /** 仅观看：从握手开始就不接受任何远程操作。 */
  viewOnly?: boolean;
  virtualDisplay?: VirtualDisplayConfig;
  nativeDecode?: Codec[];
}

export interface VirtualDisplayConfig {
  position?: number;
  scale?: number;
  on: boolean;
  width?: number;
  height?: number;
}

export interface TermSize {
  cols: number;
  rows: number;
}

export type TermError = "unavailable" | "noUser" | "tooMany" | "expired" | "spawnFailed";

export interface FileEntry {
  path: string[];
  kind: "file" | "dir" | "link";
  size: number;
  mtime: number | null;
  target?: string;
}

export type FileError =
  | "notFound"
  | "denied"
  | "changed"
  | "io"
  | "tooLarge"
  | "expired"
  | "invalid"
  | "busy"
  | "tooMany"
  | "closed";

export type Platform = "windows" | "mac" | "linux" | "android" | "ios";

export type MicState =
  | "unsupported"
  | "ready"
  | "busy"
  | "failed"
  | "preparing"
  | "noDriver";

export type PrivacyState = "unavailable" | "notAllowed" | "off" | "starting" | "on" | "failed" | "screenOnly";

export type VirtualDisplayState = "unavailable" | "off" | "starting" | "on" | "failed";

export type UnlockState = "unlocked" | "notLocked" | "failed" | "blocked" | "unsupported";

export type GamepadSupport = "unsupported" | "noDriver" | "noPermission" | "ready" | "failed";

export type SystemAction =
  | "back"
  | "home"
  | "recents"
  | "notifications"
  | "quickSettings"
  | "screenshot"
  | "lockScreen"
  | "powerMenu"
  | "volumeUp"
  | "volumeDown";

/** 一笔是一条完整的折线。坐标相对单块显示器，两个轴分别为 0..65535。 */
export type Annotation =
  | { type: "stroke"; display: number; color: number; width: number; points: [number, number][] }
  | { type: "undo" | "clear" };

export type CameraState = "unsupported" | "available" | "ready" | "streaming" | "busy" | "noDriver" | "noPermission" | "failed";
export type SessionEvent =
  | { type: "camera"; generation: number; state: CameraState }
  | { type: "annotation"; generation: number }
  | {
      type: "hello";
      hostname: string;
      os: string;
      version: string;
      displays: DisplayInfo[];
      current: number;
      shown: number[];
      maxStreams: number;
      codecs: Codec[];
      platform: Platform;
      touch: boolean;
      actions: SystemAction[];
    }
  | { type: "displays"; displays: DisplayInfo[]; current: number; shown: number[] }
  | { type: "applications"; state: ApplicationState; windows: AppWindow[]; firstSeq: number }
  | {
      type: "stats";
      route?: RouteStats | null;
      fps: number;
      kbps: number;
      rttMs: number | null;
      jitterMs: number | null;
      stallPct: number;
      width: number;
      height: number;
      frames: number;
      /** 被控端当前是否选用直连传输画面和声音，静止画面也会更新 */
      direct: boolean;
    }
  | { type: "encoder"; stream: number; codec: Codec; name: string; hardware: boolean; width: number; height: number }
  | { type: "notice"; notice: RemoteNotice }
  | { type: "clipboard"; text: string }
  | { type: "hostMute"; on: boolean; failed: boolean }
  | { type: "mic"; state: MicState; detail: string | null }
  | { type: "privacy"; state: PrivacyState; detail: string | null }
  | { type: "virtualDisplay"; state: VirtualDisplayState; display: number | null; width: number; height: number; detail: string | null }
  | { type: "unlock"; state: UnlockState; detail?: string | null }
  | { type: "gamepad"; state: GamepadSupport; detail: string | null }
  | { type: "rumble"; pad: number; large: number; small: number }
  | { type: "clipboardFiles"; clip: number; items: FileEntry[] }
  | { type: "fileError"; name: string; error: FileError }
  | { type: "terminalOpened"; term: number; token: string; offset: number; resumed: boolean }
  | { type: "terminalOutput"; term: number; data: string; bytes: number }
  | { type: "terminalExited"; term: number; code: number | null }
  | { type: "terminalFailed"; term: number; error: TermError; detail: string | null }
  | { type: "nativeDecodeFailed"; codec: Codec; reason: string }
  | { type: "closed"; reason: Problem; retry: boolean };

export type MouseButton = "left" | "right" | "middle" | "back" | "forward";

export type TouchPhase = "down" | "move" | "up" | "cancel";

export type InputEvent =
  | { type: "mouseMove"; x: number; y: number; stream?: number }
  | { type: "mouseDelta"; dx: number; dy: number }
  | { type: "mouseButton"; button: MouseButton; down: boolean }
  | { type: "wheel"; dx: number; dy: number }
  /** capsLock：控制端在按键时读到的锁定状态，省略时只转发物理键 */
  | { type: "key"; code: string; down: boolean; capsLock?: boolean }
  | { type: "text"; text: string }
  | { type: "touch"; id: number; phase: TouchPhase; x: number; y: number }
  | { type: "system"; action: SystemAction }
  | { type: "releaseAll" }
  | {
      type: "gamepad";
      pad: number;
      buttons?: number;
      leftTrigger?: number;
      rightTrigger?: number;
      leftX?: number;
      leftY?: number;
      rightX?: number;
      rightY?: number;
    }
  | { type: "gamepadRemoved"; pad: number };

export interface FrontendTelemetry {
  frontendKind?: "desktop" | "web";
  decodeMs?: number;
  decodeMaxMs?: number;
  decodeQueueSize?: number;
  renderMs?: number;
  enhanceLevel?: string;
  wsRttMs?: number | null;
  avSyncEnabled?: boolean;
  avSyncVideoDelayMs?: number;
  avSyncExtraAudioMs?: number;
  avSyncSkewMs?: number | null;
  audioEnabled?: boolean;
  audioBufferedMs?: number;
  audioTargetMs?: number;
  audioUnderruns?: number;
  audioSkips?: number;
  decoderCodec?: string | null;
  hevcStatus?: string | null;
}

export type Command =
  | { cmd: "camera"; sid: number; generation: number }
  | { cmd: "annotate"; sid: number; generation: number; action: Annotation }
  | { cmd: "input"; sid: number; events: InputEvent[] }
  | { cmd: "settings"; sid: number; settings: QualitySettings }
  | { cmd: "keyframe"; sid: number; stream?: number }
  | { cmd: "display"; sid: number; index: number }
  | { cmd: "application"; sid: number; window: number | null; size?: [number, number] }
  | { cmd: "view"; sid: number; streams: StreamView[] }
  | { cmd: "audio"; sid: number; enabled: boolean }
  | { cmd: "hostMute"; sid: number; on: boolean }
  | { cmd: "mic"; sid: number; enabled: boolean }
  | { cmd: "privacy"; sid: number; on: boolean }
  | { cmd: "virtualDisplay"; position?: number; scale?: number; sid: number; on: boolean; width?: number; height?: number }
  | { cmd: "unlockPin"; sid: number; pin: string }
  | { cmd: "clipboard"; sid: number; text: string }
  | { cmd: "clipboardSync"; sid: number; enabled: boolean }
  | { cmd: "clipboardCleared"; sid: number }
  | { cmd: "ack"; sid: number; seq: number; stream?: number }
  | { cmd: "disconnect"; sid: number }
  | { cmd: "terminalOpen"; sid: number; term: number; size: TermSize; resume?: { token: string; offset: number } }
  | { cmd: "terminalInput"; sid: number; term: number; data: string }
  | { cmd: "terminalResize"; sid: number; term: number; size: TermSize }
  | { cmd: "terminalAck"; sid: number; term: number; offset: number }
  | { cmd: "terminalClose"; sid: number; term: number }
  | { cmd: "nativeDecode"; sid: number; codecs: Codec[] }
  | { cmd: "reprobe"; sid: number }
  | { cmd: "telemetry"; sid: number; telemetry: FrontendTelemetry }
  | { cmd: "portMappingAdd"; sid: number; rule: PortMappingRule }
  | { cmd: "portMappingRemove"; sid: number; id: string }
  | { cmd: "portMappingClear"; sid: number };

export interface PortMappingRule {
  id: string;
  name: string;
  localPort: number;
  targetAddress: string;
  targetPort: number;
  protocol: "tcp" | "udp";
}

export type AppWindowAction =
  | { type: "drag" | "minimize" }
  | { type: "fit"; size: [number, number]; maximized: boolean };

export interface PopoutFrames {
  app(label: string, action: AppWindowAction): Promise<void>;
  setAppMinimized?(label: string, minimized: boolean): Promise<boolean>;
  setFullscreen(label: string, on: boolean): Promise<void>;
  isFullscreen(label: string): Promise<boolean>;
  focus(label: string): Promise<void>;
  close(label: string): Promise<void>;
}

export interface NativeKeyEvent {
  code: string;
  down: boolean;
  repeat: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

export interface KeyboardCaptureBackend {
  set(active: boolean, windowLabel?: string | null): Promise<void>;
  onKey(cb: (ev: NativeKeyEvent) => void): () => void;
}

export type DiskOp =
  | {op:"list"|"mkdir";path:string[]}
  | {op:"prepare"|"remove";path:string[];expected:FileEntry}
  | {op:"receive";path:string[];entry:FileEntry;clip:number}
  | {op:"pause";clip:number;paused:boolean}
  | {op:"status"|"cancel"|"release";clip:number};
export interface DiskReply {entries:FileEntry[];clip:number;bytes:number;finished:boolean;error:FileError|null}

export interface Backend {
  disk(sid:number,remote:boolean,action:DiskOp):Promise<DiskReply>;
  forwardClipboard(source:number,sid:number,clip:number):Promise<void>;
  prepareForward(sid:number,source:number,clip:number,entry:FileEntry):Promise<number>;
  preparePicked(sid:number,files:LocalFiles):Promise<number>;
  readonly kind: "desktop" | "web";
  appInfo(): Promise<AppInfo>;
  serverStatus(): Promise<ServerState>;
  onServerStatus(cb: (s: ServerState) => void): () => void;
  setConsoleSuspended?(suspended: boolean): void;
  setDecoderProfiles?(profiles: DecoderProfiles): void;
  view(canvas: HTMLCanvasElement, out: ViewOutput): MediaView;
  connect(
    code: string,
    opts: ConnectOptions,
    view: MediaView | null,
    onEvent: (ev: SessionEvent) => void,
    clipboard: boolean,
  ): Promise<SessionInfo>;
  onHostOnline(cb: (code: number) => void): () => void;
  command(c: Command): Promise<void>;
  localClipboardText(): Promise<string>;
  setLanguage(lang: Lang): Promise<void>;
  onLangChanged(cb: (lang: Lang) => void): () => void;
  setWindowFullscreen(on: boolean): Promise<void>;
  onWindowFullscreenExit(cb: () => void): () => void;
  readonly warpPointer?: (x: number, y: number) => Promise<void>;
  readonly popouts?: PopoutFrames;
  readonly keyboardCapture?: KeyboardCaptureBackend;
  loadDevices(): Promise<SavedDevice[] | null>;
  saveDevices(devices: SavedDevice[]): Promise<void>;
  offerFiles(sid: number, files: LocalFiles): Promise<void>;
  remoteList(sid: number, clip: number, path: string[], recursive: boolean): Promise<FileEntry[]>;
  remoteRead(
    sid: number,
    clip: number,
    file: number,
    path: string[],
    size: number,
    mtime: number | null,
    offset: number,
    len: number,
  ): Promise<Uint8Array>;
  remoteClose(sid: number, file: number): void;
  readonly frame: WindowFrame | null;
  readonly remoteWindow?: RemoteWindowBridge;
  readonly updates?: Updates;
  readonly serverSettings?: ServerSettings;
  readonly gpuSettings?: GpuSettings;
  readonly account?: AccountBackend;
  readonly settings?: ClientSettingsBackend;
  readonly logs?: LogsBackend;
  onDeviceStatus(cb: (u: DeviceStatusUpdate) => void): () => void;
  onServerMeta(cb: (m: ServerMeta) => void): () => void;
}

export type LogSourceId = "all" | "app" | "host" | "service";

export interface LogSourceSummary {
  id: string;
  path: string;
  bytes: number;
  maxBytes: number;
  exists: boolean;
}

export interface LogsSnapshot {
  source: string;
  sources: LogSourceSummary[];
  totalBytes: number;
  maxBytes: number;
  content: string;
  truncated: boolean;
  returnedBytes: number;
  logDir: string;
}

export interface LogsExportResult {
  path: string;
  fileName: string;
  bytes: number;
}

export interface LogsBackend {
  read(source?: LogSourceId, maxBytes?: number): Promise<LogsSnapshot>;
  export(source?: LogSourceId): Promise<LogsExportResult>;
  clear(): Promise<LogsSnapshot>;
  reveal(target: "logDir" | "lastExport"): Promise<void>;
}

export interface DisplaySettings {
  enhance: EnhanceLevel;
  localCursor: boolean;
  systemCursor: boolean;
  softwareCursor: boolean;
  playRemoteSound: boolean;
  scrollStyle: ScrollStyle;
}

export type PairingRefresh = "never" | "afterSession" | "hourly" | "daily" | "weekly";

export interface SecuritySettingsView {
  allowRemoteControl: boolean;
  pairingRefresh: PairingRefresh;
  disableUsbInput?: boolean;
  forceViewOnly?: boolean;
  rememberWayland?: boolean;
  nativeWlr?: boolean;
  hostRoute?: "auto" | "preferDirect" | "relayOnly";
  allowClipboardSync: boolean;
  dndEnabled: boolean;
  dndStart: string;
  dndEnd: string;
  dndActive: boolean;
  appLockEnabled: boolean;
  autoLockMinutes: number;
  appLockOnOpen: boolean;
  hasLockPassword: boolean;
  lockOnEnd: boolean;
  remoteTerminal: boolean;
  privacyMode: boolean;
  privacyOnStart: boolean;
  pairingUpdatedAt: number;
}

export interface SecuritySettingsPatch {
  allowRemoteControl: boolean;
  pairingRefresh: PairingRefresh;
  disableUsbInput?: boolean;
  forceViewOnly?: boolean;
  rememberWayland?: boolean;
  nativeWlr?: boolean;
  hostRoute?: "auto" | "preferDirect" | "relayOnly";
  allowClipboardSync: boolean;
  dndEnabled: boolean;
  dndStart: string;
  dndEnd: string;
  appLockEnabled: boolean;
  autoLockMinutes: number;
  appLockOnOpen: boolean;
  lockOnEnd: boolean;
  remoteTerminal: boolean;
  privacyMode: boolean;
  privacyOnStart: boolean;
}

export interface LockVerifyResult {
  ok: boolean;
  retryAfterSecs: number;
}

export type ProxyMode = "none" | "system" | "http" | "https" | "socks5";

export interface ProxySettingsView {
  mode: ProxyMode;
  host: string;
  port: number;
  username: string;
  hasPassword: boolean;
  noProxy: string;
  smartTunRouting: boolean;
  physicalOnly?: boolean;
}

export interface ProxySettingsInput {
  mode: ProxyMode;
  host: string;
  port: number;
  username: string;
  password?: string | null;
  noProxy: string;
  smartTunRouting: boolean;
  physicalOnly?: boolean;
}

export interface ProxyTestResult {
  ok: boolean;
  rttMs: number | null;
  udpSupported: boolean | null;
  message: string;
}

export type DriverInstallState =
  | "installed"
  | "external"
  | "builtIn"
  | "notInstalled"
  | "unsupported"
  | "unknown";

export type DriverRunState =
  | "running"
  | "standby"
  | "stopped"
  | "error"
  | "unavailable";

export interface DriverStatus {
  name: string;
  installState: DriverInstallState;
  runState: DriverRunState;
  version?: string | null;
  detail?: string | null;
  errorCode?: string | null;
  error?: string | null;
  needsReboot: boolean;
  activeCount: number;
}

export interface DriversStatus {
  virtualDisplay: DriverStatus;
  usbip: DriverStatus;
}

export interface HostControllerView {
  id: number;
  name: string;
  ip: string;
  safety: string | null;
  terminal: boolean;
  application?: boolean;
  viewOnly: boolean;
}

export interface HostPermissionsView {
  screen: boolean;
  input: boolean;
}

export interface PrivacySettings {
  saver: boolean;
  saverUsb?: boolean | null;
  image: boolean;
  revision: number;
  failed: boolean;
  vddUsable?: boolean;
}

export type PrivacySettingsChange = { saver: boolean } | { saverUsb: boolean } | { image: string | null };

export interface HostRuntimeView {
  code: number | null;
  hostKey?: string | null;
  pairing: string | null;
  pairingLocked: boolean;
  paired: number;
  activeControllers: number;
  controllers?: HostControllerView[];
  serviceMode: boolean;
  serviceConnected?: boolean | null;
  serviceRunning?: boolean | null;
  serviceElsewhere?: boolean | null;
  server?: ServerState | null;
  autostart: boolean | null;
  preventSleep: boolean | null;
  pauseAwdl: boolean | null;
  supportsPrivacyMode: boolean;
  privacySettings?: PrivacySettings | null;
  permissions?: HostPermissionsView | null;
  windowsToGo?: boolean;
  canUninstall?: boolean;
  drivers?: DriversStatus | null;
}

export interface AllSettingsSnapshot {
  display: DisplaySettings;
  keyboard: KeyboardSettings;
  gamepad: GamepadSettings;
  security: SecuritySettingsView;
  proxy: ProxySettingsView;
  host: HostRuntimeView;
}

export type HostSettingsAction =
  | "kickAll"
  | "newCode"
  | "newPairingCode"
  | "forgetPaired"
  | "startService"
  | "setAutostart"
  | "refreshAutostart"
  | "setPreventSleep"
  | "setPauseAwdl"
  | "repairAwdl"
  | "refreshDrivers"
  | "installUsbip"
  | "openPermissionScreen"
  | "openPermissionInput"
  | "uninstall";

export interface ClientSettingsBackend {
  get(): Promise<AllSettingsSnapshot>;
  onChanged(cb: (s: AllSettingsSnapshot) => void): () => void;
  setDisplay(display: DisplaySettings): Promise<DisplaySettings>;
  setKeyboard(keyboard: KeyboardSettings): Promise<KeyboardSettings>;
  setGamepad(gamepad: GamepadSettings): Promise<GamepadSettings>;
  setSecurity?(patch: SecuritySettingsPatch): Promise<SecuritySettingsView>;
  setPrivacyMethod?(change: PrivacySettingsChange): Promise<void>;
  setLockPassword(currentPassword: string | null, newPassword: string | null): Promise<SecuritySettingsView>;
  verifyLockPassword(password: string): Promise<LockVerifyResult>;
  lockApp?(): Promise<boolean>;
  setProxy?(input: ProxySettingsInput): Promise<ProxySettingsView>;
  testProxy?(input: ProxySettingsInput): Promise<ProxyTestResult>;
  hostAction?(action: HostSettingsAction, value?: boolean): Promise<AllSettingsSnapshot>;
}

export interface GpuSettings {
  status(): Promise<GpuStatus>;
  setPreference(preference: GpuPreference): Promise<GpuStatus>;
  refresh(): Promise<GpuStatus>;
  onChange(cb: (status: GpuStatus) => void): () => void;
}

export interface DeviceStatusUpdate {
  deviceId: string;
  code: number;
  online: boolean;
  name: string;
  os: string;
}

export interface ServerMeta {
  apiUrl: string | null;
  account: { userId: string; username: string } | null;
}

export interface AccountUser {
  id: string;
  username: string;
  displayName: string;
  email: string;
  emailVerified?: boolean;
  role: string;
}

export interface BoundAccount {
  deviceId: string;
  userId: string;
  username: string;
}

export interface AccountSubscription {
  planId: string;
  planName: string;
  planBadge: string;
  status: string;
  expiresAt: number | null;
  adminExempt: boolean;
  maxOwnedDevices: number | null;
  boundDevices: number;
  maxRelayKbps: number | null;
  fileLimitBytes: number | null;
  maxConcurrentSessions: number | null;
  activeSessions: number;
}

export interface AccountState {
  server: string;
  apiUrl: string | null;
  resolvedApiUrl: string | null;
  signedIn: boolean;
  user: AccountUser | null;
  hostBound: BoundAccount | null;
  pendingTicket: boolean;
  subscription?: AccountSubscription | null;
}

export interface OAuthProviders {
  google: boolean;
  github: boolean;
  wechat: boolean;
}

export interface EmailAuthStatus {
  configured: boolean;
  verifyOnRegister: boolean;
  verifyOnLogin: boolean;
  passwordResetEnabled: boolean;
}

export interface ServerAuthInfo {
  needsSetup: boolean;
  registrationMode: string;
  guestRelayKbps: number;
  publicApiUrl: string | null;
  oauth: OAuthProviders;
  email?: EmailAuthStatus;
}

export interface LoginChallenge {
  requiresEmailVerification: true;
  challengeToken: string;
  maskedEmail: string;
  needsEmailBinding: boolean;
  expiresInSecs: number;
  cooldownSecs: number;
}

export type LoginOutcome = AccountState | LoginChallenge;

export function isLoginChallenge(outcome: LoginOutcome): outcome is LoginChallenge {
  return "requiresEmailVerification" in outcome && outcome.requiresEmailVerification === true;
}

export interface SendEmailCodeInput {
  purpose: "register" | "login" | "reset_password";
  email?: string;
  challengeToken?: string;
  lang?: string;
}

export interface SendEmailCodeResult {
  ok: boolean;
  expiresInSecs: number;
  cooldownSecs: number;
}

export interface VerifyLoginEmailInput {
  challengeToken: string;
  code: string;
  email?: string;
}

export interface ConfirmPasswordResetInput {
  email: string;
  code: string;
  newPassword: string;
}

export interface BrowserLoginStart {
  ticketId: string;
  expiresInSecs: number;
  loginUrl?: string;
}

export interface BrowserLoginPoll {
  status: string;
  state: AccountState | null;
}

export type WakeResult = { status: "sent" | "online" | "noRelay" | "busy" | "failed" | "unsupported" | "timeout" };

export interface OwnedDevice {
  wakeStatus?: "ready" | "online" | "noRelay" | "unsupported";
  id: string;
  userId: string;
  ownerUsername: string;
  groupId: string | null;
  code: number;
  hostname: string;
  os: string;
  alias: string;
  hostKey: string;
  prefs: unknown;
  createdAt: number;
  lastSeenAt: number;
  online: boolean;
  activeSessions: number;
  liveName: string | null;
  liveOs: string | null;
}

export interface CloudSavedDevice {
  id: string;
  groupId: string | null;
  code: number;
  alias: string;
  hostName: string;
  hostOs: string;
  hostKey: string;
  resumeToken: number[] | null;
  prefs: unknown;
  createdAt: number;
  updatedAt: number;
}

export interface DeviceGroup {
  id: string;
  name: string;
  sortOrder: number;
  createdAt: number;
}

export interface CloudDevicesSnapshot {
  ownedDevices: OwnedDevice[];
  savedDevices: CloudSavedDevice[];
  groups: DeviceGroup[];
}

export interface UpdateDevicePatch {
  alias?: string;
  groupId?: string | null;
  prefs?: unknown;
}

export interface UpsertSavedDeviceInput {
  groupId?: string;
  code: number;
  alias: string;
  hostName: string;
  hostOs: string;
  hostKey: string;
  resumeToken?: number[];
  prefs?: unknown;
}

export interface AccountError {
  code: string;
  message: string;
}

export interface RegisterPasswordInput {
  username: string;
  password: string;
  displayName?: string;
  inviteCode?: string;
  email?: string;
  emailCode?: string;
}

export interface SetupAccountInput {
  username: string;
  password: string;
  displayName?: string;
}

export type TicketCategory = "connection" | "display_input" | "account_billing" | "feature" | "other";
export type TicketStatus = "open" | "in_progress" | "waiting_user" | "resolved" | "closed";
export type TicketPriority = "low" | "normal" | "high" | "urgent";

export interface TicketAttachmentInput {
  filename?: string;
  mimeType?: string;
  dataBase64: string;
}

export interface TicketAttachmentView {
  id: string;
  filename: string;
  mimeType: string;
  sizeBytes: number;
  createdAt: number;
}

export interface TicketAttachmentData {
  mimeType: string;
  dataUrl: string;
}

export interface TicketMessageView {
  id: string;
  ticketId: string;
  senderId?: string | null;
  senderRole: "user" | "admin" | string;
  senderName: string;
  body: string;
  isInternal: boolean;
  createdAt: number;
  attachments: TicketAttachmentView[];
}

export interface TicketSummary {
  id: string;
  ticketNo: number;
  category: TicketCategory | string;
  status: TicketStatus | string;
  priority: TicketPriority | string;
  subject: string;
  clientPlatform: string;
  clientVersion: string;
  clientOs: string;
  hasDiagnostics: boolean;
  lastMessageAt: number;
  lastMessagePreview: string;
  lastReplyBy: string;
  userUnread: number;
  closedAt: number | null;
  createdAt: number;
  updatedAt: number;
}

export interface TicketDetail extends TicketSummary {
  diagnosticsJson: string;
  diagnosticsLog: string;
  messages: TicketMessageView[];
}

export interface TicketListResponse {
  tickets: TicketSummary[];
  total: number;
  unreadCount: number;
  openCount: number;
}

export interface TicketUnreadSummary {
  unreadCount: number;
  openCount: number;
}

export interface CreateTicketInput {
  category: TicketCategory | string;
  subject: string;
  body: string;
  clientPlatform?: string;
  clientVersion?: string;
  clientOs?: string;
  diagnosticsJson?: string;
  diagnosticsLog?: string;
  attachments?: TicketAttachmentInput[];
  lang?: string;
}

export interface ReplyTicketInput {
  body: string;
  attachments?: TicketAttachmentInput[];
  lang?: string;
}

export interface TicketReplyResponse {
  ticket: TicketSummary;
  message: TicketMessageView;
}

export interface TicketReadResponse {
  ok: boolean;
  unreadCount: number;
}

export type PaymentAction =
  | { action: "plans" }
  | { action: "checkout"; planId: string }
  | { action: "status" | "cancel"; orderNo: string };

export interface PaymentPlan {
  id: string;
  name: string;
  description: string;
  badge: string;
  currency: string;
  priceCents: number;
  billingPeriod: string;
  durationDays: number | null;
  maxOwnedDevices: number | null;
  maxRelayKbps: number | null;
  maxConcurrentSessions: number | null;
  features: {label: string; value: string; included: boolean}[];
}

export interface PaymentOrder {
  outTradeNo: string;
  planName: string;
  totalAmountCents: number;
  status: string;
}

export interface PaymentResult {
  plans?: PaymentPlan[];
  qrCode?: string;
  order?: PaymentOrder;
}

export interface AccountBackend {
  state(refresh?: boolean): Promise<AccountState>;
  onChanged(cb: (s: AccountState) => void): () => void;
  serverInfo(): Promise<ServerAuthInfo>;
  loginPassword(username: string, password: string, lang?: string): Promise<LoginOutcome>;
  sendEmailCode(input: SendEmailCodeInput): Promise<SendEmailCodeResult>;
  verifyLoginEmail(input: VerifyLoginEmailInput): Promise<AccountState>;
  confirmPasswordReset(input: ConfirmPasswordResetInput): Promise<void>;
  registerPassword(input: RegisterPasswordInput): Promise<AccountState>;
  completeSetup(input: SetupAccountInput): Promise<AccountState>;
  startBrowserLogin(): Promise<BrowserLoginStart>;
  pollBrowserLogin(): Promise<BrowserLoginPoll>;
  cancelBrowserLogin(): Promise<void>;
  logout(): Promise<AccountState>;
  payment(action: PaymentAction): Promise<PaymentResult>;
  openPortal(upgrade?: boolean): Promise<void>;
  listDevices(): Promise<CloudDevicesSnapshot>;
  wakeOwned(id: string): Promise<WakeResult>;
  updateOwned(id: string, patch: UpdateDevicePatch): Promise<OwnedDevice>;
  unbindOwned(id: string): Promise<void>;
  upsertSaved(input: UpsertSavedDeviceInput): Promise<CloudSavedDevice>;
  updateSaved(id: string, patch: UpdateDevicePatch): Promise<CloudSavedDevice>;
  deleteSaved(id: string): Promise<void>;
  createGroup(name: string, sortOrder?: number): Promise<DeviceGroup>;
  updateGroup(id: string, name?: string, sortOrder?: number): Promise<DeviceGroup>;
  deleteGroup(id: string): Promise<void>;
  listTickets(query?: { status?: string; q?: string; limit?: number; offset?: number }): Promise<TicketListResponse>;
  ticketSummary(): Promise<TicketUnreadSummary>;
  createTicket(input: CreateTicketInput): Promise<TicketDetail>;
  getTicket(id: string): Promise<TicketDetail>;
  replyTicket(id: string, input: ReplyTicketInput): Promise<TicketReplyResponse>;
  updateTicketStatus(id: string, status: "resolved" | "open"): Promise<TicketSummary>;
  markTicketRead(id: string): Promise<TicketReadResponse>;
  getTicketAttachment(ticketId: string, attachmentId: string): Promise<TicketAttachmentData>;
}

export type MainNavTab = "devices" | "assist" | "support" | "settings";

export interface RemoteOpenRequest {
  moveId?: string;
  kind: "desktop" | "terminal";
  code: string;
  settings?: QualitySettings;
  opts?: {
    pairing?: string | null;
    hostKey?: string | null;
    resume?: ResumeToken | null;
    name?: string;
    os?: string;
    overrideQuality?: boolean;
    playSound?: boolean;
    viewOnly?: boolean;
    application?: boolean;
    tool?: "files" | "ports";
    shortcutTitle?: string;
  };
}

export interface RemoteWindowBridge {
  createAppShortcut?(code: string, hostKey: string, title: string): Promise<void>;
  move?(req: RemoteOpenRequest): Promise<boolean>;
  moved?(id: string): Promise<void>;
  open(req: RemoteOpenRequest): Promise<void>;
  ready(): Promise<RemoteOpenRequest[]>;
  onOpen(cb: (req: RemoteOpenRequest) => void): () => void;
  mainReady?(): Promise<void>;
  onMainVisibility?(cb: (visible: boolean) => void): () => void;
  focusMain(tab?: MainNavTab): Promise<void>;
  takeMainTab(): Promise<MainNavTab | null>;
  onMainNavigate(cb: (tab: MainNavTab) => void): () => void;
  onDevicesChanged(cb: (devices: SavedDevice[]) => void): () => void;
}

export interface WindowFrame {
  /** 不传 label 是控制台，传了是对应的弹出窗口。 */
  visibilityWindow(label?: string): Promise<VisibilityWindow | null>;
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  isMaximized(): Promise<boolean>;
  onResized(cb: () => void): () => void;
  close(): Promise<void>;
  destroy(): Promise<void>;
  onCloseRequested(cb: () => boolean): () => void;
}

export const api: Backend = isTauri() ? tauriBackend() : webBackend();

export function toProblem(e: unknown): Problem {
  if (typeof e === "object" && e !== null && typeof (e as { kind?: unknown }).kind === "string") return e as Problem;
  return { kind: "failed", detail: e instanceof Error ? e.message : String(e) };
}


export interface RouteStats {
  family: "IPv4" | "IPv6";
  kind: "physical_bypass" | "system" | "relay";
  standby: "IPv4" | "IPv6" | null;
  lostPct: number | null;
  transportMs: number;
}
