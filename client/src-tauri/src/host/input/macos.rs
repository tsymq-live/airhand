use std::collections::HashSet;
use std::time::{Duration, Instant};

use airhand_proto::session::{DisplayInfo, InputEvent, MouseButton};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventType, CGMouseButton, CGScrollEventUnit,
};
use tracing::warn;

use super::mackeys::{self, Modifier, ForceQuit};
use std::sync::Weak;
use block2::{DynBlock, RcBlock};
use dispatch2::{DispatchQoS, DispatchQueue, GlobalQueueIdentifier};
use objc2::runtime::Bool;
unsafe extern "C" {
    fn ah_show_force_quit(remaining: &DynBlock<dyn Fn(Bool) -> f32>) -> i32;
}

/// 模拟的 ⌘⌥Esc 不一定能打开系统窗口。让访达打开苹果菜单里的“强制退出…”。
fn show_force_quit(active: Weak<()>, start: Instant) -> i32 {
    // 所有 AX 查询共用一秒。访达响应期间可能已断开、切到仅观看或锁屏。
    let remaining = RcBlock::new(move |press: Bool| {
        if (press.as_bool() && macos::screen_locked() != Some(false)) || active.strong_count() == 0
        {
            return 0.0;
        }
        1.0 - start.elapsed().as_secs_f32()
    });
    unsafe { ah_show_force_quit(&remaining) }
}

fn request_force_quit(active: Weak<()>) -> bool {
    if !macos::accessibility_allowed() {
        return false; // 只有 CGEvent 权限时仍按原样发键
    }
    // 不能等访达响应才松开修饰键。
    let start = Instant::now();
    DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::UserInitiated,
    ))
    .exec_async(move || {
        if active.strong_count() == 0 || macos::screen_locked() != Some(false) {
            return;
        }
        let ax_error = show_force_quit(active, start);
        if ax_error != 0 {
            warn!(ax_error, "Finder didn't confirm the Force Quit menu action");
        }
    });
    true
}


use crate::host::macos::{self, Display};

const UNITS_PER_PIXEL: f64 = 1.2;
const PIXELS_PER_LINE: f64 = 100.0 / 3.0;
const MULTI_CLICK_TIME: Duration = Duration::from_millis(500);
const MULTI_CLICK_DISTANCE: f64 = 4.0;
const DISPLAY_CACHE: Duration = Duration::from_secs(2);
const TEXT_CHUNK: usize = 20;
const PERMISSION_CHECK: Duration = Duration::from_secs(10);

const FLAG_SHIFT: u64 = 0x0002_0000;
const FLAG_CONTROL: u64 = 0x0004_0000;
const FLAG_OPTION: u64 = 0x0008_0000;
const FLAG_COMMAND: u64 = 0x0010_0000;
const FLAG_FN: u64 = 0x0080_0000;
const FLAG_CAPS: u64 = 0x0001_0000;

pub(crate) const INJECTED: i64 = 0x4169_7248;

pub(crate) fn modifier_mask(keycode: u16) -> Option<u64> {
    if keycode == 0x39 {
        return Some(FLAG_CAPS);
    }
    let (m, _) = mackeys::modifier(keycode)?;
    Some(match m {
        Modifier::Shift => FLAG_SHIFT,
        Modifier::Control => FLAG_CONTROL,
        Modifier::Option => FLAG_OPTION,
        Modifier::Command => FLAG_COMMAND,
        Modifier::Function => FLAG_FN,
    })
}

fn modifier_flags(m: Modifier, right: bool) -> u64 {
    match (m, right) {
        (Modifier::Shift, false) => FLAG_SHIFT | 0x02,
        (Modifier::Shift, true) => FLAG_SHIFT | 0x04,
        (Modifier::Control, false) => FLAG_CONTROL | 0x01,
        (Modifier::Control, true) => FLAG_CONTROL | 0x2000,
        (Modifier::Option, false) => FLAG_OPTION | 0x20,
        (Modifier::Option, true) => FLAG_OPTION | 0x40,
        (Modifier::Command, false) => FLAG_COMMAND | 0x08,
        (Modifier::Command, true) => FLAG_COMMAND | 0x10,
        (Modifier::Function, _) => FLAG_FN,
    }
}

struct Source(CFRetained<CGEventSource>);
unsafe impl Send for Source {}

struct Clicks {
    button: MouseButton,
    at: Instant,
    pos: CGPoint,
    count: i64,
}

#[cfg(not(test))]
unsafe extern "C" {
    fn CGEventSourceFlagsState(state_id: i32) -> u64;
}

#[derive(Default)]
pub struct MacInjector {
    source: Option<Source>,
    keys: HashSet<u16>,
    force_quit: ForceQuit,
    buttons: HashSet<MouseButton>,
    caps: bool,
    caps_synced: bool,
    pos: Option<CGPoint>,
    clicks: Option<Clicks>,
    wheel: (f64, f64),
    displays: Vec<Display>,
    displays_at: Option<Instant>,
    permission_checked: Option<Instant>,
    warned: bool,
}

impl MacInjector {
    pub fn handle(&mut self, events: &[InputEvent], display: &DisplayInfo) {
        self.check_permission();
        self.sync_caps();
        for ev in events {
            match ev {
                InputEvent::MouseMove { x, y, .. } => {
                    if !x.is_finite() || !y.is_finite() {
                        continue;
                    }
                    let p = self.global_point(display, *x, *y);
                    self.mouse_move(p);
                }
                InputEvent::MouseDelta { dx, dy } => self.mouse_delta(*dx, *dy),
                InputEvent::MouseButton { button, down } => {
                    if !button.is_known() {
                        continue;
                    }
                    if *down {
                        self.buttons.insert(*button);
                    } else if !self.buttons.remove(button) {
                        continue;
                    }
                    self.mouse_button(*button, *down);
                }
                InputEvent::Wheel { dx, dy } => self.wheel(*dx as f64, *dy as f64),
                InputEvent::Key { code, down, .. } => {
                    let Some(kc) = mackeys::lookup(code) else {
                        continue;
                    };
                    if self.force_quit.intercept(kc, *down, &self.keys, request_force_quit) {
                        continue;
                    }
                    let repeat = if *down {
                        !self.keys.insert(kc)
                    } else if self.keys.remove(&kc) {
                        false
                    } else {
                        continue;
                    };
                    if kc == 0x39 && *down && !repeat {
                        self.caps = !self.caps;
                    }
                    self.key(kc, *down, repeat);
                }
                InputEvent::Text { text } => self.type_text(text),
                InputEvent::ReleaseAll => self.release_all(),
                InputEvent::Touch { .. }
                | InputEvent::System { .. }
                | InputEvent::Gamepad { .. }
                | InputEvent::GamepadRemoved { .. } => {}
            }
        }
    }

    pub fn release_all(&mut self) {
        self.force_quit = ForceQuit::default();
        let mut keys: Vec<u16> = self.keys.iter().copied().collect();
        keys.sort_by_key(|&k| mackeys::modifier(k).is_some());
        for kc in keys {
            self.keys.remove(&kc);
            self.key(kc, false, false);
        }
        for b in std::mem::take(&mut self.buttons) {
            self.mouse_button(b, false);
        }
        self.caps_synced = false;
        self.wheel = (0.0, 0.0);
    }

    fn sync_caps(&mut self) {
        if self.caps_synced {
            return;
        }
        #[cfg(not(test))]
        {
            let state = unsafe { CGEventSourceFlagsState(CGEventSourceStateID::CombinedSessionState.0) };
            self.caps = state & FLAG_CAPS != 0;
        }
        self.caps_synced = true;
    }

    fn check_permission(&mut self) {
        if self
            .permission_checked
            .is_some_and(|t| t.elapsed() < PERMISSION_CHECK)
        {
            return;
        }
        self.permission_checked = Some(Instant::now());
        let allowed = macos::input_allowed();
        if !allowed && !self.warned {
            warn!(
                "the Accessibility permission isn't granted, mouse and keyboard input is ignored (System Settings → Privacy & Security → Accessibility)"
            );
        }
        self.warned = !allowed;
    }

    fn source(&mut self) -> Option<CFRetained<CGEventSource>> {
        if self.source.is_none() {
            let s = CGEventSource::new(CGEventSourceStateID::CombinedSessionState)?;
            CGEventSource::set_local_events_suppression_interval(Some(&s), 0.0);
            CGEventSource::set_pixels_per_line(Some(&s), PIXELS_PER_LINE);
            CGEventSource::set_user_data(Some(&s), INJECTED);
            self.source = Some(Source(s));
        }
        self.source.as_ref().map(|s| s.0.clone())
    }

    fn flags(&self) -> u64 {
        let mut f = self
            .keys
            .iter()
            .filter_map(|&k| mackeys::modifier(k))
            .fold(0, |f, (m, right)| f | modifier_flags(m, right));
        if self.caps {
            f |= FLAG_CAPS;
        }
        f
    }

    fn post(&self, ev: &CGEvent, flags: u64) {
        CGEvent::set_flags(Some(ev), CGEventFlags(flags));
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(ev));
    }

    fn global_point(&mut self, d: &DisplayInfo, x: f32, y: f32) -> CGPoint {
        let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
        let y = if y.is_finite() { y.clamp(0.0, 1.0) } else { 0.0 };
        let stale = self.displays_at.is_none_or(|t| t.elapsed() > DISPLAY_CACHE);
        if stale || self.displays.len() <= d.index as usize {
            self.displays = macos::displays();
            self.displays_at = Some(Instant::now());
        }
        match self.displays.get(d.index as usize) {
            Some(m) => to_points(m, x, y),
            None => CGPoint::new(
                d.x as f64 + x as f64 * d.width as f64,
                d.y as f64 + y as f64 * d.height as f64,
            ),
        }
    }

    fn cursor(&self) -> CGPoint {
        self.pos.unwrap_or_else(|| {
            CGEvent::new(None)
                .map(|e| CGEvent::location(Some(&e)))
                .unwrap_or(CGPoint::new(0.0, 0.0))
        })
    }

    fn mouse_move(&mut self, p: CGPoint) {
        let prev = self.cursor();
        self.pos = Some(p);
        let (dx, dy) = ((p.x - prev.x).round() as i64, (p.y - prev.y).round() as i64);
        self.post_move(p, dx, dy);
    }

    fn mouse_delta(&mut self, dx: i32, dy: i32) {
        self.pos = None;
        let cur = self.cursor();
        let p = CGPoint::new(cur.x + dx as f64, cur.y + dy as f64);
        self.post_move(p, dx as i64, dy as i64);
    }

    fn post_move(&mut self, p: CGPoint, dx: i64, dy: i64) {
        let (ty, button) = if self.buttons.contains(&MouseButton::Left) {
            (CGEventType::LeftMouseDragged, CGMouseButton::Left)
        } else if self.buttons.contains(&MouseButton::Right) {
            (CGEventType::RightMouseDragged, CGMouseButton::Right)
        } else if let Some(b) = self.buttons.iter().next() {
            (CGEventType::OtherMouseDragged, cg_button(*b))
        } else {
            (CGEventType::MouseMoved, CGMouseButton::Left)
        };
        let flags = self.flags();
        let src = self.source();
        let Some(ev) = CGEvent::new_mouse_event(src.as_deref(), ty, p, button) else {
            return;
        };
        CGEvent::set_integer_value_field(Some(&ev), CGEventField::MouseEventDeltaX, dx);
        CGEvent::set_integer_value_field(Some(&ev), CGEventField::MouseEventDeltaY, dy);
        self.post(&ev, flags);
    }

    fn mouse_button(&mut self, b: MouseButton, down: bool) {
        let p = self.cursor();
        let count = if down {
            self.click_count(b, p)
        } else {
            self.clicks
                .as_ref()
                .filter(|c| c.button == b)
                .map_or(1, |c| c.count)
        };
        let ty = match (b, down) {
            (MouseButton::Left, true) => CGEventType::LeftMouseDown,
            (MouseButton::Left, false) => CGEventType::LeftMouseUp,
            (MouseButton::Right, true) => CGEventType::RightMouseDown,
            (MouseButton::Right, false) => CGEventType::RightMouseUp,
            (_, true) => CGEventType::OtherMouseDown,
            (_, false) => CGEventType::OtherMouseUp,
        };
        let flags = self.flags();
        let src = self.source();
        let button = cg_button(b);
        let Some(ev) = CGEvent::new_mouse_event(src.as_deref(), ty, p, button) else {
            return;
        };
        CGEvent::set_integer_value_field(Some(&ev), CGEventField::MouseEventClickState, count);
        CGEvent::set_integer_value_field(
            Some(&ev),
            CGEventField::MouseEventButtonNumber,
            button.0 as i64,
        );
        self.post(&ev, flags);
    }

    fn click_count(&mut self, b: MouseButton, p: CGPoint) -> i64 {
        let now = Instant::now();
        let count = match &self.clicks {
            Some(c)
                if c.button == b
                    && now.duration_since(c.at) <= MULTI_CLICK_TIME
                    && (c.pos.x - p.x).abs() <= MULTI_CLICK_DISTANCE
                    && (c.pos.y - p.y).abs() <= MULTI_CLICK_DISTANCE =>
            {
                c.count + 1
            }
            _ => 1,
        };
        self.clicks = Some(Clicks {
            button: b,
            at: now,
            pos: p,
            count,
        });
        count
    }

    fn wheel(&mut self, dx: f64, dy: f64) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let acc = |a: f64, d: f64| {
            let next = if a * d < 0.0 { d } else { a + d };
            next.clamp(-10_000.0, 10_000.0)
        };
        self.wheel.0 = acc(self.wheel.0, dx / UNITS_PER_PIXEL);
        self.wheel.1 = acc(self.wheel.1, dy / UNITS_PER_PIXEL);
        let (px, py) = (self.wheel.0.trunc(), self.wheel.1.trunc());
        if px == 0.0 && py == 0.0 {
            return;
        }
        self.wheel.0 -= px;
        self.wheel.1 -= py;
        let flags = self.flags();
        let src = self.source();
        let Some(ev) = CGEvent::new_scroll_wheel_event2(
            src.as_deref(),
            CGScrollEventUnit::Pixel,
            2,
            py as i32,
            -px as i32,
            0,
        ) else {
            return;
        };
        self.post(&ev, flags);
    }

    fn key(&mut self, kc: u16, down: bool, repeat: bool) {
        let flags = self.flags() | mackeys::extra_flags(kc);
        let src = self.source();
        let Some(ev) = CGEvent::new_keyboard_event(src.as_deref(), kc, down) else {
            return;
        };
        if repeat {
            CGEvent::set_integer_value_field(Some(&ev), CGEventField::KeyboardEventAutorepeat, 1);
        }
        self.post(&ev, flags);
    }

    fn type_text(&mut self, text: &str) {
        let mut chunk: Vec<u16> = Vec::with_capacity(TEXT_CHUNK + 1);
        for ch in text.chars() {
            let special = match ch {
                '\r' | '\n' => Some(0x24u16),
                '\t' => Some(0x30),
                c if c.is_control() => continue,
                _ => None,
            };
            if let Some(kc) = special {
                self.unicode(&chunk);
                chunk.clear();
                self.tap(kc);
                continue;
            }
            let mut buf = [0u16; 2];
            let units = ch.encode_utf16(&mut buf);
            if chunk.len() + units.len() > TEXT_CHUNK {
                self.unicode(&chunk);
                chunk.clear();
            }
            chunk.extend_from_slice(units);
        }
        self.unicode(&chunk);
    }

    fn tap(&mut self, kc: u16) {
        let src = self.source();
        for down in [true, false] {
            if let Some(ev) = CGEvent::new_keyboard_event(src.as_deref(), kc, down) {
                self.post(&ev, 0);
            }
        }
    }

    fn unicode(&mut self, units: &[u16]) {
        if units.is_empty() {
            return;
        }
        let src = self.source();
        for down in [true, false] {
            if let Some(ev) = CGEvent::new_keyboard_event(src.as_deref(), 0, down) {
                unsafe {
                    CGEvent::keyboard_set_unicode_string(
                        Some(&ev),
                        units.len() as _,
                        units.as_ptr(),
                    )
                };
                self.post(&ev, 0);
            }
        }
    }
}

fn cg_button(b: MouseButton) -> CGMouseButton {
    match b {
        MouseButton::Left => CGMouseButton::Left,
        MouseButton::Right => CGMouseButton::Right,
        MouseButton::Middle => CGMouseButton::Center,
        MouseButton::Back => CGMouseButton(3),
        MouseButton::Forward => CGMouseButton(4),
        MouseButton::Unknown(_) => CGMouseButton::Left,
    }
}

fn to_points(m: &Display, x: f32, y: f32) -> CGPoint {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
    let y = if y.is_finite() { y.clamp(0.0, 1.0) } else { 0.0 };
    let px = 1.0 / m.scale().max(1.0);
    CGPoint::new(
        m.x + x as f64 * (m.points_w - px).max(0.0),
        m.y + y as f64 * (m.points_h - px).max(0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display() -> Display {
        Display {
            id: 2,
            x: -1512.0,
            y: 0.0,
            points_w: 1512.0,
            points_h: 982.0,
            width: 3024,
            height: 1964,
            primary: false,
        }
    }

    #[test]
    fn coordinates() {
        let m = display();
        let p = to_points(&m, 0.0, 0.0);
        assert_eq!((p.x, p.y), (-1512.0, 0.0));
        let p = to_points(&m, 1.0, 1.0);
        assert_eq!((p.x, p.y), (-0.5, 981.5));
        let p = to_points(&m, 2.0, -1.0);
        assert_eq!((p.x, p.y), (-0.5, 0.0));
    }

    #[test]
    fn modifiers_and_clicks() {
        let mut inj = MacInjector::default();
        assert_eq!(inj.flags(), 0);
        inj.keys.insert(0x38);
        inj.keys.insert(0x36);
        inj.keys.insert(0x00);
        assert_eq!(inj.flags(), FLAG_SHIFT | 0x02 | FLAG_COMMAND | 0x10);
        inj.caps = true;
        assert_eq!(inj.flags() & FLAG_CAPS, FLAG_CAPS);

        let p = CGPoint::new(100.0, 100.0);
        assert_eq!(inj.click_count(MouseButton::Left, p), 1);
        assert_eq!(
            inj.click_count(MouseButton::Left, CGPoint::new(102.0, 99.0)),
            2
        );
        assert_eq!(inj.click_count(MouseButton::Left, p), 3);
        assert_eq!(inj.click_count(MouseButton::Right, p), 1, "换了键重新计数");
        assert_eq!(
            inj.click_count(MouseButton::Right, CGPoint::new(200.0, 100.0)),
            1,
            "离得太远"
        );
    }

    #[test]
    fn modifier_masks() {
        assert_eq!(modifier_mask(0x38), Some(FLAG_SHIFT));
        assert_eq!(modifier_mask(0x3C), Some(FLAG_SHIFT));
        assert_eq!(modifier_mask(0x36), Some(FLAG_COMMAND));
        assert_eq!(modifier_mask(0x3D), Some(FLAG_OPTION));
        assert_eq!(modifier_mask(0x3E), Some(FLAG_CONTROL));
        assert_eq!(modifier_mask(0x3F), Some(FLAG_FN));
        assert_eq!(modifier_mask(0x39), Some(FLAG_CAPS));
        assert_eq!(modifier_mask(0x00), None);
        for kc in [0x38, 0x3C, 0x3B, 0x3E, 0x3A, 0x3D, 0x37, 0x36, 0x3F] {
            let (m, right) = mackeys::modifier(kc).unwrap();
            let mask = modifier_mask(kc).unwrap();
            assert_eq!(modifier_flags(m, right) & mask, mask, "{kc:#x}");
        }
    }

    #[test]
    #[ignore]
    fn mac_move_to_center() {
        if !macos::input_allowed() {
            println!("没有辅助功能权限，跳过");
            return;
        }
        let here = || CGEvent::location(CGEvent::new(None).as_deref());
        let before = here();
        let d = crate::host::capture::displays()
            .into_iter()
            .find(|d| d.primary)
            .unwrap();
        let m = macos::display(d.index).unwrap();
        let mut inj = MacInjector::default();
        inj.handle(
            &[InputEvent::MouseMove {
                x: 0.5,
                y: 0.5,
                stream: 0,
            }],
            &d,
        );
        std::thread::sleep(Duration::from_millis(100));
        let after = here();
        inj.handle(
            &[InputEvent::MouseMove {
                x: ((before.x - m.x) / m.points_w) as f32,
                y: ((before.y - m.y) / m.points_h) as f32,
                stream: 0,
            }],
            &d,
        );
        let (ex, ey) = (m.x + m.points_w / 2.0, m.y + m.points_h / 2.0);
        println!("移动后 ({}, {})，期望 ({ex}, {ey})", after.x, after.y);
        assert!((after.x - ex).abs() <= 1.0 && (after.y - ey).abs() <= 1.0);
    }
}
