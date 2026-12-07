use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, CGRect, kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayRestoreColorSyncSettings, CGError, CGEvent,
    CGEventField, CGEventSourceStateID, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType, CGGammaValue, CGGetDisplayTransferByTable,
    CGSetDisplayTransferByTable,
};
use tracing::{debug, info, warn};

use crate::host::input::{INJECTED, modifier_mask};
use crate::host::macos;

const TICK: Duration = Duration::from_millis(100);
const COVER_REFRESH: Duration = Duration::from_secs(1);
const START_WAIT: Duration = Duration::from_secs(5);
const GAMMA_SIZE: usize = 256;
const GAMMA_TRIES: u32 = 10;
const GAMMA_RETRY: Duration = Duration::from_secs(10);
const MAX_COVERS: usize = 32;

static PRESSED: AtomicBool = AtomicBool::new(false);

const KINDS: [u32; 26] = [
    CGEventType::LeftMouseDown.0,
    CGEventType::LeftMouseUp.0,
    CGEventType::RightMouseDown.0,
    CGEventType::RightMouseUp.0,
    CGEventType::MouseMoved.0,
    CGEventType::LeftMouseDragged.0,
    CGEventType::RightMouseDragged.0,
    CGEventType::KeyDown.0,
    CGEventType::KeyUp.0,
    CGEventType::FlagsChanged.0,
    CGEventType::ScrollWheel.0,
    CGEventType::TabletPointer.0,
    CGEventType::TabletProximity.0,
    CGEventType::OtherMouseDown.0,
    CGEventType::OtherMouseUp.0,
    CGEventType::OtherMouseDragged.0,
    14,
    18,
    19,
    END_GESTURE,
    29,
    30,
    31,
    32,
    34,
    37,
];
const END_GESTURE: u32 = 20;
const MASK: u64 = mask(&KINDS);

const fn mask(kinds: &[u32]) -> u64 {
    let mut m = 0u64;
    let mut i = 0;
    while i < kinds.len() {
        m |= 1 << kinds[i];
        i += 1;
    }
    m
}

unsafe extern "C" {
    fn ah_cover(displays: *const u32, count: usize) -> u64;
    fn ah_cover_done() -> u64;
    fn ah_cover_generation() -> u64;
    fn ah_cover_windows(windows: *mut u32, capacity: usize) -> usize;
}

pub(super) fn usable() -> bool {
    macos::input_allowed()
}

pub(super) fn cover_windows() -> Vec<u32> {
    let mut buf = [0u32; MAX_COVERS];
    let n = unsafe { ah_cover_windows(buf.as_mut_ptr(), buf.len()) };
    buf[..n.min(buf.len())].to_vec()
}

pub(super) fn cover_generation() -> u64 {
    unsafe { ah_cover_generation() }
}

fn cover(displays: &[CGDirectDisplayID]) -> u64 {
    unsafe { ah_cover(displays.as_ptr(), displays.len()) }
}

pub(super) struct Curtain {
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    input: Option<JoinHandle<()>>,
    screens: Option<JoinHandle<()>>,
}

impl Curtain {
    pub fn start() -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let s = stop.clone();
        let input = std::thread::Builder::new()
            .name("airhand-privacy-input".into())
            .spawn(move || block_input(&s, tx))?;
        match rx.recv_timeout(START_WAIT) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = input.join();
                return Err(e);
            }
            Err(_) => {
                stop.store(true, Ordering::Release);
                return Err(anyhow!(
                    "blocking the local keyboard and mouse took too long"
                ));
            }
        }
        let mut curtain = Self {
            stop: stop.clone(),
            ready: ready.clone(),
            input: Some(input),
            screens: None,
        };
        curtain.screens = Some(
            std::thread::Builder::new()
                .name("airhand-privacy-screens".into())
                .spawn(move || blank_screens(&stop, &ready))?,
        );
        Ok(curtain)
    }

    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }
}

impl Drop for Curtain {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for t in [self.input.take(), self.screens.take()]
            .into_iter()
            .flatten()
        {
            let _ = t.join();
        }
    }
}

fn targets(
    online: &[CGDirectDisplayID],
    ours: &[CGDirectDisplayID],
) -> Vec<CGDirectDisplayID> {
    online
        .iter()
        .copied()
        .filter(|id| !ours.contains(id))
        .collect()
}

fn block_input(stop: &AtomicBool, started: mpsc::Sender<Result<()>>) {
    let tap = match Tap::install() {
        Ok(t) => t,
        Err(e) => {
            let _ = started.send(Err(e));
            return;
        }
    };
    let _ = started.send(Ok(()));
    info!("privacy mode: the local keyboard and mouse are blocked");
    PRESSED.store(false, Ordering::Relaxed);
    while !stop.load(Ordering::Acquire) {
        tap.keep_enabled();
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, TICK.as_secs_f64(), false);
        if PRESSED.swap(false, Ordering::Relaxed) {
            crate::host::ending::local_input();
        }
    }
    drop(tap);
    info!("privacy mode: the local keyboard and mouse work again");
}

fn blank_screens(stop: &AtomicBool, ready: &AtomicBool) {
    let mut layout: Vec<(CGDirectDisplayID, CGRect)> = Vec::new();
    let mut first: Option<u64> = None;
    let mut covered_at: Option<Instant> = None;
    let mut gamma = Gamma::default();
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        let ids = targets(&macos::online_display_ids(), &super::mac::our_ids());
        let now_layout: Vec<_> = ids.iter().map(|&id| (id, CGDisplayBounds(id))).collect();
        let changed = now_layout != layout;
        gamma.blacken(&ids, changed, now);
        if changed || covered_at.is_none_or(|t| now.duration_since(t) >= COVER_REFRESH) {
            if changed {
                info!(displays = ?ids, "privacy mode: blanking and covering the local displays");
            }
            let ticket = cover(&ids);
            first.get_or_insert(ticket);
            covered_at = Some(now);
            layout = now_layout;
        }
        if !ready.load(Ordering::Relaxed) && first.is_some_and(|t| unsafe { ah_cover_done() } >= t)
        {
            ready.store(true, Ordering::Release);
        }
        std::thread::sleep(TICK);
    }
    CGDisplayRestoreColorSyncSettings();
    cover(&[]);
    info!("privacy mode: the local displays are back");
}

#[derive(Default)]
struct Gamma {
    tries: HashMap<CGDirectDisplayID, u32>,
    given_up: HashMap<CGDirectDisplayID, Instant>,
    failed: HashSet<CGDirectDisplayID>,
}

impl Gamma {
    fn blacken(&mut self, ids: &[CGDirectDisplayID], force: bool, now: Instant) {
        if force {
            self.given_up.clear();
        }
        self.given_up
            .retain(|_, t| now.duration_since(*t) < GAMMA_RETRY);
        for &id in ids {
            if self.given_up.contains_key(&id) {
                continue;
            }
            if !force && is_black(id) {
                self.tries.remove(&id);
                continue;
            }
            let tries = self.tries.entry(id).or_default();
            *tries += 1;
            if *tries > GAMMA_TRIES {
                warn!(
                    id,
                    "the display doesn't stay blank, only the black window covers it"
                );
                self.tries.remove(&id);
                self.given_up.insert(id, now);
                continue;
            }
            let r = set_black(id);
            if r != CGError::Success {
                if self.failed.insert(id) {
                    warn!(id, "can't blank the display: CGError {}", r.0);
                }
            } else if !force && *tries == 1 {
                debug!(
                    id,
                    "the system put the display's gamma back, blanking it again"
                );
            }
        }
    }
}

fn set_black(id: CGDirectDisplayID) -> CGError {
    let zeros = [0.0 as CGGammaValue; GAMMA_SIZE];
    unsafe {
        CGSetDisplayTransferByTable(
            id,
            GAMMA_SIZE as u32,
            zeros.as_ptr(),
            zeros.as_ptr(),
            zeros.as_ptr(),
        )
    }
}

fn is_black(id: CGDirectDisplayID) -> bool {
    let mut t = [[1.0 as CGGammaValue; GAMMA_SIZE]; 3];
    let mut n = 0u32;
    let [r, g, b] = &mut t;
    let e = unsafe {
        CGGetDisplayTransferByTable(
            id,
            GAMMA_SIZE as u32,
            r.as_mut_ptr(),
            g.as_mut_ptr(),
            b.as_mut_ptr(),
            &mut n,
        )
    };
    let n = (n as usize).min(GAMMA_SIZE);
    e == CGError::Success && n > 0 && t.iter().all(|c| c[..n].iter().all(|&v| v <= 0.001))
}

#[derive(Debug, Clone, Copy, Default)]
struct Seen {
    kind: u32,
    ours: bool,
    local: bool,
    keycode: u16,
    flags: u64,
}

fn blocks(e: &Seen) -> bool {
    e.local && !e.ours && !releases(e)
}

fn presses(e: &Seen) -> bool {
    matches!(
        CGEventType(e.kind),
        CGEventType::KeyDown
            | CGEventType::LeftMouseDown
            | CGEventType::RightMouseDown
            | CGEventType::OtherMouseDown
            | CGEventType::ScrollWheel
    )
}

fn releases(e: &Seen) -> bool {
    match CGEventType(e.kind) {
        CGEventType::KeyUp
        | CGEventType::LeftMouseUp
        | CGEventType::RightMouseUp
        | CGEventType::OtherMouseUp => true,
        CGEventType::FlagsChanged => modifier_mask(e.keycode).is_some_and(|m| e.flags & m == 0),
        _ => e.kind == END_GESTURE,
    }
}

struct Tap {
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
    run_loop: CFRetained<CFRunLoop>,
    _cell: Box<AtomicPtr<CFMachPort>>,
}

impl Tap {
    fn install() -> Result<Self> {
        let cell = Box::new(AtomicPtr::new(null_mut()));
        let info = (&*cell as *const AtomicPtr<CFMachPort>)
            .cast_mut()
            .cast::<c_void>();
        let create = |at| unsafe {
            CGEvent::tap_create(
                at,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                MASK,
                Some(filter),
                info,
            )
        };
        let port = create(CGEventTapLocation::HIDEventTap)
            .or_else(|| create(CGEventTapLocation::SessionEventTap))
            .ok_or_else(|| {
                anyhow!("can't block the local keyboard and mouse (the Accessibility permission isn't granted?)")
            })?;
        cell.store(CFRetained::as_ptr(&port).as_ptr(), Ordering::Release);
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0).ok_or_else(|| {
            anyhow!("can't block the local keyboard and mouse (no run loop source)")
        })?;
        let run_loop = CFRunLoop::current()
            .ok_or_else(|| anyhow!("can't block the local keyboard and mouse (no run loop)"))?;
        run_loop.add_source(Some(&source), unsafe { kCFRunLoopDefaultMode });
        CGEvent::tap_enable(&port, true);
        Ok(Self {
            port,
            source,
            run_loop,
            _cell: cell,
        })
    }

    fn keep_enabled(&self) {
        if !CGEvent::tap_is_enabled(&self.port) {
            warn!("blocking the local input was turned off by the system, turning it back on");
            CGEvent::tap_enable(&self.port, true);
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.port, false);
        self.run_loop
            .remove_source(Some(&self.source), unsafe { kCFRunLoopDefaultMode });
        self.port.invalidate();
    }
}

unsafe extern "C-unwind" fn filter(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    info: *mut c_void,
) -> *mut CGEvent {
    let pass = event.as_ptr();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput
        {
            let port = unsafe { &*info.cast::<AtomicPtr<CFMachPort>>() }.load(Ordering::Acquire);
            if let Some(port) = unsafe { port.as_ref() } {
                CGEvent::tap_enable(port, true);
            }
            return pass;
        }
        let ev = unsafe { event.as_ref() };
        let field = |f| CGEvent::integer_value_field(Some(ev), f);
        let seen = Seen {
            kind: kind.0,
            ours: field(CGEventField::EventSourceUserData) == INJECTED,
            local: field(CGEventField::EventSourceStateID)
                == CGEventSourceStateID::HIDSystemState.0 as i64,
            keycode: field(CGEventField::KeyboardEventKeycode) as u16,
            flags: CGEvent::flags(Some(ev)).0,
        };
        if !blocks(&seen) {
            return pass;
        }
        if presses(&seen) {
            PRESSED.store(true, Ordering::Relaxed);
        }
        null_mut()
    }))
    .unwrap_or(pass)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(kind: CGEventType) -> Seen {
        Seen {
            kind: kind.0,
            local: true,
            ..Seen::default()
        }
    }

    #[test]
    fn blocks_local_input_only() {
        for kind in [
            CGEventType::KeyDown,
            CGEventType::LeftMouseDown,
            CGEventType::MouseMoved,
            CGEventType::LeftMouseDragged,
            CGEventType::ScrollWheel,
            CGEventType(14),
            CGEventType(29),
        ] {
            assert!(blocks(&local(kind)), "{kind:?}");
            let ours = Seen {
                ours: true,
                ..local(kind)
            };
            assert!(!blocks(&ours), "注入的 {kind:?}");
            let synthetic = Seen {
                local: false,
                ..local(kind)
            };
            assert!(!blocks(&synthetic), "合成的 {kind:?}");
        }
        for kind in [
            CGEventType::KeyUp,
            CGEventType::LeftMouseUp,
            CGEventType::RightMouseUp,
            CGEventType::OtherMouseUp,
            CGEventType(END_GESTURE),
        ] {
            assert!(!blocks(&local(kind)), "松开 {kind:?}");
        }
    }

    #[test]
    fn presses_are_someone_at_the_computer() {
        for kind in [
            CGEventType::KeyDown,
            CGEventType::LeftMouseDown,
            CGEventType::RightMouseDown,
            CGEventType::OtherMouseDown,
            CGEventType::ScrollWheel,
        ] {
            assert!(presses(&local(kind)), "{kind:?}");
        }
        for kind in [
            CGEventType::MouseMoved,
            CGEventType::LeftMouseDragged,
            CGEventType::KeyUp,
            CGEventType::LeftMouseUp,
            CGEventType::FlagsChanged,
        ] {
            assert!(!presses(&local(kind)), "{kind:?}");
        }
    }

    #[test]
    fn modifier_presses_are_blocked_releases_pass() {
        let shift = modifier_mask(0x38).unwrap();
        let press = Seen {
            keycode: 0x38,
            flags: shift,
            ..local(CGEventType::FlagsChanged)
        };
        assert!(blocks(&press));
        let release = Seen { flags: 0, ..press };
        assert!(!blocks(&release));
        let command = Seen {
            keycode: 0x37,
            flags: shift,
            ..press
        };
        assert!(!blocks(&command), "Command 松开了，Shift 还按着");
        let unknown = Seen {
            keycode: 0x00,
            flags: 0,
            ..press
        };
        assert!(blocks(&unknown));
    }

    #[test]
    fn the_mask_covers_every_kind() {
        for k in KINDS {
            assert!(k < 64);
            assert_ne!(MASK & (1 << k), 0, "{k}");
        }
        assert_eq!(MASK & 1, 0);
        assert_eq!(MASK.count_ones() as usize, KINDS.len());
    }

    #[test]
    fn our_virtual_display_is_left_alone() {
        assert_eq!(targets(&[1, 2, 3], &[2]), [1, 3]);
        assert_eq!(targets(&[1, 2, 3], &[2, 3]), [1]);
        assert_eq!(targets(&[1, 2], &[]), [1, 2]);
        assert!(targets(&[2], &[2]).is_empty());
    }

    #[test]
    #[ignore]
    fn blanks_and_restores() {
        let Some(main) = macos::displays().into_iter().next() else {
            println!("没有显示器");
            return;
        };
        assert!(!is_black(main.id), "开始之前就是黑的");
        assert_eq!(set_black(main.id), CGError::Success);
        std::thread::sleep(Duration::from_secs(1));
        let black = is_black(main.id);
        CGDisplayRestoreColorSyncSettings();
        std::thread::sleep(Duration::from_millis(200));
        assert!(black, "设了读回来不是黑的");
        assert!(!is_black(main.id), "恢复之后还是黑的");
    }
}
