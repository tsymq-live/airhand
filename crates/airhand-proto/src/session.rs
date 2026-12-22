use std::net::SocketAddr;
use std::time::Duration;

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

use crate::SessionLane;
use crate::cbor::open_enum;
use crate::files::FileMsg;
use crate::terminal::{TermEvent, TermRequest};

#[derive(Encode, Decode, Clone)]
pub enum HostMsg {
    /// 0 代的 Available 公布能力。只有收到本端请求那一代的 Streaming，控制端才送图。
    #[n(26)]
    Camera {
        #[n(0)]
        generation: u32,
        #[n(1)]
        state: CameraState,
    },
    #[n(27)]
    Annotation { #[n(0)] generation: u32 },
    #[n(0)]
    Hello(#[n(0)] HostHello),
    #[n(1)]
    Displays {
        #[n(0)]
        displays: Vec<DisplayInfo>,
        #[n(1)]
        shown: Vec<u8>,
    },
    #[n(2)]
    Notice(#[cbor(n(0), with = "crate::cbor::opt", has_nil)] Option<Notice>),
    #[n(3)]
    Encoder(#[n(0)] EncoderInfo),
    #[n(4)]
    Cursor {
        #[n(0)]
        visibility: CursorVisibility,
        #[n(1)]
        shape: Option<CursorRef>,
    },
    #[n(5)]
    Clipboard {
        #[n(0)]
        text: String,
    },
    #[n(6)]
    Bye(#[n(0)] ByeReason),
    #[n(7)]
    CursorImage {
        #[n(0)]
        reference: CursorRef,
        #[n(1)]
        image: CursorShape,
    },
    #[n(8)]
    Direct(#[n(0)] DirectOffer),
    #[n(9)]
    Mic {
        #[n(0)]
        state: MicState,
        #[n(1)]
        detail: Option<String>,
    },
    #[n(10)]
    Files(#[cbor(n(0), with = "crate::cbor::opt", has_nil)] Option<FileMsg>),
    #[n(11)]
    Privacy {
        #[n(0)]
        state: PrivacyState,
        #[n(1)]
        detail: Option<String>,
    },
    #[n(12)]
    Gamepad {
        #[n(0)]
        state: GamepadSupport,
        #[n(1)]
        detail: Option<String>,
    },
    #[n(13)]
    Rumble {
        #[n(0)]
        pad: u8,
        #[n(1)]
        large: u8,
        #[n(2)]
        small: u8,
    },
    #[n(14)]
    Terminal(#[cbor(n(0), with = "crate::cbor::opt", has_nil)] Option<TermEvent>),
    #[n(15)]
    VirtualDisplay {
        #[n(0)]
        state: VirtualDisplayState,
        #[n(1)]
        display: Option<u8>,
        #[n(2)]
        width: u32,
        #[n(3)]
        height: u32,
        #[n(4)]
        detail: Option<String>,
    },
    #[n(16)]
    Unlock {
        #[n(0)]
        state: UnlockState,
        #[n(1)]
        detail: Option<String>,
    },
    /// 画面和声音当前用哪条路。初始走中转，直连接上和每次换路时从可靠控制通道同步。
    #[n(20)]
    MediaPath {
        #[n(0)]
        direct: bool,
    },
    /// 设备操作会话的唯一回复，不发 Hello 或媒体。
    #[n(21)]
    DeviceAction(#[n(0)] DeviceActionStatus),
    /// 支持本机输出静音的被控端先发一次（两个值都是 false）。`on` 是本会话的请求，
    /// `failed` 表示请求还在，但没能静音，正在重试。多个会话都请求时，最后一个释放才恢复。
    #[n(22)]
    HostMute {
        #[n(0)]
        on: bool,
        #[n(1)]
        failed: bool,
    },
    /// 应用会话：选择时是可选窗口列表，选中后只报告该窗口。first_seq 是该窗口的首帧序号，
    /// 控制和视频通道独立到达，换窗口时不能把上一窗口的在途帧显示在新窗口里。
    #[n(19)]
    Applications {
        #[n(0)]
        state: ApplicationState,
        #[n(1)]
        windows: Vec<AppWindow>,
        #[n(2)]
        first_seq: u32,
    },
}

/// id 仅限本次会话和本次列举，不是系统窗口句柄。
#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AppWindow {
    #[n(0)]
    pub id: u32,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub width: u32,
    #[n(3)]
    pub height: u32,
    /// 只在选中后提供。旧被控端没有此项，控制端只能在本地等比缩放。
    #[n(4)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<AppFrame>,
}

/// 窗口自身的标题栏命中区域（相对于采集画面，物理像素），不暴露桌面位置或 HWND。
#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppFrame {
    #[n(0)]
    pub resizable: bool,
    #[n(1)]
    pub maximized: bool,
    #[n(2)]
    pub caption_height: u32,
    /// 可拖动的水平区间 [left, right)，不包括标签页和窗口按钮。
    #[n(3)]
    pub drag: Vec<[u32; 2]>,
}

open_enum! {
    pub enum ApplicationState {
        Choose = 0 => "choose",
        Closed = 1 => "closed",
        Locked = 2 => "locked",
        Active = 3 => "active",
        Inactive = 4 => "inactive",
        Minimized = 5 => "minimized",
        Failed = 6 => "failed",
    }
}

open_enum! {
    pub enum DeviceActionStatus {
        /// 被控端已提交请求，不保证系统最终完成关机等操作。
        Accepted = 0 => "accepted",
        Unavailable = 1 => "unavailable",
        Failed = 2 => "failed",
    }
}

impl std::fmt::Debug for HostMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Hello(h) => f.debug_tuple("Hello").field(h).finish(),
            Self::Displays { displays, shown } => f
                .debug_struct("Displays")
                .field("displays", displays)
                .field("shown", shown)
                .finish(),
            Self::Notice(n) => f.debug_tuple("Notice").field(n).finish(),
            Self::Encoder(e) => f.debug_tuple("Encoder").field(e).finish(),
            Self::Cursor { visibility, shape } => f
                .debug_struct("Cursor")
                .field("visibility", visibility)
                .field("shape", shape)
                .finish(),
            Self::Clipboard { text } => f
                .debug_struct("Clipboard")
                .field("text_len", &text.len())
                .finish(),
            Self::Bye(r) => f.debug_tuple("Bye").field(r).finish(),
            Self::CursorImage { reference, image } => f
                .debug_struct("CursorImage")
                .field("reference", reference)
                .field("image", image)
                .finish(),
            Self::Direct(d) => f.debug_tuple("Direct").field(d).finish(),
            Self::Mic { state, detail } => f
                .debug_struct("Mic")
                .field("state", state)
                .field("detail", detail)
                .finish(),
            Self::Files(files) => f.debug_tuple("Files").field(files).finish(),
            Self::Privacy { state, detail } => f
                .debug_struct("Privacy")
                .field("state", state)
                .field("detail", detail)
                .finish(),
            Self::Gamepad { state, detail } => f
                .debug_struct("Gamepad")
                .field("state", state)
                .field("detail", detail)
                .finish(),
            Self::Rumble { pad, large, small } => f
                .debug_struct("Rumble")
                .field("pad", pad)
                .field("large", large)
                .field("small", small)
                .finish(),
            Self::Terminal(t) => f.debug_tuple("Terminal").field(t).finish(),
            Self::VirtualDisplay {
                state,
                display,
                width,
                height,
                detail,
            } => f
                .debug_struct("VirtualDisplay")
                .field("state", state)
                .field("display", display)
                .field("width", width)
                .field("height", height)
                .field("detail", detail)
                .finish(),
            Self::Unlock { state, detail } => f
                .debug_struct("Unlock")
                .field("state", state)
                .field("detail", detail)
                .finish(),
            Self::MediaPath { direct } => f
                .debug_struct("MediaPath")
                .field("direct", direct)
                .finish(),
            Self::DeviceAction(s) => f.debug_tuple("DeviceAction").field(s).finish(),
            Self::Camera { generation, state } => f.debug_tuple("Camera").field(generation).field(state).finish(),
            Self::Annotation { generation } => f.debug_tuple("Annotation").field(generation).finish(),
            Self::HostMute { on, failed } => f
                .debug_struct("HostMute")
                .field("on", on)
                .field("failed", failed)
                .finish(),
            Self::Applications {
                state,
                windows,
                first_seq,
            } => f
                .debug_struct("Applications")
                .field("state", state)
                .field("windows", windows)
                .field("first_seq", first_seq)
                .finish(),
        }
    }
}

open_enum! {
    /// 被控端能不能接手柄（见模块说明的"手柄"）。不认识的值（对方版本新增的）控制端当作不支持
    pub enum GamepadSupport {
        /// 这台被控端的平台不支持（例如 macOS）
        Unsupported = 0 => "unsupported",
        /// 缺驱动：Windows 没有装 usbip-win2；Linux 既没有 vhci-hcd 也没有 uinput
        NoDriver = 1 => "noDriver",
        /// 没有权限：Linux 上 Airhand 不能用 `/dev/uinput`（也不是 root，用不了 vhci-hcd）
        NoPermission = 2 => "noPermission",
        /// 能接
        Ready = 3 => "ready",
        /// 插不上（detail 给出原因），下次用到手柄时被控端再试
        Failed = 4 => "failed",
    }
}

pub const MAX_GAMEPADS: u8 = 4;

pub mod gamepad_buttons {
    pub const DPAD_UP: u16 = 0x0001;
    pub const DPAD_DOWN: u16 = 0x0002;
    pub const DPAD_LEFT: u16 = 0x0004;
    pub const DPAD_RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LEFT_THUMB: u16 = 0x0040;
    pub const RIGHT_THUMB: u16 = 0x0080;
    pub const LEFT_SHOULDER: u16 = 0x0100;
    pub const RIGHT_SHOULDER: u16 = 0x0200;
    pub const GUIDE: u16 = 0x0400;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

pub const MAX_VIRTUAL_DISPLAYS: usize = 4;
pub const VIRTUAL_MIN_WIDTH: u32 = 640;
pub const VIRTUAL_MAX_WIDTH: u32 = 7680;
pub const VIRTUAL_MIN_HEIGHT: u32 = 480;
pub const VIRTUAL_MAX_HEIGHT: u32 = 4320;

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct VirtualDisplayConfig {
    #[serde(default)]
    #[n(0)]
    pub on: bool,
    #[serde(default)]
    #[n(1)]
    pub width: u32,
    #[serde(default)]
    #[n(2)]
    pub height: u32,
    /// Windows virtual display DPI percentage. Absent means inherit the primary display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[n(3)]
    pub scale: Option<u16>,
    /// Optional desktop edge: 1 left, 2 right, 3 above, 4 below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[n(4)]
    pub position: Option<u8>,
}

impl VirtualDisplayConfig {
    pub fn sanitized(self) -> Self {
        let (width, height) = if self.width == 0 || self.height == 0 {
            (0, 0)
        } else {
            (
                self.width.clamp(VIRTUAL_MIN_WIDTH, VIRTUAL_MAX_WIDTH) & !1,
                self.height.clamp(VIRTUAL_MIN_HEIGHT, VIRTUAL_MAX_HEIGHT) & !1,
            )
        };
        Self {
            on: self.on,
            width,
            height,
            position: self.position.filter(|p| (1..=4).contains(p)),
            scale: self.scale.filter(|v| matches!(*v, 100 | 125 | 150 | 175 | 200)),
        }
    }

    pub fn resolution(self) -> Option<(u32, u32)> {
        let s = self.sanitized();
        (s.width > 0 && s.height > 0).then_some((s.width, s.height))
    }
}

open_enum! {
    /// 被控端的虚拟屏幕状态。不认识的值（对方版本新增的）控制端当作不支持
    pub enum VirtualDisplayState {
        Unavailable = 0 => "unavailable",
        Off = 1 => "off",
        Starting = 2 => "starting",
        On = 3 => "on",
        Failed = 4 => "failed",
    }
}

pub const UNLOCK_PIN_MIN_LEN: usize = 4;
pub const UNLOCK_PIN_MAX_LEN: usize = 64;

pub fn valid_unlock_pin(pin: &str) -> bool {
    (UNLOCK_PIN_MIN_LEN..=UNLOCK_PIN_MAX_LEN).contains(&pin.len())
        && pin.bytes().all(|b| b.is_ascii_digit())
}

open_enum! {
    /// Windows 被控端自动解锁结果。不认识的值（对方版本新增的）控制端按不支持对待
    pub enum UnlockState {
        /// 解锁成功
        Unlocked = 0 => "unlocked",
        /// 当前桌面本就未锁屏（包括 UAC 界面等）
        NotLocked = 1 => "notLocked",
        /// 解锁失败（PIN 未被接受或超时仍处于锁屏）
        Failed = 2 => "failed",
        /// 已阻止（同一锁屏周期内失败熔断、UAC 激活或锁屏状态不确定）
        Blocked = 3 => "blocked",
        /// 当前被控端不支持自动解锁（非 Windows 或非系统服务安装）
        Unsupported = 4 => "unsupported",
    }
}

open_enum! {
    /// 被控端的防窥模式（见模块说明的"防窥模式"）。不认识的值（对方版本新增的）控制端当作不支持
    pub enum PrivacyState {
        /// 这台被控端还不能开：Windows 所选方式需要的驱动、系统版本或权限不满足；
        /// macOS 没有允许 Airhand 使用"辅助功能"（挡住本机的键盘鼠标要用到）
        Unavailable = 0 => "unavailable",
        /// 被控端的设置不允许
        NotAllowed = 1 => "notAllowed",
        /// 能开，现在关着
        Off = 2 => "off",
        /// 正在打开或等待恢复（Windows 隐私屏保无法覆盖安全桌面）
        Starting = 3 => "starting",
        /// 开着：本机桌面已隔离或遮盖，本机的键盘鼠标不起作用
        On = 4 => "on",
        /// 刚才没能打开（已经恢复原样），detail 给出原因
        Failed = 5 => "failed",
        /// 桌面已遮盖，但本机键鼠也能操作（Windows 隐私屏保优先使用 USB HID）。
        ScreenOnly = 6 => "screenOnly",
    }
}

open_enum! {
    /// 被控端的虚拟麦克风（见模块说明的"麦克风"）。不认识的值（对方版本新增的）控制端当作接不了
    pub enum MicState {
        /// 这台被控端的平台还不支持
        Unsupported = 0 => "unsupported",
        /// 能接：控制端打开麦克风之后，声音放进虚拟麦克风
        Ready = 1 => "ready",
        /// 另一个控制端正在用它（同一时刻只给一个）
        Busy = 2 => "busy",
        /// 打不开（例如被别的程序独占了），被控端在重试
        Failed = 3 => "failed",
        /// 正在创建、打开虚拟麦克风，或者等系统发布它的录音设备
        Preparing = 4 => "preparing",
        /// 缺驱动：Windows 被控端没有装 usbip-win2（虚拟麦克风是经它插上的 USB 麦克风，和手柄共用）。
        /// 装好之后不用重启 Airhand，被控端定时再看。detail 给出原因
        NoDriver = 5 => "noDriver",
    }
}

pub const NAT_UNKNOWN: u8 = 0;
pub const NAT_OPEN: u8 = 1;
pub const NAT_CONE: u8 = 2;
pub const NAT_SYMMETRIC_SEQ: u8 = 3;
pub const NAT_SYMMETRIC_RAND: u8 = 4;

#[derive(Encode, Decode, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirectNatInfo {
    #[n(0)]
    pub kind: u8,
    #[n(1)]
    pub port_delta: i32,
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct DirectOffer {
    #[n(0)]
    pub round: u32,
    #[n(1)]
    pub addrs: Vec<SocketAddr>,
    #[cbor(n(2), with = "minicbor::bytes")]
    pub cert: [u8; 32],
    #[n(3)]
    pub nat: DirectNatInfo,
}

pub const MAX_DIRECT_ADDRS: usize = 16;

impl HostMsg {
    pub fn lane(&self) -> SessionLane {
        match self {
            HostMsg::Files(Some(m)) => m.lane(),
            HostMsg::CursorImage { .. } | HostMsg::Clipboard { .. } => SessionLane::Bulk,
            HostMsg::Files(None) => SessionLane::Control,
            HostMsg::Hello(_)
            | HostMsg::Applications { .. }
            | HostMsg::DeviceAction(_)
            | HostMsg::Displays { .. }
            | HostMsg::Notice(_)
            | HostMsg::Encoder(_)
            | HostMsg::Cursor { .. }
            | HostMsg::Bye(_)
            | HostMsg::Direct(_)
            | HostMsg::MediaPath { .. }
            | HostMsg::Mic { .. }
            | HostMsg::Camera { .. }
            | HostMsg::Annotation { .. }
            | HostMsg::HostMute { .. }
            | HostMsg::Privacy { .. }
            | HostMsg::Gamepad { .. }
            | HostMsg::Rumble { .. }
            | HostMsg::Terminal(_)
            | HostMsg::VirtualDisplay { .. }
            | HostMsg::Unlock { .. } => SessionLane::Control,
        }
    }
}

pub(crate) fn is_zero(v: &u8) -> bool {
    *v == 0
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    #[n(0)]
    NoDisplays,
    #[n(1)]
    Wayland,
    #[n(2)]
    CaptureFailed {
        #[n(0)]
        detail: String,
    },
    #[n(3)]
    CaptureRecovered,
    #[n(4)]
    AudioFailed {
        #[n(0)]
        detail: String,
    },
    #[n(5)]
    AudioRecovered,
    #[n(6)]
    MissingPermissions {
        #[n(0)]
        screen: bool,
        #[n(1)]
        input: bool,
    },
    #[n(7)]
    Awdl {
        #[n(0)]
        active: bool,
    },
    #[n(8)]
    WindowsToGo,
}

open_enum! {
    /// 被控端结束会话的原因
    pub enum ByeReason {
        /// 被控端的用户主动断开（例如停止屏幕共享或断开所有控制端）
        Kicked = 0 => "kicked",
        /// 被控端的用户更换了控制码（所有控制端随之断开）
        CodeChanged = 1 => "codeChanged",
    }
}

open_enum! {
    /// 被控端的光标显示成什么样（见模块说明的"鼠标"）。
    /// 不认识的值（对方版本新增的）控制端按 `Shown` 对待：照常显示本地光标、发绝对坐标
    pub enum CursorVisibility {
        /// 隐藏了（游戏里转视角等）：控制端改发相对移动
        Hidden = 0 => "hidden",
        /// 显示着：控制端用本地光标显示它的形状
        Shown = 1 => "shown",
        /// 显示着，已经画在画面里了（软件光标）：控制端照常发绝对坐标，本地光标显示不显示看控制端的设置
        InFrame = 2 => "inFrame",
    }
}

pub const CURSOR_SLOTS: u8 = 32;

#[derive(Encode, Decode, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorRef {
    #[n(0)]
    pub slot: u8,
    #[n(1)]
    pub generation: u64,
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Hash)]
pub struct CursorShape {
    #[n(0)]
    pub width: u16,
    #[n(1)]
    pub height: u16,
    #[n(2)]
    pub hot_x: u16,
    #[n(3)]
    pub hot_y: u16,
    #[cbor(n(4), with = "minicbor::bytes")]
    pub rgba: Vec<u8>,
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct EncoderInfo {
    #[n(0)]
    pub codec: Codec,
    #[n(1)]
    pub name: String,
    #[n(2)]
    pub hardware: bool,
    #[n(3)]
    pub width: u32,
    #[n(4)]
    pub height: u32,
    #[n(5)]
    #[serde(default, skip_serializing_if = "is_zero")]
    pub stream: u8,
}

#[derive(Encode, Decode, Debug, Clone)]
pub struct HostHello {
    #[n(0)]
    pub hostname: String,
    #[n(1)]
    pub os: String,
    #[n(2)]
    pub version: String,
    #[n(3)]
    pub displays: Vec<DisplayInfo>,
    #[n(4)]
    pub codecs: Vec<Codec>,
    #[n(5)]
    pub platform: Platform,
    #[n(6)]
    pub touch: bool,
    #[n(7)]
    pub actions: Vec<SystemAction>,
    #[n(8)]
    pub shown: Vec<u8>,
    #[n(9)]
    pub streams: u8,
}

impl HostHello {
    pub fn max_streams(&self) -> u8 {
        self.streams.clamp(1, crate::MAX_STREAMS)
    }
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct StreamView {
    #[n(0)]
    pub display: u8,
    #[n(1)]
    #[serde(default)]
    pub max_short: u16,
}

impl StreamView {
    pub fn display(display: u8) -> Self {
        Self {
            display,
            max_short: 0,
        }
    }
}

pub fn stricter_short(a: u16, b: u16) -> u16 {
    match (a, b) {
        (0, x) | (x, 0) => x,
        (a, b) => a.min(b),
    }
}

open_enum! {
    /// 被控端的平台。控制端不认识的（对方版本新增的平台）当作一台普通的电脑（[`Platform::or_linux`]）
    pub enum Platform {
        Windows = 0 => "windows",
        Mac = 1 => "mac",
        Linux = 2 => "linux",
        Android = 3 => "android",
        /// iPhone / iPad：只能被看（iOS 不允许别的应用注入触摸），屏幕由 ReplayKit 的广播扩展采集
        Ios = 4 => "ios",
    }
}

impl Platform {
    pub fn or_linux(self) -> Self {
        if self.is_known() {
            self
        } else {
            Platform::Linux
        }
    }
}

open_enum! {
    /// 系统操作：手机上的导航键和系统界面（不是键盘上的按键，被控端用系统自己的方式执行）
    pub enum SystemAction {
        Back = 0 => "back",
        Home = 1 => "home",
        Recents = 2 => "recents",
        Notifications = 3 => "notifications",
        QuickSettings = 4 => "quickSettings",
        Screenshot = 5 => "screenshot",
        LockScreen = 6 => "lockScreen",
        PowerMenu = 7 => "powerMenu",
        VolumeUp = 8 => "volumeUp",
        VolumeDown = 9 => "volumeDown",
    }
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct DisplayInfo {
    #[n(0)]
    pub index: u8,
    #[n(1)]
    pub name: String,
    #[n(2)]
    pub x: i32,
    #[n(3)]
    pub y: i32,
    #[n(4)]
    pub width: u32,
    #[n(5)]
    pub height: u32,
    #[n(6)]
    pub primary: bool,
}

open_enum! {
    /// 视频编码格式。编号和媒体包头里的一样（见 [`crate::media`]）
    #[derive(Default)]
    pub enum Codec {
        /// H.264 Annex-B：兼容性最好，支持软件编码兜底
        #[default]
        H264 = 0 => "h264",
        /// H.265/HEVC Annex-B：同画质约节省 30~40% 带宽（需要硬件编码器）
        H265 = 1 => "h265",
        /// AV1 Main，8 位 4:2:0，OBU（需要较新的 GPU）
        AV1 = 2 => "av1",
        /// AV1 High，8 位 4:4:4，OBU。单独协商，支持 Main 不代表能解 High；只在用户选择真彩时请求
        AV1High = 3 => "av1High",
        /// RIV Hybrid（无损桌面 + 协商的视频层）。只在双方明确支持、用户选择时请求。
        /// 关键帧是 Session::header + 一条独立记录；其余帧每包一条记录。HOLD 不占画面序号。
        Riv = 4 => "riv",
    }
}

impl Codec {
    pub fn or_h264(self) -> Self {
        if self.is_known() { self } else { Codec::H264 }
    }
}

open_enum! {
    /// 反向摄像头。Ready 已插上但没有读者，Streaming 才有程序在读。
    pub enum CameraState {
        Unsupported = 0 => "unsupported",
        Available = 1 => "available",
        Ready = 2 => "ready",
        Streaming = 3 => "streaming",
        Busy = 4 => "busy",
        NoDriver = 5 => "noDriver",
        NoPermission = 6 => "noPermission",
        Failed = 7 => "failed",
    }
}

/// 反向 Video(0)：每条帧流的密文里是 `generation u32 LE | 一张 1280×720 的基线 JPEG`。
/// 和正向屏幕不同方向的密钥、独立计数；只保留最新的完整帧。最大 512 KiB，不含代号。
pub const MAX_CAMERA_JPEG: usize = 512 * 1024;

/// 屏幕标注。每次落笔提交一条完整折线（箭头、方框等由控制端生成），不靠配对的按下 / 松开。
/// 撤销和清空只影响本次会话，绝不注入键鼠。
#[derive(Encode, Decode, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Annotation {
    #[n(0)]
    Stroke {
        /// 正在看的显示器序号，不是视频流序号。
        #[n(0)]
        display: u8,
        /// 0xRRGGBB，线宽以显示器物理像素为单位。
        #[n(1)]
        color: u32,
        #[n(2)]
        width: u8,
        /// 相对该屏的横纵坐标，0 和 65535 分别为首尾像素。
        #[n(3)]
        points: Vec<(u16, u16)>,
    },
    #[n(1)]
    Undo,
    #[n(2)]
    Clear,
}

impl Annotation {
    pub fn valid(&self) -> bool {
        match self {
            Self::Stroke {
                color,
                width,
                points,
                ..
            } => {
                *color <= 0xffffff && (1..=32).contains(width) && (2..=2048).contains(&points.len())
            }
            Self::Undo | Self::Clear => true,
        }
    }
}

#[derive(Encode, Decode, Clone)]
pub enum ControllerMsg {
    /// 仅收到 Camera 能力后才能开启。每次开启用新的非零代号，0 表示关闭，旧帧不能跨代。
    #[n(21)]
    Camera {
        #[n(0)]
        generation: u32,
    },
    #[n(22)]
    Annotate { #[n(0)] generation: u32, #[n(1)] action: Annotation },
    #[n(0)]
    Input {
        #[n(0)]
        t: u64,
        #[cbor(n(1), with = "crate::cbor::open_vec")]
        events: Vec<InputEvent>,
    },
    #[n(1)]
    Settings(#[n(0)] QualitySettings),
    #[n(2)]
    RequestKeyframe {
        #[n(0)]
        after: u32,
        #[n(1)]
        stream: u8,
    },
    #[n(3)]
    Clipboard {
        #[n(0)]
        text: String,
    },
    #[n(4)]
    Audio {
        #[n(0)]
        enabled: bool,
    },
    #[n(5)]
    Direct(#[n(0)] DirectOffer),
    #[n(6)]
    Mic {
        #[n(0)]
        enabled: bool,
    },
    #[n(7)]
    View {
        #[n(0)]
        streams: Vec<StreamView>,
    },
    #[n(8)]
    Files(#[cbor(n(0), with = "crate::cbor::opt", has_nil)] Option<FileMsg>),
    #[n(9)]
    Privacy {
        #[n(0)]
        on: bool,
    },
    #[n(10)]
    Terminal(#[cbor(n(0), with = "crate::cbor::opt", has_nil)] Option<TermRequest>),
    #[n(11)]
    VirtualDisplay {
        #[n(0)]
        on: bool,
        #[n(1)]
        width: u32,
        #[n(2)]
        height: u32,
        #[n(3)]
        scale: Option<u16>,
        #[n(4)]
        position: Option<u8>,
    },
    #[n(12)]
    UnlockPin {
        #[n(0)]
        pin: String,
    },
    /// 仅静音被控端的默认输出，不改变声音传输。只在收到 [`HostMsg::HostMute`] 后发送，断开时自动释放。
    #[n(17)]
    HostMute {
        #[n(0)]
        on: bool,
    },
    /// 只适用于应用会话。None 停止采集并重新列举；再次选择当前窗口将其还原、激活。
    #[n(16)]
    Application {
        #[n(0)]
        id: Option<u32>,
        /// 仅在收到 AppWindow.frame 后发送。只改当前已选窗口的可见尺寸，不选择或激活窗口。
        #[n(1)]
        size: Option<[u32; 2]>,
    },
}

impl std::fmt::Debug for ControllerMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Input { t, events } => f
                .debug_struct("Input")
                .field("t", t)
                .field("events", events)
                .finish(),
            Self::Settings(s) => f.debug_tuple("Settings").field(s).finish(),
            Self::RequestKeyframe { after, stream } => f
                .debug_struct("RequestKeyframe")
                .field("after", after)
                .field("stream", stream)
                .finish(),
            Self::Clipboard { text } => f
                .debug_struct("Clipboard")
                .field("text_len", &text.len())
                .finish(),
            Self::Audio { enabled } => f
                .debug_struct("Audio")
                .field("enabled", enabled)
                .finish(),
            Self::Direct(d) => f.debug_tuple("Direct").field(d).finish(),
            Self::Mic { enabled } => f
                .debug_struct("Mic")
                .field("enabled", enabled)
                .finish(),
            Self::View { streams } => f
                .debug_struct("View")
                .field("streams", streams)
                .finish(),
            Self::Files(files) => f.debug_tuple("Files").field(files).finish(),
            Self::Privacy { on } => f.debug_struct("Privacy").field("on", on).finish(),
            Self::Terminal(t) => f.debug_tuple("Terminal").field(t).finish(),
            Self::VirtualDisplay { on, width, height, .. } => f
                .debug_struct("VirtualDisplay")
                .field("on", on)
                .field("width", width)
                .field("height", height)
                .finish(),
            Self::UnlockPin { .. } => f
                .debug_struct("UnlockPin")
                .field("pin", &"[REDACTED]")
                .finish(),
            Self::Camera { generation } => f.debug_tuple("Camera").field(generation).finish(),
            Self::Annotate { generation, .. } => f.debug_tuple("Annotate").field(generation).finish(),
            Self::HostMute { on } => f.debug_struct("HostMute").field("on", on).finish(),
            Self::Application { id, .. } => f.debug_struct("Application").field("id", id).finish(),
        }
    }
}

impl ControllerMsg {
    pub fn lane(&self) -> SessionLane {
        match self {
            Self::Files(Some(m)) => m.lane(),
            Self::Files(None) => SessionLane::Control,
            Self::Clipboard { .. } => SessionLane::Bulk,
            Self::Input { .. }
            | Self::Settings(_)
            | Self::RequestKeyframe { .. }
            | Self::View { .. }
            | Self::Application { .. }
            | Self::Audio { .. }
            | Self::Annotate { .. }
            | Self::HostMute { .. }
            | Self::Direct(_)
            | Self::Mic { .. }
            | Self::Camera { .. }
            | Self::Privacy { .. }
            | Self::Terminal(_)
            | Self::VirtualDisplay { .. }
            | Self::UnlockPin { .. } => SessionLane::Control,
        }
    }
}

#[derive(Encode, Decode, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerDatagram {
    #[n(0)]
    Ping {
        #[n(0)]
        t: u64,
    },
    #[n(1)]
    Ack {
        #[n(0)]
        seq: u32,
        #[n(1)]
        arrived: u64,
        #[n(2)]
        stream: u8,
    },
    #[n(2)]
    Echo {
        #[n(0)]
        t: u64,
    },
    #[n(3)]
    Lost {
        #[n(0)]
        decoded: u32,
        #[n(1)]
        stream: u8,
    },
    #[n(4)]
    Report {
        #[n(0)]
        report: VideoReport,
        #[n(1)]
        stream: u8,
    },
}

pub const REPORT_EVERY: Duration = Duration::from_millis(500);

#[derive(Encode, Decode, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoReport {
    #[n(0)]
    pub frames: u32,
    #[n(1)]
    pub stalled: u32,
}

impl VideoReport {
    pub fn is_empty(&self) -> bool {
        self.frames == 0
    }
}

#[derive(Encode, Decode, Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostDatagram {
    #[n(0)]
    Pong {
        #[n(0)]
        t: u64,
    },
    #[n(1)]
    Probe {
        #[n(0)]
        t: u64,
    },
}

pub const MAX_CLIPBOARD_TEXT: usize = 1 << 20;

pub const INPUT_MAX_AGE: Duration = Duration::from_secs(2);

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QualitySettings {
    #[n(0)]
    pub fps: u8,
    #[n(1)]
    pub bitrate_kbps: u32,
    #[n(2)]
    pub max_short: u16,
    #[n(3)]
    pub adaptive: bool,
    #[n(4)]
    pub codec: Codec,
    #[n(5)]
    #[serde(default)]
    pub draw_cursor: bool,
    /// 只暂停本会话的视频，保留选屏和其它通道；恢复时从关键帧开始。旧被控端忽略尾项，
    /// 所以暂停时仍带上后台的帧率和码率。和光标一样是临时状态，不存入设备画质。
    #[n(6)]
    #[cbor(skip_if = "is_false")]
    #[serde(default, skip_serializing_if = "is_false")]
    pub video_paused: bool,
    /// 透传 RIV VideoSet：每个视频格式都必须显式声明，空集只接收无损桌面。
    /// 由实际解码器填写，不存入设备画质。
    #[cbor(n(7), skip_if = "is_zero")]
    #[serde(default, skip_serializing_if = "is_zero")]
    pub riv_video_mask: u8,
}

pub(crate) fn is_false(v: &bool) -> bool {
    !*v
}

impl Default for QualitySettings {
    fn default() -> Self {
        Self {
            fps: 30,
            bitrate_kbps: 4_000,
            max_short: 1080,
            adaptive: true,
            codec: Codec::H264,
            draw_cursor: false,
            video_paused: false,
            riv_video_mask: 0,
        }
    }
}

impl QualitySettings {
    pub fn sanitized(mut self) -> Self {
        self.fps = self.fps.clamp(1, 120);
        self.bitrate_kbps = self.bitrate_kbps.clamp(100, 100_000);
        self.codec = self.codec.or_h264();
        if self.codec != Codec::Riv {
            self.riv_video_mask = 0;
        }
        self
    }
}

open_enum! {
    pub enum MouseButton {
        Left = 0 => "left",
        Right = 1 => "right",
        Middle = 2 => "middle",
        Back = 3 => "back",
        Forward = 4 => "forward",
    }
}

open_enum! {
    /// 触摸点的阶段
    pub enum TouchPhase {
        Down = 0 => "down",
        Move = 1 => "move",
        Up = 2 => "up",
        /// 手势被打断（例如控制端的系统接管了触摸）：被控端松开这个触摸点
        Cancel = 3 => "cancel",
    }
}

pub const MAX_TOUCH_POINTS: u8 = 10;

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InputEvent {
    #[n(0)]
    MouseMove {
        #[n(0)]
        x: f32,
        #[n(1)]
        y: f32,
        #[n(2)]
        #[serde(default, skip_serializing_if = "is_zero")]
        stream: u8,
    },
    #[n(1)]
    MouseDelta {
        #[n(0)]
        dx: i32,
        #[n(1)]
        dy: i32,
    },
    #[n(2)]
    MouseButton {
        #[n(0)]
        button: MouseButton,
        #[n(1)]
        down: bool,
    },
    #[n(3)]
    Wheel {
        #[n(0)]
        dx: i16,
        #[n(1)]
        dy: i16,
    },
    #[n(4)]
    Key {
        #[n(0)]
        code: String,
        #[n(1)]
        down: bool,
        /// 控制端在这个事件上读到的 Caps Lock 状态。普通键在按下前对齐；CapsLock 自身
        /// 两个边沿都带，支持同步的被控端只按松开时的状态对齐，不再另外翻转一次。
        /// 跟着按键走，丢弃过时输入后下一键也能校正。旧版本忽略这个字段，仍收到完整的按键。
        #[n(2)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caps_lock: Option<bool>,
    },
    #[n(5)]
    Text {
        #[n(0)]
        text: String,
    },
    #[n(6)]
    ReleaseAll,
    #[n(7)]
    Touch {
        #[n(0)]
        id: u8,
        #[n(1)]
        phase: TouchPhase,
        #[n(2)]
        x: f32,
        #[n(3)]
        y: f32,
    },
    #[n(8)]
    System {
        #[n(0)]
        action: SystemAction,
    },
    #[n(9)]
    Gamepad {
        #[n(0)]
        pad: u8,
        #[n(1)]
        #[serde(default)]
        buttons: u16,
        #[n(2)]
        #[serde(default)]
        left_trigger: u8,
        #[n(3)]
        #[serde(default)]
        right_trigger: u8,
        #[n(4)]
        #[serde(default)]
        left_x: i16,
        #[n(5)]
        #[serde(default)]
        left_y: i16,
        #[n(6)]
        #[serde(default)]
        right_x: i16,
        #[n(7)]
        #[serde(default)]
        right_y: i16,
    },
    #[n(10)]
    GamepadRemoved {
        #[n(0)]
        pad: u8,
    },
}

impl InputEvent {
    pub fn coalesce(events: &mut Vec<InputEvent>) {
        let mut out: Vec<InputEvent> = Vec::with_capacity(events.len());
        for e in events.drain(..) {
            match (out.last_mut(), e) {
                (
                    Some(InputEvent::MouseMove { x, y, stream }),
                    InputEvent::MouseMove {
                        x: nx,
                        y: ny,
                        stream: ns,
                    },
                ) => {
                    (*x, *y, *stream) = (nx, ny, ns);
                }
                (
                    Some(InputEvent::MouseDelta { dx, dy }),
                    InputEvent::MouseDelta { dx: ndx, dy: ndy },
                ) => {
                    *dx = dx.saturating_add(ndx);
                    *dy = dy.saturating_add(ndy);
                }
                (Some(last), e) if last.same_gamepad_buttons(&e) => *last = e,
                (_, e) => out.push(e),
            }
        }
        *events = out;
    }

    pub fn understood(&self) -> bool {
        match self {
            InputEvent::MouseButton { button, .. } => button.is_known(),
            InputEvent::Touch { phase, .. } => phase.is_known(),
            InputEvent::System { action } => action.is_known(),
            InputEvent::Gamepad { pad, .. } | InputEvent::GamepadRemoved { pad } => {
                *pad < MAX_GAMEPADS
            }
            _ => true,
        }
    }

    pub fn same_gamepad_buttons(&self, next: &InputEvent) -> bool {
        matches!(
            (self, next),
            (
                InputEvent::Gamepad { pad, buttons, .. },
                InputEvent::Gamepad { pad: p, buttons: b, .. },
            ) if pad == p && buttons == b
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_caps_lock_is_optional_in_both_directions() {
        // v10 原来的按键：旧被控端仍须收到 CapsLock 的按下和松开。
        #[derive(Encode, Decode, Debug, PartialEq)]
        enum OldInput {
            #[n(4)]
            Key {
                #[n(0)]
                code: String,
                #[n(1)]
                down: bool,
            },
        }
        for down in [true, false] {
            let old = OldInput::Key {
                code: "CapsLock".into(),
                down,
            };
            let key = |caps_lock| InputEvent::Key {
                code: "CapsLock".into(),
                down,
                caps_lock,
            };
            let bytes = minicbor::to_vec(&old).unwrap();
            assert_eq!(minicbor::decode::<InputEvent>(&bytes).unwrap(), key(None));
            assert_eq!(minicbor::to_vec(key(None)).unwrap(), bytes);
            let mut json = serde_json::json!({"type":"key", "code":"CapsLock", "down":down});
            assert_eq!(serde_json::to_value(key(None)).unwrap(), json);
            for on in [true, false] {
                json["capsLock"] = on.into();
                let event: InputEvent = serde_json::from_value(json.clone()).unwrap();
                assert_eq!(event, key(Some(on)));
                let bytes = minicbor::to_vec(&event).unwrap();
                assert_eq!(minicbor::decode::<InputEvent>(&bytes).unwrap(), event);
                assert_eq!(minicbor::decode::<OldInput>(&bytes).unwrap(), old);
            }
        }
    }

    #[test]
    fn coalesce_keeps_order_and_sums_deltas() {
        let mv = |x, y, stream| InputEvent::MouseMove { x, y, stream };
        let mut v = vec![
            mv(0.1, 0.1, 0),
            mv(0.2, 0.3, 1),
            InputEvent::MouseButton {
                button: MouseButton::Right,
                down: true,
            },
            InputEvent::MouseDelta { dx: 3, dy: -1 },
            InputEvent::MouseDelta { dx: 4, dy: -2 },
            InputEvent::MouseButton {
                button: MouseButton::Right,
                down: false,
            },
            InputEvent::MouseDelta { dx: 1, dy: 1 },
        ];
        InputEvent::coalesce(&mut v);
        assert_eq!(
            v,
            [
                mv(0.2, 0.3, 1),
                InputEvent::MouseButton {
                    button: MouseButton::Right,
                    down: true
                },
                InputEvent::MouseDelta { dx: 7, dy: -3 },
                InputEvent::MouseButton {
                    button: MouseButton::Right,
                    down: false
                },
                InputEvent::MouseDelta { dx: 1, dy: 1 },
            ]
        );
    }

    #[test]
    fn gamepads() {
        let pad = |pad, buttons, left_x| InputEvent::Gamepad {
            pad,
            buttons,
            left_trigger: 0,
            right_trigger: 0,
            left_x,
            left_y: 0,
            right_x: 0,
            right_y: 0,
        };
        let mut v = vec![
            pad(0, 0, 1),
            pad(0, 0, 2),
            pad(0, gamepad_buttons::A, 3),
            pad(0, gamepad_buttons::A, 4),
            pad(1, gamepad_buttons::A, 5),
            pad(0, 0, 6),
            InputEvent::GamepadRemoved { pad: 1 },
            pad(0, 0, 7),
        ];
        InputEvent::coalesce(&mut v);
        assert_eq!(
            v,
            [
                pad(0, 0, 2),
                pad(0, gamepad_buttons::A, 4),
                pad(1, gamepad_buttons::A, 5),
                pad(0, 0, 6),
                InputEvent::GamepadRemoved { pad: 1 },
                pad(0, 0, 7),
            ]
        );
        assert!(pad(MAX_GAMEPADS - 1, 0, 0).understood());
        assert!(!pad(MAX_GAMEPADS, 0, 0).understood());
        assert!(!InputEvent::GamepadRemoved { pad: MAX_GAMEPADS }.understood());

        let full = InputEvent::Gamepad {
            pad: 3,
            buttons: 0xF7FF,
            left_trigger: 255,
            right_trigger: 1,
            left_x: i16::MIN,
            left_y: i16::MAX,
            right_x: -2,
            right_y: 3,
        };
        let back: InputEvent = minicbor::decode(&minicbor::to_vec(&full).unwrap()).unwrap();
        assert_eq!(back, full);
        let state = HostMsg::Gamepad {
            state: GamepadSupport::Unknown(9),
            detail: None,
        };
        let back: HostMsg = minicbor::decode(&minicbor::to_vec(&state).unwrap()).unwrap();
        assert!(matches!(
            back,
            HostMsg::Gamepad {
                state: GamepadSupport::Unknown(9),
                detail: None
            }
        ));
        let rumble = HostMsg::Rumble {
            pad: 1,
            large: 200,
            small: 0,
        };
        let back: HostMsg = minicbor::decode(&minicbor::to_vec(&rumble).unwrap()).unwrap();
        assert!(matches!(
            back,
            HostMsg::Rumble {
                pad: 1,
                large: 200,
                small: 0
            }
        ));
        for m in [state, rumble] {
            assert_eq!(m.lane(), SessionLane::Control);
        }

        assert_eq!(
            serde_json::from_value::<InputEvent>(
                serde_json::json!({ "type": "gamepad", "pad": 1, "buttons": 4096, "leftX": -5 })
            )
            .unwrap(),
            InputEvent::Gamepad {
                pad: 1,
                buttons: gamepad_buttons::A,
                left_trigger: 0,
                right_trigger: 0,
                left_x: -5,
                left_y: 0,
                right_x: 0,
                right_y: 0,
            }
        );
        assert_eq!(
            serde_json::to_value(InputEvent::GamepadRemoved { pad: 2 }).unwrap(),
            serde_json::json!({ "type": "gamepadRemoved", "pad": 2 })
        );
        assert_eq!(
            serde_json::to_value([GamepadSupport::NoDriver, GamepadSupport::NoPermission]).unwrap(),
            serde_json::json!(["noDriver", "noPermission"])
        );
    }

    #[test]
    fn codec_codes_match_the_media_header() {
        let codecs = [
            Codec::H264,
            Codec::H265,
            Codec::AV1,
            Codec::AV1High,
            Codec::Riv,
        ];
        assert_eq!(Codec::KNOWN, codecs);
        for (id, c) in codecs.into_iter().enumerate() {
            let id = id as u32;
            assert_eq!(c.code(), id);
            assert_eq!(Codec::from_code(id), c);
            assert_eq!(minicbor::to_vec(c).unwrap(), [id as u8]);
        }
        assert_eq!(Codec::from_code(5), Codec::Unknown(5));
        assert_eq!(serde_json::to_value(Codec::AV1High).unwrap(), "av1High");
        assert_eq!(serde_json::to_value(Codec::Riv).unwrap(), "riv");
    }

    #[test]
    fn new_enum_values_from_a_newer_peer() {
        let wire = |codec: u8| {
            let mut e = minicbor::Encoder::new(Vec::new());
            e.array(6).unwrap();
            e.u8(60).unwrap().u32(8000).unwrap().u16(1080).unwrap();
            e.bool(true).unwrap().u8(codec).unwrap().bool(false).unwrap();
            e.into_writer()
        };
        let q: QualitySettings = minicbor::decode(&wire(9)).unwrap();
        assert_eq!((q.fps, q.codec), (60, Codec::Unknown(9)));
        assert_eq!(q.sanitized().codec, Codec::H264);
        let q: QualitySettings = minicbor::decode(&wire(2)).unwrap();
        assert_eq!(q.codec, Codec::AV1);
        assert!(!q.draw_cursor);

        let report = VideoReport {
            frames: 60,
            stalled: 2,
        };
        for stream in [0, 3] {
            let r = ControllerDatagram::Report { report, stream };
            let back: ControllerDatagram = minicbor::decode(&minicbor::to_vec(r).unwrap()).unwrap();
            assert_eq!(back, r);
        }
        assert!(VideoReport::default().is_empty());

        let mut e = minicbor::Encoder::new(Vec::new());
        e.array(2).unwrap().u32(6).unwrap();
        e.array(1).unwrap().u32(77).unwrap();
        let bye = e.into_writer();
        let m: HostMsg = minicbor::decode(&bye).unwrap();
        assert!(matches!(m, HostMsg::Bye(ByeReason::Unknown(77))));

        let hello = HostHello {
            hostname: "PC".into(),
            os: "OS".into(),
            version: "1".into(),
            displays: vec![],
            codecs: vec![Codec::Unknown(7), Codec::H265],
            platform: Platform::Unknown(9),
            touch: true,
            actions: vec![SystemAction::Unknown(40), SystemAction::Home],
            shown: vec![0],
            streams: 9,
        };
        let back: HostHello = minicbor::decode(&minicbor::to_vec(&hello).unwrap()).unwrap();
        assert_eq!(back.codecs, hello.codecs);
        assert_eq!(back.platform.or_linux(), Platform::Linux);
        assert_eq!(back.actions, hello.actions);
        assert!(back.touch);
        assert_eq!(back.shown, [0]);
        assert_eq!(back.max_streams(), crate::MAX_STREAMS);
        let one = HostHello { streams: 0, ..back };
        assert_eq!(one.max_streams(), 1);

        let ack = |stream| ControllerDatagram::Ack {
            seq: 5,
            arrived: 6,
            stream,
        };
        assert_eq!(minicbor::to_vec(ack(0)).unwrap(), [0x82, 1, 0x83, 5, 6, 0]);
        for m in [
            ack(2),
            ControllerDatagram::Lost {
                decoded: 3,
                stream: 1,
            },
        ] {
            let back: ControllerDatagram = minicbor::decode(&minicbor::to_vec(m).unwrap()).unwrap();
            assert_eq!(back, m);
        }
        let view = ControllerMsg::View {
            streams: vec![
                StreamView::display(1),
                StreamView {
                    display: 0,
                    max_short: 720,
                },
            ],
        };
        let back: ControllerMsg = minicbor::decode(&minicbor::to_vec(&view).unwrap()).unwrap();
        assert!(
            matches!(back, ControllerMsg::View { ref streams } if streams.len() == 2 && streams[1].max_short == 720)
        );
        assert_eq!(view.lane(), SessionLane::Control);
        assert_eq!(stricter_short(0, 720), 720);
        assert_eq!(stricter_short(1080, 0), 1080);
        assert_eq!(stricter_short(1080, 720), 720);

        let mic = HostMsg::Mic {
            state: MicState::Unknown(9),
            detail: None,
        };
        let back: HostMsg = minicbor::decode(&minicbor::to_vec(&mic).unwrap()).unwrap();
        assert!(matches!(
            back,
            HostMsg::Mic {
                state: MicState::Unknown(9),
                detail: None
            }
        ));
        assert_eq!(back.lane(), SessionLane::Control);
        assert_eq!(
            ControllerMsg::Mic { enabled: true }.lane(),
            SessionLane::Control
        );

        let privacy = HostMsg::Privacy {
            state: PrivacyState::Unknown(42),
            detail: Some("x".into()),
        };
        let back: HostMsg = minicbor::decode(&minicbor::to_vec(&privacy).unwrap()).unwrap();
        assert!(matches!(
            back,
            HostMsg::Privacy { state: PrivacyState::Unknown(42), detail: Some(ref d) } if d == "x"
        ));
        assert_eq!(back.lane(), SessionLane::Control);
        let on = ControllerMsg::Privacy { on: true };
        assert_eq!(on.lane(), SessionLane::Control);
        let back: ControllerMsg = minicbor::decode(&minicbor::to_vec(&on).unwrap()).unwrap();
        assert!(matches!(back, ControllerMsg::Privacy { on: true }));

        let e = InputEvent::MouseButton {
            button: MouseButton::Unknown(12),
            down: true,
        };
        let back: InputEvent = minicbor::decode(&minicbor::to_vec(&e).unwrap()).unwrap();
        assert_eq!(back, e);
        assert!(!back.understood());
        assert!(InputEvent::ReleaseAll.understood());
    }

    #[test]
    fn json_is_camel_case() {
        use serde_json::json;
        let q = QualitySettings {
            fps: 60,
            bitrate_kbps: 8000,
            max_short: 1080,
            adaptive: true,
            codec: Codec::AV1,
            draw_cursor: true,
            video_paused: true,
            riv_video_mask: 0,
        };
        assert_eq!(
            serde_json::to_value(q).unwrap(),
            json!({ "fps": 60, "bitrateKbps": 8000, "maxShort": 1080, "adaptive": true, "codec": "av1", "drawCursor": true, "videoPaused": true })
        );
        let old: QualitySettings = serde_json::from_value(
            json!({ "fps": 60, "bitrateKbps": 8000, "maxShort": 1080, "adaptive": true, "codec": "av1" }),
        )
        .unwrap();
        assert!(!old.draw_cursor);
        assert!(!old.video_paused);
        let events = vec![
            InputEvent::MouseMove {
                x: 0.5,
                y: 0.25,
                stream: 0,
            },
            InputEvent::MouseMove {
                x: 0.0,
                y: 1.0,
                stream: 2,
            },
            InputEvent::MouseButton {
                button: MouseButton::Left,
                down: true,
            },
            InputEvent::Touch {
                id: 1,
                phase: TouchPhase::Cancel,
                x: 0.0,
                y: 1.0,
            },
            InputEvent::System {
                action: SystemAction::QuickSettings,
            },
            InputEvent::ReleaseAll,
        ];
        let v = serde_json::to_value(&events).unwrap();
        assert_eq!(
            v,
            json!([
                { "type": "mouseMove", "x": 0.5, "y": 0.25 },
                { "type": "mouseMove", "x": 0.0, "y": 1.0, "stream": 2 },
                { "type": "mouseButton", "button": "left", "down": true },
                { "type": "touch", "id": 1, "phase": "cancel", "x": 0.0, "y": 1.0 },
                { "type": "system", "action": "quickSettings" },
                { "type": "releaseAll" }
            ])
        );
        assert_eq!(
            serde_json::from_value::<Vec<InputEvent>>(v).unwrap(),
            events
        );
        assert_eq!(
            serde_json::to_value(Platform::Android).unwrap(),
            json!("android")
        );
        assert_eq!(serde_json::to_value(Platform::Ios).unwrap(), json!("ios"));
        assert_eq!(
            serde_json::to_value([MicState::NoDriver, MicState::Ready]).unwrap(),
            json!(["noDriver", "ready"])
        );
        assert_eq!(
            serde_json::to_value([
                PrivacyState::NotAllowed,
                PrivacyState::On,
                PrivacyState::ScreenOnly
            ])
            .unwrap(),
            json!(["notAllowed", "on", "screenOnly"])
        );
        assert_eq!(
            serde_json::to_value(StreamView {
                display: 1,
                max_short: 720
            })
            .unwrap(),
            json!({ "display": 1, "maxShort": 720 })
        );
        assert_eq!(
            serde_json::from_value::<StreamView>(json!({ "display": 2 })).unwrap(),
            StreamView::display(2)
        );
    }

    #[test]
    fn virtual_display_types_and_bounds() {
        use serde_json::json;

        assert_eq!(
            VirtualDisplayConfig {
                on: true,
                width: 0,
                height: 1080,
                scale: None,
                position: None,
            }
            .sanitized(),
            VirtualDisplayConfig {
                on: true,
                width: 0,
                height: 0,
                scale: None,
                position: None,
            }
        );
        assert_eq!(
            VirtualDisplayConfig {
                on: true,
                width: 301,
                height: 9999,
                scale: None,
                position: None,
            }
            .resolution(),
            Some((VIRTUAL_MIN_WIDTH, VIRTUAL_MAX_HEIGHT))
        );
        assert_eq!(
            VirtualDisplayConfig {
                on: true,
                width: 1921,
                height: 1081,
                scale: None,
                position: None,
            }
            .resolution(),
            Some((1920, 1080))
        );

        let host = HostMsg::VirtualDisplay {
            state: VirtualDisplayState::On,
            display: Some(2),
            width: 2560,
            height: 1440,
            detail: None,
        };
        assert_eq!(host.lane(), SessionLane::Control);
        let back: HostMsg = minicbor::decode(&minicbor::to_vec(&host).unwrap()).unwrap();
        assert!(matches!(
            back,
            HostMsg::VirtualDisplay {
                state: VirtualDisplayState::On,
                display: Some(2),
                width: 2560,
                height: 1440,
                detail: None,
            }
        ));

        let ctl = ControllerMsg::VirtualDisplay {
            on: true,
            width: 2560,
            height: 1440,
            scale: None,
            position: None,
        };
        assert_eq!(ctl.lane(), SessionLane::Control);
        let back: ControllerMsg = minicbor::decode(&minicbor::to_vec(&ctl).unwrap()).unwrap();
        assert!(matches!(
            back,
            ControllerMsg::VirtualDisplay {
                on: true,
                width: 2560,
                height: 1440,
                scale: None,
                position: None,
            }
        ));

        assert_eq!(
            serde_json::to_value([
                VirtualDisplayState::Unavailable,
                VirtualDisplayState::Off,
                VirtualDisplayState::Starting,
                VirtualDisplayState::On,
                VirtualDisplayState::Failed,
            ])
            .unwrap(),
            json!(["unavailable", "off", "starting", "on", "failed"])
        );
    }

    #[test]
    fn unlock_pin_and_state_roundtrip() {
        use serde_json::json;

        assert!(!valid_unlock_pin(""));
        assert!(!valid_unlock_pin("123"));
        assert!(valid_unlock_pin("0000"));
        assert!(valid_unlock_pin("123456"));
        assert!(valid_unlock_pin(&"9".repeat(UNLOCK_PIN_MAX_LEN)));
        assert!(!valid_unlock_pin(&"9".repeat(UNLOCK_PIN_MAX_LEN + 1)));
        assert!(!valid_unlock_pin(" 1234"));
        assert!(!valid_unlock_pin("1234 "));
        assert!(!valid_unlock_pin("12ab"));
        assert!(!valid_unlock_pin("123４"));

        for (state, wire_name) in [
            (UnlockState::Unlocked, "unlocked"),
            (UnlockState::NotLocked, "notLocked"),
            (UnlockState::Failed, "failed"),
            (UnlockState::Blocked, "blocked"),
            (UnlockState::Unsupported, "unsupported"),
        ] {
            assert_eq!(serde_json::to_value(state).unwrap(), json!(wire_name));
            assert_eq!(
                serde_json::from_value::<UnlockState>(json!(wire_name)).unwrap(),
                state
            );
            let msg = HostMsg::Unlock {
                state,
                detail: Some("reason".into()),
            };
            assert_eq!(msg.lane(), SessionLane::Control);
            let back: HostMsg = minicbor::decode(&minicbor::to_vec(&msg).unwrap()).unwrap();
            assert!(matches!(
                back,
                HostMsg::Unlock {
                    state: s,
                    detail: Some(ref d),
                } if s == state && d == "reason"
            ));
        }

        let unknown = HostMsg::Unlock {
            state: UnlockState::Unknown(77),
            detail: None,
        };
        let back: HostMsg = minicbor::decode(&minicbor::to_vec(&unknown).unwrap()).unwrap();
        assert!(matches!(
            back,
            HostMsg::Unlock {
                state: UnlockState::Unknown(77),
                detail: None,
            }
        ));

        let ctl = ControllerMsg::UnlockPin {
            pin: "123456".into(),
        };
        assert_eq!(ctl.lane(), SessionLane::Control);
        assert!(!format!("{ctl:?}").contains("123456"));
        let back: ControllerMsg = minicbor::decode(&minicbor::to_vec(&ctl).unwrap()).unwrap();
        assert!(matches!(
            back,
            ControllerMsg::UnlockPin { ref pin } if pin == "123456"
        ));
    }
}
