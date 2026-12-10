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
#[cfg_attr(not(windows), allow(dead_code))]
mod vdd_path;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::session::{
    DisplayInfo, MAX_VIRTUAL_DISPLAYS, PrivacyState, VirtualDisplayConfig, VirtualDisplayState,
};
use tokio::sync::watch;

const HAS_PRIVACY: bool = cfg!(any(windows, target_os = "macos"));
const HAS_VIRTUAL_DISPLAY: bool = cfg!(any(windows, target_os = "macos"));

const PRIVACY_HOLD_MAX: Duration = Duration::from_secs(90);
#[cfg(any(windows, target_os = "macos"))]
const SESSION_LINGER: Duration = Duration::from_secs(30);
pub const APPEAR_WAIT: Duration = Duration::from_secs(15);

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

#[derive(Default)]
struct Wanted {
    sessions: HashSet<u64>,
    holders: HashSet<u64>,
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
    failed: Option<String>,
    on: bool,
    usable: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    curtain: bool,
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    last_error: Option<String>,
    poked: bool,
    running: bool,
    stopping: bool,
}

impl Wanted {
    fn next_virtual_req_gen(&mut self) -> u64 {
        self.virtual_req_gen = self.virtual_req_gen.wrapping_add(1).max(1);
        self.virtual_req_gen
    }

    fn privacy(&self, now: Instant) -> bool {
        !self.holders.is_empty() || self.linger.is_some_and(|t| now < t)
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn sessions(&self, now: Instant) -> bool {
        !self.sessions.is_empty() || self.idle_since.is_some_and(|t| now < t + SESSION_LINGER)
    }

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
        self.privacy_auto_virtuals.remove(&sid);
        self.virtual_failed.remove(&sid);
        if on {
            if self.virtuals.contains_key(&sid) {
                let req_gen = self.next_virtual_req_gen();
                if let Some(existing) = self.virtuals.get_mut(&sid) {
                    existing.width = cfg.width;
                    existing.height = cfg.height;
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
                        req_gen,
                    },
                );
            } else {
                self.virtual_failed
                    .insert(sid, "maximum virtual displays reached".into());
            }
        } else {
            self.virtuals.remove(&sid);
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
                    let req_gen = self.next_virtual_req_gen();
                    self.virtuals.insert(
                        sid,
                        SessionVirtual {
                            slot,
                            width: 0,
                            height: 0,
                            req_gen,
                        },
                    );
                    self.privacy_auto_virtuals.insert(sid);
                } else {
                    self.failed = Some("maximum virtual displays reached".into());
                    return;
                }
            }
            self.holders.insert(sid);
        } else {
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

    fn apply_force_release_privacy(&mut self) {
        self.holders.clear();
        self.linger = None;
        self.linger_virtual = None;
        for sid in self.privacy_auto_virtuals.drain() {
            self.virtuals.remove(&sid);
        }
    }

    #[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
    fn apply_fail_privacy(&mut self, detail: String) {
        self.apply_force_release_privacy();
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

pub fn supports_privacy() -> bool {
    HAS_PRIVACY
}

pub fn allowed() -> bool {
    PRIVACY_ALLOWED.load(std::sync::atomic::Ordering::Acquire)
}

pub fn set_allowed(on: bool) {
    PRIVACY_ALLOWED.store(on, std::sync::atomic::Ordering::Release);
    if !on {
        force_release_privacy();
        return;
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

pub(super) fn publish_virtual() {
    HUB.virtual_changes.send_modify(|g| *g = g.wrapping_add(1));
}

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

    pub fn privacy_changes(&self) -> watch::Receiver<Privacy> {
        HUB.privacy.subscribe()
    }

    pub fn display_changes(&self) -> watch::Receiver<u64> {
        HUB.displays.subscribe()
    }

    pub fn can_fill_in(&self) -> bool {
        HUB.wants.lock().unwrap().usable
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let now = Instant::now();
        let mut w = HUB.wants.lock().unwrap();
        w.sessions.remove(&self.session_id);
        w.privacy_auto_virtuals.remove(&self.session_id);
        w.virtual_failed.remove(&self.session_id);
        let had_virtual = w.virtuals.remove(&self.session_id);
        if w.holders.remove(&self.session_id) && w.holders.is_empty() {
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

    #[test]
    fn without_the_driver_nothing_happens() {
        let a = join(9001);
        let b = join(9002);
        if HUB.wants.lock().unwrap().privacy_possible() {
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

        w.apply_set_privacy(1, true, true, true, now);
        assert!(w.holders.contains(&1));
        assert_eq!(
            w.virtuals.get(&1),
            Some(&SessionVirtual {
                slot: 0,
                width: 0,
                height: 0,
                req_gen: 1,
            })
        );

        w.apply_set_privacy(1, false, true, true, now);
        assert!(w.holders.is_empty());
        assert!(w.virtuals.contains_key(&1));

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
                height: 1440,
                req_gen: 2,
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
                height: 1440,
                req_gen: 2,
            })
        );
    }

    #[test]
    fn disallowing_privacy_force_releases_active_holders() {
        let now = Instant::now();
        let mut w = usable_wanted(&[1, 2]);
        w.apply_set_virtual(2, true, 1920, 1080, now);
        w.apply_set_privacy(1, true, true, true, now);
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
        w.apply_set_virtual(2, true, 2560, 1440, now);
        w.apply_set_privacy(1, true, true, true, now);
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

        w.apply_set_virtual(1, true, 1080, 2400, now);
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
        w.apply_set_virtual(1, true, 1080, 2400, now);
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
