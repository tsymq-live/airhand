mod lid;

use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fmt;
use std::process::{Command, Stdio};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsAsleep, CGDisplayIsBuiltin,
    CGDisplayIsMain, CGDisplayMirrorsDisplay, CGDisplayMode, CGDisplayScreenSize, CGMainDisplayID,
};
use tracing::{info, warn};

use super::curtain::{self, Curtain};
use super::{ActiveVirtual, HUB, fail_virtual_slot, publish_virtual};
use crate::host::{macos, power};

const WATCH: Duration = Duration::from_millis(500);
const WATCH_READY: Duration = Duration::from_secs(2);
const SETTLE: Duration = Duration::from_secs(2);
const MODE_FIRST: Duration = Duration::from_millis(500);
const MODE_CHECKS: u32 = 4;
const AC_CHECK: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(10);
const STARTING: Duration = Duration::from_millis(100);
const COVER_WAIT: Duration = Duration::from_secs(5);
const HZ: f64 = 60.0;
const VENDOR: u32 = 0x4148;
const PRODUCT: u32 = 0x7670;
const SERIAL: u32 = if cfg!(test) { 0x7e57 } else { 1 };
const HELPER_WAIT: Duration = Duration::from_secs(5);
const MODE_ARG: &str = "--virtual-display-mode";
const REPORT: &str = "airhand-plus-virtual-display-mode";

unsafe extern "C" {
    fn ah_vd_supported() -> c_int;
    fn ah_vd_create(
        width: u32,
        height: u32,
        hidpi: c_int,
        hz: f64,
        mm_w: f64,
        mm_h: f64,
        vendor: u32,
        product: u32,
        serial: u32,
        name: *const c_char,
        display: *mut u32,
        error: *mut c_char,
        len: usize,
    ) -> *mut c_void;
    fn ah_vd_destroy(display: *mut c_void);
    fn ah_vd_mirror(display: u32, of: u32) -> i32;
    fn ah_vd_mode(display: u32, out: *mut u32) -> c_int;
    fn ah_vd_set_mode(
        display: u32,
        width: u32,
        height: u32,
        pixel_width: u32,
        pixel_height: u32,
    ) -> i32;
}

fn mirror(id: CGDirectDisplayID, of: CGDirectDisplayID) {
    let r = unsafe { ah_vd_mirror(id, of) };
    if r == 0 {
        info!(id, of, "virtual display mirroring");
    } else {
        warn!(id, of, "can't mirror the virtual display: CGError {r}");
    }
}

pub(super) fn usable() -> bool {
    unsafe { ah_vd_supported() != 0 }
}

static CURRENT: LazyLock<Mutex<HashMap<CGDirectDisplayID, (u32, u32)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static SEEN: Mutex<Option<Shape>> = Mutex::new(None);

static MODE_GEN: AtomicU64 = AtomicU64::new(0);

pub(super) fn mode_generation() -> u64 {
    MODE_GEN.load(Ordering::Relaxed)
}

pub(super) fn our_ids() -> Vec<CGDirectDisplayID> {
    CURRENT.lock().unwrap().keys().copied().collect()
}

pub fn pixels(id: CGDirectDisplayID) -> Option<(u32, u32)> {
    CURRENT.lock().unwrap().get(&id).copied()
}

fn set_pixels(id: CGDirectDisplayID, (w, h): (u32, u32)) -> bool {
    let mut c = CURRENT.lock().unwrap();
    match c.get_mut(&id) {
        Some(sz) if *sz != (w, h) => {
            *sz = (w, h);
            true
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mode {
    points: (u32, u32),
    pixels: (u32, u32),
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (p, px) = (self.points, self.pixels);
        write!(f, "{}x{} ({}x{} px)", p.0, p.1, px.0, px.1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Shape {
    width: u32,
    height: u32,
    hidpi: bool,
    mm: (f64, f64),
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            hidpi: false,
            mm: (527.0, 296.0),
        }
    }
}

impl Shape {
    fn custom(width: u32, height: u32) -> Self {
        let w = (width & !1).max(2);
        let h = (height & !1).max(2);
        let per_mm = 110.0 / 25.4;
        Self {
            width: w,
            height: h,
            hidpi: false,
            mm: (w as f64 / per_mm, h as f64 / per_mm),
        }
    }

    fn of(points: (f64, f64), pixels: (u32, u32), mm: (f64, f64)) -> Self {
        let even = |v: f64| ((v.round() as u32) & !1).max(2);
        let hidpi = points.0 > 0.0 && pixels.0 as f64 / points.0 >= 1.5;
        let (width, height) = if hidpi {
            (even(points.0), even(points.1))
        } else {
            (pixels.0 & !1, pixels.1 & !1)
        };
        let mm = if mm.0 > 10.0 && mm.1 > 10.0 {
            mm
        } else {
            let per_mm = 110.0 / 25.4;
            (width as f64 / per_mm, height as f64 / per_mm)
        };
        Self {
            width,
            height,
            hidpi,
            mm,
        }
    }

    fn pixels(&self) -> (u32, u32) {
        let k = if self.hidpi { 2 } else { 1 };
        (self.width * k, self.height * k)
    }

    fn mode(&self) -> Mode {
        Mode {
            points: (self.width, self.height),
            pixels: self.pixels(),
        }
    }
}

fn shape_of(id: CGDirectDisplayID) -> Option<Shape> {
    let mode = CGDisplayCopyDisplayMode(id)?;
    let points = (
        CGDisplayMode::width(Some(&mode)) as f64,
        CGDisplayMode::height(Some(&mode)) as f64,
    );
    let pixels = (
        CGDisplayMode::pixel_width(Some(&mode)) as u32,
        CGDisplayMode::pixel_height(Some(&mode)) as u32,
    );
    if points.0 < 1.0 || points.1 < 1.0 || pixels.0 < 2 || pixels.1 < 2 {
        return None;
    }
    let b = CGDisplayBounds(id).size;
    let portrait = if b.width > 0.0 && b.height > 0.0 {
        b.height > b.width
    } else {
        points.1 > points.0
    };
    let mm = CGDisplayScreenSize(id);
    Some(Shape::of(
        orient(points, portrait),
        orient(pixels, portrait),
        orient((mm.width, mm.height), portrait),
    ))
}

fn orient<T: PartialOrd>((w, h): (T, T), portrait: bool) -> (T, T) {
    if (h > w) != portrait { (h, w) } else { (w, h) }
}

struct VirtualDisplay {
    handle: NonNull<c_void>,
    id: CGDirectDisplayID,
    shape: Shape,
}

unsafe impl Send for VirtualDisplay {}

impl VirtualDisplay {
    fn create(shape: Shape) -> Result<Self> {
        Self::create_with(shape, SERIAL, c"Airhand Plus")
    }

    fn create_with(shape: Shape, serial: u32, name: &CStr) -> Result<Self> {
        let mut id = 0;
        let mut error = [0 as c_char; 256];
        let handle = unsafe {
            ah_vd_create(
                shape.width,
                shape.height,
                shape.hidpi as c_int,
                HZ,
                shape.mm.0,
                shape.mm.1,
                VENDOR,
                PRODUCT,
                serial,
                name.as_ptr(),
                &mut id,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        let Some(handle) = NonNull::new(handle) else {
            let msg = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
            bail!("can't create the virtual display: {msg}");
        };
        let (pw, ph) = shape.pixels();
        CURRENT.lock().unwrap().insert(id, (pw, ph));
        Ok(Self { handle, id, shape })
    }
}

impl Drop for VirtualDisplay {
    fn drop(&mut self) {
        CURRENT.lock().unwrap().remove(&self.id);
        unsafe { ah_vd_destroy(self.handle.as_ptr()) };
    }
}

pub(super) fn cli() -> Option<i32> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(MODE_ARG) {
        return None;
    }
    Some(helper(&args.collect::<Vec<_>>()))
}

fn helper(args: &[String]) -> i32 {
    let numbers: Option<Vec<u32>> = args.iter().map(|a| a.parse().ok()).collect();
    let Some(&[id, w, h, pw, ph]) = numbers.as_deref() else {
        eprintln!("usage: {MODE_ARG} <display> <width> <height> <pixel width> <pixel height>");
        return 2;
    };
    let want = Mode {
        points: (w, h),
        pixels: (pw, ph),
    };
    let Some(before) = read_mode(id) else {
        eprintln!("can't read the mode of display {id}");
        return 2;
    };
    if before != want && CGDisplayMirrorsDisplay(id) != 0 {
        eprintln!("display {id} is in a mirror set: not switching it");
    } else if before != want {
        let r = unsafe { ah_vd_set_mode(id, w, h, pw, ph) };
        if r != 0 {
            eprintln!("can't switch display {id} to {want}: CGError {r}");
        }
    }
    let after = read_mode(id).unwrap_or(before);
    println!("{}", report(before, after));
    if after == want { 0 } else { 1 }
}

fn read_mode(id: CGDirectDisplayID) -> Option<Mode> {
    let mut m = [0u32; 4];
    (unsafe { ah_vd_mode(id, m.as_mut_ptr()) } != 0).then_some(Mode {
        points: (m[0], m[1]),
        pixels: (m[2], m[3]),
    })
}

fn report(before: Mode, after: Mode) -> String {
    let n = |m: Mode| {
        format!(
            "{} {} {} {}",
            m.points.0, m.points.1, m.pixels.0, m.pixels.1
        )
    };
    format!("{REPORT} {} {}", n(before), n(after))
}

fn parse_report(out: &str) -> Option<(Mode, Mode)> {
    out.lines().find_map(|line| {
        let numbers: Vec<u32> = line
            .strip_prefix(REPORT)?
            .split_whitespace()
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        let &[a, b, c, d, e, f, g, h] = numbers.as_slice() else {
            return None;
        };
        Some((
            Mode {
                points: (a, b),
                pixels: (c, d),
            },
            Mode {
                points: (e, f),
                pixels: (g, h),
            },
        ))
    })
}

#[cfg(not(test))]
fn helper_command(args: &[String]) -> Result<Command> {
    let mut c = Command::new(std::env::current_exe()?);
    c.arg(MODE_ARG).args(args);
    Ok(c)
}

#[cfg(test)]
fn helper_command(args: &[String]) -> Result<Command> {
    let mut c = Command::new(std::env::current_exe()?);
    c.args([
        "--exact",
        "host::virtual_display::mac::tests::mode_helper",
        "--ignored",
        "--nocapture",
    ])
    .env(tests::HELPER_ARGS, args.join(" "));
    Ok(c)
}

fn check_mode(id: CGDirectDisplayID, want: Mode) -> Result<(Mode, Mode)> {
    let args = [
        id,
        want.points.0,
        want.points.1,
        want.pixels.0,
        want.pixels.1,
    ]
    .map(|n| n.to_string());
    let mut child = helper_command(&args)?
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("can't start the helper process")?;
    let deadline = Instant::now() + HELPER_WAIT;
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("the helper process didn't finish in {HELPER_WAIT:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output()?;
    match parse_report(&String::from_utf8_lossy(&out.stdout)) {
        Some(modes) => Ok(modes),
        None => bail!(
            "the helper process ({}) said: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}

#[derive(Debug)]
struct ModeWatch {
    id: CGDirectDisplayID,
    since: Instant,
    next: Option<Instant>,
    checks: u32,
    last: Option<Mode>,
}

impl ModeWatch {
    fn new(id: CGDirectDisplayID, now: Instant) -> Self {
        Self {
            id,
            since: now,
            next: Some(now + MODE_FIRST),
            checks: 0,
            last: None,
        }
    }

    fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|t| now >= t)
    }

    fn checked(&mut self, now: Instant, want: Mode, modes: Option<(Mode, Mode)>) -> bool {
        self.checks += 1;
        let Some((before, after)) = modes else {
            self.next = (self.checks < MODE_CHECKS).then(|| now + SETTLE);
            return false;
        };
        let changed = before != after || self.last.is_some_and(|m| m != before);
        self.last = Some(after);
        let settled = before == want && now.duration_since(self.since) >= SETTLE;
        self.next = (!settled && self.checks < MODE_CHECKS).then(|| now + SETTLE);
        changed
    }
}

fn follow_mode(vd: &VirtualDisplay, watch: &mut ModeWatch) {
    let want = vd.shape.mode();
    let modes = check_mode(vd.id, want)
        .inspect_err(|e| warn!(id = vd.id, "can't check the virtual display's mode: {e:#}"))
        .ok();
    let changed = watch.checked(Instant::now(), want, modes);
    let Some((before, after)) = modes else {
        return;
    };
    let check = watch.checks;
    if after == want {
        info!(id = vd.id, %before, mode = %after, check, "virtual display mode");
    } else {
        warn!(
            id = vd.id,
            %before,
            mode = %after,
            wanted = %want,
            check,
            "the virtual display keeps a mode it wasn't created with: capturing it as it is"
        );
    }
    if watch.next.is_none() && before != want {
        warn!(id = vd.id, check, "gave up on the virtual display's mode");
    }
    if changed {
        MODE_GEN.fetch_add(1, Ordering::Relaxed);
    }
    if set_pixels(vd.id, after.pixels) || changed {
        bump();
    }
}

/// 内建屏熄灭时，CoreGraphics 可能暂时查不到 WindowServer 仍保留的镜像关系（#339）。
/// 重试和合盖监听要依据同一次采样判断。
struct StandbyMirror {
    builtin: CGDirectDisplayID,
    of: CGDirectDisplayID,
    asleep: bool,
}

impl StandbyMirror {
    fn read(id: CGDirectDisplayID, builtin: CGDirectDisplayID) -> Self {
        Self {
            builtin,
            of: CGDisplayMirrorsDisplay(id),
            asleep: CGDisplayIsAsleep(builtin),
        }
    }

    /// 只有亮着且持续没在镜像里才重试。熄屏期间重设镜像可能卡住十秒，唤醒后重新等系统放回镜像。
    fn retry(&self, since: &mut Option<Instant>, now: Instant) -> bool {
        if self.asleep || self.of != 0 {
            *since = None;
            return false;
        }
        if now.duration_since(*since.get_or_insert(now)) < SETTLE {
            return false;
        }
        *since = None;
        true
    }

    /// 熄屏时的 0 只能延续同一对屏的监听，不能把镜像失败或独立扩展屏当成预备镜像。
    fn confirmed(&self, watched: Option<CGDirectDisplayID>) -> bool {
        self.of == self.builtin || (self.asleep && self.of == 0 && watched == Some(self.builtin))
    }
}

/// 虚拟显示器（预备着，或者补着屏）。撤屏、重建时不能把旧屏的监听和重试时间带给新屏。
struct Filling {
    lid_watch: Option<(CGDirectDisplayID, lid::Watch)>,
    unmirrored_since: Option<Instant>,
    display: VirtualDisplay,
    _running: power::Running,
}

impl Filling {
    fn follow_standby(&mut self, standby: Option<CGDirectDisplayID>, ready: bool, now: Instant) {
        let Some(builtin) = standby else {
            self.lid_watch = None;
            self.unmirrored_since = None;
            return;
        };
        let id = self.display.id;
        let mut state = StandbyMirror::read(id, builtin);
        if state.retry(&mut self.unmirrored_since, now) {
            mirror(id, builtin);
            bump();
            state = StandbyMirror::read(id, builtin);
        }
        let watched = self.lid_watch.as_ref().map(|&(b, _)| b);
        if !ready || !state.confirmed(watched) {
            self.lid_watch = None;
        } else if let Some((b, watch)) = &mut self.lid_watch {
            *b = builtin;
            watch.sample(state.asleep);
        } else {
            // 第一次订阅期间可能刚好熄屏，注册好通知后再读一次。
            let watch = lid::Watch::new();
            watch.sample(CGDisplayIsAsleep(builtin));
            self.lid_watch = Some((builtin, watch));
        }
    }
}

unsafe extern "C" {
    fn ah_vd_move(display: CGDirectDisplayID, x: i32, y: i32) -> i32;
}

struct CustomDisplay {
    positioned: Option<u64>,
    display: VirtualDisplay,
    requested: Option<(u32, u32)>,
    _running: power::Running,
}

fn custom_name(slot: usize) -> &'static CStr {
    match slot {
        0 => c"Airhand Plus Virtual 1",
        1 => c"Airhand Plus Virtual 2",
        2 => c"Airhand Plus Virtual 3",
        _ => c"Airhand Plus Virtual 4",
    }
}

pub(super) fn spawn() {
    if let Err(e) = std::thread::Builder::new()
        .name("airhand-plus-virtual-display".into())
        .spawn(run)
    {
        warn!("can't start the virtual display manager: {e}");
        HUB.wants.lock().unwrap().running = false;
    }
}

fn bump() {
    HUB.displays.send_modify(|g| *g = g.wrapping_add(1));
}

fn usable_displays(
    online: &[CGDirectDisplayID],
    ours: &[CGDirectDisplayID],
    lid: bool,
) -> Vec<CGDirectDisplayID> {
    online
        .iter()
        .copied()
        .filter(|&id| !ours.contains(&id) && !(lid && CGDisplayIsBuiltin(id)))
        .collect()
}

fn follow_privacy(curtain: &mut Option<(Curtain, Instant)>, wanted: bool, now: Instant) {
    if !wanted {
        *curtain = None;
    } else if curtain.is_none() {
        match Curtain::start() {
            Ok(c) => *curtain = Some((c, now)),
            Err(e) => super::fail(crate::host::capture::wire_detail(&e)),
        }
    }
    if let Some((c, since)) = curtain
        && !c.ready()
        && now.duration_since(*since) > COVER_WAIT
    {
        *curtain = None;
        super::fail("the black windows over the local displays didn't show up".into());
    }
    let on = curtain.as_ref().is_some_and(|(c, _)| c.ready());
    let mut w = HUB.wants.lock().unwrap();
    if w.on != on {
        w.on = on;
        if on {
            info!("privacy mode is on");
        }
    }
    super::publish(&w);
}

fn run() {
    info!("virtual display manager started");
    let can_create = usable();
    let mut curtain: Option<(Curtain, Instant)> = None;
    let mut filling: Option<Filling> = None;
    let mut custom: BTreeMap<usize, CustomDisplay> = BTreeMap::new();
    let mut usable_since: Option<Instant> = None;
    let mut retry_at: Option<Instant> = None;
    let mut last_layout: Option<(bool, CGDirectDisplayID)> = None;
    let mut ac = (true, None::<Instant>);
    let mut mode_watch: Option<ModeWatch> = None;
    loop {
        let now = Instant::now();
        let lid_state = macos::lid_state();
        let lid = lid_state == Some(true);
        if lid && filling.as_ref().is_some_and(|f| f.lid_watch.is_some()) {
            lid::closed();
        }
        let can = curtain::usable();
        let (sessions, connected, ready, stopping, privacy, slot_reqs, slot_gens, positions) = {
            let mut w = HUB.wants.lock().unwrap();
            if w.curtain != can {
                w.curtain = can;
                super::publish(&w);
            }
            let (slot_reqs, slot_gens) = if w.stopping {
                (BTreeMap::new(), BTreeMap::new())
            } else {
                (
                    w.active_virtual_slots(now),
                    w.active_virtual_slot_gens(now),
                )
            };
            let privacy = w.privacy(now) && !w.stopping;
            (
                w.sessions(now),
                !w.sessions.is_empty(),
                w.ready,
                w.stopping,
                privacy,
                slot_reqs,
                slot_gens,
                w.virtuals.values().chain(w.linger_virtual.iter())
                    .filter_map(|sv| sv.position.map(|side| (sv.req_gen, side)))
                    .collect::<HashMap<_, _>>(),
            )
        };
        let layout = (lid, CGMainDisplayID());
        if last_layout.is_some_and(|l| l != layout) {
            bump();
        }
        last_layout = Some(layout);
        if ac.1.is_none_or(|t| now.duration_since(t) >= AC_CHECK) {
            ac = (power::on_ac(), Some(now));
        }
        let online = macos::online_display_ids();
        let remove_slots: Vec<usize> = custom
            .iter()
            .filter_map(|(&slot, c)| {
                let req = slot_reqs.get(&slot);
                let gone = !online.contains(&c.display.id);
                if gone {
                    warn!(slot, id = c.display.id, "custom virtual display went away");
                }
                (req != Some(&c.requested) || gone).then_some(slot)
            })
            .collect();
        if !remove_slots.is_empty() {
            for slot in remove_slots {
                custom.remove(&slot);
            }
            bump();
        }
        let ours_before: Vec<CGDirectDisplayID> = filling
            .iter()
            .map(|f| f.display.id)
            .chain(custom.values().map(|c| c.display.id))
            .collect();
        let usable_before = usable_displays(&online, &ours_before, lid);
        let main_before = usable_before.iter().copied().find(|&id| CGDisplayIsMain(id));
        let seen_before = main_before
            .into_iter()
            .chain(usable_before.iter().copied())
            .find_map(shape_of);
        let fallback_shape = {
            let mut last = SEEN.lock().unwrap();
            if seen_before.is_some() {
                *last = seen_before;
            }
            last.unwrap_or_default()
        };
        for (&slot, &req_res) in &slot_reqs {
            if custom.contains_key(&slot) {
                continue;
            }
            if !can_create {
                fail_virtual_slot(slot, "CGVirtualDisplay is unavailable".into());
                continue;
            }
            let shape = req_res
                .map(|(w, h)| Shape::custom(w, h))
                .unwrap_or(fallback_shape);
            match VirtualDisplay::create_with(
                shape,
                SERIAL + 1 + slot as u32,
                custom_name(slot),
            ) {
                Ok(vd) => {
                    let (w, h) = shape.pixels();
                    info!(slot, id = vd.id, w, h, "custom virtual display created");
                    custom.insert(
                        slot,
                        CustomDisplay {
                            positioned: None,
                            display: vd,
                            requested: req_res,
                            _running: power::keep_running(),
                        },
                    );
                    bump();
                }
                Err(e) => {
                    warn!(slot, "{e:#}");
                    fail_virtual_slot(slot, crate::host::capture::wire_detail(&e));
                }
            }
        }
        for (&slot, c) in &mut custom {
            let Some(&generation) = slot_gens.get(&slot) else { continue };
            let Some(&side) = positions.get(&generation) else { continue };
            let id = c.display.id;
            if c.positioned == Some(generation) || !online.contains(&id) || privacy { continue; }
            let others: Vec<_> = online.iter().copied().filter(|&d| d != id && !CGDisplayIsAsleep(d))
                .map(|d| {
                    let r = CGDisplayBounds(d);
                    (r.origin.x as i32, r.origin.y as i32, r.size.width as i32, r.size.height as i32)
                }).collect();
            let size = CGDisplayBounds(id).size;
            if let Some((x,y)) = super::layout::origin(side,(size.width as i32,size.height as i32),&others) {
                let err = unsafe { ah_vd_move(id,x,y) };
                if err != 0 { warn!(slot,err,"keeping macOS display position"); }
                c.positioned = Some(generation);
            }
        }
        let next_active: BTreeMap<usize, ActiveVirtual> = custom
            .iter()
            .map(|(&slot, c)| {
                let (pw, ph) = c.display.shape.pixels();
                (
                    slot,
                    ActiveVirtual {
                        name: format!("Display {}", c.display.id),
                        cg_id: c.display.id,
                        width: pw,
                        height: ph,
                        mode_error: None,
                        applied_gen: slot_gens.get(&slot).copied().unwrap_or(0),
                    },
                )
            })
            .collect();
        let active_changed = {
            let mut w = HUB.wants.lock().unwrap();
            let changed = w.active_slots != next_active;
            if changed {
                w.active_slots = next_active;
            }
            changed
        };
        if active_changed {
            publish_virtual();
        }
        follow_privacy(&mut curtain, privacy, now);
        if let Some(f) = &filling
            && !online.contains(&f.display.id)
        {
            warn!(id = f.display.id, "the virtual display went away");
            filling = None;
            bump();
        }
        let all_ours: Vec<CGDirectDisplayID> = filling
            .iter()
            .map(|f| f.display.id)
            .chain(custom.values().map(|c| c.display.id))
            .collect();
        let usable = usable_displays(&online, &all_ours, lid);
        let builtin = online
            .iter()
            .copied()
            .find(|&id| !all_ours.contains(&id) && CGDisplayIsBuiltin(id));
        let external = online
            .iter()
            .any(|&id| !all_ours.contains(&id) && !CGDisplayIsBuiltin(id));
        let standby = match builtin {
            Some(b) if lid_state == Some(false) && ac.0 && !external => Some(b),
            _ => None,
        };
        let fill = usable.is_empty();
        let main = usable.iter().copied().find(|&id| CGDisplayIsMain(id));
        let seen = main
            .into_iter()
            .chain(usable.iter().copied())
            .find_map(shape_of);
        let shape = {
            let mut last = SEEN.lock().unwrap();
            if seen.is_some() {
                *last = seen;
            }
            last.or_else(|| builtin.and_then(shape_of))
                .unwrap_or_default()
        };
        if fill {
            usable_since = None;
        } else {
            usable_since.get_or_insert(now);
        }
        let wanted = can_create
            && !stopping
            && ((sessions && (fill || standby.is_some()))
                || (ready && (standby.is_some() || (fill && filling.is_some()))));
        match (&filling, wanted) {
            (None, true) if retry_at.is_none_or(|t| now >= t) => {
                match VirtualDisplay::create(shape) {
                    Ok(vd) => {
                        let (w, h) = shape.pixels();
                        info!(
                            id = vd.id,
                            w,
                            h,
                            hidpi = shape.hidpi,
                            seen = seen.is_some(),
                            lid_closed = lid,
                            standby = standby.is_some(),
                            "virtual display created"
                        );
                        if let Some(b) = standby && !CGDisplayIsAsleep(b) {
                            mirror(vd.id, b);
                        }
                        filling = Some(Filling {
                            lid_watch: None,
                            unmirrored_since: None,
                            display: vd,
                            _running: power::keep_running(),
                        });
                        retry_at = None;
                        bump();
                    }
                    Err(e) => {
                        warn!("{e:#}");
                        retry_at = Some(now + RETRY);
                    }
                }
            }
            (Some(_), false) => {
                let settled = usable_since.is_some_and(|t| now.duration_since(t) >= SETTLE);
                if stopping || !(sessions || ready) || settled {
                    info!("removing the virtual display");
                    filling = None;
                    bump();
                }
            }
            _ => {}
        }
        if let Some(f) = &mut filling {
            f.follow_standby(standby, ready && !stopping, now);
        }
        let mut mode_next = None;
        let alone = filling
            .as_ref()
            .filter(|f| standby.is_none() && CGDisplayMirrorsDisplay(f.display.id) == 0);
        match alone {
            None => mode_watch = None,
            Some(f) => {
                if mode_watch.as_ref().is_none_or(|w| w.id != f.display.id) {
                    mode_watch = Some(ModeWatch::new(f.display.id, now));
                }
                if let Some(w) = mode_watch.as_mut()
                    && connected
                {
                    if w.due(now) {
                        follow_mode(&f.display, w);
                    }
                    mode_next = w.next;
                }
            }
        }
        if filling.is_none() && custom.is_empty() && curtain.is_none() {
            let mut w = HUB.wants.lock().unwrap();
            let laptop = lid_state.is_some() && can_create;
            let now = Instant::now();
            if w.stopping
                || (!w.sessions(now)
                    && !w.privacy(now)
                    && !w.has_custom_virtual(now)
                    && !(w.ready && laptop))
            {
                w.running = false;
                w.on = false;
                w.active_slots.clear();
                super::publish(&w);
                publish_virtual();
                HUB.wake.notify_all();
                break;
            }
        }
        let starting = curtain.as_ref().is_some_and(|(c, _)| !c.ready());
        let period = if starting {
            STARTING
        } else if sessions || curtain.is_some() || !custom.is_empty() {
            WATCH
        } else {
            WATCH_READY
        };
        let mode_due = mode_next
            .map(|t| t.saturating_duration_since(Instant::now()));
        wait(mode_due.map_or(period, |d| d.min(period)));
    }
    info!("virtual display manager stopped");
}

fn wait(period: Duration) {
    let mut w = HUB.wants.lock().unwrap();
    if !w.poked && !w.stopping {
        w = HUB
            .wake
            .wait_timeout_while(w, period, |w| !w.poked && !w.stopping)
            .unwrap()
            .0;
    }
    w.poked = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    static HARDWARE: Mutex<()> = Mutex::new(());

    pub(super) const HELPER_ARGS: &str = "AIRHAND_TEST_VIRTUAL_DISPLAY_MODE";

    #[test]
    #[ignore = "the helper process of the tests that check modes"]
    fn mode_helper() {
        if let Ok(args) = std::env::var(HELPER_ARGS) {
            let args: Vec<String> = args.split_whitespace().map(String::from).collect();
            helper(&args);
        }
    }

    #[test]
    fn parses_the_helper_report() {
        let hidpi = Mode {
            points: (1512, 982),
            pixels: (3024, 1964),
        };
        let low = Mode {
            points: (1512, 982),
            pixels: (1512, 982),
        };
        let out = format!(
            "\nrunning 1 test\n{}\ntest mode_helper ... ok\n",
            report(low, hidpi)
        );
        assert_eq!(parse_report(&out), Some((low, hidpi)));
        assert_eq!(parse_report("running 1 test\n"), None);
        assert_eq!(parse_report(&format!("{REPORT} 1 2 3 4 5 6 7")), None);
        assert_eq!(parse_report(&format!("{REPORT} 1 2 3 4 5 6 7 x")), None);
        assert_eq!(low.to_string(), "1512x982 (1512x982 px)");
    }

    const HIDPI: Mode = Mode {
        points: (1470, 956),
        pixels: (2940, 1912),
    };
    const LOW: Mode = Mode {
        points: (1470, 956),
        pixels: (1470, 956),
    };
    const FIRST: Mode = Mode {
        points: (800, 520),
        pixels: (800, 520),
    };

    fn check(watch: &mut ModeWatch, at: Duration, modes: Option<(Mode, Mode)>) -> bool {
        watch.checked(watch.since + at, HIDPI, modes)
    }

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// #339：熄屏后虚拟屏的镜像目标从 1 变成 0，约 42 秒后合盖。期间不能撤掉合盖监听或重设镜像。
    #[test]
    fn keeps_only_the_confirmed_standby_mirror_while_asleep() {
        let now = Instant::now();
        let mut since = None;
        let mut mirror = StandbyMirror {
            builtin: 1,
            of: 1,
            asleep: false,
        };
        assert!(mirror.confirmed(None));
        assert!(!mirror.retry(&mut since, now));
        mirror.of = 0;
        mirror.asleep = true;
        for i in 1..=21 {
            assert!(mirror.confirmed(Some(1)));
            assert!(!mirror.retry(&mut since, now + WATCH_READY * i));
        }
        assert_eq!(since, None);
        assert!(!mirror.confirmed(None), "从没确认过镜像");
        assert!(!mirror.confirmed(Some(2)), "不是原来的内建屏");
        mirror.of = 2;
        assert!(!mirror.confirmed(Some(1)), "明确镜像着别的屏");
    }

    #[test]
    fn waits_for_a_fresh_settle_interval_after_display_wake() {
        let now = Instant::now();
        let mut since = None;
        let mut mirror = StandbyMirror {
            builtin: 1,
            of: 0,
            asleep: false,
        };
        assert!(!mirror.confirmed(Some(1)));
        assert!(!mirror.retry(&mut since, now));
        mirror.asleep = true;
        assert!(!mirror.retry(&mut since, now + SETTLE));
        assert_eq!(since, None);
        mirror.asleep = false;
        let wake = now + SETTLE * 2;
        assert!(!mirror.retry(&mut since, wake));
        assert!(mirror.retry(&mut since, wake + SETTLE));
        assert_eq!(since, None);
        mirror.of = 1;
        assert!(!mirror.retry(&mut since, wake + SETTLE * 2));
        assert!(mirror.confirmed(None));
    }

    #[test]
    fn switches_back_then_confirms() {
        let since = Instant::now();
        let mut w = ModeWatch::new(7, since);
        assert!(!w.due(since + ms(499)));
        assert!(w.due(since + MODE_FIRST));
        assert!(
            check(&mut w, ms(900), Some((FIRST, HIDPI))),
            "换过，要重开采集"
        );
        assert_eq!(w.next, Some(since + ms(900) + SETTLE));
        assert!(!check(&mut w, ms(3300), Some((HIDPI, HIDPI))));
        assert_eq!(w.next, None);
        assert_eq!(w.checks, 2);
    }

    #[test]
    fn confirms_once_settled() {
        let since = Instant::now();
        let mut w = ModeWatch::new(7, since);
        assert!(!check(&mut w, ms(900), Some((HIDPI, HIDPI))));
        assert!(w.next.is_some(), "还没过 SETTLE：再看一眼");
        assert!(check(&mut w, ms(3300), Some((LOW, HIDPI))));
        assert!(w.next.is_some(), "换过：再看一眼");
        assert!(!check(&mut w, ms(5700), Some((HIDPI, HIDPI))));
        assert_eq!(w.next, None);
    }

    #[test]
    fn notices_changes_between_checks() {
        let since = Instant::now();
        let mut w = ModeWatch::new(7, since);
        assert!(!check(&mut w, ms(900), Some((LOW, LOW))));
        assert!(
            check(&mut w, ms(3300), Some((HIDPI, HIDPI))),
            "系统自己换了"
        );
        assert_eq!(w.next, None);
    }

    #[test]
    fn gives_up_after_a_few_checks() {
        let since = Instant::now();
        let mut w = ModeWatch::new(7, since);
        let mut at = MODE_FIRST;
        for i in 1..=MODE_CHECKS {
            let modes = (i != 2).then_some((LOW, LOW));
            check(&mut w, at, modes);
            assert_eq!(w.next.is_some(), i < MODE_CHECKS, "第 {i} 次");
            at += SETTLE;
        }
    }

    #[test]
    fn shape_follows_the_local_display() {
        let retina = Shape::of((1440.0, 900.0), (2880, 1800), (286.9, 179.3));
        assert_eq!(
            retina,
            Shape {
                width: 1440,
                height: 900,
                hidpi: true,
                mm: (286.9, 179.3)
            }
        );
        assert_eq!(retina.pixels(), (2880, 1800));
        assert_eq!(
            retina.mode(),
            Mode {
                points: (1440, 900),
                pixels: (2880, 1800)
            }
        );
        let plain = Shape::of((1920.0, 1080.0), (1920, 1080), (0.0, 0.0));
        assert!(!plain.hidpi);
        assert_eq!(plain.pixels(), (1920, 1080));
        assert_eq!(plain.mode().points, plain.mode().pixels);
        assert!((plain.mm.0 - 443.3).abs() < 0.1, "{:?}", plain.mm);
        let scaled = Shape::of((1470.0, 956.0), (2940, 1912), (300.0, 195.0));
        assert_eq!(
            (scaled.width, scaled.height, scaled.hidpi),
            (1470, 956, true)
        );
        assert_eq!(orient((2560u32, 1440u32), true), (1440, 2560));
        assert_eq!(orient((1440.0, 2560.0), true), (1440.0, 2560.0));
        assert_eq!(orient((286.0, 179.0), false), (286.0, 179.0));
    }

    #[test]
    fn reads_shapes_like_the_display_list() {
        for d in macos::displays() {
            if pixels(d.id).is_some() || objc2_core_graphics::CGDisplayRotation(d.id) != 0.0 {
                continue;
            }
            let mm = CGDisplayScreenSize(d.id);
            let listed = Shape::of(
                (d.points_w, d.points_h),
                (d.width, d.height),
                (mm.width, mm.height),
            );
            assert_eq!(shape_of(d.id), Some(listed), "{d:?}");
        }
    }

    #[test]
    fn closed_lid_hides_the_built_in_display() {
        let online = macos::online_display_ids();
        let builtin: Vec<_> = online
            .iter()
            .copied()
            .filter(|&id| CGDisplayIsBuiltin(id))
            .collect();
        assert_eq!(usable_displays(&online, &[], false), online);
        let closed = usable_displays(&online, &[], true);
        assert!(closed.iter().all(|id| !builtin.contains(id)));
        if let Some(&first) = online.first() {
            assert!(!usable_displays(&online, &[first], false).contains(&first));
        }
    }

    #[test]
    #[ignore]
    fn creates_a_virtual_display() {
        let _one = HARDWARE.lock().unwrap_or_else(|e| e.into_inner());
        assert!(usable(), "这个 macOS 上建不了虚拟显示器");
        let shape = Shape {
            width: 1280,
            height: 800,
            hidpi: true,
            mm: (286.0, 179.0),
        };
        let vd = VirtualDisplay::create(shape).expect("建虚拟显示器");
        let id = vd.id;
        std::thread::sleep(Duration::from_millis(500));
        let listed = macos::displays().into_iter().find(|d| d.id == id);
        println!("{listed:#?}");
        let d = listed.expect("虚拟显示器不在列表里");
        assert_eq!((d.width, d.height), (2560, 1600));
        assert_eq!((d.points_w, d.points_h), (1280.0, 800.0));
        assert!(macos::online_display_ids().contains(&id));
        std::thread::sleep(Duration::from_millis(1500));
        drop(vd);
        std::thread::sleep(Duration::from_millis(500));
        assert!(!macos::online_display_ids().contains(&id), "丢掉之后还在");
        assert_eq!(pixels(id), None);
    }

    #[test]
    #[ignore]
    fn mirrors_the_built_in_display() {
        let _one = HARDWARE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(builtin) = macos::online_display_ids()
            .into_iter()
            .find(|&id| CGDisplayIsBuiltin(id))
        else {
            println!("没有内建的显示器");
            return;
        };
        let before = macos::displays();
        let vd = VirtualDisplay::create(shape_of(builtin).expect("内建的显示器的样子"))
            .expect("建虚拟显示器");
        mirror(vd.id, builtin);
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(CGDisplayMirrorsDisplay(vd.id), builtin);
        let during = macos::displays();
        println!("{during:#?}");
        assert_eq!(during, before, "镜像时显示器列表、内建显示器的大小都不该变");
        drop(vd);
        std::thread::sleep(Duration::from_millis(500));
    }

    #[test]
    #[ignore]
    fn fixes_the_mode_macos_remembered() {
        let _one = HARDWARE.lock().unwrap_or_else(|e| e.into_inner());
        assert!(usable(), "这个 macOS 上建不了虚拟显示器");
        let shape = Shape {
            width: 1280,
            height: 800,
            hidpi: true,
            mm: (286.0, 179.0),
        };
        let want = shape.mode();
        let low = Mode {
            points: want.points,
            pixels: want.points,
        };
        let alone = || {
            let vd = VirtualDisplay::create(shape).expect("建虚拟显示器");
            std::thread::sleep(Duration::from_millis(1000));
            if CGDisplayMirrorsDisplay(vd.id) != 0 {
                mirror(vd.id, 0);
                std::thread::sleep(Duration::from_millis(1000));
            }
            assert_eq!(CGDisplayMirrorsDisplay(vd.id), 0, "拿不出镜像");
            vd
        };
        let vd = alone();
        assert_eq!(check_mode(vd.id, low).expect("换成 1x").1, low);
        drop(vd);
        std::thread::sleep(Duration::from_millis(1000));
        let vd = alone();
        let (before, after) = check_mode(vd.id, want).expect("换回 HiDPI");
        println!("{before} -> {after}");
        assert_eq!(before, low, "系统没换上记着的 1x（复现不了）");
        assert_eq!(after, want);
        drop(vd);
        std::thread::sleep(Duration::from_millis(1000));
        let vd = alone();
        let (before, _) = check_mode(vd.id, want).expect("看模式");
        assert_eq!(before, want, "系统没记住换回来的");
        drop(vd);
        std::thread::sleep(Duration::from_millis(500));
    }
}
