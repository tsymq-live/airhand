#[cfg(windows)]
mod block;
#[cfg(windows)]
pub(crate) use block::blocking_input;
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
pub(crate) mod saver;
#[cfg(windows)]
mod topology;
#[cfg_attr(not(windows), allow(dead_code))]
mod vdd_path;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::session::{
    DisplayInfo, MAX_VIRTUAL_DISPLAYS, PrivacyState, VirtualDisplayConfig, VirtualDisplayState,
};
use tokio::sync::watch;

use crate::config::PrivacyPolicy;
use crate::host::ending;
#[cfg(windows)]
use plan::Capture;

const HAS_PRIVACY: bool = cfg!(any(windows, target_os = "macos"));
const HAS_VIRTUAL_DISPLAY: bool = cfg!(any(windows, target_os = "macos"));

const PRIVACY_HOLD_MAX: Duration = Duration::from_secs(90);
#[cfg(any(windows, target_os = "macos"))]
const SESSION_LINGER: Duration = Duration::from_secs(30);
pub const APPEAR_WAIT: Duration = Duration::from_secs(15);
/// 会话启动时每 300ms、之后每 2s 列一次屏。一次空列表可能只是切换显示模式；
/// 会话不再报告时也不能一直拿旧的空列表重启设备。
#[cfg(windows)]
const EMPTY_SETTLE: Duration = Duration::from_secs(1);
#[cfg(windows)]
const REPORT_EXPIRY: Duration = Duration::from_secs(5);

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Privacy {
    pub state: PrivacyState,
    pub detail: Option<String>,
}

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
    pub scale: Option<u16>,
    pub position: Option<u8>,
    pub req_gen: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(super) struct ActiveVirtual {
    pub name: String,
    #[cfg(target_os = "macos")]
    pub cg_id: u32,
    pub width: u32,
    pub height: u32,
    pub mode_error: Option<String>,
    pub applied_gen: u64,
}

struct Hub {
    wants: Mutex<Wanted>,
    wake: Condvar,
    privacy: watch::Sender<Privacy>,
    displays: watch::Sender<u64>,
    virtual_changes: watch::Sender<u64>,
}

/// 各会话枚举的是同一个桌面，只保留最近的报告。报告者退出、停止报告或看到本机屏就不再干预补屏。
#[cfg(windows)]
struct CaptureReport {
    session_id: u64,
    capture: Capture,
    since: Instant,
    last: Instant,
}

#[derive(Default)]
struct Wanted {
    policy: PrivacyPolicy,
    sessions: HashSet<u64>,
    #[cfg(windows)]
    report: Option<CaptureReport>,
    holders: HashSet<u64>,
    privacy_failures: HashMap<u64, String>,
    linger: Option<Instant>,
    linger_virtual: Option<SessionVirtual>,
    virtuals: HashMap<u64, SessionVirtual>,
    privacy_auto_virtuals: HashSet<u64>,
    virtual_failed: HashMap<u64, String>,
    virtual_req_gen: u64,
    active_slots: BTreeMap<usize, ActiveVirtual>,
    idle_since: Option<Instant>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    ready: bool,
    #[cfg(any(target_os = "macos", test))]
    standby_asleep: Option<bool>,
    failed: Option<String>,
    on: bool,
    usable: bool,
    #[cfg(windows)]
    saver: bool,
    /// 仅屏保：被控端明确允许 USB HID 可用时放开本机键鼠。
    #[cfg(windows)]
    saver_usb: bool,
    /// 当前屏保实际放开了本机键鼠，不能对控制端报告已拦截。
    #[cfg(windows)]
    screen_only: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    curtain: bool,
    #[cfg(windows)]
    active_saver: bool,
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    last_error: Option<String>,
    poked: bool,
    running: bool,
    stopping: bool,
}

impl Wanted {
    #[cfg(any(target_os = "macos", test))]
    fn take_standby_wake(&mut self) -> bool {
        self.standby_asleep.take() == Some(true)
            && self.ready
            && !self.stopping
            && self.sessions.is_empty()
    }

    fn next_virtual_req_gen(&mut self) -> u64 {
        self.virtual_req_gen = self.virtual_req_gen.wrapping_add(1).max(1);
        self.virtual_req_gen
    }

    fn set_usable(&mut self, usable: bool) {
        self.usable = usable;
        #[cfg(windows)]
        if !usable && !self.active_saver {
            // 隔离中途驱动被移除：不能让失效的请求一直占着防窥开关；屏保不依赖它。
            self.apply_force_release_privacy();
            self.on = false;
        }
    }

    fn privacy(&self, now: Instant) -> bool {
        !self.holders.is_empty() || self.linger.is_some_and(|t| now < t)
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn sessions(&self, now: Instant) -> bool {
        !self.sessions.is_empty() || self.idle_since.is_some_and(|t| now < t + SESSION_LINGER)
    }

    #[cfg(windows)]
    fn use_saver(&self, now: Instant) -> bool {
        if self.on || self.privacy(now) {
            self.active_saver
        } else {
            self.saver && !(self.usable && self.has_custom_virtual(now))
        }
    }

    #[cfg(windows)]
    fn wants_saver(&self, now: Instant) -> bool {
        !self.stopping && self.active_saver && self.privacy(now)
    }

    fn privacy_possible(&self, _now: Instant) -> bool {
        #[cfg(windows)]
        {
            self.running
                && if self.use_saver(_now) {
                    saver::supported()
                } else {
                    self.usable
                }
        }
        #[cfg(target_os = "macos")]
        {
            self.usable && self.curtain
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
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
    pub(super) fn active_virtual_slot_gens(&self, now: Instant) -> BTreeMap<usize, u64> {
        let mut out = BTreeMap::new();
        for sv in self.virtuals.values() {
            out.insert(sv.slot, sv.req_gen);
        }
        if let Some(sv) = self.linger_virtual
            && self.linger.is_some_and(|t| now < t)
        {
            out.entry(sv.slot).or_insert(sv.req_gen);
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

    fn set_policy(&mut self, policy: PrivacyPolicy) {
        self.policy = policy;
        // 手动和自动之间切换不改变本次开关。禁止则马上撤销，包括等待重连的防窥。
        if policy == PrivacyPolicy::Disabled {
            self.apply_force_release_privacy();
            self.failed = None;
        }
    }

    fn apply_set_virtual(
        &mut self,
        sid: u64,
        on: bool,
        width: u32,
        height: u32,
        scale: Option<u16>,
        position: Option<u8>,
        now: Instant,
    ) {
        let cfg = VirtualDisplayConfig { on, width, height, scale, position }.sanitized();
        if !self.usable || !self.sessions.contains(&sid) {
            return;
        }
        // Isolation owns this display until the session explicitly releases privacy.
        if !on && self.holders.contains(&sid) && self.virtuals.contains_key(&sid) {
            return;
        }
        self.privacy_auto_virtuals.remove(&sid);
        self.virtual_failed.remove(&sid);
        if on {
            #[cfg(windows)]
            if self.active_saver && self.privacy(now) {
                self.virtual_failed.insert(
                    sid,
                    "turn off privacy mode before enabling a virtual display".into(),
                );
                return;
            }
            if self.virtuals.contains_key(&sid) {
                let req_gen = self.next_virtual_req_gen();
                if let Some(existing) = self.virtuals.get_mut(&sid) {
                    existing.width = cfg.width;
                    existing.height = cfg.height;
                    existing.scale = cfg.scale;
                    existing.position = cfg.position;
                    existing.req_gen = req_gen;
                }
            } else if let Some(slot) = self.allocate_slot(now) {
                let req_gen = self.next_virtual_req_gen();
                self.virtuals.insert(
                    sid,
                    SessionVirtual {
                        slot,
                        width: cfg.width,
                        height: cfg.height,
                        scale: cfg.scale,
                        position: cfg.position,
                        req_gen,
                    },
                );
            } else {
                self.virtual_failed
                    .insert(sid, "maximum virtual displays reached".into());
            }
        } else {
            self.virtuals.remove(&sid);
        }
    }

    fn apply_set_privacy(&mut self, sid: u64, on: bool, possible: bool, now: Instant) {
        if !possible
            || self.policy == PrivacyPolicy::Disabled
            || !self.sessions.contains(&sid)
        {
            return;
        }
        self.privacy_failures.remove(&sid);
        if !on {
            // A peer cannot release another controller's lease or reconnect grace.
            self.holders.remove(&sid);
            return;
        }
        self.failed = None;
        self.linger = None;
        self.linger_virtual = None;
        #[cfg(windows)]
        {
            self.active_saver = self.use_saver(now);
            if self.active_saver {
                if self.has_custom_virtual(now) {
                    self.failed = Some("privacy screen is still being restored".into());
                    return;
                }
                self.holders.insert(sid);
                return;
            }
        }
        if !self.virtuals.contains_key(&sid) {
            if let Some(slot) = self.allocate_slot(now) {
                let req_gen = self.next_virtual_req_gen();
                self.virtuals.insert(
                    sid,
                    SessionVirtual {
                        slot,
                        width: 0,
                        height: 0,
                        scale: None,
                        position: None,
                        req_gen,
                    },
                );
                self.privacy_auto_virtuals.insert(sid);
            } else {
                self.privacy_failures.insert(sid, "maximum virtual displays reached".into());
                return;
            }
        }
        self.holders.insert(sid);
    }

    /// `requested` 是控制端握手里带的重连状态，不是用户刚刚操作了开关。
    fn start_privacy(
        &mut self,
        sid: u64,
        first: bool,
        vd: Option<VirtualDisplayConfig>,
        requested: bool,
        possible: bool,
        now: Instant,
    ) {
        if first {
            self.failed = None;
        }
        let want = match self.policy {
            PrivacyPolicy::Disabled => false,
            PrivacyPolicy::Manual => requested,
            // 这一轮的实际状态优先于重连时可能过期的开关。
            PrivacyPolicy::Automatic => first || self.privacy(now),
        };
        if want && possible {
            self.linger = None;
            self.linger_virtual = None;
        }
        if let Some(cfg) = vd
            && cfg.on
        {
            self.apply_set_virtual(sid, true, cfg.width, cfg.height, cfg.scale, cfg.position, now);
        }
        if !want {
            return;
        }
        if !possible {
            self.failed = Some("privacy mode is unavailable".into());
            return;
        }
        self.apply_set_privacy(sid, true, possible, now);
    }

    fn leave(&mut self, sid: u64, now: Instant) {
        self.sessions.remove(&sid);
        self.privacy_failures.remove(&sid);
        #[cfg(windows)]
        if self.report.as_ref().is_some_and(|r| r.session_id == sid) {
            self.report = None;
        }
        self.privacy_auto_virtuals.remove(&sid);
        self.virtual_failed.remove(&sid);
        let had_virtual = self.virtuals.remove(&sid);
        if self.holders.remove(&sid) && self.holders.is_empty() {
            self.linger = Some(now + PRIVACY_HOLD_MAX);
            self.linger_virtual = had_virtual;
        }
        if self.sessions.is_empty() {
            self.idle_since = Some(now);
        }
    }

    #[cfg(windows)]
    fn capture(&self, now: Instant) -> Capture {
        let Some(r) = &self.report else {
            return Capture::Other;
        };
        if self.stopping
            || !self.usable
            || self.privacy(now)
            || self.has_custom_virtual(now)
            || now.saturating_duration_since(r.last) >= REPORT_EXPIRY
            || (r.capture == Capture::Empty && r.last.duration_since(r.since) < EMPTY_SETTLE)
        {
            return Capture::Other;
        }
        r.capture
    }

    #[cfg(windows)]
    fn report_displays(&mut self, id: u64, capture: Capture, now: Instant) {
        let before = self.capture(now);
        if capture == Capture::Other
            || !self.usable
            || self.privacy(now)
            || self.has_custom_virtual(now)
        {
            self.report = None;
        } else if let Some(r) = &mut self.report
            && r.capture == capture
            && now.duration_since(r.last) < REPORT_EXPIRY
        {
            r.last = now;
            r.session_id = id;
        } else {
            self.report = Some(CaptureReport {
                session_id: id,
                capture,
                since: now,
                last: now,
            });
        }
        let after = self.capture(now);
        if before != after {
            tracing::info!(session_id = id, capture = ?after, "desktop capture availability changed");
            self.poke();
        }
    }

    fn apply_force_release_privacy(&mut self) {
        self.holders.clear();
        self.privacy_failures.clear();
        self.linger = None;
        self.linger_virtual = None;
        for sid in self.privacy_auto_virtuals.drain() {
            self.virtuals.remove(&sid);
        }
    }

    #[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
    fn apply_fail_privacy(&mut self, detail: String) {
        self.apply_force_release_privacy();
        self.on = false;
        self.failed = Some(detail.clone());
        self.last_error = Some(detail);
    }

    #[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
    fn virtual_display_status(&self, sid: u64) -> VirtualDisplayStatus {
        if !self.usable {
            return VirtualDisplayStatus {
                state: VirtualDisplayState::Unavailable,
                display_name: None,
                #[cfg(target_os = "macos")]
                cg_id: None,
                width: 0,
                height: 0,
                detail: None,
            };
        }
        if let Some(sv) = self.virtuals.get(&sid) {
            if let Some(av) = self.active_slots.get(&sv.slot)
                && av.applied_gen == sv.req_gen
            {
                return VirtualDisplayStatus {
                    state: VirtualDisplayState::On,
                    display_name: Some(av.name.clone()),
                    #[cfg(target_os = "macos")]
                    cg_id: Some(av.cg_id),
                    width: av.width,
                    height: av.height,
                    detail: av.mode_error.clone(),
                };
            }
            return VirtualDisplayStatus {
                state: VirtualDisplayState::Starting,
                display_name: None,
                #[cfg(target_os = "macos")]
                cg_id: None,
                width: sv.width,
                height: sv.height,
                detail: None,
            };
        }
        if let Some(detail) = self.virtual_failed.get(&sid) {
            return VirtualDisplayStatus {
                state: VirtualDisplayState::Failed,
                display_name: None,
                #[cfg(target_os = "macos")]
                cg_id: None,
                width: 0,
                height: 0,
                detail: Some(detail.clone()),
            };
        }
        VirtualDisplayStatus {
            state: VirtualDisplayState::Off,
            display_name: None,
            #[cfg(target_os = "macos")]
            cg_id: None,
            width: 0,
            height: 0,
            detail: None,
        }
    }

    fn poke(&mut self) {
        self.poked = true;
        HUB.wake.notify_all();
    }
}

static HUB: LazyLock<Hub> = LazyLock::new(|| Hub {
    wants: Mutex::new(Wanted {
        policy: crate::config::settings().privacy_policy,
        #[cfg(windows)]
        saver: crate::config::settings().privacy_saver,
        #[cfg(windows)]
        saver_usb: crate::config::settings().privacy_saver_usb,
        ..Default::default()
    }),
    wake: Condvar::new(),
    privacy: watch::Sender::new(Privacy {
        state: PrivacyState::Unavailable,
        detail: None,
    }),
    displays: watch::Sender::new(0),
    virtual_changes: watch::Sender::new(0),
});

pub fn supports_privacy() -> bool {
    HAS_PRIVACY
}

pub fn policy() -> PrivacyPolicy {
    HUB.wants.lock().unwrap_or_else(|e| e.into_inner()).policy
}

pub fn allowed() -> bool {
    policy().is_allowed()
}

pub fn on_start() -> bool {
    policy().is_automatic()
}

pub fn set_policy(policy: PrivacyPolicy) {
    let mut w = HUB.wants.lock().unwrap_or_else(|e| e.into_inner());
    w.set_policy(policy);
    publish(&w);
    publish_virtual();
    w.poke();
}

pub(super) fn publish_virtual() {
    HUB.virtual_changes.send_modify(|g| *g = g.wrapping_add(1));
}

fn privacy_status_with(w: &Wanted, possible: bool, now: Instant) -> Privacy {
    let (state, detail) = if w.policy == PrivacyPolicy::Disabled {
        (PrivacyState::NotAllowed, None)
    } else if !possible {
        (PrivacyState::Unavailable, w.failed.clone())
    } else if w.privacy(now) {
        let state = match w.on {
            false => PrivacyState::Starting,
            #[cfg(windows)]
            true if w.active_saver && w.screen_only => PrivacyState::ScreenOnly,
            true => PrivacyState::On,
        };
        (state, None)
    } else if let Some(d) = &w.failed {
        (PrivacyState::Failed, Some(d.clone()))
    } else {
        (PrivacyState::Off, None)
    };
    Privacy { state, detail }
}

#[cfg(test)]
fn privacy_status(w: &Wanted, now: Instant) -> Privacy {
    privacy_status_with(w, w.privacy_possible(now), now)
}

fn publish(w: &Wanted) {
    let now = Instant::now();
    let p = privacy_status_with(w, w.privacy_possible(now), now);
    HUB.privacy.send_if_modified(|old| {
        let changed = *old != p;
        *old = p;
        changed
    });
}

#[cfg(any(windows, target_os = "macos"))]
fn fail(detail: String) {
    tracing::warn!("privacy mode failed: {detail}");
    {
        let mut w = HUB.wants.lock().unwrap();
        w.apply_fail_privacy(detail);
        publish(&w);
        publish_virtual();
        w.poke();
    }
    crate::host::drivers::schedule_refresh();
}

#[cfg(target_os = "macos")]
pub(super) fn fail_virtual_slot(slot: usize, detail: String) {
    tracing::warn!(slot, "virtual display slot failed: {detail}");
    {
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
                w.privacy_failures.insert(sid, detail.clone());
                priv_changed = true;
                if w.holders.is_empty() {
                    w.linger = None;
                    w.linger_virtual = None;
                }
            }
        }
        w.last_error = Some(detail);
        if priv_changed {
            publish(&w);
            // Other owners may keep the global state unchanged.
            HUB.privacy.send_modify(|_| {});
        }
        publish_virtual();
    }
    crate::host::drivers::schedule_refresh();
}

#[cfg(windows)]
pub(super) fn fail_all_pending_virtual(detail: String) {
    tracing::warn!("virtual display failed: {detail}");
    {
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
                w.privacy_failures.insert(sid, detail.clone());
                priv_changed = true;
                if w.holders.is_empty() {
                    w.linger = None;
                    w.linger_virtual = None;
                }
            }
        }
        w.last_error = Some(detail);
        if priv_changed {
            publish(&w);
            // Other owners may keep the global state unchanged.
            HUB.privacy.send_modify(|_| {});
        }
        publish_virtual();
    }
    crate::host::drivers::schedule_refresh();
}

pub struct Lease {
    session_id: u64,
}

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
    w.set_usable(usable);
    #[cfg(target_os = "macos")]
    {
        w.curtain = privacy;
    }
    #[cfg(windows)]
    if (usable || saver::supported()) && !w.running {
        w.stopping = false;
        w.running = manager::spawn();
    }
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
    /// Windows 在确认握手之前不要先唤醒可能要隔离的显示器。
    pub(super) fn defer_wake(&self, requested: bool) -> bool {
        if !HAS_PRIVACY {
            return false;
        }
        match HUB.wants.lock().unwrap().policy {
            PrivacyPolicy::Disabled => false,
            PrivacyPolicy::Manual => requested,
            PrivacyPolicy::Automatic => true,
        }
    }

    /// 登记确认、自动防窥与重连状态在同一把锁内完成，确保并发桌面会话看到一致的本轮状态。
    pub(super) fn confirm_desktop(
        &self,
        presence: &ending::Slot,
        virtual_display: Option<VirtualDisplayConfig>,
        requested: bool,
    ) {
        let now = Instant::now();
        let mut w = HUB.wants.lock().unwrap();
        let first = presence.confirmed(self.session_id, true);
        if !w.sessions.contains(&self.session_id) {
            return;
        }
        let possible = w.privacy_possible(now);
        if HAS_PRIVACY {
            w.start_privacy(
                self.session_id,
                first,
                virtual_display,
                requested,
                possible,
                now,
            );
        } else if HAS_VIRTUAL_DISPLAY
            && let Some(cfg) = virtual_display
            && cfg.on
        {
            w.apply_set_virtual(self.session_id, true, cfg.width, cfg.height, cfg.scale, cfg.position, now);
        }
        publish(&w);
        publish_virtual();
        w.poke();
    }

    pub fn set_privacy(&self, on: bool) {
        let now = Instant::now();
        let mut w = HUB.wants.lock().unwrap();
        let possible = w.privacy_possible(now);
        if !possible
            || w.policy == PrivacyPolicy::Disabled
            || !w.sessions.contains(&self.session_id)
        {
            return;
        }
        w.apply_set_privacy(self.session_id, on, possible, now);
        tracing::info!(
            session_id = self.session_id,
            on,
            "the controller switched privacy mode"
        );
        publish(&w);
        publish_virtual();
        w.poke();
    }

    pub fn set_virtual_display(&self, on: bool, width: u32, height: u32, scale: Option<u16>, position: Option<u8>) {
        let now = Instant::now();
        let mut w = HUB.wants.lock().unwrap();
        if !w.usable || !w.sessions.contains(&self.session_id) {
            return;
        }
        w.apply_set_virtual(self.session_id, on, width, height, scale, position, now);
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

    pub fn virtual_display(&self) -> Option<VirtualDisplayStatus> {
        if !HAS_VIRTUAL_DISPLAY {
            return None;
        }
        let w = HUB.wants.lock().unwrap();
        Some(w.virtual_display_status(self.session_id))
    }

    pub fn virtual_display_changes(&self) -> watch::Receiver<u64> {
        HUB.virtual_changes.subscribe()
    }

    pub fn privacy(&self) -> Option<Privacy> {
        HAS_PRIVACY.then(|| HUB.privacy.borrow().clone())
    }

    // The physical protection is global, but only an owner can rely on it
    // across another controller's disconnect. Keep internal checks global.
    pub fn session_privacy(&self) -> Option<Privacy> {
        HAS_PRIVACY.then(|| {
            let w = HUB.wants.lock().unwrap();
            let now = Instant::now();
            if w.policy != PrivacyPolicy::Disabled && !w.holders.contains(&self.session_id)
                && let Some(detail) = w.privacy_failures.get(&self.session_id)
            {
                return Privacy { state: PrivacyState::Failed, detail: Some(detail.clone()) };
            }
            if w.privacy(now) && !w.holders.contains(&self.session_id) {
                return Privacy {
                    state: PrivacyState::Off,
                    detail: None,
                };
            }
            privacy_status_with(&w, w.privacy_possible(now), now)
        })
    }

    pub fn privacy_changes(&self) -> watch::Receiver<Privacy> {
        HUB.privacy.subscribe()
    }

    pub fn display_changes(&self) -> watch::Receiver<u64> {
        HUB.displays.subscribe()
    }

    pub fn can_fill_in(&self) -> bool {
        HUB.wants.lock().unwrap().usable
    }

    /// 只报告实际枚举结果；驱动设置、启用和停用始终由管理线程串行处理。
    pub(super) fn report_displays(
        &self,
        _displays: Option<&[DisplayInfo]>,
        _fill_in: Option<&str>,
    ) {
        #[cfg(windows)]
        {
            let capture = match _displays {
                Some([]) => Capture::Empty,
                Some([d]) if Some(d.name.as_str()) == _fill_in => Capture::VirtualOnly,
                _ => Capture::Other,
            };
            HUB.wants
                .lock()
                .unwrap()
                .report_displays(self.session_id, capture, Instant::now());
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut w = HUB.wants.lock().unwrap();
        w.leave(self.session_id, Instant::now());
        publish(&w);
        publish_virtual();
        w.poke();
    }
}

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

pub fn force_release_privacy() {
    let mut w = HUB.wants.lock().unwrap_or_else(|e| e.into_inner());
    w.apply_force_release_privacy();
    publish(&w);
    publish_virtual();
    w.poke();
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) struct RuntimeState {
    pub active_count: u32,
    pub privacy_on: bool,
    pub last_error: Option<String>,
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) fn runtime_state() -> RuntimeState {
    let w = HUB.wants.lock().unwrap();
    RuntimeState {
        active_count: w.active_slots.len() as u32,
        privacy_on: w.on,
        last_error: w.last_error.clone(),
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn mac_usable() -> bool {
    mac::usable()
}

#[cfg(target_os = "macos")]
pub fn set_ready(on: bool) {
    let mut w = HUB.wants.lock().unwrap();
    if w.ready == on {
        return;
    }
    w.ready = on;
    if !on {
        w.standby_asleep = None;
    }
    if on && !w.running && crate::host::macos::lid_state().is_some() && mac::usable() {
        w.running = true;
        w.stopping = false;
        mac::spawn();
    }
    w.poke();
}

#[cfg(target_os = "macos")]
pub fn pixels(id: u32) -> Option<(u32, u32)> {
    mac::pixels(id)
}

/// Whether a GDI device name belongs to an active Airhand virtual display.
#[cfg(windows)]
pub fn is_virtual_gdi(device_name: &str) -> bool {
    topology::virtual_gdi_names()
        .iter()
        .any(|name| name.eq_ignore_ascii_case(device_name))
}

#[cfg(target_os = "macos")]
pub fn mode_generation() -> u64 {
    mac::mode_generation()
}

#[cfg(target_os = "macos")]
pub fn cli() -> Option<i32> {
    mac::cli()
}

#[cfg(target_os = "macos")]
pub fn cover_windows() -> Vec<u32> {
    curtain::cover_windows()
}

#[cfg(target_os = "macos")]
pub fn cover_generation() -> u64 {
    curtain::cover_generation()
}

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

pub fn recover() {
    #[cfg(windows)]
    if device::usable() {
        manager::recover();
    } else {
        device::release_vdd_path();
    }
}

pub fn adopt_existing_driver() {
    #[cfg(windows)]
    device::try_adopt_existing_driver();
}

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
    #[test]
    fn wakes_only_a_sleeping_standby_mirror_once_per_close() {
        let mut w = Wanted {
            ready: true,
            ..Default::default()
        };
        assert!(!w.take_standby_wake(), "没有预备镜像");
        w.standby_asleep = Some(false);
        assert!(!w.take_standby_wake(), "亮着合盖");
        assert_eq!(w.standby_asleep, None);
        w.standby_asleep = Some(true);
        assert!(w.take_standby_wake());
        assert!(!w.take_standby_wake(), "重复通知、管理线程兜底不能再叫一次");

        w.sessions.insert(1);
        w.standby_asleep = Some(true);
        assert!(!w.take_standby_wake(), "会话自己负责唤醒");
        w.leave(1, Instant::now());
        assert!(!w.take_standby_wake(), "断开后不能重用上次合盖的状态");
        w.standby_asleep = Some(true);
        assert!(w.take_standby_wake(), "重新开盖又熄屏，正在等重连");
        w.ready = false;
        w.standby_asleep = Some(true);
        assert!(!w.take_standby_wake());
        w.ready = true;
        w.stopping = true;
        w.standby_asleep = Some(true);
        assert!(!w.take_standby_wake());
    }

    use super::*;

    fn usable_wanted(sids: &[u64]) -> Wanted {
        usable_wanted_with(PrivacyPolicy::Manual, sids)
    }

    fn usable_wanted_with(policy: PrivacyPolicy, sids: &[u64]) -> Wanted {
        let mut w = Wanted {
            policy,
            usable: true,
            #[cfg(windows)]
            running: true,
            #[cfg(target_os = "macos")]
            curtain: true,
            ..Wanted::default()
        };
        for &sid in sids {
            w.sessions.insert(sid);
        }
        w
    }

    #[cfg(windows)]
    #[test]
    fn fill_recovery_requires_repeated_fresh_reports_from_live_sessions() {
        let mut w = usable_wanted(&[1, 2, 3, 4]);
        let t = Instant::now();
        w.report_displays(1, Capture::Empty, t);
        // 一次空列表再等多久也不算；另一个会话看到画面时撤回。
        assert_eq!(w.capture(t + EMPTY_SETTLE), Capture::Other);
        w.report_displays(1, Capture::Empty, t + EMPTY_SETTLE);
        assert!(w.poked);
        assert_eq!(w.capture(t + EMPTY_SETTLE), Capture::Empty);
        w.stopping = true;
        assert_eq!(w.capture(t + EMPTY_SETTLE), Capture::Other);
        w.stopping = false;
        w.holders.insert(2);
        assert_eq!(w.capture(t + EMPTY_SETTLE), Capture::Other);
        w.holders.clear();
        w.report_displays(2, Capture::Other, t + EMPTY_SETTLE);
        assert_eq!(w.capture(t + EMPTY_SETTLE), Capture::Other);
        let t = t + EMPTY_SETTLE;
        w.report_displays(1, Capture::Empty, t);
        w.report_displays(1, Capture::Empty, t + EMPTY_SETTLE);
        let t = t + EMPTY_SETTLE + REPORT_EXPIRY;
        assert_eq!(w.capture(t), Capture::Other);
        w.report_displays(1, Capture::Empty, t);
        assert_eq!(w.capture(t), Capture::Other);
        w.report_displays(1, Capture::Empty, t + EMPTY_SETTLE);
        let t = t + EMPTY_SETTLE;
        for id in 1..=4 {
            w.leave(id, t);
        }
        assert_eq!(w.capture(t), Capture::Other);
        assert!(w.sessions(t));
        assert!(!w.sessions(t + SESSION_LINGER));
    }

    #[cfg(windows)]
    #[test]
    fn privacy_reports_actual_input_protection_not_the_preference() {
        if !saver::supported() {
            return;
        }
        let now = Instant::now();
        let mut w = Wanted {
            policy: PrivacyPolicy::Manual,
            running: true,
            saver: true,
            saver_usb: true,
            sessions: HashSet::from([1]),
            ..Default::default()
        };
        w.apply_set_privacy(1, true, true, now);
        assert!(w.wants_saver(now));
        assert_eq!(privacy_status(&w, now).state, PrivacyState::Starting);
        w.on = true;
        assert_eq!(privacy_status(&w, now).state, PrivacyState::On);
        w.screen_only = true;
        assert_eq!(privacy_status(&w, now).state, PrivacyState::ScreenOnly);
        w.on = false; // 安全桌面
        assert_eq!(privacy_status(&w, now).state, PrivacyState::Starting);
        w.screen_only = false; // 设备已断开，回到普通桌面后继续拦截
        w.on = true;
        assert_eq!(privacy_status(&w, now).state, PrivacyState::On);
        w.apply_set_privacy(1, false, true, now);
        assert_eq!(privacy_status(&w, now).state, PrivacyState::Off);
    }

    #[cfg(windows)]
    #[test]
    fn saver_needs_no_driver_and_stays_selected_across_reconnect() {
        let now = Instant::now();
        let mut w = Wanted {
            running: true,
            saver: true,
            sessions: HashSet::from([1, 2]),
            ..Default::default()
        };
        assert_eq!(w.privacy_possible(now), saver::supported());
        assert!(!w.usable);
        w.active_saver = w.use_saver(now);
        w.holders.insert(1);
        w.set_usable(false);
        w.saver = false; // 只影响下一次，不在防窥中途改拓扑
        assert!(w.wants_saver(now) && w.use_saver(now));
        w.holders.clear();
        w.linger = Some(now + PRIVACY_HOLD_MAX);
        assert!(w.wants_saver(now) && w.use_saver(now));
        w.holders.insert(2);
        w.linger = None;
        assert!(w.wants_saver(now) && w.use_saver(now));
        w.stopping = true;
        assert!(!w.wants_saver(now));
        w.stopping = false;
        w.holders.clear();
        assert!(!w.use_saver(now) && !w.privacy_possible(now));
        w.usable = true;
        assert!(w.privacy_possible(now));
        w.active_saver = w.use_saver(now);
        w.holders.insert(1);
        w.on = true;
        w.set_usable(false);
        assert!(!w.privacy(now) && !w.on);
    }

    #[test]
    fn without_the_driver_nothing_happens() {
        let a = join(9001);
        let b = join(9002);
        if HUB
            .wants
            .lock()
            .unwrap()
            .privacy_possible(Instant::now())
        {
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

    #[cfg(windows)]
    #[test]
    fn portrait_privacy_isolates_on_the_requested_virtual_display() {
        let now = Instant::now();
        for saver in [false, true] {
            let mut w = usable_wanted(&[1]);
            w.saver = saver;
            let cfg = VirtualDisplayConfig {
                on: true,
                width: 1080,
                height: 1920,
                scale: None,
                position: None,
            };
            w.start_privacy(1, true, Some(cfg), true, true, now);
            assert!(w.holders.contains(&1));
            assert!(!w.wants_saver(now));
            assert!(w.privacy_auto_virtuals.is_empty());
            let vd = &w.virtuals[&1];
            assert_eq!((vd.width, vd.height), (1080, 1920));
        }
    }

    #[test]
    fn privacy_and_virtual_display_coupling() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1, 2]);

        w.apply_set_privacy(1, true, true, now);
        assert!(w.holders.contains(&1));
        assert_eq!(
            w.virtuals.get(&1),
            Some(&SessionVirtual {
                slot: 0,
                width: 0,
                height: 0,
                scale: None,
                position: None,
                req_gen: 1,
            })
        );

        w.apply_set_privacy(1, false, true, now);
        assert!(w.holders.is_empty());
        assert!(w.virtuals.contains_key(&1));

        w.apply_set_virtual(2, true, 2560, 1440, None, None, now);
        assert_eq!(w.virtuals.get(&2).map(|v| v.slot), Some(1));
        w.apply_set_privacy(1, true, true, now);
        w.apply_set_virtual(1, false, 0, 0, None, None, now);
        assert!(w.holders.contains(&1));
        assert!(w.virtuals.contains_key(&1));
        w.apply_set_privacy(1, false, true, now);
        w.apply_set_virtual(1, false, 0, 0, None, None, now);
        assert!(!w.virtuals.contains_key(&1));
        assert_eq!(
            w.virtuals.get(&2),
            Some(&SessionVirtual {
                slot: 1,
                width: 2560,
                height: 1440,
                scale: None,
                position: None,
                req_gen: 2,
            })
        );
    }

    #[test]
    fn allocates_up_to_four_slots_and_rejects_fifth() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1, 2, 3, 4, 5]);
        for (idx, sid) in [1u64, 2, 3, 4].into_iter().enumerate() {
            w.apply_set_virtual(sid, true, 1920, 1080, None, None, now);
            assert_eq!(w.virtuals.get(&sid).map(|v| v.slot), Some(idx));
        }
        w.apply_set_virtual(5, true, 1920, 1080, None, None, now);
        assert!(!w.virtuals.contains_key(&5));
        assert!(w.virtual_failed.contains_key(&5));
    }

    #[test]
    fn reconnect_with_privacy_reuses_lingering_slot() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1]);
        w.apply_set_privacy(1, true, true, now);
        w.leave(1, now);

        w.sessions.insert(2);
        w.start_privacy(
            2,
            false,
            Some(VirtualDisplayConfig {
                on: true,
                width: 2560,
                height: 1440,
                scale: None,
                position: None,
            }),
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
                height: 1440,
                scale: None,
                position: None,
                req_gen: 2,
            })
        );
    }

    #[test]
    fn privacy_release_is_scoped_to_one_controller() {
        let now = Instant::now();
        let mut w = usable_wanted_with(PrivacyPolicy::Manual, &[1, 2]);
        for id in [1, 2] {
            w.apply_set_privacy(id, true, true, now);
        }
        w.apply_set_privacy(1, false, true, now);
        assert_eq!(w.holders, HashSet::from([2]));
        w.leave(2, now);
        w.apply_set_privacy(1, false, true, now);
        assert!(w.privacy(now));
    }

    #[cfg(windows)]
    #[test]
    fn portrait_handshake_selects_isolation_even_with_saver_default() {
        let now = Instant::now();
        let mut w = usable_wanted_with(PrivacyPolicy::Manual, &[1]);
        w.saver = true;
        w.apply_set_virtual(1, true, 1080, 1920, None, None, now);
        w.apply_set_privacy(1, true, true, now);
        assert!(w.holders.contains(&1) && !w.active_saver);
    }

    #[test]
    fn automatic_privacy_is_shared_and_respects_a_manual_stop() {
        let now = Instant::now();
        let mut w = usable_wanted_with(PrivacyPolicy::Automatic, &[1, 2, 3, 4]);
        w.start_privacy(1, true, None, false, true, now);
        assert_eq!(privacy_status_with(&w, true, now).state, PrivacyState::Starting);
        w.on = true;
        w.start_privacy(2, false, None, false, true, now);
        w.leave(1, now);
        assert_eq!(w.holders, HashSet::from([2]));
        assert_eq!(privacy_status_with(&w, true, now).state, PrivacyState::On);
        w.leave(2, now);
        assert!(w.linger.is_some());
        // 断线回来，哪怕控制端没来得及收到 on，也不能露出本机画面。
        w.start_privacy(3, false, None, false, true, now);
        assert!(w.linger.is_none());
        assert_eq!(w.holders, HashSet::from([3]));
        w.apply_set_privacy(3, false, true, now);
        w.on = false;
        w.leave(3, now);
        w.start_privacy(4, false, None, true, true, now); // 过期的重连状态
        assert_eq!(privacy_status_with(&w, true, now).state, PrivacyState::Off);
        w.leave(4, now);
        w.sessions.insert(5);
        w.start_privacy(5, true, None, false, true, now);
        assert_eq!(w.holders, HashSet::from([5]));
    }

    #[test]
    fn privacy_policy_changes_do_not_start_privacy_or_bypass_a_denial() {
        let now = Instant::now();
        let mut w = usable_wanted_with(PrivacyPolicy::Manual, &[1, 2, 3, 4]);
        w.start_privacy(1, true, None, false, true, now);
        w.set_policy(PrivacyPolicy::Automatic);
        w.start_privacy(2, false, None, false, true, now);
        assert!(!w.privacy(now));
        w.apply_set_privacy(1, true, true, now);
        w.set_policy(PrivacyPolicy::Manual);
        assert!(w.privacy(now));
        w.leave(1, now);
        w.start_privacy(3, false, None, true, true, now); // 手动模式仍按握手重连
        assert_eq!(w.holders, HashSet::from([3]));
        w.set_policy(PrivacyPolicy::Disabled);
        assert!(!w.privacy(now));
        w.start_privacy(4, true, None, true, true, now);
        w.apply_set_privacy(4, true, true, now);
        assert!(!w.privacy(now));
        assert_eq!(privacy_status_with(&w, true, now).state, PrivacyState::NotAllowed);
        w.set_policy(PrivacyPolicy::Manual);
        assert_eq!(privacy_status_with(&w, true, now).state, PrivacyState::Off);
    }

    #[test]
    fn unavailable_privacy_only_warns_after_an_attempt() {
        let now = Instant::now();
        let mut w = Wanted {
            sessions: HashSet::from([1]),
            policy: PrivacyPolicy::Automatic,
            ..Default::default()
        };
        assert!(privacy_status(&w, now).detail.is_none());
        w.start_privacy(1, true, None, false, false, now);
        let status = privacy_status(&w, now);
        assert_eq!(status.state, PrivacyState::Unavailable);
        assert!(status.detail.is_some());
        assert!(!w.privacy(now));
    }

    #[test]
    fn disallowing_privacy_force_releases_active_holders() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1, 2]);
        w.apply_set_virtual(2, true, 1920, 1080, None, None, now);
        w.apply_set_privacy(1, true, true, now);
        assert!(w.holders.contains(&1));
        assert!(w.virtuals.contains_key(&1));
        assert!(w.privacy_auto_virtuals.contains(&1));
        assert!(!w.privacy_auto_virtuals.contains(&2));

        w.apply_force_release_privacy();
        assert!(w.holders.is_empty());
        assert!(w.linger.is_none());
        assert!(w.linger_virtual.is_none());
        assert!(!w.virtuals.contains_key(&1));
        assert!(w.virtuals.contains_key(&2));
    }

    #[test]
    fn privacy_failure_rolls_back_auto_allocated_virtual_slot() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1, 2]);
        w.apply_set_virtual(2, true, 2560, 1440, None, None, now);
        w.apply_set_privacy(1, true, true, now);
        assert!(w.virtuals.contains_key(&1));
        assert!(w.virtuals.contains_key(&2));

        w.apply_fail_privacy("can't block local input".into());
        assert!(w.holders.is_empty());
        assert!(!w.virtuals.contains_key(&1));
        assert!(w.virtuals.contains_key(&2));
        assert_eq!(w.failed.as_deref(), Some("can't block local input"));
        assert_eq!(w.last_error.as_deref(), Some("can't block local input"));
    }

    #[test]
    fn virtual_display_status_tracks_req_gen_and_mode_error() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1]);

        w.apply_set_virtual(1, true, 1080, 2400, None, None, now);
        assert_eq!(w.active_virtual_slot_gens(now).get(&0), Some(&1));
        let st1 = w.virtual_display_status(1);
        assert_eq!(st1.state, VirtualDisplayState::Starting);
        assert_eq!(st1.width, 1080);
        assert_eq!(st1.height, 2400);

        w.active_slots.insert(
            0,
            ActiveVirtual {
                name: "DISPLAY2".into(),
                #[cfg(target_os = "macos")]
                cg_id: 1,
                width: 1920,
                height: 1080,
                mode_error: Some("mode rejected".into()),
                applied_gen: 1,
            },
        );
        let st2 = w.virtual_display_status(1);
        assert_eq!(st2.state, VirtualDisplayState::On);
        assert_eq!(st2.width, 1920);
        assert_eq!(st2.height, 1080);
        assert_eq!(st2.detail.as_deref(), Some("mode rejected"));

        // Re-requesting the exact same resolution bumps req_gen so status returns to Starting
        // until the manager completes the retry.
        w.apply_set_virtual(1, true, 1080, 2400, None, None, now);
        assert_eq!(w.active_virtual_slot_gens(now).get(&0), Some(&2));
        let st3 = w.virtual_display_status(1);
        assert_eq!(st3.state, VirtualDisplayState::Starting);

        w.active_slots.insert(
            0,
            ActiveVirtual {
                name: "DISPLAY2".into(),
                #[cfg(target_os = "macos")]
                cg_id: 1,
                width: 1080,
                height: 2400,
                mode_error: None,
                applied_gen: 2,
            },
        );
        let st4 = w.virtual_display_status(1);
        assert_eq!(st4.state, VirtualDisplayState::On);
        assert_eq!(st4.width, 1080);
        assert_eq!(st4.height, 2400);
        assert_eq!(st4.detail, None);
    }
}

#[cfg(any(windows, target_os = "macos", test))]
mod layout;
