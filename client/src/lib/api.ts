// 与 Rust 端的命令 / 数据结构一一对应。
//
// 控制台有两种运行方式，界面完全相同（见 Backend）。会话都走同一种 WebSocket（console.ts，协议见
// crates/airhand-link/src/console.rs），只是连的地方不同：
// * 桌面版：Tauri 窗口，连本程序只监听 127.0.0.1 的服务；窗口、我的设备这些走 invoke（backend/tauri.ts）；
// * 网页版：浏览器打开 airhand-web（web/）的端口，连它的 `/ws`（backend/web.ts）。
//
// 对会话的操作是 Command（与 Rust 的 airhand_link::controller::Command 相同，Android 也一样），
// 画面 / 光标 / 声音是媒体包（见 media.ts）。样例见 crates/airhand-link/tests/protocol.json。
//
// 和 Rust 之间的 JSON 全都是 camelCase：字段名、枚举值（"h264"、"android"、"quickSettings"），
// 带字段的联合类型用一个字段标明是哪一种（命令 cmd、事件和输入 type、问题和提示 kind）。
import { isTauri } from "@tauri-apps/api/core";
import { tauriBackend } from "./backend/tauri";
import { webBackend } from "./backend/web";
import type { MediaView, ViewOutput } from "./console";
import type { DevicePrefs } from "./device-prefs";
import type { EnhanceLevel } from "./enhance";
import type { LocalFiles } from "./files";
import type { GpuInfo, GpuPreference, GpuStatus } from "./gpu";
import type { Lang } from "./i18n";
import type { KeyboardSettings } from "./keyboard-settings";
import type { ScrollStyle } from "./scroll-style";

export type { GpuInfo, GpuPreference, GpuStatus };
export type Codec = "h264" | "h265" | "av1";

/** 与 airhand_proto::session::QualitySettings 对应 */
export interface QualitySettings {
  fps: number;
  bitrateKbps: number;
  /** 输出画面短边上限，0 = 原始分辨率 */
  maxShort: number;
  adaptive: boolean;
  codec: Codec;
  /**
   * 让对方把光标画进画面里（游戏模式，见 input.ts）。不是画质的一部分：由会话按鼠标模式在发出去的时候加上
   * （session.ts 的 effectiveSettings），保存的画质里没有它
   */
  drawCursor?: boolean;
}

/**
 * 鼠标模式（见 input.ts 和 airhand_proto::session 的"鼠标"）：
 * auto：平时跟着本机指针，对方隐藏光标时（游戏里转视角）自动锁定、发相对移动（默认）；
 * desktop：一直跟着本机指针，从不锁定；
 * game：锁定本机指针、一直发相对移动，对方把光标画进画面里
 */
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

/**
 * 一路画面看哪个显示器（airhand_proto::session::StreamView，见那里的"多屏"）：`display` 是 DisplayInfo.index，
 * `maxShort` 是按这一路显示的大小要的短边上限（0 = 不限，和画质设置里的取较严的）
 */
export interface StreamView {
  display: number;
  maxShort: number;
}

export type ServerState =
  | { state: "connecting" }
  | { state: "connected" }
  | { state: "disconnected"; reason: Problem };

/**
 * 显示给用户的问题，与 Rust 端 airhand_link::Problem 一一对应（JSON 以 kind 区分）。
 *
 * Rust 端只传类型，界面显示时才按当前语言变成文字（见 messages.ts 的 problemText），
 * 所以不会出现别的电脑或服务器的语言，切换语言时已显示的问题也会跟着变。
 * `detail` 是技术信息（英文），原样显示。
 */
export type Problem =
  // 与中转服务器的连接
  | { kind: "serverUnreachable"; detail: string }
  | { kind: "certMismatch" }
  | { kind: "incompatible"; server: number; client: number }
  | { kind: "serverLost"; detail: string }
  // 连接被控端
  | { kind: "notConnected" }
  | { kind: "invalidCode" }
  | { kind: "codeNotFound" }
  | { kind: "rateLimited" }
  | { kind: "hostBusy" }
  | { kind: "serverTimeout" }
  /** 重连时对方不在线（服务器确认过是之前连上的那台）：对方重新上线时会收到 onHostOnline */
  | { kind: "hostOffline" }
  | { kind: "guestRelayDisabled" }
  | { kind: "remoteControlDisabled" }
  | { kind: "doNotDisturb" }
  // 端到端加密（见 Rust 的 airhand_proto::handshake）
  /** 对方的身份（公钥）和记下的不一样：不自动重连，用户确认是对方重装之后输入配对码重新配对 */
  | { kind: "hostKeyChanged" }
  /** 对方要求配对码（第一次连这台电脑） */
  | { kind: "pairingRequired" }
  | { kind: "pairingFailed" }
  /** 对方暂停了配对（有人多次输错配对码） */
  | { kind: "pairingUnavailable" }
  /** 与对方的会话版本不兼容：peer 比 ours 大要更新本机，否则对方更新 */
  | { kind: "peerIncompatible"; peer: number; ours: number }
  /** 要开远程终端，对方不提供（手机，或者对方关掉了"允许远程终端"）：不自动重连 */
  | { kind: "terminalUnavailable" }
  // 会话
  | { kind: "hostEnded" }
  | { kind: "hostUnresponsive" }
  | { kind: "kicked" }
  | { kind: "codeChanged" }
  | { kind: "sessionEnded" }
  // 其它
  | { kind: "noSession" }
  | { kind: "noClipboardText" }
  | { kind: "failed"; detail: string }
  // 只在控制台里产生（Rust 端没有）
  /** 与控制端服务（桌面版：本程序；网页版：airhand-web）的连接断了 */
  | { kind: "consoleLost" }
  /** 浏览器不允许读取剪贴板 */
  | { kind: "clipboardBlocked" };

/** 被控端发来的提示，与 Rust 端 airhand_link::controller::NoticeView 对应 */
export type RemoteNotice =
  | { kind: "noDisplays" }
  | { kind: "wayland" }
  | { kind: "captureFailed"; detail: string }
  /** 屏幕采集恢复：撤下 captureFailed（本身不显示） */
  | { kind: "captureRecovered" }
  /** 被控端无法采集声音（只发给开着声音的控制端） */
  | { kind: "audioFailed"; detail: string }
  /** 声音采集恢复：撤下 audioFailed（本身不显示） */
  | { kind: "audioRecovered" }
  /** 被控端（macOS）缺少的系统权限；两项都为 false 表示已经全部授予 */
  | { kind: "missingPermissions"; screen: boolean; input: boolean }
  /** 对方 Mac 走 Wi-Fi、AWDL（隔空投送等用的 Wi-Fi 直连）开着，画面可能周期性地卡顿；active 为 false 时撤下 */
  | { kind: "awdl"; active: boolean }
  /** 对方电脑（Windows）被标记成了 Windows To Go，系统不给用硬件编码器，画面只能软件编码 */
  | { kind: "windowsToGo" };

export interface AppInfo {
  version: string;
  /** 中转服务器地址 */
  server: string;
  pinned: boolean;
  /** 被控端看到的本控制端名称（桌面版是计算机名） */
  hostname: string;
  lang: Lang;
  /** 配置文件（也保存着"我的设备"）的路径；网页版没有 */
  configPath?: string | null;
}

/** 中转服务器的设置（桌面版，与 Rust 的 config::ServerConfig 对应） */
export interface ServerConfig {
  /** 现在用的服务器地址 host:port */
  server: string;
  /** 固定的证书指纹（64 位小写十六进制）；"" = 不固定，第一次连接时记住服务器的证书 */
  fingerprint: string;
  /** 没有固定指纹时，第一次连上这个服务器时记住的证书指纹（还没连上过时为 null） */
  remembered: string | null;
  /** 编译进程序的地址和指纹（恢复默认用） */
  defaultServer: string;
  defaultFingerprint: string;
}

/** 桌面版：在控制台里改中转服务器的设置（网页版的服务器由部署时的环境变量决定，不能在页面里改） */
export interface ServerSettings {
  get(): Promise<ServerConfig>;
  /**
   * 保存（写进 config.toml），本机的被控端和控制台马上用新的设置重新连接：和控制台之间的连接会断开一下，
   * 会话自己重试。返回换好之后的设置
   */
  set(server: string, fingerprint: string): Promise<ServerConfig>;
}

/** 更新通道（与 Rust 的 update::Channel 对应）：正式版（默认）/ 也升级到预发布版（-rc.N） */
export type UpdateChannel = "stable" | "prerelease";

/** 找到的新版本（update::Release） */
export interface UpdateRelease {
  version: string;
  prerelease: boolean;
  /** 发布页面（更新说明、手动下载） */
  page: string;
}

/** 为什么没能更新（update::UpdateProblem）。detail 是技术信息（英文） */
export type UpdateProblem =
  | { kind: "network"; detail: string }
  | { kind: "corrupted" }
  | { kind: "declined" }
  | { kind: "noPermission" }
  | { kind: "install"; detail: string };

/** 自动更新的状态（update::UpdateStatus，只有桌面版） */
export type UpdateStatus = {
  /** 这个构建有更新源；没有时不显示更新的选项 */
  enabled: boolean;
  current: string;
  channel: UpdateChannel;
  autoCheck: boolean;
  /** 能自己装新版本；不能的话"更新"打开发布页面 */
  canInstall: boolean;
} & (
  | { state: "idle" | "checking" | "upToDate" }
  | { state: "available"; release: UpdateRelease }
  | { state: "downloading"; release: UpdateRelease; received: number; total: number }
  | { state: "installing"; release: UpdateRelease }
  | { state: "failed"; problem: UpdateProblem; release: UpdateRelease | null }
);

/** 桌面版的自动更新（由 Rust 做，见 src-tauri/src/update/） */
export interface Updates {
  status(): Promise<UpdateStatus>;
  /** 状态变了（包括在托盘菜单里操作的）。返回取消订阅的函数 */
  onChanged(cb: (s: UpdateStatus) => void): () => void;
  check(): Promise<void>;
  /** 下载、安装找到的新版本（不能自己装时打开发布页面） */
  install(): Promise<void>;
  /** 在浏览器里打开发布页面 */
  openPage(): Promise<void>;
  setChannel(channel: UpdateChannel): Promise<void>;
  setAutoCheck(on: boolean): Promise<void>;
}

/** "我的设备"里的一台：连接过的电脑（与 Rust 端 devices::Device 对应，保存在 config.toml 的 [[device]] 里） */
export interface SavedDevice {
  /** 6 位控制码 */
  code: string;
  /** 用户起的名字，null 表示用对方的设备名 */
  alias: string | null;
  /** 对方的设备名 */
  name: string;
  os: string;
  /** 重连凭证：对方不在线时等它上线，不算猜码 */
  resume: ResumeToken | null;
  /** 最后一次连上的时间（Unix 毫秒） */
  lastUsed: number;
  /** 上次用的画质 */
  quality: QualitySettings | null;
  /** 上次用的鼠标模式；没有（自动、之前的版本、网页版刚记下的）就是自动 */
  mouse?: MouseMode | null;
  /** 操作这台 Mac 时互换物理 Ctrl 和 Command 键，默认关闭 */
  swapCtrlCommand?: boolean;
  /** 对方的端到端加密公钥（64 位十六进制，第一次连上时记下）：之后只认它 */
  hostKey: string | null;
  /** 防窥、声音、麦克风、缩放、显示器等其余每台设备的独立配置 */
  prefs?: DevicePrefs | null;
  /** 自动解锁这台 Windows 主机时使用的本地纯数字 PIN（仅保存在控制端本机，绝不同步云端） */
  unlockPin?: string | null;
}

/**
 * 重连凭证（与 airhand_proto::signal::ResumeToken 对应，16 个字节）：连上时得到，会话断了之后重连时原样带上。
 * 带凭证的重连不会被服务器当成猜控制码而限速；对方不在线时回答 hostOffline，对方回来时通知 onHostOnline
 */
export type ResumeToken = number[];

export interface SessionInfo {
  sid: number;
  code: string;
  hostName: string;
  hostOs: string;
  resume: ResumeToken;
  /** 对方的端到端加密公钥：记进我的设备，下次连时带上（ConnectOptions.hostKey） */
  hostKey: string;
  /** 安全码：对方托盘里显示的是同一个 */
  safety: string;
  guestThrottled?: boolean;
}

/**
 * 怎样连这台电脑（除了控制码），开始时的画质和声音。与 Rust 的 airhand_link::controller::ConnectOptions 对应，
 * 三种界面的 connect 都是这些字段加上控制码
 */
export interface ConnectOptions {
  /** 重连凭证：之前连上时得到的，第一次连接时为 null */
  resume: ResumeToken | null;
  /** 之前记下的对方公钥：只认它（对不上是 hostKeyChanged） */
  hostKey: string | null;
  /** 配对码（对方要求配对时） */
  pairing: string | null;
  /** 开始时的画质：在端到端握手里交给对方，它一开始就按这个建编码器 */
  settings: QualitySettings;
  /** 开始时要不要声音（同上） */
  audio: boolean;
  /** 开始时看哪几个显示器（第 i 项是第 i 路画面）；不带、空的是只看主显示器（第一次连时还不知道对方有哪些显示器） */
  view?: StreamView[];
  /** 开始时要不要防窥模式：重连时带上现在的开关，对方的屏幕不会在重连的间隙里露出来；不带是不要 */
  privacy?: boolean;
  /** 终端会话（见 terminal.ts）：对方不传画面和声音，只开终端；不带是桌面会话 */
  terminal?: boolean;
  /** 开始时要不要自定义虚拟屏幕及分辨率 */
  virtualDisplay?: VirtualDisplayConfig;
}

/** 虚拟屏幕期望开关与自定义分辨率（width / height 为 0 或省略时表示自动） */
export interface VirtualDisplayConfig {
  on: boolean;
  width?: number;
  height?: number;
}

/** 终端的大小（字符数，airhand_proto::terminal::TermSize） */
export interface TermSize {
  cols: number;
  rows: number;
}

/**
 * 终端开不了的原因（airhand_proto::terminal::TermError）：unavailable = 对方开不了终端，noUser = 对方电脑没有人登录，
 * tooMany = 开的终端太多了，expired = 要接回的终端已经不在了，spawnFailed = 启动 shell 失败
 */
export type TermError = "unavailable" | "noUser" | "tooMany" | "expired" | "spawnFailed";

/**
 * 剪贴板里的文件的一项（airhand_proto::files::FileEntry）：公告里 path 只有一段（名称），列表里是相对被列的目录的几段。
 * 链接带着它指向的路径（分隔符是 /）
 */
export interface FileEntry {
  path: string[];
  kind: "file" | "dir" | "link";
  size: number;
  /** 修改时间（Unix 毫秒） */
  mtime: number | null;
  target?: string;
}

/** 剪贴板里的文件为什么传不了（airhand_proto::files::FileError） */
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

/** 被控端的平台，与 airhand_proto::session::Platform 对应（对方的版本更新、报了这边不认识的平台时是 linux） */
export type Platform = "windows" | "mac" | "linux" | "android" | "ios";

/**
 * 被控端能不能接本机的麦克风（airhand_proto::session::MicState）：unsupported = 那个平台还不支持；
 * noDriver = Windows 缺驱动 usbip-win2，preparing = 正在准备设备。
 * 用 Steam Streaming Microphone 的旧版本 Windows 被控端还会发：noDevice = 打开转发时可安装驱动，
 * steamMissing = 需要先安装 Steam，setupFailed = 驱动未就绪。
 */
export type MicState =
  | "unsupported"
  | "noDevice"
  | "ready"
  | "busy"
  | "failed"
  | "steamMissing"
  | "preparing"
  | "setupFailed"
  | "noDriver";

/**
 * 被控端的防窥模式（airhand_proto::session::PrivacyState）：unavailable = 对方没装虚拟显示器驱动（或不是为所有用户安装的），
 * Mac 没有允许辅助功能，notAllowed = 对方的设置不允许，starting = 正在打开（Windows 换成虚拟显示器），
 * failed = 刚才没能打开（已恢复原样）。
 */
export type PrivacyState = "unavailable" | "notAllowed" | "off" | "starting" | "on" | "failed";

/**
 * 被控端的自定义虚拟屏幕状态（airhand_proto::session::VirtualDisplayState）：
 * unavailable = 驱动不可用，off = 未开启，starting = 创建中，on = 已就绪，failed = 打开失败。
 */
export type VirtualDisplayState = "unavailable" | "off" | "starting" | "on" | "failed";

/**
 * 远程 Windows 自动解锁的结果状态（airhand_proto::session::UnlockState）：
 * unlocked = 已提交 PIN，notLocked = 未锁屏，failed = 被拒绝/桌面未离开安全桌面，
 * blocked = 当前是 UAC 等提权弹窗，unsupported = 主机不支持或非桌面 Windows。
 */
export type UnlockState = "unlocked" | "notLocked" | "failed" | "blocked" | "unsupported";

/**
 * 被控端能不能接本机的手柄（airhand_proto::session::GamepadSupport）：unsupported = 那个平台不支持（macOS），
 * noDriver = 缺驱动（Windows 没装 usbip-win2，Linux 没有 vhci-hcd / uinput），noPermission = Linux 上不能用 /dev/uinput，
 * failed = 插不上（下次用手柄时再试）。
 */
export type GamepadSupport = "unsupported" | "noDriver" | "noPermission" | "ready" | "failed";

/** 系统操作（手机的导航键等），与 airhand_proto::session::SystemAction 对应 */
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

export type SessionEvent =
  | {
      type: "hello";
      hostname: string;
      os: string;
      version: string;
      displays: DisplayInfo[];
      /** 第 0 路画面是哪个显示器 */
      current: number;
      /** 每一路画面是哪个显示器（第 i 项是第 i 路） */
      shown: number[];
      /** 对方最多能同时发几路画面（同时看几个显示器） */
      maxStreams: number;
      codecs: Codec[];
      platform: Platform;
      /** 能接收多点触摸（控制台用鼠标，不发触摸） */
      touch: boolean;
      /** 支持的系统操作 */
      actions: SystemAction[];
    }
  | { type: "displays"; displays: DisplayInfo[]; current: number; shown: number[] }
  | {
      type: "stats";
      fps: number;
      kbps: number;
      rttMs: number | null;
      /** 往返时延前后两次相差多少（平滑过），还没量过两次时为 null */
      jitterMs: number | null;
      /** 最近收到的画面里受丢包影响的占百分之几（等重传卡住过的，或者收到了却解不了、跳过的） */
      stallPct: number;
      width: number;
      height: number;
      frames: number;
      /** 画面是从直连来的（两台设备之间打通的路，不经过服务器） */
      direct: boolean;
    }
  /** 第 stream 路画面的编码器 */
  | { type: "encoder"; stream: number; codec: Codec; name: string; hardware: boolean; width: number; height: number }
  | { type: "notice"; notice: RemoteNotice }
  /** 被控端复制的文本（只有网页版会收到，由 backend/web.ts 处理） */
  | { type: "clipboard"; text: string }
  /** 被控端能不能接本机的麦克风：会话开始时一次，之后有变化再来；对方的版本旧时没有。detail：出错时的技术信息 */
  | { type: "mic"; state: MicState; detail: string | null }
  /** 被控端的防窥模式：会话开始时一次，之后有变化再来；对方不支持（Linux、手机、版本旧）时没有。detail：没能打开的原因 */
  | { type: "privacy"; state: PrivacyState; detail: string | null }
  /** 自定义虚拟屏幕状态与所分配显示器序号：支持虚拟屏幕的桌面被控端会发送 */
  | { type: "virtualDisplay"; state: VirtualDisplayState; display: number | null; width: number; height: number; detail: string | null }
  /** 自动输入预置 Windows Hello PIN 解锁的结果：仅桌面 Windows 被控端在收到 unlockPin 后发送 */
  | { type: "unlock"; state: UnlockState; detail?: string | null }
  /** 被控端能不能接本机的手柄：会话开始时一次，之后有变化再来；对方不能接（手机、版本旧）时没有。detail：出错时的技术信息 */
  | { type: "gamepad"; state: GamepadSupport; detail: string | null }
  /** 游戏让第 pad 个手柄震动：大马达、小马达 0-255，照着震到下一次；都是 0 是停下 */
  | { type: "rumble"; pad: number; large: number; small: number }
  /** 被控端复制了文件（只有网页版会收到；桌面版直接放进本机剪贴板）：要内容时用 remoteList / remoteRead 取 */
  | { type: "clipboardFiles"; clip: number; items: FileEntry[] }
  /** 剪贴板里的文件传不了（被控端那边的、这边的）：哪个文件、为什么 */
  | { type: "fileError"; name: string; error: FileError }
  /**
   * 终端开好了 / 接回来了（resumed）：token 是断线重连之后接回它用的，offset 是接下来的输出从第几个字节开始
   * （接回来的比要的晚：中间丢了一段）
   */
  | { type: "terminalOpened"; term: number; token: string; offset: number; resumed: boolean }
  /** 终端的输出（解好的文字）。bytes：这些文字是几个字节，显示了就加到收到的位置上（确认、接回终端用） */
  | { type: "terminalOutput"; term: number; data: string; bytes: number }
  /** 终端里的程序退出了（输出都已经来了） */
  | { type: "terminalExited"; term: number; code: number | null }
  /** 终端开不了、接不回来 */
  | { type: "terminalFailed"; term: number; error: TermError; detail: string | null }
  | { type: "closed"; reason: Problem; retry: boolean };

export type MouseButton = "left" | "right" | "middle" | "back" | "forward";

export type TouchPhase = "down" | "move" | "up" | "cancel";

/** 与 airhand_proto::session::InputEvent 对应（以 type 区分） */
export type InputEvent =
  /** 移到这个位置（0..1，相对第 stream 路画面；第 0 路不写） */
  | { type: "mouseMove"; x: number; y: number; stream?: number }
  /** 相对移动（被控端光标隐藏时，例如游戏里转视角）：鼠标的原始计数，约等于被控端的像素 */
  | { type: "mouseDelta"; dx: number; dy: number }
  | { type: "mouseButton"; button: MouseButton; down: boolean }
  | { type: "wheel"; dx: number; dy: number }
  | { type: "key"; code: string; down: boolean }
  | { type: "text"; text: string }
  /** 触摸点（只发给能接收触摸的被控端；控制台用鼠标，不发） */
  | { type: "touch"; id: number; phase: TouchPhase; x: number; y: number }
  | { type: "system"; action: SystemAction }
  | { type: "releaseAll" }
  /**
   * 第 pad 个手柄现在的样子（同 XInput 的 XINPUT_GAMEPAD）：buttons 是 XInput 的位，扳机 0-255，摇杆 -32768..32767、
   * Y 向上为正。是 0 的可以不写。只发给说了能接手柄的被控端（见 gamepad.ts）
   */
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
  /** 第 pad 个手柄拔掉了：被控端拔掉对应的虚拟手柄 */
  | { type: "gamepadRemoved"; pad: number };

/** 对会话的操作，与 airhand_link::controller::Command 对应（JSON 以 cmd 区分） */
export type Command =
  | { cmd: "input"; sid: number; events: InputEvent[] }
  | { cmd: "settings"; sid: number; settings: QualitySettings }
  /** 请被控端马上给第 stream 路画面编一个关键帧（不写是第 0 路） */
  | { cmd: "keyframe"; sid: number; stream?: number }
  /** 只看被控端的第 index 个显示器 */
  | { cmd: "display"; sid: number; index: number }
  /** 看被控端的哪几个显示器：第 i 项是第 i 路画面（多屏同时显示） */
  | { cmd: "view"; sid: number; streams: StreamView[] }
  /** 开启 / 关闭被控端的声音 */
  | { cmd: "audio"; sid: number; enabled: boolean }
  /** 打开 / 关闭本机的麦克风（打开之后 Worker 把编好的声音包发给控制端服务，见 media.ts 的 micMessage） */
  | { cmd: "mic"; sid: number; enabled: boolean }
  /** 打开 / 关闭被控端的防窥模式（对方的显示器黑屏、键盘鼠标不起作用） */
  | { cmd: "privacy"; sid: number; on: boolean }
  /** 打开 / 关闭自定义虚拟屏幕并可选设置分辨率（0×0 表示自动） */
  | { cmd: "virtualDisplay"; sid: number; on: boolean; width?: number; height?: number }
  /** 自动解锁远程 Windows 锁屏界面（纯数字 Windows Hello PIN，绝不写进日志） */
  | { cmd: "unlockPin"; sid: number; pin: string }
  /** 把这里复制的文本发给被控端（网页版：浏览器自己读剪贴板） */
  | { cmd: "clipboard"; sid: number; text: string }
  /** 打开 / 关闭剪贴板同步 */
  | { cmd: "clipboardSync"; sid: number; enabled: boolean }
  /** 这里的剪贴板换成了文件以外的东西：之前公告的文件不再是最新的（网页版） */
  | { cmd: "clipboardCleared"; sid: number }
  /** 收到了第 seq 帧画面（累积确认；控制台的 Worker 收到画面时自己发，走二进制，见 ack.ts） */
  | { cmd: "ack"; sid: number; seq: number; stream?: number }
  | { cmd: "disconnect"; sid: number }
  /** 开一个终端（终端会话里，term 由这边分配：不叫 id，控制台的命令里 id 是请求的编号）；带着 resume 是接回断线前的那个（token 和收到了哪里） */
  | { cmd: "terminalOpen"; sid: number; term: number; size: TermSize; resume?: { token: string; offset: number } }
  /** 终端的输入（键盘、粘贴） */
  | { cmd: "terminalInput"; sid: number; term: number; data: string }
  | { cmd: "terminalResize"; sid: number; term: number; size: TermSize }
  /** 显示了到 offset 为止的输出（累积） */
  | { cmd: "terminalAck"; sid: number; term: number; offset: number }
  /** 关掉终端（结束里面的程序） */
  | { cmd: "terminalClose"; sid: number; term: number };

/** 桌面版的弹出窗口（Tauri 窗口，按 label 找到它，见 src-tauri/src/popout.rs） */
export interface PopoutFrames {
  setFullscreen(label: string, on: boolean): Promise<void>;
  isFullscreen(label: string): Promise<boolean>;
  /** 把窗口拿到前面（最小化了的先还原） */
  focus(label: string): Promise<void>;
  close(label: string): Promise<void>;
}

/** 控制台与控制端服务之间的通道。会话的部分两种运行方式共用（console.ts 的 ConsoleLink） */
export interface Backend {
  /** desktop = 桌面版（Tauri 窗口）；web = 网页版（浏览器） */
  readonly kind: "desktop" | "web";
  appInfo(): Promise<AppInfo>;
  serverStatus(): Promise<ServerState>;
  /** 返回取消订阅的函数 */
  onServerStatus(cb: (s: ServerState) => void): () => void;
  /** 会话的画面：canvas 交给 Worker 绘制（之后主线程不能再画它），`out` 收它的消息 */
  view(canvas: HTMLCanvasElement, out: ViewOutput): MediaView;
  /**
   * 连接。`opts`：重连凭证、记下的对方公钥、配对码、开始时的画质和声音（见 ConnectOptions）；
   * `view`：画面和声音交给它（终端会话没有）；`onEvent`：会话事件；`clipboard`：开始时是否同步剪贴板
   */
  connect(
    code: string,
    opts: ConnectOptions,
    view: MediaView | null,
    onEvent: (ev: SessionEvent) => void,
    clipboard: boolean,
  ): Promise<SessionInfo>;
  /** 在等的被控端（connect 返回过 hostOffline）重新上线了，参数是控制码（数字）。返回取消订阅的函数 */
  onHostOnline(cb: (code: number) => void): () => void;
  /** 对会话的操作（画面的确认由 Worker 在收到画面时自己发） */
  command(c: Command): Promise<void>;
  /** 读取本机剪贴板文本（用于"作为按键输入"） */
  localClipboardText(): Promise<string>;
  /** 切换界面语言（桌面版同时作用于托盘菜单） */
  setLanguage(lang: Lang): Promise<void>;
  /** 语言被切换（包括在托盘菜单里切换） */
  onLangChanged(cb: (lang: Lang) => void): () => void;
  /** 让窗口全屏（桌面版；网页版只有网页全屏，什么也不做） */
  setWindowFullscreen(on: boolean): Promise<void>;
  /** 窗口退出了全屏（例如按了系统快捷键） */
  onWindowFullscreenExit(cb: () => void): () => void;
  /**
   * 把系统指针移到主窗口网页里的 (x, y)（CSS 像素），见 scroll-style.ts 的边缘模式。只有桌面版（网页不能移动系统指针）；
   * 系统不让移（Linux 的 Wayland）时 reject
   */
  readonly warpPointer?: (x: number, y: number) => Promise<void>;
  /**
   * 弹出窗口（把对方的一个显示器放到单独的窗口里，见 popout.ts）的全屏、关闭：桌面版按窗口的 label 由 Rust 处理
   * （网页全屏不会让 WebView2 的窗口变大，window.close 在 macOS、Linux 上关不掉窗口）；网页版没有，用浏览器自己的
   */
  readonly popouts?: PopoutFrames;
  /** 我的设备（桌面版：config.toml 里的）。返回 null 表示不能保存（网页版：只在本页面的内存里） */
  loadDevices(): Promise<SavedDevice[] | null>;
  /** 保存整个列表 */
  saveDevices(devices: SavedDevice[]): Promise<void>;
  /**
   * 剪贴板里的文件（见 files.ts）。这里复制的文件（粘贴到画面上、拖到画面上的）公告给被控端，它粘贴时才来取
   * （由 `files` 读）；桌面版的本机剪贴板由 Rust 端自己同步，只有拖放走这里
   */
  offerFiles(sid: number, files: LocalFiles): Promise<void>;
  /** 被控端复制的文件（clipboardFiles 事件）：列出目录 */
  remoteList(sid: number, clip: number, path: string[], recursive: boolean): Promise<FileEntry[]>;
  /** 被控端复制的文件：从 offset 开始最多读 len 字节（`file` 是这边选的编号，一个文件一个；读完了 remoteClose） */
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
  /** 桌面版的无边框窗口（标题栏和窗口按钮由界面自己画）；网页版在浏览器里，为 null */
  readonly frame: WindowFrame | null;
  /** 自动更新（只有桌面版；网页控制台随 Docker 镜像更新） */
  readonly updates?: Updates;
  /** 改中转服务器的设置（只有桌面版） */
  readonly serverSettings?: ServerSettings;
  /** 编码显卡选择（只有桌面版） */
  readonly gpuSettings?: GpuSettings;
  /** 账号与云端设备（桌面版与网页控制台） */
  readonly account?: AccountBackend;
  /** 客户端设置（常规显示、热键与键盘映射、安全与锁屏、网络代理、被控端运行控制） */
  readonly settings?: ClientSettingsBackend;
  /** 云端已绑定被控端上下线状态推送 */
  onDeviceStatus(cb: (u: DeviceStatusUpdate) => void): () => void;
  /** 信令握手 / 认证响应中服务器宣告的元信息（apiUrl 与账号） */
  onServerMeta(cb: (m: ServerMeta) => void): () => void;
}

export interface DisplaySettings {
  enhance: EnhanceLevel;
  localCursor: boolean;
  scrollStyle: ScrollStyle;
}

export type PairingRefresh = "never" | "afterSession" | "hourly" | "daily" | "weekly";

export interface SecuritySettingsView {
  allowRemoteControl: boolean;
  pairingRefresh: PairingRefresh;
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
  pairingUpdatedAt: number;
}

export interface SecuritySettingsPatch {
  allowRemoteControl: boolean;
  pairingRefresh: PairingRefresh;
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
}

export interface ProxySettingsInput {
  mode: ProxyMode;
  host: string;
  port: number;
  username: string;
  password?: string | null;
  noProxy: string;
}

export interface ProxyTestResult {
  ok: boolean;
  rttMs: number | null;
  udpSupported: boolean | null;
  message: string;
}

export interface HostRuntimeView {
  code: number | null;
  pairing: string | null;
  pairingLocked: boolean;
  paired: number;
  activeControllers: number;
  serviceMode: boolean;
  autostart: boolean | null;
  preventSleep: boolean | null;
  pauseAwdl: boolean | null;
  supportsPrivacyMode: boolean;
}

export interface AllSettingsSnapshot {
  display: DisplaySettings;
  keyboard: KeyboardSettings;
  security: SecuritySettingsView;
  proxy: ProxySettingsView;
  host: HostRuntimeView;
}

export type HostSettingsAction =
  | "kickAll"
  | "newCode"
  | "newPairingCode"
  | "forgetPaired"
  | "setAutostart"
  | "setPreventSleep"
  | "setPauseAwdl"
  | "repairAwdl";

export interface ClientSettingsBackend {
  get(): Promise<AllSettingsSnapshot>;
  onChanged(cb: (s: AllSettingsSnapshot) => void): () => void;
  setDisplay(display: DisplaySettings): Promise<DisplaySettings>;
  setKeyboard(keyboard: KeyboardSettings): Promise<KeyboardSettings>;
  setSecurity?(patch: SecuritySettingsPatch): Promise<SecuritySettingsView>;
  setLockPassword(currentPassword: string | null, newPassword: string | null): Promise<SecuritySettingsView>;
  verifyLockPassword(password: string): Promise<LockVerifyResult>;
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

export interface AccountState {
  server: string;
  apiUrl: string | null;
  resolvedApiUrl: string | null;
  signedIn: boolean;
  user: AccountUser | null;
  hostBound: BoundAccount | null;
  pendingTicket: boolean;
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

export interface OwnedDevice {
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
  openPortal(): Promise<void>;
  bindHost?(alias?: string): Promise<OwnedDevice>;
  unbindHost?(): Promise<AccountState>;
  listDevices(): Promise<CloudDevicesSnapshot>;
  updateOwned(id: string, patch: UpdateDevicePatch): Promise<OwnedDevice>;
  unbindOwned(id: string): Promise<void>;
  upsertSaved(input: UpsertSavedDeviceInput): Promise<CloudSavedDevice>;
  updateSaved(id: string, patch: UpdateDevicePatch): Promise<CloudSavedDevice>;
  deleteSaved(id: string): Promise<void>;
  createGroup(name: string, sortOrder?: number): Promise<DeviceGroup>;
  updateGroup(id: string, name?: string, sortOrder?: number): Promise<DeviceGroup>;
  deleteGroup(id: string): Promise<void>;
}

/** 无边框窗口的操作。拖动和双击最大化由 Tauri 按 data-tauri-drag-region 处理 */
export interface WindowFrame {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  isMaximized(): Promise<boolean>;
  /** 窗口大小变化（包括最大化 / 还原）。返回取消订阅的函数 */
  onResized(cb: () => void): () => void;
  /** 请求关闭：和点系统的关闭按钮、Alt+F4 一样，先经过 onCloseRequested */
  close(): Promise<void>;
  /** 直接关闭，不再询问（关闭控制台 = 断开所有会话；本机的被控端不受影响） */
  destroy(): Promise<void>;
  /** 用户要关闭窗口：回调返回 false 时先不关（界面询问之后再调用 destroy）。返回取消订阅的函数 */
  onCloseRequested(cb: () => boolean): () => void;
}

export const api: Backend = isTauri() ? tauriBackend() : webBackend();

/** Rust 命令失败时返回的是 Problem；其它异常（例如前端自己抛出的）包装成 failed */
export function toProblem(e: unknown): Problem {
  if (typeof e === "object" && e !== null && typeof (e as { kind?: unknown }).kind === "string") return e as Problem;
  return { kind: "failed", detail: e instanceof Error ? e.message : String(e) };
}
