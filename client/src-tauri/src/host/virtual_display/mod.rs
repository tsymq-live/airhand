//! 虚拟显示器（Windows）：被控端的显示器关了电源也能远程控制；防窥模式。macOS 上补屏（合上盖子、
//! 没接显示器时，见 [`mac`]），防窥模式不用虚拟显示器（见 [`curtain`]），状态和 Windows 一样在这里管。
//!
//! # 显示器关了电源
//!
//! 很多显示器（尤其是 DP 接口的）关了电源，线上的热插拔信号也就断了，Windows 把它从桌面上移走。一个显示器都不剩时
//! 没有桌面可以采集，控制端看到的是"没有显示器"、"屏幕采集失败"。有会话、本机却没有显示器在桌面上时，这里启用一块
//! 虚拟显示器补上（"补屏"）；显示器回来了就停用它。会话开始时没有显示器的话，会话等它出来再开始
//! （见 `host::session`）。
//!
//! # 防窥模式
//!
//! 控制端打开防窥模式时（见 `airhand_proto::session` 的"防窥模式"），启用虚拟显示器，只留它在桌面上、撤下本机所有的
//! 显示器（显示器没有信号，什么也看不到：开始菜单、UAC 确认框、锁屏、鼠标指针都在虚拟显示器上），挡住本机的键盘
//! 鼠标（[`block`]）。控制端看到、操作的是虚拟显示器。macOS 上控制端看到、操作的还是本机的显示器，本机的显示器
//! 调黑、盖上采集时去掉的黑窗口，挡住本机的键盘鼠标（见 [`curtain`]）。
//!
//! * 整台被控端一份：哪个控制端打开的都一样，哪一个都能关；
//! * 打开它的控制端都走了：接着开着，远程控制结束了才关掉（[`release_privacy`]，见 `host::ending`）——
//!   控制端断开了马上关（一个会话都不剩的话先锁屏），断线了等它重连一会儿（重连时在介绍里带着它，接着开着，
//!   本机屏幕不会在重连的间隙里露出来）。控制端断线之后本机有人按键、点鼠标（或者按了之后不久控制端
//!   断线了：手机上划掉了应用）就不等它重连，马上锁屏、关掉防窥（[`block`]、[`curtain`] 告诉 `host::ending`）。
//!   本机的人想结束还连着的控制端开的防窥：断开网络，过一会儿会话断了，再按一下键（锁着屏）；或者重启电脑；
//! * 关掉时停用虚拟显示器，按 Windows 记着的设置恢复本机的显示器（改设置时从不存进 Windows 的显示设置数据库，
//!   见 [`topology`]）。进程意外退出、断电重启之后，下次启动时恢复（[`recover`]）。macOS 上进程退出时系统自己
//!   恢复（gamma 表、窗口、事件监听都是这个进程的）；
//! * 被控端的 `config.toml` 里 `privacy_mode = false` 时不允许（[`PrivacyState::NotAllowed`]）。
//!
//! # 驱动
//!
//! 用的是 MttVDD（Virtual Display Driver），随安装包带着，为所有用户安装时问用户要不要装（见 [`device`]）。
//! 没装、或者 Airhand 不是为所有用户安装的（没有权限启用、停用设备）时都用不了：补屏不做，防窥是
//! [`PrivacyState::Unavailable`]。macOS 用系统自带的（私有的）`CGVirtualDisplay`，不用装什么；macOS 的防窥
//! 要"辅助功能"权限（挡住本机的键盘鼠标），没有时是 [`PrivacyState::Unavailable`]。Linux 没有防窥（不发防窥的
//! 状态，控制端不显示这个开关）。
//!
//! 别的地方用的是 [`join`] 得到的 [`Lease`]：每个会话一个，会话结束时丢掉。

#[cfg(windows)]
mod block;
#[cfg(target_os = "macos")]
mod curtain;
#[cfg(windows)]
pub(crate) mod device;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod manager;
#[cfg_attr(not(windows), allow(dead_code))]
mod plan;
#[cfg(windows)]
mod topology;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::session::{
    DisplayInfo, MAX_VIRTUAL_DISPLAYS, PrivacyState, VirtualDisplayConfig, VirtualDisplayState,
};
use tokio::sync::watch;

/// 这个平台有防窥模式（告诉控制端它的状态，控制端才显示这个开关）
const HAS_PRIVACY: bool = cfg!(any(windows, target_os = "macos"));
/// 这个平台支持自定义虚拟屏幕
const HAS_VIRTUAL_DISPLAY: bool = cfg!(any(windows, target_os = "macos"));

/// 打开防窥的控制端都走了之后，防窥最多再开这么久。平时不到这么久就关了（[`release_privacy`]），这是兜底：
/// 万一没人叫它，本机的显示器也不会一直黑着、键盘鼠标一直不能用
const PRIVACY_HOLD_MAX: Duration = Duration::from_secs(90);
/// 最后一个会话结束之后，补屏的虚拟显示器再留这么久（等断线重连）
#[cfg(any(windows, target_os = "macos"))]
const SESSION_LINGER: Duration = Duration::from_secs(30);
/// 会话开始时没有显示器：最多等虚拟显示器这么久
pub const APPEAR_WAIT: Duration = Duration::from_secs(15);

/// 一个显示模式：虚拟显示器用和本机主显示器一样的（控制端看到的画面大小不变）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

impl Default for Mode {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            hz: 60,
        }
    }
}

/// 防窥模式现在怎么样（整台被控端一份，发给每个控制端：`HostMsg::Privacy`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Privacy {
    pub state: PrivacyState,
    pub detail: Option<String>,
}

/// 某一个会话视角的自定义虚拟屏幕状态
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualDisplayStatus {
    pub state: VirtualDisplayState,
    pub display_name: Option<String>,
    #[cfg(target_os = "macos")]
    pub cg_id: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SessionVirtual {
    pub slot: usize,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(super) struct ActiveVirtual {
    pub name: String,
    #[cfg(target_os = "macos")]
    pub cg_id: u32,
    pub width: u32,
    pub height: u32,
}

struct Hub {
    wants: Mutex<Wanted>,
    /// 叫醒管理线程（[`Wanted::poked`]）、等它退出
    wake: Condvar,
    privacy: watch::Sender<Privacy>,
    /// 改过显示设置、启用停用过虚拟显示器就加一：会话据此马上重新列出显示器
    displays: watch::Sender<u64>,
    /// 某个会话的虚拟屏幕状态 / 槽位 / 失败信息变了就加一
    virtual_changes: watch::Sender<u64>,
}

#[derive(Default)]
struct Wanted {
    /// 有哪些会话
    sessions: HashSet<u64>,
    /// 打开了防窥的会话
    holders: HashSet<u64>,
    /// 打开防窥的会话都结束了：接着开着，直到 [`release_privacy`]（最多到这个时刻，见模块说明）
    linger: Option<Instant>,
    /// 最后一个开着防窥的会话离开时顺带着保活它的虚拟屏幕，避免重连窗口内闪屏
    linger_virtual: Option<SessionVirtual>,
    /// 按会话记录自定义虚拟屏幕的槽位与期望分辨率（0×0 表示自动）
    virtuals: HashMap<u64, SessionVirtual>,
    /// 打开虚拟屏幕失败的原因（按会话保存；重新操作或离开时清掉）
    virtual_failed: HashMap<u64, String>,
    /// 底层已经出现在桌面上的虚拟屏幕槽位（由管理线程同步）
    active_slots: BTreeMap<usize, ActiveVirtual>,
    /// 最后一个会话结束的时刻
    idle_since: Option<Instant>,
    /// 被控端在运行、开着"不自动睡眠"（macOS）：没有会话也预备着虚拟显示器（见 `set_ready`）
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    ready: bool,
    /// 上次没能打开防窥的原因（再打开、关掉时清掉）
    failed: Option<String>,
    /// 防窥开着（Windows：只留着虚拟显示器；macOS：调黑了、盖上了，由管理线程设置）
    on: bool,
    /// 能用虚拟显示器（每个会话加入时重新看一次：可能刚装上驱动）
    usable: bool,
    /// macOS 能开防窥：有"辅助功能"权限（会话加入时、管理线程每一轮重新看）
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    curtain: bool,
    /// 有事了，管理线程马上看一眼
    poked: bool,
    /// 管理线程在运行
    running: bool,
    /// 进程要退出了：管理线程恢复原样之后结束
    stopping: bool,
}

impl Wanted {
    fn privacy(&self, now: Instant) -> bool {
        !self.holders.is_empty() || self.linger.is_some_and(|t| now < t)
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn sessions(&self, now: Instant) -> bool {
        !self.sessions.is_empty() || self.idle_since.is_some_and(|t| now < t + SESSION_LINGER)
    }

    /// 这台被控端现在能开防窥（前提也是先具备虚拟屏幕能力）：Windows 需要虚拟显示器可用，macOS 需要虚拟显示器 + 辅助功能权限
    fn privacy_possible(&self) -> bool {
        if cfg!(windows) {
            self.usable
        } else if cfg!(target_os = "macos") {
            self.usable && self.curtain
        } else {
            false
        }
    }

    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    pub(super) fn active_virtual_slots(&self, now: Instant) -> BTreeMap<usize, Option<(u32, u32)>> {
        let mut out = BTreeMap::new();
        for sv in self.virtuals.values() {
            let res = (sv.width > 0 && sv.height > 0).then_some((sv.width, sv.height));
            out.insert(sv.slot, res);
        }
        if let Some(sv) = self.linger_virtual
            && self.linger.is_some_and(|t| now < t)
        {
            let res = (sv.width > 0 && sv.height > 0).then_some((sv.width, sv.height));
            out.entry(sv.slot).or_insert(res);
        }
        out
    }

    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    pub(super) fn has_custom_virtual(&self, now: Instant) -> bool {
        !self.active_virtual_slots(now).is_empty()
    }

    fn allocate_slot(&self, now: Instant) -> Option<usize> {
        let mut used = [false; MAX_VIRTUAL_DISPLAYS];
        for sv in self.virtuals.values() {
            if sv.slot < MAX_VIRTUAL_DISPLAYS {
                used[sv.slot] = true;
            }
        }
        if let Some(sv) = self.linger_virtual
            && self.linger.is_some_and(|t| now < t)
            && sv.slot < MAX_VIRTUAL_DISPLAYS
        {
            used[sv.slot] = true;
        }
        used.iter().position(|&u| !u)
    }

    fn apply_set_virtual(
        &mut self,
        sid: u64,
        on: bool,
        width: u32,
        height: u32,
        now: Instant,
    ) {
        let cfg = VirtualDisplayConfig { on, width, height }.sanitized();
        if !self.usable || !self.sessions.contains(&sid) {
            return;
        }
        self.virtual_failed.remove(&sid);
        if on {
            if let Some(existing) = self.virtuals.get_mut(&sid) {
                existing.width = cfg.width;
                existing.height = cfg.height;
            } else if let Some(slot) = self.allocate_slot(now) {
                self.virtuals.insert(
                    sid,
                    SessionVirtual {
                        slot,
                        width: cfg.width,
                        height: cfg.height,
                    },
                );
            } else {
                self.virtual_failed
                    .insert(sid, "maximum virtual displays reached".into());
            }
        } else {
            self.virtuals.remove(&sid);
            // 关闭虚拟屏幕时必须同步关闭防窥（开启防窥的前提是虚拟屏幕）
            if self.holders.remove(&sid) && self.holders.is_empty() {
                self.linger = None;
                self.linger_virtual = None;
            }
        }
    }

    fn apply_set_privacy(
        &mut self,
        sid: u64,
        on: bool,
        possible: bool,
        is_allowed: bool,
        now: Instant,
    ) {
        if !possible || !is_allowed || !self.sessions.contains(&sid) {
            return;
        }
        self.failed = None;
        self.linger = None;
        self.linger_virtual = None;
        if on {
            if !self.virtuals.contains_key(&sid) {
                if let Some(slot) = self.allocate_slot(now) {
                    self.virtuals.insert(
                        sid,
                        SessionVirtual {
                            slot,
                            width: 0,
                            height: 0,
                        },
                    );
                } else {
                    self.failed = Some("maximum virtual displays reached".into());
                    return;
                }
            }
            self.holders.insert(sid);
        } else {
            // 关闭防窥保留虚拟屏幕
            self.holders.clear();
        }
    }

    fn apply_start(
        &mut self,
        sid: u64,
        vd: Option<VirtualDisplayConfig>,
        privacy: bool,
        possible: bool,
        is_allowed: bool,
        now: Instant,
    ) {
        if privacy && possible && is_allowed {
            self.linger = None;
            self.linger_virtual = None;
        }
        if let Some(cfg) = vd
            && cfg.on
        {
            self.apply_set_virtual(sid, true, cfg.width, cfg.height, now);
        }
        if privacy {
            self.apply_set_privacy(sid, true, possible, is_allowed, now);
        }
    }

    fn poke(&mut self) {
        self.poked = true;
        HUB.wake.notify_all();
    }
}

static HUB: LazyLock<Hub> = LazyLock::new(|| Hub {
    wants: Mutex::default(),
    wake: Condvar::new(),
    privacy: watch::Sender::new(Privacy {
        state: PrivacyState::Unavailable,
        detail: None,
    }),
    displays: watch::Sender::new(0),
    virtual_changes: watch::Sender::new(0),
});

static PRIVACY_ALLOWED: LazyLock<std::sync::atomic::AtomicBool> =
    LazyLock::new(|| std::sync::atomic::AtomicBool::new(crate::config::settings().privacy_mode));

/// 当前平台是否支持防窥模式
pub fn supports_privacy() -> bool {
    HAS_PRIVACY
}

/// 被控端的设置允许防窥模式
pub fn allowed() -> bool {
    PRIVACY_ALLOWED.load(std::sync::atomic::Ordering::Acquire)
}

pub fn set_allowed(on: bool) {
    PRIVACY_ALLOWED.store(on, std::sync::atomic::Ordering::Release);
    if !on {
        release_privacy();
    }
    let w = HUB.wants.lock().unwrap_or_else(|e| e.into_inner());
    publish(&w);
}

pub fn save_allowed(hub: &crate::status::StatusHub, on: bool) {
    match crate::config::save_privacy_mode(on) {
        Ok(()) => set_allowed(on),
        Err(e) => tracing::warn!("can't save privacy_mode: {e:#}"),
    }
    let current = allowed();
    hub.send_modify(|s| s.host.privacy_mode = Some(current));
}

/// 通知会话虚拟屏幕状态可能有变化
pub(super) fn publish_virtual() {
    HUB.virtual_changes.send_modify(|g| *g = g.wrapping_add(1));
}

/// 按现在想要的、管理线程报告的，更新发给控制端的状态
fn publish(w: &Wanted) {
    let now = Instant::now();
    let (state, detail) = if !w.privacy_possible() {
        (PrivacyState::Unavailable, None)
    } else if !allowed() {
        (PrivacyState::NotAllowed, None)
    } else if w.privacy(now) {
        (
            if w.on {
                PrivacyState::On
            } else {
                PrivacyState::Starting
            },
            None,
        )
    } else if let Some(d) = &w.failed {
        (PrivacyState::Failed, Some(d.clone()))
    } else {
        (PrivacyState::Off, None)
    };
    let p = Privacy { state, detail };
    HUB.privacy.send_if_modified(|old| {
        let changed = *old != p;
        *old = p;
        changed
    });
}

/// 防窥没能打开（由管理线程调用）：不再要它，告诉控制端为什么
#[cfg(any(windows, target_os = "macos"))]
fn fail(detail: String) {
    tracing::warn!("privacy mode failed: {detail}");
    let mut w = HUB.wants.lock().unwrap();
    w.holders.clear();
    w.linger = None;
    w.linger_virtual = None;
    w.failed = Some(detail);
    publish(&w);
}

#[cfg(any(windows, target_os = "macos"))]
pub(super) fn fail_virtual_slot(slot: usize, detail: String) {
    tracing::warn!(slot, "virtual display slot failed: {detail}");
    let mut w = HUB.wants.lock().unwrap();
    let sids: Vec<u64> = w
        .virtuals
        .iter()
        .filter_map(|(&sid, sv)| (sv.slot == slot).then_some(sid))
        .collect();
    let mut priv_changed = false;
    for sid in sids {
        w.virtuals.remove(&sid);
        w.virtual_failed.insert(sid, detail.clone());
        if w.holders.remove(&sid) {
            priv_changed = true;
            if w.holders.is_empty() {
                w.linger = None;
                w.linger_virtual = None;
            }
        }
    }
    if priv_changed {
        publish(&w);
    }
    publish_virtual();
}

#[cfg(windows)]
pub(super) fn fail_all_pending_virtual(detail: String) {
    tracing::warn!("virtual display failed: {detail}");
    let mut w = HUB.wants.lock().unwrap();
    let pending: Vec<u64> = w
        .virtuals
        .iter()
        .filter_map(|(&sid, sv)| (!w.active_slots.contains_key(&sv.slot)).then_some(sid))
        .collect();
    let mut priv_changed = false;
    for sid in pending {
        w.virtuals.remove(&sid);
        w.virtual_failed.insert(sid, detail.clone());
        if w.holders.remove(&sid) {
            priv_changed = true;
            if w.holders.is_empty() {
                w.linger = None;
                w.linger_virtual = None;
            }
        }
    }
    if priv_changed {
        publish(&w);
    }
    publish_virtual();
}

/// 一个会话对虚拟显示器的需要（见模块说明）。丢掉时离开
pub struct Lease {
    session_id: u64,
}

/// 会话开始：有会话就要有显示器可看（补屏）
pub fn join(session_id: u64) -> Lease {
    #[cfg(windows)]
    let usable = device::usable();
    #[cfg(target_os = "macos")]
    let usable = mac::usable();
    #[cfg(not(any(windows, target_os = "macos")))]
    let usable = false;
    #[cfg(target_os = "macos")]
    let privacy = curtain::usable();
    let mut w = HUB.wants.lock().unwrap();
    w.sessions.insert(session_id);
    w.idle_since = None;
    w.usable = usable;
    #[cfg(target_os = "macos")]
    {
        w.curtain = privacy;
    }
    #[cfg(windows)]
    if usable && !w.running {
        w.running = true;
        w.stopping = false;
        manager::spawn();
    }
    // 补屏、防窥都在 mac 的管理线程上
    #[cfg(target_os = "macos")]
    if (usable || privacy) && !w.running {
        w.running = true;
        w.stopping = false;
        mac::spawn();
    }
    publish(&w);
    publish_virtual();
    w.poke();
    Lease { session_id }
}

impl Lease {
    /// 控制端打开 / 关闭防窥模式（打开时自动连带开启虚拟屏幕；不能用、不允许时什么也不做）
    pub fn set_privacy(&self, on: bool) {
        let now = Instant::now();
        let mut w = HUB.wants.lock().unwrap();
        let possible = w.privacy_possible();
        let is_allowed = allowed();
        if !possible || !is_allowed || !w.sessions.contains(&self.session_id) {
            return;
        }
        w.apply_set_privacy(self.session_id, on, possible, is_allowed, now);
        tracing::info!(
            session_id = self.session_id,
            on,
            "the controller switched privacy mode"
        );
        publish(&w);
        publish_virtual();
        w.poke();
    }

    /// 控制端打开 / 关闭自定义虚拟屏幕并设置分辨率（关闭虚拟屏幕时同步关闭防窥）
    pub fn set_virtual_display(&self, on: bool, width: u32, height: u32) {
        let now = Instant::now();
        let mut w = HUB.wants.lock().unwrap();
        if !w.usable || !w.sessions.contains(&self.session_id) {
            return;
        }
        w.apply_set_virtual(self.session_id, on, width, height, now);
        tracing::info!(
            session_id = self.session_id,
            on,
            width,
            height,
            "the controller updated virtual display"
        );
        publish(&w);
        publish_virtual();
        w.poke();
    }

    /// 会话握手确认之后一次应用开始时的自定义虚拟屏幕和防窥偏好
    pub fn apply_start(&self, virtual_display: Option<VirtualDisplayConfig>, privacy: bool) {
        let now = Instant::now();
        let mut w = HUB.wants.lock().unwrap();
        if !w.sessions.contains(&self.session_id) {
            return;
        }
        let possible = w.privacy_possible();
        let is_allowed = allowed();
        w.apply_start(
            self.session_id,
            virtual_display,
            privacy,
            possible,
            is_allowed,
            now,
        );
        publish(&w);
        publish_virtual();
        w.poke();
    }

    /// 本会话的自定义虚拟屏幕状态；这个平台不支持时为 `None`
    pub fn virtual_display(&self) -> Option<VirtualDisplayStatus> {
        if !HAS_VIRTUAL_DISPLAY {
            return None;
        }
        let w = HUB.wants.lock().unwrap();
        if !w.usable {
            return Some(VirtualDisplayStatus {
                state: VirtualDisplayState::Unavailable,
                display_name: None,
                #[cfg(target_os = "macos")]
                cg_id: None,
                width: 0,
                height: 0,
                detail: None,
            });
        }
        if let Some(sv) = w.virtuals.get(&self.session_id) {
            if let Some(av) = w.active_slots.get(&sv.slot) {
                return Some(VirtualDisplayStatus {
                    state: VirtualDisplayState::On,
                    display_name: Some(av.name.clone()),
                    #[cfg(target_os = "macos")]
                    cg_id: Some(av.cg_id),
                    width: av.width,
                    height: av.height,
                    detail: None,
                });
            }
            return Some(VirtualDisplayStatus {
                state: VirtualDisplayState::Starting,
                display_name: None,
                #[cfg(target_os = "macos")]
                cg_id: None,
                width: sv.width,
                height: sv.height,
                detail: None,
            });
        }
        if let Some(detail) = w.virtual_failed.get(&self.session_id) {
            return Some(VirtualDisplayStatus {
                state: VirtualDisplayState::Failed,
                display_name: None,
                #[cfg(target_os = "macos")]
                cg_id: None,
                width: 0,
                height: 0,
                detail: Some(detail.clone()),
            });
        }
        Some(VirtualDisplayStatus {
            state: VirtualDisplayState::Off,
            display_name: None,
            #[cfg(target_os = "macos")]
            cg_id: None,
            width: 0,
            height: 0,
            detail: None,
        })
    }

    /// 虚拟屏幕状态变了
    pub fn virtual_display_changes(&self) -> watch::Receiver<u64> {
        HUB.virtual_changes.subscribe()
    }

    /// 防窥模式的状态；这个平台没有防窥模式时为 `None`（不告诉控制端，它就不显示这个开关）
    pub fn privacy(&self) -> Option<Privacy> {
        HAS_PRIVACY.then(|| HUB.privacy.borrow().clone())
    }

    /// 防窥模式的状态变了
    pub fn privacy_changes(&self) -> watch::Receiver<Privacy> {
        HUB.privacy.subscribe()
    }

    /// 改过显示设置了（会话马上重新列出显示器）
    pub fn display_changes(&self) -> watch::Receiver<u64> {
        HUB.displays.subscribe()
    }

    /// 能补一块虚拟显示器（会话开始时没有显示器的话值得等它，见 [`APPEAR_WAIT`]）
    pub fn can_fill_in(&self) -> bool {
        HUB.wants.lock().unwrap().usable
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let now = Instant::now();
        let mut w = HUB.wants.lock().unwrap();
        w.sessions.remove(&self.session_id);
        w.virtual_failed.remove(&self.session_id);
        let had_virtual = w.virtuals.remove(&self.session_id);
        if w.holders.remove(&self.session_id) && w.holders.is_empty() {
            // 打开防窥的都走了：接着开着，远程控制结束了才关（先锁屏，或者给断线的重连的时间，见 host::ending）
            w.linger = Some(now + PRIVACY_HOLD_MAX);
            w.linger_virtual = had_virtual;
        }
        if w.sessions.is_empty() {
            w.idle_since = Some(now);
        }
        publish(&w);
        publish_virtual();
        w.poke();
    }
}

/// 远程控制结束了（或者打开防窥的控制端走了、不会回来了，见 `host::ending`）：打开防窥的会话都不在的话，
/// 防窥马上关掉。还有会话开着它（例如断线的控制端带着它重连上了）时什么也不做
pub fn release_privacy() {
    let mut w = HUB.wants.lock().unwrap();
    if !w.holders.is_empty() || w.linger.is_none() {
        return;
    }
    w.linger = None;
    w.linger_virtual = None;
    tracing::info!("privacy mode ends with the remote control");
    publish(&w);
    publish_virtual();
    w.poke();
}

/// 被控端在运行、开着"不自动睡眠"（macOS，见 `power`）：没有会话时也预备着镜像的虚拟显示器，合上盖子之后
/// 连上来也有画面（虚拟显示器得在合盖之前就建好，见 [`mac`]）。笔记本才需要，台式机什么也不做
#[cfg(target_os = "macos")]
pub fn set_ready(on: bool) {
    let mut w = HUB.wants.lock().unwrap();
    if w.ready == on {
        return;
    }
    w.ready = on;
    if on && !w.running && crate::host::macos::lid_state().is_some() && mac::usable() {
        w.running = true;
        w.stopping = false;
        mac::spawn();
    }
    w.poke();
}

/// 本进程补屏的虚拟显示器的像素大小（macOS，见 [`mac`]）；`id` 不是它时为 `None`
#[cfg(target_os = "macos")]
pub fn pixels(id: u32) -> Option<(u32, u32)> {
    mac::pixels(id)
}

/// 补屏的虚拟显示器的模式变过就加一（macOS，见 [`mac`]）：在这之前打开的、采集它的流要重新打开
#[cfg(target_os = "macos")]
pub fn mode_generation() -> u64 {
    mac::mode_generation()
}

/// macOS：被控端起来看、换补屏的虚拟显示器的模式的子进程（本进程做不了，见 [`mac`]）。不是它的命令行时为 `None`，
/// 否则是退出码
#[cfg(target_os = "macos")]
pub fn cli() -> Option<i32> {
    mac::cli()
}

/// 防窥模式盖在本机显示器上的黑窗口（macOS，窗口编号，见 [`curtain`]）：采集时去掉它们
#[cfg(target_os = "macos")]
pub fn cover_windows() -> Vec<u32> {
    curtain::cover_windows()
}

/// 黑窗口变了就加一（macOS）：在这之前打开的采集要重新打开
#[cfg(target_os = "macos")]
pub fn cover_generation() -> u64 {
    curtain::cover_generation()
}

/// 补屏的虚拟显示器在桌面上的名字（和 `DisplayInfo::name` 一样，例如 `DISPLAY19`）；没在补屏（没有它、开着防窥、
/// 或开着自定义虚拟屏幕）时为 `None`。本机的显示器回到桌面上之后它马上就要停用：会话不再跟着它（见 `host::session`）。
/// 要查显示设置，放在不挡异步任务的线程上调用
pub fn filling_in() -> Option<String> {
    #[cfg(windows)]
    {
        let now = Instant::now();
        let w = HUB.wants.lock().unwrap();
        if w.privacy(now) || w.has_custom_virtual(now) {
            return None;
        }
        drop(w);
        topology::virtual_name()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// 根据虚拟屏幕状态在本机显示器列表里找出对应 `DisplayInfo::index`
pub fn resolve_display_index(
    status: &VirtualDisplayStatus,
    displays: &[DisplayInfo],
) -> Option<u8> {
    #[cfg(windows)]
    {
        let name = status.display_name.as_deref()?;
        displays.iter().find(|d| d.name == name).map(|d| d.index)
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(id) = status.cg_id {
            let expected = format!("Display {id}");
            if let Some(d) = displays.iter().find(|d| d.name == expected) {
                return Some(d.index);
            }
            if objc2_core_graphics::CGDisplayIsMain(id) {
                return displays.iter().find(|d| d.primary).map(|d| d.index);
            }
        }
        status
            .display_name
            .as_deref()
            .and_then(|name| displays.iter().find(|d| d.name == name).map(|d| d.index))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (status, displays);
        None
    }
}

/// 进程启动时（还没有会话）、卸载时：上次意外退出没恢复的恢复掉（见模块说明）
pub fn recover() {
    #[cfg(windows)]
    if device::usable() {
        manager::recover();
    }
}

/// 进程退出：恢复原样（停用虚拟显示器、放回本机的显示器、放开键盘鼠标；macOS 撤掉补屏的虚拟显示器），最多等几秒
pub fn shutdown() {
    let mut w = HUB.wants.lock().unwrap();
    if !w.running {
        return;
    }
    w.stopping = true;
    w.poke();
    let _ = HUB
        .wake
        .wait_timeout_while(w, Duration::from_secs(5), |w| w.running)
        .unwrap();
}

/// 测试用：现在有哪些会话、各自打开了防窥没有
#[cfg(test)]
fn sessions() -> std::collections::HashMap<u64, bool> {
    let w = HUB.wants.lock().unwrap();
    w.sessions
        .iter()
        .map(|s| (*s, w.holders.contains(s)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usable_wanted(sids: &[u64]) -> Wanted {
        let mut w = Wanted {
            usable: true,
            ..Wanted::default()
        };
        for &sid in sids {
            w.sessions.insert(sid);
        }
        w
    }

    /// 开不了防窥（Windows 没装驱动、没有权限，macOS 没有"辅助功能"权限）：开关防窥什么也不做，会话进出照常记着
    #[test]
    fn without_the_driver_nothing_happens() {
        let a = join(9001);
        let b = join(9002);
        if HUB.wants.lock().unwrap().privacy_possible() {
            // 这台电脑装了驱动、测试又有管理员权限（macOS：终端有辅助功能权限）：不在这里黑屏、挡住键盘鼠标
            return;
        }
        a.set_privacy(true);
        assert_eq!(sessions().get(&9001), Some(&false));
        assert_eq!(
            a.privacy().map(|p| p.state),
            HAS_PRIVACY.then_some(PrivacyState::Unavailable)
        );
        drop(a);
        assert!(!sessions().contains_key(&9001));
        assert!(sessions().contains_key(&9002));
        drop(b);
    }

    #[test]
    fn privacy_and_virtual_display_coupling() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1, 2]);

        // 开启防窥会自动分配并开启虚拟屏幕
        w.apply_set_privacy(1, true, true, true, now);
        assert!(w.holders.contains(&1));
        assert_eq!(
            w.virtuals.get(&1),
            Some(&SessionVirtual {
                slot: 0,
                width: 0,
                height: 0
            })
        );

        // 关闭防窥保留虚拟屏幕
        w.apply_set_privacy(1, false, true, true, now);
        assert!(w.holders.is_empty());
        assert!(w.virtuals.contains_key(&1));

        // 再次开启防窥并更新分辨率后关闭虚拟屏幕 -> 自动关闭防窥，且不影响其他会话的虚拟屏幕
        w.apply_set_virtual(2, true, 2560, 1440, now);
        assert_eq!(w.virtuals.get(&2).map(|v| v.slot), Some(1));
        w.apply_set_privacy(1, true, true, true, now);
        w.apply_set_virtual(1, false, 0, 0, now);
        assert!(!w.holders.contains(&1));
        assert!(!w.virtuals.contains_key(&1));
        assert_eq!(
            w.virtuals.get(&2),
            Some(&SessionVirtual {
                slot: 1,
                width: 2560,
                height: 1440
            })
        );
    }

    #[test]
    fn allocates_up_to_four_slots_and_rejects_fifth() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1, 2, 3, 4, 5]);
        for (idx, sid) in [1u64, 2, 3, 4].into_iter().enumerate() {
            w.apply_set_virtual(sid, true, 1920, 1080, now);
            assert_eq!(w.virtuals.get(&sid).map(|v| v.slot), Some(idx));
        }
        w.apply_set_virtual(5, true, 1920, 1080, now);
        assert!(!w.virtuals.contains_key(&5));
        assert!(w.virtual_failed.contains_key(&5));
    }

    #[test]
    fn reconnect_with_privacy_reuses_lingering_slot() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1]);
        w.apply_set_privacy(1, true, true, true, now);
        let sv = w.virtuals.remove(&1);
        w.holders.remove(&1);
        w.sessions.remove(&1);
        w.linger = Some(now + PRIVACY_HOLD_MAX);
        w.linger_virtual = sv;

        // 重连会话带着 privacy + 自定义分辨率进来：应清掉 linger 并继续占槽位 0
        w.sessions.insert(2);
        w.apply_start(
            2,
            Some(VirtualDisplayConfig {
                on: true,
                width: 2560,
                height: 1440,
            }),
            true,
            true,
            true,
            now,
        );
        assert!(w.linger.is_none());
        assert!(w.linger_virtual.is_none());
        assert!(w.holders.contains(&2));
        assert_eq!(
            w.virtuals.get(&2),
            Some(&SessionVirtual {
                slot: 0,
                width: 2560,
                height: 1440
            })
        );
    }
}
