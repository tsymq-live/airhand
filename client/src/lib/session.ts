import { readDefaults } from "./connection-defaults";
import { rivVideoMask } from "./riv";
import {
  api,
  toProblem,
  type Annotation,
  type AppWindow,
  type ApplicationState,
  type Codec,
  type Command,
  type DisplayInfo,
  type InputEvent,
  type MouseMode,
  type Problem,
  type QualitySettings,
  type ResumeToken,
  type SavedDevice,
  type SessionEvent,
  type MicState,
  type CameraState,
  type Platform,
  type PrivacyState,
  type VirtualDisplayConfig,
  type VirtualDisplayState,
  type GamepadSupport,
  type StreamView,
  type SystemAction,
  type FileEntry,
  type FileError,
  type FrontendTelemetry,
} from "./api";
import { VIRTUAL_SCALES, isMutableNoticeKind, type DevicePrefs, type MutableNoticeKind } from "./device-prefs";
import { isValidUnlockPin } from "./devices";
import { download as downloadFiles, LocalFiles } from "./files";
import * as media from "./media";
import { AudioOutput } from "./audio";
import { MicCapture, type MicError } from "./mic";
import { CameraCapture, type CameraError } from "./camera";
import { ConnectionAttempt } from "./connection-attempt";
import { RemoteInput, physicalCode } from "./input";
import type { ShortcutMode } from "./keyboard-lock";
import {
  DEFAULT_MAC_KEYMAP,
  buildModifierMap,
  classifyHotkey,
  defaultKeyboardSettings,
} from "./keyboard-settings";
import type { Cursor, CursorShape } from "./cursor";
import { OS } from "./platform";
import { gamepads, MAX_PADS, type GamepadTarget } from "./gamepad";
import type { AvSyncStats } from "./avsync";
import {
  bestCodec,
  canFallbackToNativeDecoder,
  codecUsable,
  disableNativeDecoder,
  enableNativeDecoder,
  hevcProbeStatus,
  nativeDecodeCodecs,
} from "./codec";
import type { MediaView, ViewDebugStats, NativeVideoStatus, VideoRect } from "./console";
import { RECOVERS, type SessionNotice } from "./messages";
import { CODEC_LABEL } from "./presets";
import { store } from "./store";
import { fitSize, fullSize, viewMaxShort } from "./fit";
import { renderPlan, type Area } from "./enhance";
import { hitTest, layoutTiles, placeDisplays, type Rect } from "./screens";
import { Popout } from "./popout";
import { ApplicationWindow } from "./application-window";
import { ViewScroll } from "./scroll-style";

export type SessionState = "connecting" | "live" | "reconnecting" | "waiting" | "closed";
const NATIVE_RETRY_MS = [500, 2000, 5000];
const NATIVE_STABLE_MS = 30_000;
type VideoMode = "active" | "background" | "paused";
export const SCALE_MODES = ["fit", "localFit", "native", "cover", "wide"] as const;
export type ScaleMode = (typeof SCALE_MODES)[number];
export const ZOOM_LEVELS = [0.5, 0.75, 1.5, 2, 2.5, 3, 3.5, 4] as const;
const MAX_ZOOM = ZOOM_LEVELS[ZOOM_LEVELS.length - 1];

export interface ToastNotice {
  id: number;
  notice: SessionNotice;
  action?: "muteAudio";
  mutable?: MutableNoticeKind;
}

export interface Stats {
  fps: number;
  kbps: number;
  rttMs: number | null;
  width: number;
  height: number;
  decodeMs: number;
  /** 当前媒体选路；本次连接还没收到统计时不显示 */
  direct: boolean | null;
  route?: import("./api").RouteStats | null;
  jitterMs?: number | null;
  stallPct?: number;
}

function initialStats(): Stats {
  return { fps: 0, kbps: 0, rttMs: null, width: 0, height: 0, decodeMs: 0, direct: null };
}

export interface EncoderState {
  codec: Codec;
  name: string;
  hardware: boolean;
  width: number;
  height: number;
}

const BACKGROUND_FPS = 5;
const MIN_BITRATE_KBPS = 100;
const CODEC_SWITCH_TIMEOUT_MS = 6000;
const HOST_FALLBACK_SETTLE_MS = 1200;
const MAX_STREAMS = 4;
const MADE_CURSORS = 4;
const VIEW_LIMIT_DELAY_MS = 400;
const MAX_RETRIES = 30;
const WAIT_CHECK_MS = 60_000;
const NO_SERVER_RETRY_MS = 5_000;
const GIVE_UP = new Set<Problem["kind"]>([
  "codeNotFound", "rateLimited", "invalidCode", "kicked", "guestRelayDisabled",
  "remoteControlDisabled", "doNotDisturb", "sessionLimitReached",
  "hostKeyChanged", "pairingRequired", "pairingFailed", "pairingUnavailable", "peerIncompatible",
  "applicationUnavailable",
]);
const NO_SERVER = new Set<Problem["kind"]>(["notConnected", "serverLost", "serverUnreachable", "consoleLost"]);

const VIRTUAL_MIN_W = 640;
const VIRTUAL_MAX_W = 7680;
const VIRTUAL_MIN_H = 480;
const VIRTUAL_MAX_H = 4320;

export const sessionHotkeys: {
  onConsoleShortcut: ((e: KeyboardEvent) => void) | null;
  onToggleFullscreen: (() => void) | null;
} = {
  onConsoleShortcut: null,
  onToggleFullscreen: null,
};

let activeNativeCapture: { input: RemoteInput; windowLabel: string | null } | null = null;
let unlistenNativeKey: (() => void) | null = null;

function ensureNativeKeyListener() {
  if (unlistenNativeKey) return;
  const cap = api.keyboardCapture;
  if (!cap) return;
  unlistenNativeKey = cap.onKey((ev) => {
    activeNativeCapture?.input.handleNativeKey(ev);
  });
}

function setNativeCapture(input: RemoteInput, active: boolean, windowLabel: string | null) {
  const cap = api.keyboardCapture;
  if (!cap) return;
  if (active) {
    ensureNativeKeyListener();
    activeNativeCapture = { input, windowLabel };
    void cap.set(true, windowLabel).catch(() => {});
  } else if (activeNativeCapture?.input === input) {
    activeNativeCapture = null;
    void cap.set(false, windowLabel).catch(() => {});
  }
}

function clampVirtualRes(width?: number, height?: number): { width: number; height: number } {
  if (
    typeof width !== "number" ||
    typeof height !== "number" ||
    !Number.isFinite(width) ||
    !Number.isFinite(height) ||
    width <= 0 ||
    height <= 0
  ) {
    return { width: 0, height: 0 };
  }
  const w = Math.max(VIRTUAL_MIN_W, Math.min(VIRTUAL_MAX_W, Math.round(width))) & ~1;
  const h = Math.max(VIRTUAL_MIN_H, Math.min(VIRTUAL_MAX_H, Math.round(height))) & ~1;
  return { width: w, height: h };
}

let nextId = 1;

export class RemoteSession implements GamepadTarget {
  readonly kind = "desktop" as const;
  /** 应用和桌面共享画面/输入/重连机制，但在握手时就分开，不能通过选屏切换。 */
  readonly application: boolean;
  appState: ApplicationState | null = null;
  appWindows: AppWindow[] = [];
  appShortcut: { title: string; hostKey: string } | null = null;
  shortcutMiss = false;
  appWindow: AppWindow | null = null;
  appReady = false;
  appPopupBlocked = false;
  appSeparate = true;
  private appFirstSeq?: number;
  readonly id: string;
  private replacement: RemoteSession | null = null;
  get switchingMode() { return this.replacement !== null; }

  // Keep the existing view attached until the host authorizes the new mode.
  async authorizeMode(next: RemoteSession) {
    if (this.disposed || this.replacement) return false;
    this.replacement = next;
    this.emit();
    try {
      await next.connect();
      if (next.sid === null || next.isDisposed || this.disposed) return false;
      if (next.state !== "live") {
        await new Promise<void>((resolve, reject) => {
          const finish = (ok: boolean) => {
            clearTimeout(timer);
            unsubscribe();
            if (ok) resolve();
            else reject(next.closedReason ?? { kind: "notConnected" });
          };
          const timer = setTimeout(() => finish(false), 10000);
          const unsubscribe = next.subscribe(() => {
            if (next.state !== "connecting") finish(next.state === "live");
          });
          if (next.state !== "connecting") finish(next.state === "live");
        });
      }
      return !this.disposed && !next.isDisposed && next.state === "live";
    } finally {
      this.replacement = null;
      this.emit();
    }
  }
  readonly code: string;
  readonly viewOnly: boolean;
  readonly screen: HTMLDivElement;

  state: SessionState = "connecting";
  closedReason: Problem | null = null;
  sid: number | null = null;
  hostName = "";
  hostOs = "";
  hostVersion = "";
  readonly tool?: "files" | "ports";
  guestThrottled = false;
  displays: DisplayInfo[] = [];
  currentDisplay = 0;
  shown: number[] = [0];
  maxStreams = 1;
  allDisplays = false;
  hostCodecs: Codec[] = ["h264"];
  private rivFailed = new Set<Codec>();
  rivLossless = false;

  setRivLossless(value: boolean) {
    this.rivLossless = value;
    if (this.settings.codec === "riv") this.pushSettings();
    this.emit();
  }

  hostPlatform: Platform | null = null;
  hostActions: SystemAction[] = [];
  encoder: EncoderState | null = null;
  stats = initialStats();
  latencyHistory: { at: number; ms: number }[] = [];
  probeAfter = 0;
  blockingNotice: SessionNotice | null = null;
  toastNotice: ToastNotice | null = null;
  toolbarNoticeSeq = 0;
  noOpus = false;
  private activeToolbarNotices = new Map<string, SessionNotice>();
  private sessionDismissed = new Set<string>();
  private mutedNotices = new Set<MutableNoticeKind>();
  private mutedNoticesTouched = false;
  private toastSeq = 0;
  private audioToastShown = false;
  private noOpusToastShown = false;
  private sessionToasted = new Set<string>();
  private unlockPin: string | null = null;
  private unlockSentSid: number | null = null;
  private unlockFailedPin: string | null = null;
  audioError: string | null = null;
  settings: QualitySettings;
  scaleMode: ScaleMode = "fit";
  zoom = 1;
  clipboardSync = true;
  audioEnabled = true;
  /** 对方报告本会话的静音请求，null = 还没收到或不支持。和本机播放、标签页前后台无关。 */
  /** 只属于本次连接；不写进设备偏好，不随重连恢复。 */
  cameraState: CameraState | null = null;
  cameraEnabled = false;
  cameraError: CameraError | null = null;
  screenState: CameraState | null = null;
  screenEnabled = false;
  private cameraGeneration = 0;
  private screenGeneration = 0;
  private readonly camera = new CameraCapture(
    (generation, port) => this.view.setCamera(generation, port),
    (error) => {
      this.cameraError = error;
      this.setCameraEnabled(false);
    },
  );
  annotationGeneration = 0;
  annotating = false;
  private localInk = false;

  // A capability arriving mid-stroke must never turn local ink into remote input.
  get localAnnotation() {
    return this.annotating ? this.localInk : this.privacyWanted || !this.annotationGeneration ||
      this.virtualDisplayWanted || this.virtualDisplayState === "on" || this.virtualDisplayState === "starting";
  }
  hostMute: boolean | null = null;
  hostMuteFailed = false;
  private hostMuteWanted = false;
  autoHostMute = false;
  avSync = false;
  micState: MicState | null = null;
  micDetail: string | null = null;
  micEnabled = false;
  micError: MicError | null = null;
  privacyState: PrivacyState | null = null;
  private privacyTimer?: ReturnType<typeof setTimeout>;

  private watchPrivacy() {
    clearTimeout(this.privacyTimer);
    const expected = this.privacyState;
    const sid = this.sid;
    if (expected !== "starting" && !(expected === null && this.privacyWanted && sid !== null)) return;
    this.privacyTimer = setTimeout(() => {
      if (this.disposed || this.sid !== sid || this.privacyState !== expected) return;
      this.privacyState = "failed";
      this.privacyDetail = "confirmation_timeout";
      this.privacyWarning = true;
      this.privacyWanted = false;
      this.emit();
    }, 15000);
  }
  privacyDetail: string | null = null;
  /** 自动开启可能失败，此时用户没有打开防窥菜单。单独提示，不覆盖其他问题。 */
  privacyWarning = false;
  privacyWanted = false;
  virtualDisplayState: VirtualDisplayState | null = null;
  virtualDisplayIndex: number | null = null;
  virtualDisplayWidth = 0;
  virtualDisplayHeight = 0;
  virtualDisplayDetail: string | null = null;
  virtualDisplayWanted = false;
  virtualWidth = 0;
  virtualHeight = 0;
  virtualPosition = 0;
  virtualScale = 0;
  private virtualScaleTouched = false;
  readonly initialVirtualDisplay: boolean;
  private privacyPref = false;
  private autoPrivacy?: boolean;
  private audioExplicit = false;
  private temporarySound = false;
  private priorAudio?: boolean;
  private virtualDisplayPref = false;
  private virtualDisplayTouched = false;
  private micPref = false;
  private displayPref: string | null = null;
  private prefsUpdatedAt = 0;
  private readonly savedClipboardSync: boolean;
  private readonly savedGamepadEnabled: boolean;
  private readonly savedMouseMode: MouseMode;
  private readonly savedAudioEnabled: boolean;
  private readonly savedAvSync: boolean;
  gamepadState: GamepadSupport | null = null;
  gamepadDetail: string | null = null;
  gamepadEnabled = true;
  copiedFiles: {clip:number; name:string; expires:number} | null = null;
  remoteFiles: { clip: number; items: FileEntry[] } | null = null;
  download: { done: number; total: number } | null = null;
  syncStats: AvSyncStats = { skewMs: null, videoDelayMs: 0, extraMs: 0 };
  retries = 0;
  private connectedOnce = false;

  onConnected: ((s: RemoteSession) => void) | null = null;
  onSettingsChange: ((s: RemoteSession) => void) | null = null;
  swapCtrlCommand = false;
  onInputSettingsChange: ((s: RemoteSession) => void) | null = null;
  onPrefsChange: ((s: RemoteSession) => void) | null = null;
  shortcutMode: ShortcutMode = "focus";
  mainImmersive = false;
  fullscreenPending = false;

  version = 0;
  private listeners = new Set<() => void>();

  private readonly view: MediaView;
  private nativeRect: VideoRect | null = null;
  private nativeViewport = "";
  private nativeGeneration = 0;
  nativeAvailable = false;
  private nativePrepared = false;
  private nativeReadyAt?: number;
  private nativeFailures = 0;
  private nativeRetry?: ReturnType<typeof setTimeout>;
  private nativeTimeout?: ReturnType<typeof setTimeout>;
  metalFps: number | null = null;
  private readonly canvases: HTMLCanvasElement[] = [];
  private readonly canvasHome: (Popout | null)[] = [];
  private readonly popouts = new Map<string, Detached>();
  private readonly opening = new Map<string, Popout>();
  private frames: { w: number; h: number }[] = [{ w: 16, h: 9 }];
  private wantName: string | null = null;
  private decodeMs = 0;
  private videoDebug: ViewDebugStats = {};
  private videoSync: AvSyncStats = { skewMs: null, videoDelayMs: 0, extraMs: 0 };
  private readonly attempt = new ConnectionAttempt();
  private disposed = false;
  private retryTimer: number | undefined;
  // Failures constrain automatic fallback only, never the advertised capabilities.
  private readonly codecFailures = new Set<Codec>();
  private codecWatchTimer: ReturnType<typeof setTimeout> | undefined;
  private codecWatchTarget: Codec | null = null;
  private codecFallbackTimer: ReturnType<typeof setTimeout> | undefined;
  private codecWatchTimeoutMs = CODEC_SWITCH_TIMEOUT_MS;
  private hostFallbackSettleMs = HOST_FALLBACK_SETTLE_MS;
  private readonly codeNum: number;
  private resume: ResumeToken | null = null;
  hostKey: string | null = null;
  safety: string | null = null;
  private pairing: string | null = null;
  private attemptAt = 0;
  private onlineAt = -1;

  readonly audio = new AudioOutput((port) => this.view.setAudio(port));
  private readonly mic = new MicCapture((port) => this.view.setMic(port));
  private foreground = false;
  private audioOn = false;
  private micOn = false;
  private micCapturing = false;
  private gamepadClaimed = false;
  private gamepadTold = false;
  private syncOn = false;

  private hostEl: HTMLElement | null = null;
  private resizeObs: ResizeObserver | null = null;
  private viewport: { w: number; h: number } | null = null;
  private sentView: StreamView[] | null = null;
  private viewTimer: number | undefined;
  private viewAt = -Infinity;
  private sentLayouts: string[] = [];

  private interactive = false;
  private appLocked = store.get().appLocked;
  /** 新会话握手时还没加入标签列表，默认它会被选中。 */
  private mainVideo: VideoMode = store.get().consoleHidden ? "paused" : "active";
  private videoMode = this.mainVideo;
  private readonly input: RemoteInput;
  private readonly scroller = new ViewScroll(
    () => (this.nativeScale && this.zoom === 1 && !this.annotating && !this.input.relative && !this.input.gamePaused ? store.get().scrollStyle : "bar"),
    (at) => this.input.repoint(at),
    api.warpPointer,
  );

  private cursorRaw: CursorImage | null = null;
  private cursorSlots = new Map<number, CursorImage>();
  private cursorVisible = true;
  private cursorInFrame = false;
  private sharingDesktopPointer = false;


  constructor(
    code: string,
    settings: QualitySettings,
    saved?: Pick<SavedDevice, "resume" | "name" | "os" | "hostKey" | "mouse" | "swapCtrlCommand" | "prefs" | "unlockPin">,
    pairing?: string | null,
    extra?: { playSound?: boolean; tool?: "files" | "ports"; tabId?: string; virtualDisplay?: VirtualDisplayConfig; forceVirtualDisplay?: boolean; viewOnly?: boolean; application?: boolean },
  ) {
    this.id = extra?.tabId ?? `s${nextId++}`;
    this.application = Boolean(extra?.application);
    this.viewOnly = !this.application && Boolean(extra?.viewOnly);
    this.tool = extra?.tool;
    if (this.tool) this.mainVideo = this.videoMode = "paused";
    const locked = this.viewOnly || this.application || !!this.tool;
    this.code = code;
    this.codeNum = Number(code.replace(/\D/g, ""));
    this.settings = settings;
    if (saved) {
      this.resume = saved.resume;
      this.hostName = saved.name;
      this.hostOs = saved.os;
      this.hostKey = saved.hostKey ?? null;
      this.unlockPin = !locked && saved.unlockPin && isValidUnlockPin(saved.unlockPin) ? saved.unlockPin : null;
    }
    const p = saved?.prefs;
    const defaults = { ...readDefaults(), ...readDefaults(code) };
    this.fullscreenPending = !this.application && !this.tool && !extra?.forceVirtualDisplay && defaults.fullscreen === true;
    this.privacyPref = p?.privacy ?? false;
    this.autoHostMute = p?.autoHostMute === true;
    this.hostMuteWanted = !locked && this.autoHostMute;
    this.autoPrivacy = p?.autoPrivacy;
    this.privacyWanted = !locked && this.privacyOnConnect;
    this.virtualPosition = extra?.virtualDisplay?.position ?? 0;
    const scale = extra?.virtualDisplay?.scale ?? p?.virtualScale;
    if (scale !== undefined && VIRTUAL_SCALES.includes(scale)) {
      this.virtualScale = scale;
      this.virtualScaleTouched = true;
    }
    const savedVdRes = clampVirtualRes(p?.virtualWidth, p?.virtualHeight);
    const extraVdRes = clampVirtualRes(extra?.virtualDisplay?.width, extra?.virtualDisplay?.height);
    if (p?.virtualDisplay !== undefined || savedVdRes.width > 0) {
      this.virtualDisplayTouched = true;
    }
    this.virtualDisplayPref = extra?.virtualDisplay?.on ?? p?.virtualDisplay ?? false;
    this.virtualDisplayWanted = !locked && Boolean(extra?.virtualDisplay?.on || p?.virtualDisplay);
    this.virtualWidth = extra?.virtualDisplay ? extraVdRes.width : savedVdRes.width;
    this.virtualHeight = extra?.virtualDisplay ? extraVdRes.height : savedVdRes.height;
    this.initialVirtualDisplay = !locked && Boolean(extra?.forceVirtualDisplay || extra?.virtualDisplay?.on);
    this.audioExplicit = p?.audio !== undefined;
    this.temporarySound = extra?.playSound !== undefined;
    this.priorAudio = p?.audio;
    this.savedAudioEnabled = extra?.playSound ?? defaults.audio ?? p?.audio ?? store.get().playRemoteSound ?? true;
    this.audioEnabled = this.application || this.tool ? false : this.savedAudioEnabled;
    this.savedAvSync = p?.avSync ?? false;
    this.avSync = this.application ? false : this.savedAvSync;
    this.micPref = p?.mic ?? false;
    this.micEnabled = !locked && this.micPref;
    this.savedClipboardSync = defaults.clipboard ?? p?.clipboardSync ?? (store.get().settings?.security.allowClipboardSync ?? true);
    this.clipboardSync = !this.tool && !this.viewOnly && this.savedClipboardSync;
    this.savedGamepadEnabled = p?.gamepad ?? true;
    this.gamepadEnabled = !locked && this.savedGamepadEnabled;
    this.savedMouseMode = defaults.mouse ?? p?.mouse ?? saved?.mouse ?? "auto";
    this.scaleMode = p?.scaleMode === "cover" || p?.scaleMode === "wide" || p?.scaleMode === "native" || p?.scaleMode === "localFit" ? p.scaleMode : "fit";
    this.zoom =
      this.scaleMode === "native" && typeof p?.zoom === "number" && Number.isFinite(p.zoom)
        ? Math.max(ZOOM_LEVELS[0], Math.min(MAX_ZOOM, p.zoom))
        : 1;
    this.allDisplays = p?.allDisplays ?? false;
    this.displayPref = typeof p?.displayName === "string" && p.displayName.trim() ? p.displayName.trim() : null;
    this.wantName = this.displayPref;
    if (Array.isArray(p?.mutedNotices)) {
      this.mutedNoticesTouched = true;
      for (const kind of p.mutedNotices) {
        if (isMutableNoticeKind(kind)) this.mutedNotices.add(kind);
      }
    }
    this.prefsUpdatedAt = typeof p?.updatedAt === "number" && p.updatedAt > 0 ? p.updatedAt : 0;

    this.pairing = pairing ?? null;
    this.screen = document.createElement("div");
    this.screen.className = "remote-screen";
    this.screen.tabIndex = 0;
    const first = this.newCanvas(null);
    this.canvases.push(first);
    this.canvasHome.push(null);
    this.view = api.view(first, {
      nativeVideo: (generation, status) => this.nativeStatus(generation, status),
      screenOutput: (generation, state) => this.onScreenStatus(generation, state),
      size: (stream, w, h, firstSeq) => {
        if (this.application && (firstSeq === undefined || firstSeq !== this.appFirstSeq)) return;
        this.frames[stream] = { w, h };
        this.layout();
        if (this.application && !this.appReady) {
          this.appReady = true;
          this.emit();
        }
      },
      cursor: (pkt) => this.onCursor(pkt),
      undecodable: (codec, video) => this.onUndecodable(codec, video),
      recovered: (codec) => {
        if ((this.codecWatchTarget ?? null) === codec) this.clearCodecWatch();
        if (this.blockingNotice?.kind === "h264Undecodable") { this.blockingNotice = null; this.emit(); }
      },
      stats: (decodeMs, sync, debug) => {
        if (!this.nativePrepared) this.decodeMs = decodeMs;
        this.videoSync = sync;
        if (debug) this.videoDebug = debug;
      },
    });
    this.input = this.newInput(this.screen, (x, y) => this.locate(x, y));
    this.swapCtrlCommand = p?.swapCtrlCommand ?? saved?.swapCtrlCommand ?? false;
    this.input.setMode(locked ? "desktop" : this.savedMouseMode, false);
    this.audio.onClock = (hostUs, localMs, appliedMs) => this.view.audioClock(hostUs, localMs, appliedMs);
    this.audio.onUnsupported = () => {
      this.noOpus = true;
      this.audioEnabled = false;
      this.syncAudio();
      if (!this.noOpusToastShown && !this.mutedNotices.has("noOpus")) {
        this.noOpusToastShown = true;
        this.pushToast({ kind: "noOpus" }, { action: "muteAudio", mutable: "noOpus" });
      }
      this.emit();
    };
    this.mic.onEnded = (error) => this.micFailed(error);
  }

  exportPrefs(): DevicePrefs {
    const quality = { ...this.settings };
    delete quality.drawCursor;
    const locked = this.viewOnly || this.application;
    const out: DevicePrefs = {
      quality,
      mouse: locked ? this.savedMouseMode : this.input.mode,
      swapCtrlCommand: this.swapCtrlCommand,
      privacy: this.privacyPref,
      autoHostMute: this.autoHostMute,
      ...(this.autoPrivacy !== undefined ? { autoPrivacy: this.autoPrivacy } : {}),
      ...(this.audioExplicit ? { audio: this.temporarySound ? this.priorAudio : this.application ? this.savedAudioEnabled : this.audioEnabled } : {}),
      avSync: this.application ? this.savedAvSync : this.avSync,
      mic: this.micPref,
      clipboardSync: this.viewOnly ? this.savedClipboardSync : this.clipboardSync,
      gamepad: locked ? this.savedGamepadEnabled : this.gamepadEnabled,
      scaleMode: this.scaleMode,
      zoom: this.zoom,
      allDisplays: this.allDisplays,
    };
    if (this.virtualScaleTouched) out.virtualScale = this.virtualScale;
    if (this.virtualDisplayTouched || this.virtualDisplayPref || (this.virtualWidth > 0 && this.virtualHeight > 0)) {
      out.virtualDisplay = this.virtualDisplayPref;
      if (this.virtualWidth > 0 && this.virtualHeight > 0) {
        out.virtualWidth = this.virtualWidth;
        out.virtualHeight = this.virtualHeight;
      }
    }
    if (this.displayPref) out.displayName = this.displayPref;
    if (this.mutedNotices.size > 0 || this.mutedNoticesTouched) {
      out.mutedNotices = [...this.mutedNotices];
    }
    if (this.prefsUpdatedAt > 0) out.updatedAt = this.prefsUpdatedAt;
    return out;
  }

  private markPrefsChanged() {
    this.prefsUpdatedAt = Date.now();
    this.onPrefsChange?.(this);
  }

  get toolbarNotices(): SessionNotice[] {
    const out: SessionNotice[] = [];
    for (const n of this.activeToolbarNotices.values()) {
      if (!this.sessionDismissed.has(n.kind) && !this.isNoticeMuted(n.kind)) {
        out.push(n);
      }
    }
    return out;
  }

  get mutedNoticeKinds(): MutableNoticeKind[] {
    return [...this.mutedNotices];
  }

  isNoticeMuted(kind: string): boolean {
    return isMutableNoticeKind(kind) && this.mutedNotices.has(kind);
  }

  private pushToast(notice: SessionNotice, opts?: { action?: "muteAudio"; mutable?: MutableNoticeKind }) {
    this.toastNotice = {
      id: ++this.toastSeq,
      notice,
      action: opts?.action,
      mutable: opts?.mutable,
    };
  }

  private addToolbarNotice(notice: SessionNotice, toastOnce = false) {
    const hidden = this.sessionDismissed.has(notice.kind) || this.isNoticeMuted(notice.kind);
    const wasVisible = !hidden && this.activeToolbarNotices.has(notice.kind);
    this.activeToolbarNotices.set(notice.kind, notice);
    if (!hidden && !wasVisible) this.toolbarNoticeSeq++;
    if (toastOnce && !hidden && !this.sessionToasted.has(notice.kind)) {
      this.sessionToasted.add(notice.kind);
      this.pushToast(notice, {
        mutable: isMutableNoticeKind(notice.kind) ? notice.kind : undefined,
      });
    }
  }

  private removeToolbarNotice(kind: string) {
    this.activeToolbarNotices.delete(kind);
    if (this.toastNotice?.notice.kind === kind) this.toastNotice = null;
  }

  dismissBlockingNotice() {
    if (!this.blockingNotice) return;
    this.blockingNotice = null;
    this.emit();
  }

  dismissPrivacyWarning() {
    if (!this.privacyWarning) return;
    this.privacyWarning = false;
    this.emit();
  }

  dismissToast(id?: number) {
    if (!this.toastNotice) return;
    if (id !== undefined && this.toastNotice.id !== id) return;
    this.toastNotice = null;
    this.emit();
  }

  dismissToolbarNotice(kind: string) {
    this.sessionDismissed.add(kind);
    if (this.toastNotice?.notice.kind === kind) this.toastNotice = null;
    this.emit();
  }

  muteNotice(kind: MutableNoticeKind) {
    this.mutedNotices.add(kind);
    this.mutedNoticesTouched = true;
    if (this.toastNotice?.notice.kind === kind || this.toastNotice?.mutable === kind) {
      this.toastNotice = null;
    }
    this.markPrefsChanged();
    this.emit();
  }

  unmuteNotice(kind: MutableNoticeKind) {
    const changed = this.mutedNotices.delete(kind);
    this.sessionDismissed.delete(kind);
    if (kind === "audioFailed") this.audioToastShown = false;
    if (kind === "noOpus") this.noOpusToastShown = false;
    if (changed) {
      this.mutedNoticesTouched = true;
      this.markPrefsChanged();
    }
    this.emit();
  }

  clearMutedNotices() {
    if (this.mutedNotices.size === 0 && this.sessionDismissed.size === 0) return;
    const hadMuted = this.mutedNotices.size > 0;
    this.mutedNotices.clear();
    this.sessionDismissed.clear();
    this.audioToastShown = false;
    this.noOpusToastShown = false;
    if (hadMuted) {
      this.mutedNoticesTouched = true;
      this.markPrefsChanged();
    }
    this.emit();
  }

  private newInput(
    screen: HTMLElement,
    locate: (x: number, y: number) => { x: number; y: number; stream: number } | null,
    windowLabel: string | null = null,
    home: Popout | null = null,
  ) {
    const input = new RemoteInput(
      screen,
      // 入队和发送时都检查，包括失焦时的 releaseAll、菜单快捷键以及所有弹出窗口。
      () => !this.tool && !this.viewOnly && this.sid !== null && !this.disposed && !this.appLocked,
      (events) => {
        // 换画布时新首帧可能还没到，但必须让对方松开旧窗口里按着的键。
        if (this.annotating || (this.application && !this.appInteractive)) {
          if (!events.some((e) => e.type === "releaseAll")) return;
          events = [{ type: "releaseAll" }];
        }
        if (this.sid !== null) this.command({ cmd: "input", sid: this.sid, events });
      },
      locate,
      this.application ? "Remote application" : undefined,
    );
    input.allowGame = !this.application;
    input.locateDrag = (e) => this.locateDrag(home, e);
    input.onModeChange = () => {
      this.applyCursor();
      this.emit();
    };
    input.shouldSwapCtrlCommand = () => this.canSwapCtrlCommand && this.swapCtrlCommand;
    input.shouldSyncCapsLock = () => this.hostPlatform === "windows" && !this.application;
    input.resolveKeyMap = () =>
      buildModifierMap({
        localIsMac: OS === "mac",
        remotePlatform: this.hostPlatform,
        mac: store.get().settings?.keyboard.mac ?? DEFAULT_MAC_KEYMAP,
        legacySwapCtrlCmd: this.swapCtrlCommand,
      });
    input.classifyHotkey = (e) =>
      classifyHotkey(
        {
          code: physicalCode(e),
          ctrlKey: e.ctrlKey,
          altKey: e.altKey,
          shiftKey: e.shiftKey,
          metaKey: e.metaKey,
          repeat: e.repeat,
        },
        store.get().settings?.keyboard ?? defaultKeyboardSettings(),
        {
          isDesktopApp: api.kind === "desktop",
          isMacLocal: OS === "mac",
        },
      );
    input.onLocalConsoleShortcut = (e) => sessionHotkeys.onConsoleShortcut?.(e);
    input.onLocalFullscreen = () => sessionHotkeys.onToggleFullscreen?.();
    if (OS === "win" && !this.application) input.setNativeCaptureAllowed(false);
    input.onCaptureChange = (active) => setNativeCapture(input, active, windowLabel);
    input.onReleaseAll = () => {
      if (!this.viewOnly && !this.application && this.gamepadClaimed) gamepads.resync(this);
    };
    input.onMouseMode = (mode) => {
      if (this.viewOnly || this.application) return;
      for (const other of this.inputs) if (other !== input && other.mode !== mode) other.setMode(mode, false);
      this.pushSettings();
      this.emit();
      this.onInputSettingsChange?.(this);
      this.markPrefsChanged();
    };
    if (api.kind === "web" && !this.viewOnly) {
      input.onPaste = (e) => {
        const files = LocalFiles.fromDataTransfer(e.clipboardData);
        if (files && this.offerFiles(files)) e.preventDefault();
      };
    }
    return input;
  }

  private get inputs(): RemoteInput[] {
    return [this.input, ...[...this.popouts.values()].map((d) => d.input)];
  }

  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };
  getVersion = () => this.version;

  private emit() {
    if (this.application) this.syncSharedPointer();
    const live = !this.annotating && !this.viewOnly && this.state === "live" && !this.disposed && !this.appLocked && (!this.application || this.appInteractive);
    for (const d of this.popouts.values()) if (d.input.interactive !== live) d.input.interactive = live;
    this.version++;
    for (const l of this.listeners) l();
  }

  async start(): Promise<void> {
    const gen = this.attempt.begin();
    const onEvent = (ev: SessionEvent) => {
      if (this.attempt.accepts(gen)) this.onEvent(ev);
    };
    this.hostPlatform = null;
    if (this.application) this.clearApplication();
    this.stats = initialStats();
    this.latencyHistory = [];
    this.probeAfter = 0;
    this.unlockSentSid = null;
    this.cursorSlots.clear();
    this.blockingNotice = null;
    this.activeToolbarNotices.clear();
    this.toastNotice = null;
    this.audioError = null;
    this.hostMute = null;
    this.hostMuteFailed = false;
    this.micState = null;
    this.micDetail = null;
    this.micOn = false;
    this.privacyState = null;
    clearTimeout(this.privacyTimer);
    this.privacyDetail = null;
    this.privacyWarning = false;
    this.virtualDisplayState = null;
    this.virtualDisplayIndex = null;
    this.virtualDisplayWidth = 0;
    this.virtualDisplayHeight = 0;
    this.virtualDisplayDetail = null;
    this.gamepadState = null;
    this.gamepadDetail = null;
    this.gamepadTold = false;
    this.syncGamepads();
    this.attemptAt = performance.now();
    let info;
    const sent = this.effectiveSettings();
    const audio = !this.application && this.audioEnabled && this.foreground && !this.appLocked;
    const view = this.application ? [] : this.wantedView();
    this.placeCanvases(view.map((v) => v.display));
    this.sentView = null;
    const nativeDecode = nativeDecodeCodecs();
    try {
      info = await api.connect(
        this.code,
        {
          resume: this.resume,
          hostKey: this.hostKey,
          pairing: this.pairing,
          settings: sent,
          ...(this.tool === "files" ? { filePanel: true } : {}),
          audio,
          view,
          privacy: !this.viewOnly && !this.application && this.privacyWanted,
          ...(this.application ? { application: true } : this.viewOnly ? { viewOnly: true } : {}),
          ...(nativeDecode.length ? { nativeDecode } : {}),
          ...(!this.viewOnly && !this.application && this.virtualDisplayWanted
            ? {
                virtualDisplay: {
                  on: true,
                  width: this.virtualWidth,
                  height: this.virtualHeight,
                  ...(this.virtualPosition ? { position: this.virtualPosition } : {}),
                  ...(this.virtualScale ? { scale: this.virtualScale } : {}),
                },
              }
            : {}),
        },
        this.view,
        onEvent,
        !this.viewOnly && this.clipboardSync,
      );
    } catch (e) {
      if (!this.attempt.accepts(gen) || this.disposed) return;
      throw e;
    } finally {
      this.attempt.finish(gen);
    }
    if (!this.attempt.accepts(gen) || this.disposed) {
      this.command({ cmd: "disconnect", sid: info.sid });
      return;
    }
    this.resume = info.resume;
    this.hostKey = info.hostKey;
    this.safety = info.safety;
    this.pairing = null;
    this.connectedOnce = true;
    this.sid = info.sid;
    this.watchPrivacy();
    this.hostName = info.hostName;
    this.hostOs = info.hostOs;
    this.guestThrottled = Boolean(info.guestThrottled);
    this.retries = 0;
    this.closedReason = null;
    const current = this.effectiveSettings();
    if (!sameQuality(current, sent)) {
      this.pushSettings();
      if (sent.videoPaused && !current.videoPaused) this.view.requestKeyframe();
    }
    if (view.length) this.sentView = view;
    this.nativeFailures = 0;
    this.updateView(true);
    this.audioOn = audio;
    if (audio) this.audio.enable();
    this.applySyncState();
    this.syncAudio();
    // 静音能力可能比 connect 的返回值先到，拿到 sid 才能恢复请求。
    if (!this.viewOnly && !this.application && this.hostMute === false && this.hostMuteWanted) this.setHostMute(true);
    this.syncMic();
    this.maybeSendAutoUnlock();
    this.tryAppShortcut();
    this.emit();
    this.onConnected?.(this);
  }

  private async connect(): Promise<void> {
    try {
      await this.start();
    } catch (e) {
      if (toProblem(e).kind !== "kicked" || this.resume === null || this.disposed) throw e;
      this.resume = null;
      if (this.connectedOnce) throw e;
      await this.start();
    }
  }

  async open(): Promise<void> {
    try {
      await this.connect();
    } catch (e) {
      const p = toProblem(e);
      if (p.kind !== "hostOffline" || this.disposed) throw e;
      this.scheduleRetry(p);
    }
  }

  failOpen(problem: Problem) {
    if (this.disposed) return;
    this.state = "closed";
    this.closedReason = problem;
    this.emit();
  }

  get resumeToken(): ResumeToken | null {
    return this.resume;
  }

  private scheduleRetry(reason: Problem | null) {
    if (this.disposed) return;
    this.stopUsbVideo();
    this.cameraState = this.cameraError = this.screenState = null;
    this.clearCodecWatch();
    this.stopNative();
    this.copiedFiles = null;
    this.sid = null;
    this.remoteFiles = null;
    this.annotationGeneration = 0;
    this.setAnnotating(false);
    this.syncAudio();
    this.syncMic();
    this.syncGamepads();
    this.closedReason = reason;
    clearTimeout(this.retryTimer);
    const kind = reason?.kind;
    let delay: number;
    if (kind === "hostOffline") {
      this.state = "waiting";
      this.retries = 0;
      delay = this.onlineAt >= this.attemptAt ? 0 : WAIT_CHECK_MS;
    } else if (kind && GIVE_UP.has(kind)) {
      this.state = "closed";
      this.emit();
      return;
    } else if (kind && NO_SERVER.has(kind)) {
      this.state = "reconnecting";
      delay = NO_SERVER_RETRY_MS;
    } else {
      if (this.retries >= MAX_RETRIES) {
        this.state = "closed";
        this.emit();
        return;
      }
      this.state = "reconnecting";
      delay = Math.min(1000 * 2 ** Math.min(this.retries, 3), 8000);
      this.retries++;
    }
    this.emit();
    this.retryTimer = window.setTimeout(() => this.retryNow(), delay);
  }

  private retryNow() {
    clearTimeout(this.retryTimer);
    this.retryTimer = undefined;
    if (this.disposed || this.attempt.attempting) return;
    this.connect().catch((e) => this.scheduleRetry(toProblem(e)));
  }

  hostOnline(code: number) {
    if (code !== this.codeNum || this.disposed) return;
    this.onlineAt = performance.now();
    if (this.state === "waiting") this.retryNow();
  }

  serverConnected() {
    const kind = this.closedReason?.kind;
    if (this.state === "waiting" || (this.state === "reconnecting" && kind && NO_SERVER.has(kind))) this.retryNow();
  }

  pairWith(pairing: string) {
    this.pairing = pairing.replace(/\D/g, "");
    this.reconnect();
  }

  reconnect() {
    if (this.disposed) return;
    this.retries = 0;
    this.state = "reconnecting";
    this.emit();
    this.retryNow();
  }

  dispose() {
    clearTimeout(this.privacyTimer);
    if (this.disposed) return;
    this.stopUsbVideo();
    this.disposed = true;
    this.replacement?.dispose();
    this.annotationGeneration = 0;
    this.annotating = false;
    this.attempt.invalidate();
    clearTimeout(this.retryTimer);
    this.clearCodecWatch();
    this.input.dispose();
    this.stopNative();
    this.view.dispose();
    clearTimeout(this.viewTimer);
    if (this.sid !== null) this.command({ cmd: "disconnect", sid: this.sid });
    this.copiedFiles = null;
    this.sid = null;
    this.state = "closed";
    this.audio.disable();
    this.syncMic();
    this.syncGamepads();
    this.detach();
    for (const name of [...this.popouts.keys()]) this.dropPopout(name);
    for (const p of this.opening.values()) p.close();
    this.opening.clear();
    this.emit();
  }

  private onEvent(ev: SessionEvent) {
    const locked = this.viewOnly || this.application;
    switch (ev.type) {
      case "hello":
        this.state = "live";
        this.hostName = ev.hostname;
        this.hostOs = ev.os;
        this.hostPlatform = ev.platform;
        if (!this.application && (ev.platform === "android" || ev.platform === "ios") && this.input.mode !== "auto") {
          for (const input of this.inputs) input.setMode("auto", false);
          this.pushSettings();
        }
        this.hostActions = ev.actions;
        if (ev.platform === "ios" && !locked) this.addToolbarNotice({ kind: "iosViewOnly" }, true);
        this.hostVersion = ev.version;
        this.maxStreams = Math.max(1, ev.maxStreams ?? 1);
        if (!this.application) this.setShown(ev.displays, ev.current, ev.shown);
        this.codecFailures.clear();
        this.hostCodecs = ev.codecs;
        this.fitCodec();
        if (this.settings.codec === "riv" || this.settings.codec === "av1High") this.pushSettings();
        if (this.settings.codec === "h264") this.clearCodecWatch();
        else if (this.encoder?.codec !== this.settings.codec && (this.codecWatchTarget ?? null) !== this.settings.codec) {
          this.armCodecWatch(this.settings.codec);
        }
        this.layout();
        this.updateView();
        if (!locked) this.maybeSendAutoUnlock();
        break;
      case "displays":
        if (this.application) return;
        if (ev.displays.length > 0 && this.blockingNotice?.kind === "noDisplays") this.blockingNotice = null;
        this.setShown(ev.displays, ev.current, ev.shown);
        this.layout();
        this.updateView();
        break;
      case "applications":
        if (!this.application) return;
        this.onApplications(ev);
        break;
      case "stats":
        if (ev.rttMs != null && Number.isFinite(ev.rttMs)) {
          const at = Date.now();
          this.latencyHistory = this.latencyHistory.filter(p => at - p.at < 60000).slice(-119);
          this.latencyHistory.push({ at, ms: ev.rttMs });
        }
        this.stats = {
          route: ev.route,
          jitterMs: ev.jitterMs,
          stallPct: ev.stallPct,
          fps: ev.fps,
          kbps: ev.kbps,
          rttMs: ev.rttMs,
          width: ev.width,
          height: ev.height,
          decodeMs: this.decodeMs,
          direct: ev.direct,
        };
        this.syncStats = this.videoSync;
        this.reportTelemetry();
        break;
      case "encoder":
        if ((ev.stream ?? 0) !== 0) return;
        this.encoder = { codec: ev.codec, name: ev.name, hardware: ev.hardware, width: ev.width, height: ev.height };
        this.onEncoderChanged(ev.codec);
        break;
      case "annotation":
        if (this.application || this.viewOnly) return;
        this.annotationGeneration = ev.generation;
        if (!ev.generation && !this.localInk) this.setAnnotating(false);
        break;
      case "hostMute": {
        if (locked) return;
        const first = this.hostMute === null;
        this.hostMute = ev.on;
        this.hostMuteFailed = ev.failed;
        if (first && this.hostMuteWanted && !ev.on) this.setHostMute(true);
        else this.hostMuteWanted = ev.on;
        break;
      }
      case "mic":
        if (locked) return;
        this.micState = ev.state;
        this.micDetail = ev.detail;
        this.syncMic();
        break;
      case "camera":
        if (this.application || this.viewOnly || this.appLocked) return;
        if (ev.generation === 0) {
          if (!this.cameraEnabled && ev.state === "available") this.cameraState = ev.state;
          break;
        }
        // 迟到的 Ready / Streaming 绝不能自行打开本机摄像头。
        if (!this.cameraEnabled || ev.generation !== this.cameraGeneration || !this.foreground || this.sid === null) return;
        if (this.cameraState === ev.state) return;
        this.cameraState = ev.state;
        if (ev.state === "streaming") void this.camera.start(ev.generation);
        else if (ev.state === "ready") this.camera.stop();
        else this.setCameraEnabled(false);
        break;
      case "privacy": {
        if (locked) return;
        const requested = this.privacyState === null && this.privacyWanted;
        this.privacyState = ev.state;
        this.watchPrivacy();
        this.privacyDetail = ev.detail;
        this.privacyWanted = ev.state === "on" || ev.state === "screenOnly" || ev.state === "starting";
        this.privacyWarning = (requested && !this.privacyWanted) || ev.state === "screenOnly"
          || ev.state === "failed" || (ev.state === "unavailable" && !!ev.detail);
        if (this.privacyWanted && !this.localInk) this.setAnnotating(false);
        break;
      }
      case "virtualDisplay": {
        if (locked) return;
        if (this.annotating && !this.localInk && (ev.state === "starting" || ev.state === "on")) {
          this.setAnnotating(false);
          this.virtualDisplayWanted = true;
          this.setAnnotating(true);
        }
        const wasActive = this.virtualDisplayState === "on" || this.virtualDisplayState === "starting";
        this.virtualDisplayState = ev.state;
        this.virtualDisplayIndex = ev.display ?? null;
        this.virtualDisplayWidth = ev.width ?? 0;
        this.virtualDisplayHeight = ev.height ?? 0;
        this.virtualDisplayDetail = ev.detail ?? null;
        if (ev.state === "on" || ev.state === "starting") {
          this.virtualDisplayWanted = true;
        } else if (ev.state === "unavailable" || ev.state === "failed" || (wasActive && ev.state === "off")) {
          this.virtualDisplayWanted = false;
        }
        break;
      }
      case "unlock":
        if (locked) return;
        if (ev.state === "unlocked") {
          this.unlockFailedPin = null;
          this.pushToast({ kind: "unlockSucceeded" });
          break;
        }
        if (ev.state === "failed") {
          this.unlockFailedPin = this.unlockPin;
          this.pushToast({ kind: "unlockFailed" });
          break;
        }
        if (ev.state === "blocked") {
          this.pushToast({ kind: "unlockBlocked" });
          break;
        }
        if (ev.state === "unsupported") {
          this.pushToast({ kind: "unlockUnsupported" });
          break;
        }
        return;
      case "gamepad": {
        if (locked) return;
        const could = this.gamepadSendable;
        this.gamepadState = ev.state;
        this.gamepadDetail = ev.detail;
        if (!could && this.gamepadSendable) {
          if (this.toastNotice?.notice.kind === "gamepadUnavailable") this.toastNotice = null;
          if (this.gamepadClaimed) gamepads.resync(this);
        }
        this.syncGamepads();
        break;
      }
      case "rumble":
        if (locked) return;
        gamepads.rumble(this, ev.pad, ev.large, ev.small);
        return;
      case "clipboardFiles":
        if (api.kind === "desktop" && !locked && this.clipboardSync && !this.tool) {
          this.copiedFiles = ev.items.length ? {clip: ev.clip, name: ev.items[0].path[0], expires: Date.now()+120000} : null;
          this.emit();
          return;
        }
        if (locked || (api.kind === "desktop" && (this.tool !== "files" || !this.clipboardSync))) return;
        this.remoteFiles = ev.items.length ? { clip: ev.clip, items: ev.items } : null;
        break;
      case "fileError":
        this.pushToast({ kind: "fileError", name: ev.name, error: ev.error });
        break;
      case "notice": {
        const n = ev.notice;
        if (locked && n.kind === "missingPermissions" && n.input && !n.screen) {
          if (this.blockingNotice?.kind === "missingPermissions") this.blockingNotice = null;
          return;
        }
        if (n.kind === "captureRecovered" || n.kind === "audioRecovered") {
          if (n.kind === "audioRecovered") {
            this.audioError = null;
            this.audioToastShown = false;
            if (this.toastNotice?.notice.kind === "audioFailed") this.toastNotice = null;
          } else if (this.blockingNotice?.kind === RECOVERS[n.kind]) {
            this.blockingNotice = null;
          }
        } else if (n.kind === "missingPermissions" && !n.screen && !n.input) {
          if (this.blockingNotice?.kind === "missingPermissions") this.blockingNotice = null;
          this.removeToolbarNotice("missingPermissions");
          this.removeToolbarNotice("androidNoInput");
        } else if (n.kind === "missingPermissions" && this.hostPlatform === "android") {
          this.addToolbarNotice({ kind: "androidNoInput" }, true);
        } else if (n.kind === "missingPermissions") {
          if (n.screen) {
            this.removeToolbarNotice("missingPermissions");
            this.blockingNotice = n;
          } else {
            if (this.blockingNotice?.kind === "missingPermissions") this.blockingNotice = null;
            this.addToolbarNotice(n, true);
          }
        } else if (n.kind === "awdl") {
          if (!n.active) this.removeToolbarNotice("awdl");
          else this.addToolbarNotice(n, false);
        } else if (n.kind === "windowsToGo" || (n.kind === "wayland" && this.displays.length > 0)) {
          this.addToolbarNotice(n, false);
        } else if (n.kind === "audioFailed") {
          this.audioError = n.detail;
          if (!this.audioToastShown && !this.mutedNotices.has("audioFailed")) {
            this.audioToastShown = true;
            this.pushToast(n, { action: "muteAudio", mutable: "audioFailed" });
          }
        } else {
          this.blockingNotice = n;
        }
        break;
      }
      case "nativeDecodeFailed":
        if (ev.codec !== this.settings.codec || !nativeDecodeCodecs().includes(ev.codec)) break;
        console.warn(`native ${ev.codec} decoder failed: ${ev.reason}`);
        disableNativeDecoder(ev.codec);
        this.onUndecodable(ev.codec);
        break;
      case "closed":
        this.annotationGeneration = 0;
        this.setAnnotating(false);
        if (this.disposed) return;
        this.attempt.invalidate();
        clearTimeout(this.retryTimer);
        this.clearCodecWatch();
        for (const input of this.inputs) input.reset();
        // 后台标签没有主画面重新挂载触发布局。独立窗口也要马上恢复系统指针，
        // 下次连接收到新形状前不能再用上一台主机的图像或隐藏状态。
        this.cursorRaw = null;
        this.cursorVisible = true;
        this.cursorInFrame = false;
        if (this.application) this.clearApplication();
        if (ev.retry) {
          this.scheduleRetry(ev.reason);
        } else {
          this.stopNative();
          this.copiedFiles = null;
          this.sid = null;
          this.stopUsbVideo();
          this.syncAudio();
          this.syncMic();
          this.syncGamepads();
          this.closedReason = ev.reason;
          if (ev.reason.kind === "codeChanged" || ev.reason.kind === "kicked") this.resume = null;
          this.state = "closed";
          this.emit();
        }
        this.applyCursor();
        return;
    }
    this.emit();
  }

  private command(c: Command) {
    void api.command(c).catch(() => {});
  }

  get syncActive(): boolean {
    return this.syncOn;
  }

  private clearCodecWatch() {
    clearTimeout(this.codecWatchTimer);
    this.codecWatchTimer = undefined;
    clearTimeout(this.codecFallbackTimer);
    this.codecFallbackTimer = undefined;
    this.codecWatchTarget = null;
  }

  private armCodecWatch(codec: Codec) {
    if (this.tool) return;
    this.clearCodecWatch();
    if (codec === "h264" || this.sid === null || this.state !== "live" || this.disposed) return;
    this.codecWatchTarget = codec;
    this.codecWatchTimer = setTimeout(() => {
      this.codecWatchTimer = undefined;
      if (!this.disposed && (this.codecWatchTarget ?? null) === codec && this.settings.codec === codec) {
        this.onHostCodecFailed(codec);
      }
    }, this.codecWatchTimeoutMs ?? CODEC_SWITCH_TIMEOUT_MS);
  }

  private onEncoderChanged(codec: Codec) {
    const target = this.codecWatchTarget ?? null;
    if (!target) return;
    if (codec === target) {
      clearTimeout(this.codecFallbackTimer);
      this.codecFallbackTimer = undefined;
      return;
    }
    if (this.settings.codec !== target || this.codecFallbackTimer !== undefined) return;
    this.codecFallbackTimer = setTimeout(() => {
      this.codecFallbackTimer = undefined;
      if (
        !this.disposed &&
        (this.codecWatchTarget ?? null) === target &&
        this.settings.codec === target &&
        this.encoder?.codec !== target
      ) {
        this.onHostCodecFailed(target);
      }
    }, this.hostFallbackSettleMs ?? HOST_FALLBACK_SETTLE_MS);
  }

  private fallbackCodec(codec: Codec) {
    this.codecFailures.add(codec);
    const choices = this.hostCodecs.filter(c => !this.codecFailures.has(c));
    return bestCodec(store.get().decoders, choices);
  }

  private onHostCodecFailed(codec: Codec) {
    this.clearCodecWatch();
    if (codec === "h264" || this.disposed) return;
    const to = this.fallbackCodec(codec);
    console.warn(`remote host failed to encode ${codec}, switching to ${to}`);
    this.pushToast({ kind: "encoderFallback", codec: CODEC_LABEL[codec], to: CODEC_LABEL[to] });
    this.updateSettings({ ...this.settings, codec: to }, false);
  }

  private onUndecodable(codec: Codec, video?: Codec) {
    if (this.disposed || codec !== this.settings.codec) return;
    if (codec === "riv" && video && this.settings.codec === "riv") {
      this.rivFailed.add(video);
      this.pushSettings();
      return;
    }
    this.clearCodecWatch();
    if (codec === "h264") {
      this.blockingNotice = { kind: "h264Undecodable" };
      this.emit();
      return;
    }
    if (this.sid !== null && canFallbackToNativeDecoder(codec)) {
      enableNativeDecoder(codec);
      console.warn(`WebCodecs ${codec} decode failed, switching to native decoder`);
      this.command({ cmd: "nativeDecode", sid: this.sid, codecs: nativeDecodeCodecs() });
      this.command({ cmd: "keyframe", sid: this.sid });
      this.armCodecWatch(codec);
      return;
    }
    const to = this.fallbackCodec(codec);
    console.warn(`can't decode ${codec} here, switching to ${to}`);
    this.pushToast({ kind: "codecFallback", codec: CODEC_LABEL[codec], to: CODEC_LABEL[to] });
    this.updateSettings({ ...this.settings, codec: to }, false);
  }

  private onCursor(pkt: Uint8Array) {
    if (this.viewOnly) return; // 对方把真实光标画在画面里，不跟随本机指针。
    const dv = new DataView(pkt.buffer, pkt.byteOffset, pkt.byteLength);
    const c = media.cursorHeader(dv);
    const rgba = media.payload(pkt, dv);
    this.cursorVisible = c.visible;
    this.cursorInFrame = c.inFrame;
    const s = c.shape;
    if (s && s.width > 0 && s.height > 0 && rgba.byteLength >= s.width * s.height * 4) {
      const img: CursorImage = {
        w: s.width,
        h: s.height,
        hx: s.hotX,
        hy: s.hotY,
        rgba: new Uint8ClampedArray(rgba.subarray(0, s.width * s.height * 4)),
      };
      this.cursorSlots.set(c.slot, img);
      this.cursorRaw = img;
    } else if (c.cached) {
      this.cursorRaw = this.cursorSlots.get(c.slot) ?? this.cursorRaw;
    }
    for (const input of this.inputs) input.setRemoteCursorHidden(!c.visible);
    this.applyCursor();
  }

  private sameHost(other: RemoteSession) {
    return this.hostKey && other.hostKey
      ? this.hostKey === other.hostKey
      : !!this.code && this.code === other.code;
  }

  // Opening or closing a window need not change the DXGI cursor flags. Refresh
  // sibling desktops on this transition even if the mouse has not moved.
  private syncSharedPointer() {
    const shared = !!this.appWindow && this.state === "live" && !this.disposed;
    if (this.sharingDesktopPointer === shared) return;
    this.sharingDesktopPointer = shared;
    for (const peer of store.get().sessions) {
      if (peer.kind === "desktop" && !peer.application && !peer.disposed && this.sameHost(peer)) {
        peer.refreshCursor();
      }
    }
  }

  private applyCursor() {
    const { softwareCursor, systemCursor } = store.get();
    const software = softwareCursor && !systemCursor && !this.viewOnly && this.state === "live";
    const root = this.hostEl?.closest<HTMLElement>(".session-view");
    if (software && root) this.input.cursor.attach(root);
    else this.input.cursor.detach();
    this.input.cursor.set(this.cursorFor(this.input, () => this.streamScale(this.mainStreams[0] ?? 0)), software && this.input.mode !== "game");
    for (const d of this.popouts.values()) {
      const i = this.canvasHome.indexOf(d.popout);
      if (software) d.input.cursor.attach(d.popout.root);
      else d.input.cursor.detach();
      d.input.cursor.set(this.cursorFor(d.input, () => this.streamScale(Math.max(0, i))), software && d.input.mode !== "game");
    }
  }

  private cursorFor(input: RemoteInput, scaleOf: () => number): Cursor {
    if (this.viewOnly) return "default";
    if (input.mode === "game") return input.relative ? "none" : "default";
    if (!this.cursorVisible || input.relative) return input.relative ? "none" : "default";
    if (this.cursorInFrame) {
      const { localCursor, sessions } = store.get();
      if (!localCursor || (!this.application && sessions.some(peer =>
        peer.kind === "desktop" && peer.sharingDesktopPointer && this.sameHost(peer)
      ))) return "none";
    }
    if (store.get().systemCursor) return "default";
    const c = this.cursorRaw;
    if (!c) return "default";
    const scale = Math.min(Math.max(scaleOf(), 0.35), 2, 128 / Math.max(c.w, c.h));
    const made = c.made?.find((m) => Math.abs(scale - m.scale) < 0.02);
    if (made) return made;
    const src = new OffscreenCanvas(c.w, c.h);
    src.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(c.rgba), c.w, c.h), 0, 0);
    const w = Math.max(1, Math.round(c.w * scale));
    const h = Math.max(1, Math.round(c.h * scale));
    const out = document.createElement("canvas");
    out.width = w;
    out.height = h;
    const octx = out.getContext("2d")!;
    octx.imageSmoothingQuality = "high";
    octx.drawImage(src, 0, 0, w, h);
    const hx = Math.min(w - 1, Math.round(c.hx * scale));
    const hy = Math.min(h - 1, Math.round(c.hy * scale));
    const shape = { scale, url: out.toDataURL("image/png"), hx, hy };
    c.made = [shape, ...(c.made ?? [])].slice(0, MADE_CURSORS);
    return shape;
  }

  private streamScale(i: number): number {
    const display = this.displays[this.shown[i]] ?? this.displays[this.currentDisplay];
    const frame = this.frames[i] ?? this.frames[0];
    const srcWidth = display?.width || frame.w;
    const cssWidth = this.canvases[i]?.getBoundingClientRect().width || frame.w;
    return cssWidth / srcWidth;
  }

  attach(host: HTMLElement) {
    this.detach();
    this.hostEl = host;
    host.appendChild(this.screen);
    const root = host.closest<HTMLElement>(".session-view");
    if (root && store.get().softwareCursor && !store.get().systemCursor) this.input.cursor.attach(root);
    host.classList?.toggle("native", this.nativeScale);
    this.scroller.attach(host);
    this.resizeObs = new ResizeObserver(() => this.layout());
    this.resizeObs.observe(host);
    this.layout();
  }

  detach() {
    this.stopNative();
    this.resizeObs?.disconnect();
    this.resizeObs = null;
    this.scroller.detach();
    this.input.cursor.detach();
    if (this.hostEl && this.screen.parentElement === this.hostEl) this.hostEl.removeChild(this.screen);
    this.hostEl = null;
  }

  setScaleMode(m: ScaleMode, zoom = 1) {
    const nextZoom = m === "native" && Number.isFinite(zoom) ? Math.max(ZOOM_LEVELS[0], Math.min(MAX_ZOOM, zoom)) : 1;
    if (this.scaleMode === m && this.zoom === nextZoom) return;
    const host = this.hostEl;
    const beforeHost = host?.getBoundingClientRect();
    const before = host && this.screen.getBoundingClientRect();
    const clamp = (v: number) => Math.min(1, Math.max(0, v));
    const focus = beforeHost && before && before.width > 0 && before.height > 0
      ? {
          x: clamp((beforeHost.left + beforeHost.width / 2 - before.left) / before.width),
          y: clamp((beforeHost.top + beforeHost.height / 2 - before.top) / before.height),
        }
      : null;
    this.scaleMode = m;
    this.zoom = nextZoom;
    host?.classList.toggle("native", this.nativeScale);
    this.layout(true);
    if (host && m !== "native") {
      host.scrollLeft = host.scrollTop = 0;
    } else if (host && beforeHost && focus) {
      const after = this.screen.getBoundingClientRect();
      host.scrollLeft += after.left + focus.x * after.width - (beforeHost.left + beforeHost.width / 2);
      host.scrollTop += after.top + focus.y * after.height - (beforeHost.top + beforeHost.height / 2);
    }
    this.markPrefsChanged();
    this.emit();
  }

  refreshLayout() {
    this.layout();
  }

  refreshCursor() {
    this.applyCursor();
  }

  private layout(now = false) {
    const main = this.layoutMain();
    for (const d of this.popouts.values()) this.layoutPopout(d);
    if (!main && !this.popouts.size) return;
    this.applyCursor();
    this.updateView(now);
    this.updateNative();
  }

  /** 只有 macOS 桌面版注入此能力。总览、弹窗、滚动画面和需要 Worker 处理的功能保留 Canvas。 */
  private updateNative() {
    const { enhance } = store.get();
    const nativeDecoders = (globalThis as { __AIRHAND_METAL_CODECS__?: Codec[] }).__AIRHAND_METAL_CODECS__ ?? [];
    if (!nativeDecoders.length) return;
    this.nativeAvailable = false;
    if (this.disposed || this.nativeFailures > NATIVE_RETRY_MS.length || this.state !== "live" || this.sid === null ||
        this.scaleMode === "wide" || this.appLocked || this.mainVideo !== "active" || !this.interactive || !this.hostEl || this.application ||
        this.syncOn || this.screenEnabled || this.popouts.size || this.streamCount !== 1 ||
        this.canvasHome[0] || enhance !== "off") return this.stopNative();
    const r = this.canvases[0].getBoundingClientRect();
    const host = this.hostEl.getBoundingClientRect();
    // 画面大于滚动区时由浏览器裁切。其余情况只在布局变化时把最终的矩形交给 AppKit。
    if (!r.width || !r.height || r.width > host.width + 0.5 || r.height > host.height + 0.5 ||
        !innerWidth || !innerHeight) return this.stopNative();
    this.nativeAvailable = true;
    if (!nativeDecoders.includes(this.settings.codec)) return this.stopNative();
    if (this.nativeRetry !== undefined) return;
    const next = { x: r.left / innerWidth, y: r.top / innerHeight, w: r.width / innerWidth, h: r.height / innerHeight };
    const prev = this.nativeRect;
    // 全屏或等比缩放时相对位置可能完全相同，但 AppKit 仍要重新量一次设备像素。
    const viewport = `${innerWidth}x${innerHeight}@${devicePixelRatio}`;
    if (prev && viewport === this.nativeViewport &&
        prev.x === next.x && prev.y === next.y && prev.w === next.w && prev.h === next.h) return;
    if (!prev) {
      ++this.nativeGeneration;
      this.watchNative();
    }
    this.nativeRect = next;
    this.nativeViewport = viewport;
    this.view.setNativeVideo(this.nativeGeneration, next);
  }

  /** 由主线程独立观察：首帧超时，或显示线程连定期统计也发不出来。静止画面仍有统计。 */
  private watchNative() {
    clearTimeout(this.nativeTimeout);
    const generation = this.nativeGeneration;
    this.nativeTimeout = setTimeout(() => this.nativeStatus(generation, { state: "failed" }), 3000);
  }

  private stopNative() {
    clearTimeout(this.nativeRetry);
    this.nativeRetry = undefined;
    if (!this.nativeRect) return;
    this.nativePrepared = false;
    this.nativeReadyAt = undefined;
    this.nativeRect = null;
    this.metalFps = null;
    clearTimeout(this.nativeTimeout);
    this.canvases[0].classList.remove("metal-ready");
    this.view.setNativeVideo(this.nativeGeneration, null);
  }

  private nativeStatus(generation: number, status: NativeVideoStatus) {
    if (!this.nativeRect || generation !== this.nativeGeneration) return;
    if (status.state === "prepared") {
      if (this.nativePrepared) return;
      this.nativePrepared = true;
      this.clearCodecWatch();
      return;
    }
    if (status.state === "stats") {
      this.metalFps = status.presentedFps;
      this.decodeMs = status.decodeMs;
      if (this.nativeReadyAt !== undefined) {
        this.watchNative();
        if (status.presentedFps > 0 && performance.now() - this.nativeReadyAt >= NATIVE_STABLE_MS) {
          this.nativeFailures = 0;
        }
      }
      return;
    }
    if (status.state === "failed") {
      this.stopNative();
      const delay = NATIVE_RETRY_MS[this.nativeFailures++];
      if (delay === undefined) {
        this.nativeAvailable = false;
        return;
      }
      const timer = setTimeout(() => {
        if (this.nativeRetry !== timer || this.nativeGeneration !== generation) return;
        this.nativeRetry = undefined;
        this.updateNative(); // 重新检查前台、模式和窗口尺寸；新一代从关键帧开始
      }, delay);
      this.nativeRetry = timer;
      return;
    }
    this.nativeReadyAt ??= performance.now();
    this.watchNative();
    this.frames[0] = { w: status.width, h: status.height };
    this.canvases[0].classList.add("metal-ready");
    if (this.blockingNotice?.kind === "h264Undecodable") { this.blockingNotice = null; this.emit(); }
    this.layout();
  }

  private layoutMain(): boolean {
    const host = this.hostEl;
    if (!host) return false;
    host.classList?.toggle("native", this.nativeScale);
    const dpr = devicePixelRatio || 1;
    const r = host.getBoundingClientRect();
    if (r.width > 0 && r.height > 0) {
      this.viewport = { w: Math.max(1, Math.round(r.width * dpr)), h: Math.max(1, Math.round(r.height * dpr)) };
    }
    const area = this.nativeScale ? null : this.viewport;
    const zoom = this.nativeScale ? this.zoom : 1;
    const main = this.mainStreams;
    let tiles: Rect[] = [];
    let box = { w: 0, h: 0 };
    let snap = true;
    if (main.length === 1) {
      const m = main[0];
      const { w: fw, h: fh } = this.frameSize(m);
      const fill = this.interactive && !this.application && (this.scaleMode === "cover" || this.scaleMode === "wide") ? this.scaleMode : null;
      const size = !area ? { w: Math.round(fw * zoom), h: Math.round(fh * zoom) }
        : fill ? fullSize(fw, fh, area.w, area.h, fill) : fitSize(fw, fh, area.w, area.h);
      tiles = [{ x: 0, y: 0, w: size.w, h: size.h }];
      box = size;
      snap = this.sendLayout(m, fill || zoom < 1 ? { w: size.w, h: size.h, fixed: true } : area, size);
    } else if (main.length > 1) {
      const placed = layoutTiles(placeDisplays(main.map((i) => this.displays[this.shown[i]])), area, zoom);
      tiles = placed.tiles;
      box = placed;
    }
    const ss = this.screen.style;
    ss.width = `${box.w / dpr}px`;
    ss.height = `${box.h / dpr}px`;
    this.canvases.forEach((c, i) => {
      if (this.canvasHome[i]) return;
      const st = c.style;
      const k = main.indexOf(i);
      const tile = tiles[k];
      if (k < 0 || !tile) {
        st.display = "none";
        return;
      }
      st.display = "";
      let size = { w: tile.w, h: tile.h };
      if (main.length > 1) {
        const { w: fw, h: fh } = this.frameSize(i);
        size = fitSize(fw, fh, tile.w, tile.h);
        this.sendLayout(i, area || zoom < 1 ? { w: tile.w, h: tile.h } : null, size);
      }
      st.left = `${(tile.x + Math.floor((tile.w - size.w) / 2)) / dpr}px`;
      st.top = `${(tile.y + Math.floor((tile.h - size.h) / 2)) / dpr}px`;
      st.width = `${size.w / dpr}px`;
      st.height = `${size.h / dpr}px`;
    });
    ss.left = ss.top = "";
    if (snap && (!this.nativeScale || zoom < 1)) {
      const c = this.screen.getBoundingClientRect();
      const align = (v: number) => (Math.round(v * dpr) - v * dpr) / dpr;
      ss.left = `${align(c.left)}px`;
      ss.top = `${align(c.top)}px`;
    }
    return true;
  }

  private layoutPopout(d: Detached) {
    const p = d.popout;
    const i = this.canvasHome.indexOf(p);
    const c = this.canvases[i];
    const area = p.viewport;
    if (!c || !area) return;
    const dpr = p.dpr;
    const display = this.displays.find((x) => x.name === d.name);
    const { w: fw, h: fh } = this.frames[i] ?? (display ? { w: display.width, h: display.height } : this.frameSize(i));
    const size = d.app ? area : fitSize(fw, fh, area.w, area.h);
    const snap = this.sendLayout(i, area, size);
    const ss = p.screen.style;
    ss.width = `${size.w / dpr}px`;
    ss.height = `${size.h / dpr}px`;
    const st = c.style;
    st.display = "";
    st.left = st.top = "0px";
    st.width = ss.width;
    st.height = ss.height;
    ss.left = ss.top = "";
    if (snap) {
      const r = p.screen.getBoundingClientRect();
      const align = (v: number) => (Math.round(v * dpr) - v * dpr) / dpr;
      ss.left = `${align(r.left)}px`;
      ss.top = `${align(r.top)}px`;
    }
  }

  private frameSize(i: number): { w: number; h: number } {
    const f = this.frames[i];
    if (f) return f;
    const d = this.displays[this.shown[i]];
    return d ? { w: d.width, h: d.height } : { w: 16, h: 9 };
  }

  private sendLayout(stream: number, area: Area | null, size: Area) {
    const { w, h } = this.frameSize(stream);
    // 总览缩略图不处理；独立窗口即使主窗口在后台也按自己的尺寸绘制。
    const active = this.interactive || !!this.canvasHome[stream];
    const enhance = active ? store.get().enhance : "off";
    const plan = renderPlan(w, h, active ? area : null, enhance);
    const shown = plan.enhance ? area : null;
    const key = shown ? `${shown.w}x${shown.h}/${shown.fixed ? "fixed" : "fit"}/${enhance}` : `-/${enhance}`;
    if (key !== this.sentLayouts[stream]) {
      this.sentLayouts[stream] = key;
      this.view.setLayout(stream, shown, enhance);
    }
    // 125% 等分数 DPI 下 CSS 布局取整仍可能让合成器再插值一次。只有绘制和显示尺寸
    // 一致才关闭插值；固定放大等路径要恢复平滑缩放，即使没有新布局要发给 Worker。
    const exact = active && plan.w === size.w && plan.h === size.h;
    this.canvases[stream].style.imageRendering = exact ? "pixelated" : "";
    return exact;
  }

  private get nativeScale() {
    return this.scaleMode === "native" && this.interactive;
  }

  private get streamCount(): number {
    const n = this.shown.length;
    const ok = n <= this.canvases.length && this.shown.every((i) => i < this.displays.length);
    return n > 1 && ok ? n : 1;
  }

  private setShown(displays: DisplayInfo[], current: number, shown: number[] | undefined) {
    if (this.annotating && this.localAnnotation) this.setAnnotating(false);
    this.displays = displays;
    this.currentDisplay = current;
    this.shown = shown?.length ? shown : [current];
    if (this.wantName === null) this.wantName = displays[current]?.name ?? null;
    for (const name of [...this.popouts.keys()]) {
      if ((this.maxStreams < 2 && !this.popouts.get(name)?.wholeTab) || (displays.length > 0 && !displays.some((d) => d.name === name))) this.dropPopout(name);
    }
    this.placeCanvases(this.shown);
  }

  private newCanvas(home: Popout | null): HTMLCanvasElement {
    const c = (home?.doc ?? document).createElement("canvas");
    c.className = "remote-canvas";
    c.width = 16;
    c.height = 9;
    (home?.screen ?? this.screen).appendChild(c);
    return c;
  }

  private placeCanvases(displays: number[], replace = false) {
    if (this.application && this.appFirstSeq === undefined) return;
    const n = Math.min(displays.length, MAX_STREAMS);
    const first = this.displays[displays[0]];
    // Ordinary display popouts must leave a main canvas. Detached tabs own the entire view.
    const detached = n === 1 && first && this.popouts.get(first.name)?.wholeTab;
    if (!this.application && !detached && first && displays.slice(0, n).every(d => this.homeOf(d))) {
      this.dropPopout(first.name);
    }
    for (let i = 0; i < n; i++) {
      const home = this.homeOf(displays[i]);
      if (!replace && this.canvases[i] && this.canvasHome[i] === home) continue;
      if (this.application) this.appReady = false;
      this.canvases[i]?.remove();
      const c = this.newCanvas(home);
      this.canvases[i] = c;
      this.canvasHome[i] = home;
      this.sentLayouts[i] = "";
      this.view.addCanvas(i, c, this.appFirstSeq);
    }
    for (let i = n; i < this.canvases.length; i++) {
      this.canvases[i]?.remove();
      this.view.removeCanvas?.(i);
    }
    this.canvases.length = n;
    this.canvasHome.length = n;
    this.sentLayouts.length = n;
  }

  private homeOf(display: number): Popout | null {
    const name = this.displays[display]?.name;
    return (name !== undefined && this.popouts.get(name)?.popout) || null;
  }

  private get mainStreams(): number[] {
    const out: number[] = [];
    for (let i = 0; i < this.streamCount; i++) if (!this.canvasHome[i] && this.canvases[i]) out.push(i);
    return out;
  }

  private locate(x: number, y: number): { x: number; y: number; stream: number } | null {
    const main = this.mainStreams;
    const hit = hitTest(main.map((i) => this.canvases[i].getBoundingClientRect()), x, y);
    return hit ? { x: hit.x, y: hit.y, stream: main[hit.index] } : null;
  }

  private locatePopout(popout: Popout, x: number, y: number): { x: number; y: number; stream: number } | null {
    const i = this.canvasHome.indexOf(popout);
    const c = this.canvases[i];
    const hit = c ? hitTest([c.getBoundingClientRect()], x, y) : null;
    return hit ? { x: hit.x, y: hit.y, stream: i } : null;
  }

  /** 只在按住鼠标拖出窗口时找同一会话的另一块画面。普通窗口的标题栏、边框高度未知，
   * 只有真正全屏时才能把窗口的屏幕原点当作网页原点。屏幕和网页坐标都用 CSS 像素。 */
  private locateDrag(from: Popout | null, e: PointerEvent) {
    if (!this.popouts.size || this.shown.length < 2 || this.application || this.tool || this.state !== "live" || this.annotating) return;
    const source = from?.win ?? window;
    if (e.clientX >= 0 && e.clientY >= 0 && e.clientX < source.innerWidth && e.clientY < source.innerHeight) return;
    if (!Number.isFinite(e.screenX) || !Number.isFinite(e.screenY)
      || !(from?.screen ?? this.screen).hasPointerCapture?.(e.pointerId)) return;

    if (from) {
      const at = this.dragIn(null, this.input, e);
      if (at !== undefined) return at;
    }
    for (const { popout, input } of this.popouts.values()) {
      if (popout === from || !popout.ready || popout.closed || popout.hidden) continue;
      const at = this.dragIn(popout, input, e);
      if (at !== undefined) return at;
    }
    return null;
  }

  private dragIn(home: Popout | null, input: RemoteInput, e: PointerEvent) {
    const doc = home?.doc ?? document;
    if ((api.kind !== "desktop" && !doc.fullscreenElement) || doc.hidden || !doc.defaultView) return;
    const win = doc.defaultView;
    const x = e.screenX - win.screenX, y = e.screenY - win.screenY;
    if (!(x >= 0 && y >= 0 && x < win.innerWidth && y < win.innerHeight)) return;
    if (!input.interactive || input.relative || input.gamePaused) return null;
    // 主窗口可能还有几块拼接的画面。只量指针下面那一块，工具栏和黑边不算。
    const hit = doc.elementFromPoint(x, y);
    const stream = this.canvases.findIndex((canvas) => canvas === hit);
    if (stream < 0 || stream >= this.streamCount || this.canvasHome[stream] !== home) return null;
    const r = this.canvases[stream].getBoundingClientRect();
    if (!(r.width > 0 && r.height > 0)) return null;
    const u = (x - r.left) / r.width, v = (y - r.top) / r.height;
    if (!(u >= 0 && u <= 1 && v >= 0 && v <= 1)) return null;
    return stream ? { x: u, y: v, stream } : { x: u, y: v };
  }

  private wanted(): number[] {
    const n = this.displays.length;
    if (!n) return [];
    let first = this.displays.findIndex((d) => d.name === this.wantName);
    if (first < 0) first = this.currentDisplay < n ? this.currentDisplay : 0;
    const limit = Math.min(this.maxStreams, MAX_STREAMS);
    if (limit < 2) return [first];
    const popped = (i: number) => this.popouts.has(this.displays[i].name);
    const rest = this.displays.map((_, i) => i).filter((i) => i !== first && (this.allDisplays || popped(i)));
    const order = [first, ...rest];
    if (order.length <= limit) return order;
    const keep = new Set(order.filter((i) => i === first || popped(i)).slice(0, limit));
    for (const i of order) if (keep.size < limit) keep.add(i);
    return order.filter((i) => keep.has(i));
  }

  private wantedView(): StreamView[] {
    const ds = this.wanted();
    const limits = ds.map(() => 0);
    // 总览和弹出窗口仍按各自的显示区域限制分辨率。
    const vp = this.interactive && this.scaleMode !== "fit" ? null : this.viewport;
    const main = ds.map((_, k) => k).filter((k) => !this.homeOf(ds[k]));
    const infos = main.map((k) => this.displays[ds[k]]);
    if (vp && infos.length === 1) {
      limits[main[0]] = viewMaxShort(infos[0].width, infos[0].height, vp.w, vp.h);
    } else if (vp && infos.length > 1) {
      const { tiles } = layoutTiles(placeDisplays(infos), vp);
      infos.forEach((d, j) => (limits[main[j]] = viewMaxShort(d.width, d.height, tiles[j].w, tiles[j].h)));
    }
    ds.forEach((display, k) => {
      const area = this.homeOf(display)?.viewport;
      const d = this.displays[display];
      if (area) limits[k] = viewMaxShort(d.width, d.height, area.w, area.h);
    });
    return ds.map((display, k) => ({ display, maxShort: limits[k] }));
  }

  private updateView(now = false) {
    if (this.sid === null || this.disposed) return;
    if (this.application && this.appFirstSeq === undefined) return;
    const want = this.wantedView();
    if (!want.length) return;
    clearTimeout(this.viewTimer);
    this.viewTimer = undefined;
    const sent = this.sentView;
    if (sent && sameView(sent, want)) return;
    const apply = () => {
      this.viewTimer = undefined;
      if (this.sid === null) return;
      this.placeCanvases(want.map((v) => v.display));
      this.sentView = want;
      this.command({ cmd: "view", sid: this.sid, streams: want });
    };
    const moved = !sent || sent.length !== want.length || sent.some((s, i) => s.display !== want[i].display);
    const t = performance.now();
    const quiet = t - this.viewAt >= VIEW_LIMIT_DELAY_MS;
    this.viewAt = t;
    if (now || moved || quiet) apply();
    else this.viewTimer = window.setTimeout(apply, VIEW_LIMIT_DELAY_MS);
  }

  /** 标签在控制台中可见（包括总览）和控制台本身可见是两件事。 */
  setVisible(inView: boolean, consoleHidden = false) {
    const mode = this.tool || consoleHidden ? "paused" : inView ? "active" : "background";
    if (mode === this.mainVideo) return;
    this.mainVideo = mode;
    this.updateNative();
    this.syncVideo();
  }

  /** 每个会话单独判断：有任一弹窗可见就保持原画质。单窗口会话弹出后，主窗口里没有画面。 */
  private syncVideo() {
    if (this.disposed) return;
    let mode: VideoMode = this.popouts.size && (this.application || this.mainStreams.length === 0) ? "paused" : this.mainVideo;
    for (const { popout } of this.popouts.values()) {
      if (!popout.hidden) {
        mode = "active";
        break;
      }
    }
    // OBS 还在使用画面时，最小化控制台不能让它停在最后一帧。
    if (this.screenEnabled) mode = "active";
    const previous = this.videoMode;
    if (mode === previous) return;
    this.videoMode = mode;
    if (this.sid === null) return;
    this.pushSettings();
    if (mode === "active" || previous === "paused") this.view.requestKeyframe();
  }

  setForeground(v: boolean) {
    if (this.tool) v = false;
    if (this.foreground === v) return;
    if (!v) this.stopUsbVideo();
    this.foreground = v;
    this.syncAudio();
    this.syncMic();
    this.syncGamepads();
  }

  setGamepadEnabled(v: boolean) {
    if (this.viewOnly || this.application || this.gamepadEnabled === v) return;
    this.gamepadEnabled = v;
    if (!v && this.gamepadState !== null) {
      this.enqueue(Array.from({ length: MAX_PADS }, (_, pad) => ({ type: "gamepadRemoved", pad }) as const), true);
    }
    if (v && this.gamepadClaimed) gamepads.resync(this);
    this.markPrefsChanged();
    this.emit();
  }

  get gamepadSendable(): boolean {
    return this.gamepadEnabled && (this.gamepadState === "ready" || this.gamepadState === "failed");
  }

  private syncGamepads() {
    const want =
      !this.viewOnly && !this.application && !this.annotating && this.foreground && this.interactive && !this.appLocked && this.sid !== null && !this.disposed && this.gamepadState !== null;
    if (want === this.gamepadClaimed) return;
    this.gamepadClaimed = want;
    if (want) gamepads.claim(this);
    else gamepads.release(this);
  }

  gamepadInput(events: InputEvent[], urgent: boolean) {
    if (this.viewOnly || this.application) return;
    if (this.gamepadSendable) {
      this.enqueue(events, urgent);
      return;
    }
    const pressed = events.some((e) => e.type === "gamepad" && (e.buttons ?? 0) !== 0);
    if (pressed && this.gamepadEnabled && this.gamepadState !== null && !this.gamepadTold) {
      this.gamepadTold = true;
      if (!this.mutedNotices.has("gamepadUnavailable")) {
        this.pushToast(
          { kind: "gamepadUnavailable", state: this.gamepadState, platform: this.hostPlatform, detail: this.gamepadDetail },
          { mutable: "gamepadUnavailable" },
        );
        this.emit();
      }
    }
  }

  setMicEnabled(v: boolean) {
    if (this.viewOnly || this.application) return;
    const changed = this.micPref !== v || this.micEnabled !== v;
    this.micPref = v;
    this.micEnabled = v;
    if (v) this.micError = null;
    this.syncMic();
    if (changed) this.markPrefsChanged();
    this.emit();
  }

  private sendPrivacy(on: boolean) {
    if (this.sid === null || this.privacyState === null) return;
    this.command({ cmd: "privacy", sid: this.sid, on });
    this.privacyState = on ? "starting" : "off";
    this.watchPrivacy();
    this.privacyDetail = null;
    this.privacyWarning = false;
  }

  private sendVirtualDisplay(on: boolean) {
    if (this.sid === null || this.virtualDisplayState === null) return;
    this.command({
      cmd: "virtualDisplay", sid: this.sid, on, width: this.virtualWidth, height: this.virtualHeight,
      ...(on && this.virtualPosition ? { position: this.virtualPosition } : {}),
      ...(on && this.virtualScale ? { scale: this.virtualScale } : {}),
    });
    this.virtualDisplayState = on ? "starting" : "off";
    this.virtualDisplayDetail = null;
    if (!on) {
      this.virtualDisplayIndex = null;
      this.virtualDisplayWidth = 0;
      this.virtualDisplayHeight = 0;
    }
  }

  // Existing devices follow the last toggle until a connection preference is chosen.
  get privacyOnConnect() { return this.autoPrivacy ?? this.privacyPref; }

  setPrivacyOnConnect(on: boolean) {
    if (this.viewOnly || this.application) return;
    this.autoPrivacy = on;
    this.markPrefsChanged();
    this.emit();
  }

  setPrivacy(on: boolean) {
    if (on) this.setAnnotating(false);
    if (this.viewOnly || this.application) return;
    if (on && (this.privacyState === "unavailable" || this.privacyState === "notAllowed")) return;
    const changed = this.privacyPref !== on || this.privacyWanted !== on;
    this.privacyPref = on;
    this.privacyWanted = on;
    this.sendPrivacy(on);
    if (changed) this.markPrefsChanged();
    this.emit();
  }

  setUnlockPin(pin: string | null) {
    if (this.viewOnly || this.application) return;
    const valid = pin !== null && isValidUnlockPin(pin) ? pin : null;
    if (valid === this.unlockPin) return;
    this.unlockPin = valid;
    this.unlockFailedPin = null;
    if (valid === null) return;
    if (this.sid !== null && this.unlockSentSid === this.sid) this.unlockSentSid = null;
    this.maybeSendAutoUnlock();
  }

  private maybeSendAutoUnlock() {
    if (this.viewOnly || this.application || this.disposed || this.sid === null || this.hostPlatform !== "windows") return;
    if (this.tool || !this.unlockPin || !isValidUnlockPin(this.unlockPin)) return;
    if (this.unlockSentSid === this.sid || this.unlockFailedPin === this.unlockPin) return;
    this.unlockSentSid = this.sid;
    this.command({ cmd: "unlockPin", sid: this.sid, pin: this.unlockPin });
  }

  setVirtualDisplay(on: boolean, width?: number, height?: number) {
    if (this.viewOnly || this.application) return;
    if (on && this.virtualDisplayState === "unavailable") return;
    if (!on && (this.privacyWanted || this.privacyState === "starting" || this.privacyState === "on" || this.privacyState === "screenOnly")) return;
    let resChanged = false;
    if (width !== undefined && height !== undefined) {
      const res = clampVirtualRes(width, height);
      resChanged = this.virtualWidth !== res.width || this.virtualHeight !== res.height;
      this.virtualWidth = res.width;
      this.virtualHeight = res.height;
    }
    const changed = this.virtualDisplayPref !== on || this.virtualDisplayWanted !== on || resChanged;
    this.virtualDisplayPref = on;
    this.virtualDisplayWanted = on;
    this.virtualDisplayTouched = true;
    this.sendVirtualDisplay(on);
    if (changed) this.markPrefsChanged();
    this.emit();
  }

  get supportsVirtualScale(): boolean {
    // Older hosts ignore the optional field and may never acknowledge a scale-only change.
    const version = /^(\d+)\.(\d+)\.(\d+)/.exec(this.hostVersion);
    if (this.hostPlatform !== "windows" || !version) return false;
    const [, major, minor, patch] = version.map(Number);
    return major > 0 || minor > 6 || (minor === 6 && patch >= 12);
  }

  setVirtualPosition(position: number) {
    if (this.viewOnly || this.application || ![0, 1, 2, 3, 4].includes(position)) return;
    this.virtualPosition = position;
    if (this.virtualDisplayWanted || this.virtualDisplayState === "on") this.sendVirtualDisplay(true);
    this.emit();
  }

  setVirtualScale(scale: number) {
    if (this.viewOnly || this.application || !this.supportsVirtualScale || !VIRTUAL_SCALES.includes(scale)) return;
    this.virtualScale = scale;
    this.virtualScaleTouched = true;
    if (this.virtualDisplayWanted || this.virtualDisplayState === "on") this.sendVirtualDisplay(true);
    this.markPrefsChanged();
    this.emit();
  }

  setVirtualResolution(width: number, height: number) {
    if (this.viewOnly || this.application) return;
    const res = clampVirtualRes(width, height);
    const changed = this.virtualWidth !== res.width || this.virtualHeight !== res.height || !this.virtualDisplayTouched;
    this.virtualWidth = res.width;
    this.virtualHeight = res.height;
    this.virtualDisplayTouched = true;
    if (this.virtualDisplayWanted || this.virtualDisplayState === "on" || this.virtualDisplayState === "starting") {
      this.sendVirtualDisplay(true);
    }
    if (changed) this.markPrefsChanged();
    this.emit();
  }

  get micLive(): boolean {
    return this.micCapturing && this.micState === "ready";
  }

  private syncMic() {
    const want =
      !this.viewOnly && !this.application && this.micEnabled && this.foreground && !this.appLocked && this.sid !== null && !this.disposed
      && this.micState !== null && this.micState !== "unsupported";
    if (want !== this.micOn && this.sid !== null) this.command({ cmd: "mic", sid: this.sid, enabled: want });
    this.micOn = want;
    const capture = want && this.micState === "ready";
    if (capture === this.micCapturing) return;
    this.micCapturing = capture;
    if (!capture) {
      this.mic.stop();
      return;
    }
    this.mic.start().catch((e: unknown) => {
      if (this.micCapturing) this.micFailed(typeof e === "string" ? (e as MicError) : "failed");
    });
  }

  private micFailed(e: MicError) {
    this.micCapturing = false;
    this.mic.stop();
    this.micError = e;
    this.micEnabled = false;
    this.syncMic();
    this.emit();
  }

  setAudioEnabled(v: boolean) {
    if (this.application || this.audioEnabled === v) return;
    this.temporarySound = false;
    this.audioExplicit = true;
    this.audioEnabled = v;
    if (v) {
      this.noOpus = false;
      this.audioToastShown = false;
      this.noOpusToastShown = false;
    } else if (this.toastNotice?.notice.kind === "audioFailed" || this.toastNotice?.notice.kind === "noOpus") {
      this.toastNotice = null;
    }
    this.syncAudio();
    this.markPrefsChanged();
    this.emit();
  }

  setAutoHostMute(on: boolean) {
    if (this.viewOnly || this.application || this.hostMute === null || this.disposed) return;
    this.autoHostMute = on;
    this.markPrefsChanged();
    this.emit();
  }

  setHostMute(on: boolean) {
    if (this.viewOnly || this.application || this.hostMute === null || this.disposed) return;
    this.hostMuteWanted = on;
    if (this.sid !== null) this.command({ cmd: "hostMute", sid: this.sid, on });
  }

  setAvSync(v: boolean) {
    if (this.application || this.avSync === v) return;
    this.avSync = v;
    this.applySyncState();
    this.markPrefsChanged();
    this.emit();
  }

  private applySyncState() {
    this.syncOn = this.avSync && this.audioOn;
    this.view.setSync(this.syncOn);
    this.updateNative();
  }

  private syncAudio() {
    const want = !this.application && this.audioEnabled && this.foreground && !this.appLocked && this.sid !== null && !this.disposed;
    if (want === this.audioOn) return;
    this.audioOn = want;
    if (want) this.audio.enable();
    else this.audio.disable();
    this.applySyncState();
    if (this.sid !== null) this.command({ cmd: "audio", sid: this.sid, enabled: want });
    if (!want) this.clearAudioError();
  }

  private clearAudioError() {
    const shown = this.toastNotice?.notice.kind === "audioFailed";
    if (this.audioError === null && !shown) return;
    this.audioError = null;
    if (shown) this.toastNotice = null;
    this.emit();
  }

  setInteractive(v: boolean) {
    if (this.tool) v = false;
    // 主画面仍可放大、滚动、增强；仅关闭发往对方的输入。
    if (!v) this.setAnnotating(false);
    this.interactive = v;
    this.input.interactive = v && !this.annotating && !this.appLocked && !this.viewOnly;
    if (!v || this.appLocked) this.releaseAll();
    this.syncGamepads();
    this.layout();
  }

  setAppLocked(locked: boolean) {
    this.replacement?.setAppLocked(locked);
    if (this.appLocked === locked) return;
    if (locked) this.setAnnotating(false);
    if (locked) this.stopUsbVideo();
    this.appLocked = locked;
    this.updateNative();
    this.input.interactive = this.interactive && !locked && !this.viewOnly;
    const live = !this.annotating && !this.viewOnly && this.state === "live" && !this.disposed && !locked && (!this.application || this.appInteractive);
    for (const d of this.popouts.values()) d.input.interactive = live;
    if (locked) {
      for (const inp of this.inputs) inp.releaseAll();
    }
    this.syncAudio();
    this.syncMic();
    this.syncGamepads();
    this.emit();
  }

  updateSettings(s: QualitySettings, fromUser = true) {
    const prevCodec = this.settings.codec;
    if (fromUser && s.codec !== prevCodec) {
      this.codecFailures.clear();
      if (this.sid !== null && enableNativeDecoder(s.codec, true)) {
        this.command({ cmd: "nativeDecode", sid: this.sid, codecs: nativeDecodeCodecs() });
      }
    }
    this.settings = s;
    this.updateNative();
    this.pushSettings();
    if (s.codec !== prevCodec) {
      if (s.codec === "h264") this.clearCodecWatch();
      else this.armCodecWatch(s.codec);
    }
    this.emit();
    if (fromUser) {
      this.onSettingsChange?.(this);
      this.markPrefsChanged();
    }
  }

  private fitCodec() {
    const decoders = store.get().decoders;
    if (!decoders.some(c => this.hostCodecs.includes(c))) {
      this.blockingNotice = { kind: "noCommonCodec" };
      this.emit();
      return;
    }
    if (this.blockingNotice?.kind === "noCommonCodec") this.blockingNotice = null;
    if (codecUsable(this.settings.codec, decoders, this.hostCodecs)) return;
    this.updateSettings({ ...this.settings, codec: bestCodec(decoders, this.hostCodecs) }, false);
  }

  private effectiveSettings(): QualitySettings {
    const s = { ...this.settings };
    delete s.rivVideoMask;
    if ((s.codec === "riv" || s.codec === "av1High") && !this.hostCodecs.includes(s.codec)) {
      s.codec = bestCodec(store.get().decoders, this.hostCodecs);
    }
    if (s.codec === "riv" && !this.rivLossless) {
      const available = store.get().decoders.filter(c => !this.rivFailed.has(c) && !nativeDecodeCodecs().includes(c));
      s.rivVideoMask = rivVideoMask(available);
    }
    delete s.drawCursor;
    if (this.viewOnly || (!this.application && this.input.mode === "game")) s.drawCursor = true;
    delete s.videoPaused;
    if (this.videoMode === "paused") s.videoPaused = true;
    if (this.videoMode !== "active" && s.fps > BACKGROUND_FPS) {
      // 保持每帧的字节预算不变：只降帧率时，恒定码率编码器会把静止画面的补帧也填得很大。
      s.bitrateKbps = Math.max(MIN_BITRATE_KBPS, Math.round((s.bitrateKbps * BACKGROUND_FPS) / s.fps));
      s.fps = BACKGROUND_FPS;
    }
    return s;
  }

  private pushSettings() {
    if (this.sid === null) return;
    this.command({ cmd: "settings", sid: this.sid, settings: this.effectiveSettings() });
  }

  selectDisplay(index: number) {
    if (this.application) return;
    const d = this.displays[index];
    if (d && this.isPopped(index)) this.dockDisplay(index);
    if (!d || (!this.allDisplays && this.wantName === d.name && this.currentDisplay === index)) return;
    this.releaseAll();
    this.allDisplays = false;
    this.wantName = d.name;
    this.displayPref = d.name.trim() || null;
    this.updateView(true);
    this.markPrefsChanged();
    this.emit();
  }

  get canShowAll(): boolean {
    return !this.application && this.displays.length > 1 && this.maxStreams > 1;
  }

  setAllDisplays(on: boolean) {
    if (this.application || this.allDisplays === on) return;
    this.releaseAll();
    this.allDisplays = on;
    this.updateView(true);
    this.markPrefsChanged();
    this.emit();
  }

  // ───────────────────────── 单窗口会话 ─────────────────────────

  setCameraEnabled(on: boolean) {
    if (on === this.cameraEnabled) return;
    if (on && (this.disposed || !this.foreground || this.state !== "live" || this.sid === null ||
      this.application || this.viewOnly || this.appLocked || !this.cameraState || this.cameraState === "unsupported")) return;
    this.cameraEnabled = on;
    if (on) {
      this.cameraGeneration = (this.cameraGeneration + 1) >>> 0 || 1;
      this.cameraError = null;
      this.cameraState = "available";
    } else {
      this.camera.stop();
      if (this.cameraState === "ready" || this.cameraState === "streaming") this.cameraState = "available";
    }
    if (this.sid !== null) {
      this.command({ cmd: "camera", sid: this.sid, generation: on ? this.cameraGeneration : 0 });
    }
    this.emit();
  }

  setScreenEnabled(on: boolean) {
    if (on === this.screenEnabled) return;
    if (on && (api.kind !== "desktop" || this.appLocked || !this.foreground || this.disposed || this.application ||
      this.state !== "live" || this.sid === null)) return;
    this.screenEnabled = on;
    this.updateNative();
    this.screenState = null;
    if (on) this.screenGeneration = (this.screenGeneration + 1) >>> 0 || 1;
    this.view.setScreenOutput(on ? this.screenGeneration : 0);
    this.syncVideo();
    this.emit();
  }

  private onScreenStatus(generation: number, state: CameraState) {
    if (!this.screenEnabled || generation !== this.screenGeneration) return;
    if (state !== "ready" && state !== "streaming") this.setScreenEnabled(false);
    this.screenState = state;
    this.emit();
  }

  private stopUsbVideo() {
    if (this.cameraEnabled) this.setCameraEnabled(false);
    if (this.screenEnabled) this.setScreenEnabled(false);
  }

  get canAnnotate() {
    return !this.application && !this.viewOnly && !this.appLocked && this.state === "live" && !this.disposed && this.sid !== null;
  }

  setAnnotating(on: boolean) {
    if (on === this.annotating || (on && !this.canAnnotate)) return;
    if (!on) this.annotate(this.annotationGeneration, { type: "clear" });
    this.localInk = on && this.localAnnotation;
    this.annotating = on;
    if (on) {
      // 包括单独打开的显示器。退出指针锁定，释放之前按着的键，不改变保存的鼠标模式。
      for (const input of this.inputs) {
        input.interactive = false;
        input.releaseAll();
      }
    } else {
      this.input.interactive = this.interactive && !this.viewOnly && !this.appLocked;
    }
    this.syncGamepads();
    this.emit();
  }

  /** 不同于鼠标落在缝里时吸附最近的画面，标注必须在实际画面内起笔。 */
  annotationTarget(screen: HTMLElement, x: number, y: number) {
    for (let i = 0; i < this.streamCount; i++) {
      const canvas = this.canvases[i];
      const display = this.displays[this.shown[i]];
      if (!display || !canvas || canvas.parentElement !== screen) continue;
      const r = canvas.getBoundingClientRect();
      if (r.width > 0 && r.height > 0 && x >= r.left && x < r.left + r.width && y >= r.top && y < r.top + r.height) {
        return { canvas, display };
      }
    }
  }

  annotate(generation: number, action: Annotation) {
    if (!this.annotating || this.localAnnotation || !generation || this.privacyWanted || !this.canAnnotate || generation !== this.annotationGeneration || this.sid === null) return;
    this.command({ cmd: "annotate", sid: this.sid, generation, action });
  }

  get appInteractive(): boolean {
    return this.appReady && (this.appState === "active" || this.appState === "inactive");
  }

  private clearApplication() {
    clearTimeout(this.viewTimer);
    this.appFirstSeq = undefined;
    this.appReady = false;
    this.appPopupBlocked = false;
    this.appState = null;
    this.appWindow = null;
    this.appWindows = [];
    this.sentView = null;
    this.encoder = null;
    this.input.reset();
    this.dockDisplay(0);
    this.displays = [];
    // 下一窗口第一帧确认之前，不能让 layoutMain 再显示旧画布（包括已断开的连接）。
    this.canvases[0]?.remove();
    this.canvasHome[0] = null;
  }

  /** 只让布局层看到一块随窗口变化的画布，名字不依赖文档标题。 */
  private setApplication(w: AppWindow) {
    this.appWindow = w;
    this.displays = [{ index: 0, name: `app:${w.id}`, x: 0, y: 0, width: w.width, height: w.height, primary: true }];
  }

  private onApplications(ev: Extract<SessionEvent, { type: "applications" }>) {
    if (ev.state === "active" || ev.state === "inactive" || ev.state === "minimized") {
      const w = ev.windows[0];
      // 用户已经退回列表：忽略与命令交错到达的窗口更新。
      if (!w || w.id !== this.appWindow?.id) return;
      const app = this.popouts.get(this.displays[0].name)?.app;
      if (ev.state !== "minimized") app?.update(w);
      else if (this.appInteractive) app?.minimize();
      this.setApplication(w);
      this.appState = ev.state;
      if (this.appFirstSeq !== ev.firstSeq) {
        this.appFirstSeq = ev.firstSeq;
        this.frames[0] = { w: w.width, h: w.height };
        this.placeCanvases([0], true);
      }
      this.layout();
      this.updateView();
      return;
    }
    this.clearApplication();
    this.appWindows = ev.windows;
    this.appState = ev.state;
    this.tryAppShortcut();
  }

  // The first window list can arrive before connect resolves. Never reuse a
  // window id across connections or guess between two identical titles.
  private tryAppShortcut() {
    const target = this.appShortcut;
    if (!target || this.appState !== "choose" || this.sid === null || this.state !== "live") return;
    this.appShortcut = null;
    const matches = this.appWindows.filter(w => w.title === target.title);
    this.shortcutMiss = this.hostKey !== target.hostKey || matches.length !== 1;
    if (!this.shortcutMiss) this.selectApplication(matches[0].id, true);
  }

  /** 由用户点击触发，先开本地窗口以保留浏览器的用户激活；被拦截时继续在标签页里操作。 */
  selectApplication(id: number, separate: boolean) {
    const w = this.appWindows.find((item) => item.id === id);
    if (!this.application || !w || this.appWindow || this.sid === null || this.state !== "live") return;
    this.appWindows = [];
    this.appState = null;
    this.shortcutMiss = false;
    this.appShortcut = null;
    this.appSeparate = separate;
    this.setApplication(w);
    if (separate) this.appPopupBlocked = !this.popOut(0);
    this.command({ cmd: "application", sid: this.sid, window: id });
    this.emit();
  }

  listApplications() {
    if (!this.application || this.sid === null || this.state !== "live") return;
    this.clearApplication();
    this.command({ cmd: "application", sid: this.sid, window: null });
    this.emit();
  }

  activateApplication() {
    if (this.appWindow && this.sid !== null) {
      this.command({ cmd: "application", sid: this.sid, window: this.appWindow.id });
      if (this.isPopped(0)) this.focusPopout(0);
      else this.focus();
    }
  }

  private requestActivation() {
    if (this.appWindow && this.sid !== null && this.state === "live" && !this.disposed) {
      this.command({ cmd: "application", sid: this.sid, window: this.appWindow.id });
    }
  }

  get popoutWindows(): { display: number; popout: Popout; gamePaused: boolean }[] {
    const out: { display: number; popout: Popout; gamePaused: boolean }[] = [];
    for (const d of this.popouts.values()) {
      const display = this.displays.findIndex((x) => x.name === d.name);
      if (display >= 0) out.push({ display, popout: d.popout, gamePaused: d.input.gamePaused });
    }
    return out;
  }

  isPopped(index: number): boolean {
    const name = this.displays[index]?.name;
    return name !== undefined && (this.popouts.has(name) || this.opening.has(name));
  }

  canPopOut(index: number): boolean {
    if (this.application) return index === 0 && !!this.appWindow && this.state === "live" && !this.isPopped(0);
    if (!this.displays[index] || this.state !== "live" || this.maxStreams < 2 || this.isPopped(index)) return false;
    const want = this.wanted();
    if (want.includes(index)) return want.filter((i) => !this.isPopped(i)).length > 1;
    const pending = [...this.opening.keys()].filter((name) => !want.some((i) => this.displays[i].name === name));
    return want.length + pending.length < Math.min(this.maxStreams, MAX_STREAMS);
  }

  popOut(index: number, detachTab = false): boolean {
    const single = detachTab && !this.application && this.state === "live" && this.shown.length === 1
      && this.shown[0] === index && !!this.displays[index] && !this.isPopped(index);
    if (!single && !this.canPopOut(index)) return false;
    const name = this.displays[index].name;
    const popout = Popout.open(this.appWindow?.title || this.hostName || this.code, this.appWindow ?? undefined);
    if (!popout) return false;
    this.opening.set(name, popout);
    popout.onClosed = () => {
      if (this.opening.get(name) === popout) {
        this.opening.delete(name);
        if (this.application) this.appPopupBlocked = true;
      }
      this.emit();
    };
    popout.onReady = () => {
      if (this.opening.get(name) === popout) this.opening.delete(name);
      if (this.disposed || this.sid === null || this.state === "closed" || this.popouts.has(name) || !this.displays.some((d) => d.name === name)) popout.close();
      else this.attachPopout(name, popout, single);
    };
    this.emit();
    return true;
  }

  private attachPopout(name: string, popout: Popout, wholeTab = false) {
    this.appPopupBlocked = false;
    if (this.application) popout.root.classList.add("application");
    const input = this.newInput(popout.screen, (x, y) => this.locatePopout(popout, x, y), popout.label, popout);
    if (store.get().softwareCursor && !store.get().systemCursor) input.cursor.attach(popout.root);
    input.setMode(this.input.mode, false);
    input.setRemoteCursorHidden(!this.cursorVisible);
    const d: Detached = { name, popout, input, wholeTab };
    this.popouts.set(name, d);
    const frames = api.popouts;
    if (this.application && this.appWindow && frames) {
      popout.root.classList.add("seamless");
      d.app = new ApplicationWindow(this.appWindow, popout.viewport, (action) => {
        void frames.app(popout.label, action).catch(() => {});
      }, (size) => {
        if (this.disposed || this.sid === null || !this.appInteractive || !this.appWindow
          || this.popouts.get(name) !== d || popout.hidden) return false;
        this.command({ cmd: "application", sid: this.sid, window: this.appWindow.id, size });
        return true;
      });
      input.windowDrag = d.app;
      // 切到另一个应用后，用户用 Alt+Tab 切回来也应能直接打字；不要在后台反复抢焦点。
      popout.onFocus = () => {
        if (this.appState === "inactive") this.requestActivation();
      };
    }

    popout.onClosed = () => {
      if (this.popouts.get(name) !== d) return;
      this.dropPopout(name);
      this.popoutsChanged();
    };
    popout.onResize = () => {
      if (!popout.hidden) d.app?.resized(popout.viewport);
      this.layout();
    };
    popout.onVisibilityChange = () => {
      this.syncVideo();
      if (!d.app) return;
      if (popout.hidden) d.app.cancel();
      else {
        d.app.restored(popout.viewport);
        if (this.appState === "minimized") this.requestActivation();
      }
    };
    popout.onChange = () => this.emit();
    this.releaseAll();
    this.popoutsChanged();
    if (!this.appLocked) popout.focus();
  }

  private dropPopout(name: string) {
    const d = this.popouts.get(name);
    if (!d) return;
    this.popouts.delete(name);
    d.app?.cancel();
    d.input.dispose();
    d.popout.onClosed = null;
    d.popout.onFocus = null;
    d.popout.onResize = null;
    d.popout.onVisibilityChange = null;
    d.popout.close();
    this.releaseAll();
    this.syncVideo();
  }

  private popoutsChanged() {
    this.placeCanvases(this.wanted());
    this.layout();
    this.updateView(true);
    this.syncVideo();
    this.emit();
  }

  dockDisplay(index: number) {
    const name = this.displays[index]?.name;
    if (name === undefined) return;
    const opening = this.opening.get(name);
    if (opening) {
      this.opening.delete(name);
      opening.close();
    }
    if (!this.popouts.has(name)) return this.emit();
    this.dropPopout(name);
    this.popoutsChanged();
  }

  focusPopout(index: number) {
    const name = this.displays[index]?.name;
    if (name !== undefined) this.popouts.get(name)?.popout.focus();
  }

  setClipboardSync(v: boolean) {
    if (this.viewOnly || this.disposed || this.clipboardSync === v) return;
    this.copiedFiles = null;
    this.clipboardSync = v;
    if (!v) this.remoteFiles = null;
    if (this.sid !== null) this.command({ cmd: "clipboardSync", sid: this.sid, enabled: v });
    this.markPrefsChanged();
    this.emit();
  }

  offerFiles(files: LocalFiles): boolean {
    if (this.viewOnly || this.sid === null || !this.clipboardSync) return false;
    api.offerFiles(this.sid, files).catch((e) => {
      this.pushToast({ kind: "filesUnsupported" });
      console.warn("can't offer the files", e);
      this.emit();
    });
    return true;
  }

  async downloadRemoteFiles() {
    const offer = this.remoteFiles;
    if (!offer || this.sid === null || this.download) return;
    this.download = { done: 0, total: 0 };
    this.emit();
    let last = 0;
    try {
      const saved = await downloadFiles(api, this.sid, offer.clip, offer.items, (done, total) => {
        this.download = { done, total };
        const now = performance.now();
        if (now - last > 200 || done === total) {
          last = now;
          this.emit();
        }
      });
      if (saved && this.remoteFiles === offer) this.remoteFiles = null;
    } catch (e) {
      const error = typeof e === "string" ? (e as FileError) : "io";
      const name = offer.items.length === 1 ? offer.items[0].path[0] : `${offer.items.length}`;
      this.pushToast({ kind: "fileError", name, error });
    } finally {
      this.download = null;
      this.emit();
    }
  }

  dismissRemoteFiles() {
    this.remoteFiles = null;
    this.emit();
  }

  sendCombo(codes: string[]) {
    if (this.viewOnly) return;
    const evs: InputEvent[] = [];
    for (const code of codes) evs.push({ type: "key", code, down: true });
    for (const code of [...codes].reverse()) evs.push({ type: "key", code, down: false });
    this.enqueue(evs, true);
  }

  sendSystem(action: SystemAction) {
    if (!this.viewOnly && !this.application && this.hostActions.includes(action)) this.enqueue([{ type: "system", action }], true);
  }

  sendText(text: string) {
    if (this.viewOnly || !text) return;
    const t = text.replace(/\r\n/g, "\n").replace(/\n/g, "\r");
    let piece = "", count = 0;
    for (const char of t) {
      piece += char;
      if (++count === 512) {
        this.enqueue([{ type: "text", text: piece }], true);
        piece = "";
        count = 0;
      }
    }
    if (piece) this.enqueue([{ type: "text", text: piece }], true);
  }

  get canSwapCtrlCommand() {
    return this.hostPlatform === "mac" || (OS === "mac" && this.hostPlatform === "windows" && !this.application);
  }

  setSwapCtrlCommand(enabled: boolean) {
    if (this.viewOnly || !this.canSwapCtrlCommand || this.swapCtrlCommand === enabled) return;
    this.swapCtrlCommand = enabled;
    this.onInputSettingsChange?.(this);
    this.markPrefsChanged();
    this.emit();
  }

  setShortcutCapture(screen: HTMLElement, enabled: boolean) {
    if (OS !== "win" || this.application) return;
    const input = screen === this.screen ? this.input
      : [...this.popouts.values()].find(d => d.popout.screen === screen)?.input;
    input?.setNativeCaptureAllowed(enabled && this.canCaptureKeyboard && this.shortcutMode !== "local");
  }

  setShortcutMode(mode: ShortcutMode) {
    if (this.shortcutMode === mode) return;
    this.shortcutMode = mode;
    this.emit();
  }

  get canCaptureKeyboard(): boolean {
    return (
      !this.viewOnly &&
      this.state === "live" &&
      this.sid !== null &&
      !this.disposed &&
      !this.appLocked &&
      !this.annotating &&
      this.hostPlatform !== "ios" &&
      (!this.application || this.appInteractive)
    );
  }

  get isDisposed(): boolean { return this.disposed; }
  get mouseMode(): MouseMode { return this.input.mode; }
  get pointerLocked(): boolean { return this.input.locked; }
  get gamePaused(): boolean { return !this.annotating && this.input.gamePaused; }

  setMouseMode(mode: MouseMode) {
    if (this.viewOnly || this.application) return;
    this.input.setMode(mode);
    this.focus();
  }

  focus() {
    if (!this.appLocked && !this.disposed) this.input.focus();
  }
  private releaseAll() {
    for (const inp of this.inputs) inp.releaseAll();
  }
  private enqueue(events: InputEvent[], urgent: boolean) { this.input.enqueue(events, urgent); }

  private hevcTelemetryStatus(): string {
    const probed = hevcProbeStatus();
    if (probed.startsWith("supported:") && !store.get().decoders.includes("h265")) {
      return "runtime_fallback";
    }
    return probed;
  }

  private reportTelemetry() {
    if (this.sid === null || this.disposed) return;
    const vd = this.videoDebug ?? {};
    const sync = this.videoSync;
    const audioStats = this.audio?.stats ?? null;
    const hevcStatus = this.hevcTelemetryStatus();
    const telemetry: FrontendTelemetry = {
      ...(api.kind ? { frontendKind: api.kind } : {}),
      decodeMs: this.decodeMs ?? 0,
      ...(vd.decodeMaxMs !== undefined ? { decodeMaxMs: vd.decodeMaxMs } : {}),
      ...(vd.decodeQueueSize !== undefined ? { decodeQueueSize: vd.decodeQueueSize } : {}),
      ...(vd.renderMs !== undefined ? { renderMs: vd.renderMs } : {}),
      ...(vd.enhanceLevel !== undefined ? { enhanceLevel: vd.enhanceLevel } : {}),
      ...(vd.decoderCodec !== undefined ? { decoderCodec: vd.decoderCodec } : {}),
      ...(hevcStatus !== "unprobed" ? { hevcStatus } : {}),
      ...(vd.wsRttMs !== undefined && vd.wsRttMs !== null ? { wsRttMs: vd.wsRttMs } : {}),
      avSyncEnabled: this.avSync,
      ...(sync ? { avSyncVideoDelayMs: sync.videoDelayMs, avSyncExtraAudioMs: sync.extraMs } : {}),
      ...(sync && sync.skewMs !== null ? { avSyncSkewMs: sync.skewMs } : {}),
      audioEnabled: this.audioEnabled,
      ...(audioStats
        ? {
            audioBufferedMs: audioStats.bufferedMs,
            audioTargetMs: audioStats.targetMs,
            audioUnderruns: audioStats.underruns,
            audioSkips: audioStats.skips,
          }
        : {}),
    };
    void api.command?.({ cmd: "telemetry", sid: this.sid, telemetry })?.catch(() => {});
  }
}

interface Detached {
  wholeTab?: boolean;
  name: string;
  popout: Popout;
  input: RemoteInput;
  /** 只有桌面版的应用弹窗接管本机窗口的拖动和大小。 */
  app?: ApplicationWindow;
}

interface CursorImage {
  w: number;
  h: number;
  hx: number;
  hy: number;
  rgba: Uint8ClampedArray;
  made?: (CursorShape & { scale: number })[];
}

function sameView(a: StreamView[], b: StreamView[]): boolean {
  return a.length === b.length && a.every((v, i) => v.display === b[i].display && v.maxShort === b[i].maxShort);
}

function sameQuality(a: QualitySettings, b: QualitySettings): boolean {
  return a.fps === b.fps && a.bitrateKbps === b.bitrateKbps && a.maxShort === b.maxShort
    && a.adaptive === b.adaptive && a.codec === b.codec && a.rivVideoMask === b.rivVideoMask
    && !!a.drawCursor === !!b.drawCursor && !!a.videoPaused === !!b.videoPaused;
}
