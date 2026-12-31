//! Windows：优先用 airhand-dock 经 usbip-win2 插上的 USB HID 键鼠。
//!
//! 每个会话已有自己的注入线程（见 `thread`）。共用一套设备和按键计数，在同一把锁下按顺序交给
//! USB 或 SendInput，不再另排一个取消不了的输入队列。按下时选定路径，松开时仍走原路。

mod usb;
mod text;
mod window;
pub(super) use window::WindowInput;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::{Duration, Instant};

use airhand_dock::usb::LinkEvent;
use airhand_dock::{KeyboardMouse, UsbDevice};
use airhand_proto::session::{DisplayInfo, InputEvent, MouseButton};
use tracing::warn;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, GetKeyState, SendInput, VIRTUAL_KEY, VK_CAPITAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MSG, PM_NOREMOVE, PeekMessageW, SM_CMONITORS, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WM_KEYFIRST, WM_KEYLAST,
};

use super::keymap::{self, Key, WinKey};
use crate::host::desktop::FollowOutcome;

/// 防窥模式下只放过带这个 dwExtraInfo 的 SendInput，见 `host::virtual_display::block`。
pub(crate) const INJECTED: usize = 0x4169_7248; // "AirH"
const SEND_WARN_INTERVAL: Duration = Duration::from_secs(5);
const RESPAWN_COOLDOWN: Duration = Duration::from_secs(2);

static ACTIVE: Mutex<Weak<Mutex<Shared>>> = Mutex::new(Weak::new());

/// 屏保要先确认 Windows 已在读 HID，才可以撤掉会拦住它的钩子。
pub(crate) fn usb_ready() -> bool {
    if !usb::active_console() {
        return false;
    }
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
    active.is_some_and(|shared| {
        let shared = shared.lock().unwrap_or_else(|e| e.into_inner());
        shared.usb_ready()
    })
}

struct CleanWorker {
    tx: Option<mpsc::Sender<Vec<INPUT>>>,
    busy: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl CleanWorker {
    fn spawn() -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Vec<INPUT>>();
        let busy = Arc::new(AtomicBool::new(false));
        let worker_busy = busy.clone();
        let handle = std::thread::Builder::new()
            .name("airhand-input-clean".into())
            .spawn(move || {
                let mut last_send_warn = None;
                while let Ok(batch) = rx.recv() {
                    if let FollowOutcome::SetFailed { busy: true } =
                        crate::host::desktop::follow_detailed()
                    {
                        worker_busy.store(true, Ordering::Release);
                        break;
                    }
                    send_inputs(&batch, &mut last_send_warn);
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            busy,
            handle: Some(handle),
        })
    }

    fn needs_respawn(&self) -> bool {
        self.busy.load(Ordering::Acquire) || self.handle.as_ref().is_some_and(|h| h.is_finished())
    }

    fn send(&self, batch: Vec<INPUT>) -> Result<(), Vec<INPUT>> {
        match &self.tx {
            Some(tx) => tx.send(batch).map_err(|e| e.0),
            None => Err(batch),
        }
    }
}

impl Drop for CleanWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Control {
    Key(Key),
    Button(MouseButton),
}

impl Control {
    fn hid(self, device: &KeyboardMouse, down: bool) -> bool {
        match self {
            Self::Key(key) => key.hid.is_some_and(|k| device.key(k, down)),
            Self::Button(button) => {
                let id = match button {
                    MouseButton::Left => 1,
                    MouseButton::Right => 2,
                    MouseButton::Middle => 3,
                    MouseButton::Back => 4,
                    MouseButton::Forward => 5,
                    MouseButton::Unknown(_) => return false,
                };
                device.button(id, down)
            }
        }
    }

    fn fallback(self, down: bool) -> INPUT {
        match self {
            Self::Key(key) => {
                let up = if down {
                    KEYBD_EVENT_FLAGS(0)
                } else {
                    KEYEVENTF_KEYUP
                };
                match key.win {
                    WinKey::Scan(sc, ext) => {
                        let ext = if ext {
                            KEYEVENTF_EXTENDEDKEY
                        } else {
                            KEYBD_EVENT_FLAGS(0)
                        };
                        keybd(0, sc, KEYEVENTF_SCANCODE | ext | up)
                    }
                    WinKey::Vk(vk) => keybd(vk, 0, up),
                }
            }
            Self::Button(button) => {
                let (press, release, data) = match button {
                    MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                    MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                    MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                    MouseButton::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
                    MouseButton::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
                    MouseButton::Unknown(_) => unreachable!("filtered in handle"),
                };
                mouse(if down { press } else { release }, 0, 0, data)
            }
        }
    }
}

struct Held {
    sessions: usize,
    usb: bool,
}

struct Shared {
    device: KeyboardMouse,
    held: HashMap<Control, Held>,
    keep: Option<mpsc::Sender<()>>,
    pending_caps: Option<(bool, Instant)>,
}

impl Shared {
    fn get() -> Arc<Mutex<Self>> {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = active.upgrade() {
            return existing;
        }
        let device = KeyboardMouse::new();
        let shared = Arc::new_cyclic(|owner| Mutex::new(Self {
            keep: (!crate::config::security_config().disable_usb_input)
                .then(|| usb::start(device.clone(), owner.clone())),
            device,
            held: HashMap::new(),
            pending_caps: None,
        }));
        *active = Arc::downgrade(&shared);
        shared
    }

    fn usb_ready(&self) -> bool {
        self.keep.is_some() && self.device.is_ready()
    }

    // 共享锁下停止入队并再次确认积压。只清空当前 HID，保留其他 USB 设备和会话按键计数。
    fn drain_usb(&mut self) {
        if self.keep.is_none() || self.device.wait_idle(Duration::from_millis(150)) {
            return;
        }
        self.device.device().device().on_link(LinkEvent::Reset);
        self.keep = None;
        for held in self.held.values_mut() {
            held.usb = false;
        }
        warn!("USB input stalled, using SendInput until all controllers disconnect");
    }

    /// 同一个键要等最后一个按着它的会话松开。返回需要交给 SendInput 的事件。
    fn change(
        &mut self,
        own: &mut HashSet<Control>,
        key: Control,
        down: bool,
        allow_usb: bool,
    ) -> Option<INPUT> {
        if !down {
            return if own.remove(&key) {
                self.release(key)
            } else {
                None
            };
        }
        let first = own.insert(key);
        if let Some(held) = self.held.get_mut(&key) {
            if first {
                held.sessions += 1;
            } else if !held.usb && matches!(key, Control::Key(_)) {
                // USB 键盘的按住重复由 Windows 产生；兼容路径仍用控制端发来的重复。
                return Some(key.fallback(true));
            }
            return None;
        }
        let usb = allow_usb && self.keep.is_some() && key.hid(&self.device, true);
        self.held.insert(key, Held { sessions: 1, usb });
        (!usb).then(|| key.fallback(true))
    }

    fn release(&mut self, key: Control) -> Option<INPUT> {
        let held = self.held.get_mut(&key)?;
        held.sessions -= 1;
        if held.sessions != 0 {
            return None;
        }
        let usb = held.usb;
        self.held.remove(&key);
        // 即使中途开了防窥也要在原设备上松开（钩子放过松开事件）；设备断了则补一个软件松开。
        if usb && key.hid(&self.device, false) {
            self.drain_usb();
            if self.usb_ready() {
                return None;
            }
        }
        Some(key.fallback(false))
    }

    fn key(
        &mut self,
        own: &mut HashSet<Control>,
        code: &str,
        down: bool,
        caps_lock: Option<bool>,
        allow_usb: bool,
    ) -> Option<INPUT> {
        let key = Control::Key(keymap::lookup(code)?);
        match (code, caps_lock) {
            // CapsLock 的 keydown 可能给的是切换前的状态。只在 keyup 校正一次；
            // 即使还没松开就开始打字，普通键也会在注入前自行校正。
            ("CapsLock", Some(on)) if !own.contains(&key) => {
                if !down {
                    self.sync_caps(own, on, allow_usb, caps_lock_on(), send);
                }
                return None;
            }
            // 旧控制端、菜单等仍发物理键。已按下的键一定要沿原路松开。
            ("CapsLock", _) => self.pending_caps = None,
            (_, Some(on)) if down => self.sync_caps(own, on, allow_usb, caps_lock_on(), send),
            _ => {}
        }
        self.change(own, key, down, allow_usb)
    }

    /// 按下和松开必须沿用正常按键的路径（包括 USB 停读时只补松开），不能再发一整次按键。
    fn sync_caps(
        &mut self,
        own: &mut HashSet<Control>,
        want: bool,
        allow_usb: bool,
        observed: bool,
        mut send: impl FnMut(Option<&KeyboardMouse>, &[INPUT]) -> usize,
    ) {
        // 只在刚刚注入、还没读到结果的短时间内相信发出去的值。之后本机用户、其它控制端
        // 改过状态，或者注入没生效，下一键按实际状态重新对齐。
        if let Some((target, at)) = self.pending_caps
            && (target == observed || at.elapsed() >= Duration::from_millis(100))
        {
            self.pending_caps = None;
        }
        if self.pending_caps.map_or(observed, |(target, _)| target) == want {
            return;
        }
        let key = Control::Key(keymap::lookup("CapsLock").unwrap());
        if self.held.contains_key(&key) {
            return; // 旧控制端还按着，不能替它松开
        }
        let down = self.change(own, key, true, allow_usb);
        let up = self.change(own, key, false, allow_usb);
        let sent = match (down, up) {
            (None, None) => true,
            (Some(down), Some(up)) => match send(self.keep.as_ref().map(|_| &self.device), &[down, up]) {
                2 => true,
                1 => send(self.keep.as_ref().map(|_| &self.device), &[up]) == 1,
                _ => false,
            },
            (None, Some(up)) => {
                send(self.keep.as_ref().map(|_| &self.device), &[up]);
                false // USB 途中断开，按下不一定生效
            }
            (Some(_), None) => unreachable!("software key must be released in software"),
        };
        self.pending_caps = sent.then(|| (want, Instant::now()));
    }
}

#[derive(Default)]
pub struct WinInjector {
    shared: Option<Arc<Mutex<Shared>>>,
    own: HashSet<Control>,
    batch: Vec<INPUT>,
    last_send_warn: Option<Instant>,
    fallback_worker: Option<CleanWorker>,
    last_respawn: Option<Instant>,
}

impl WinInjector {
    /// 握手经控制端确认之后提前插好，重放的握手不引起插拔。
    pub(super) fn prepare(&mut self) {
        self.shared.get_or_insert_with(Shared::get);
    }

    pub fn handle(&mut self, events: &[InputEvent], display: &DisplayInfo) {
        let shared = self.shared.get_or_insert_with(Shared::get);
        let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
        let follow = crate::host::desktop::follow_detailed();
        let on_desktop = matches!(follow, FollowOutcome::AlreadyOn | FollowOutcome::Switched);
        let permitted = usb::allowed(on_desktop);
        for ev in events {
            let allow_usb = shared.keep.is_some() && permitted;
            match ev {
                InputEvent::MouseMove { x, y, .. } => {
                    if !x.is_finite() || !y.is_finite() {
                        continue;
                    }
                    let (nx, ny, single) = to_absolute(display, *x, *y);
                    // 标准 HID 绝对鼠标没有 MOUSE_VIRTUAL_DESKTOP 标志，多屏按原来的整个虚拟桌面定位。
                    if !(allow_usb && single && shared.device.move_absolute(nx, ny)) {
                        self.batch.push(mouse(
                            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                            nx.into(),
                            ny.into(),
                            0,
                        ));
                    }
                }
                InputEvent::MouseDelta { dx, dy } => {
                    if allow_usb
                        && let (Ok(x), Ok(y)) = ((*dx).try_into(), (*dy).try_into())
                        && shared.device.move_relative(x, y)
                    {
                        continue;
                    }
                    // 超出 HID 有符号 16 位范围的合并移动也不截断。
                    self.batch.push(mouse(MOUSEEVENTF_MOVE, *dx, *dy, 0));
                }
                InputEvent::MouseButton { button, down } => {
                    if button.is_known() {
                        self.batch.extend(shared.change(
                            &mut self.own,
                            Control::Button(*button),
                            *down,
                            allow_usb,
                        ));
                    }
                }
                InputEvent::Wheel { dx, dy } => {
                    if allow_usb && shared.device.scroll(*dx, *dy) {
                        continue;
                    }
                    if *dy != 0 {
                        self.batch
                            .push(mouse(MOUSEEVENTF_WHEEL, 0, 0, *dy as i32 as u32));
                    }
                    if *dx != 0 {
                        self.batch
                            .push(mouse(MOUSEEVENTF_HWHEEL, 0, 0, *dx as i32 as u32));
                    }
                }
                InputEvent::Key {
                    code,
                    down,
                    caps_lock,
                } => self.batch.extend(shared.key(
                    &mut self.own,
                    code,
                    *down,
                    caps_lock.filter(|_| on_desktop),
                    allow_usb,
                )),
                InputEvent::Text { text } => {
                    // 先等前面的 USB 按键完成，避免文字抢在它们之前进入 VMware 控制台。
                    shared.device.wait_idle(Duration::from_millis(20));
                    if let Some(batch) = text::prepare_text(text, shared.held.keys()) {
                        self.batch.extend(batch);
                    }
                }
                InputEvent::ReleaseAll => release(&mut shared, &mut self.own, &mut self.batch),
                InputEvent::Touch { .. }
                | InputEvent::System { .. }
                | InputEvent::Gamepad { .. }
                | InputEvent::GamepadRemoved { .. } => {}
            }
            flush_batch(
                &shared.device,
                follow,
                &mut self.batch,
                &mut self.fallback_worker,
                &mut self.last_respawn,
                &mut self.last_send_warn,
            );
        }
    }

    pub fn release_all(&mut self) {
        if let Some(shared) = &self.shared
            && !self.own.is_empty()
        {
            let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
            let follow = crate::host::desktop::follow_detailed();
            release(&mut shared, &mut self.own, &mut self.batch);
            flush_batch(
                &shared.device,
                follow,
                &mut self.batch,
                &mut self.fallback_worker,
                &mut self.last_respawn,
                &mut self.last_send_warn,
            );
        }
    }
}

fn release(shared: &mut Shared, own: &mut HashSet<Control>, batch: &mut Vec<INPUT>) {
    batch.extend(own.drain().filter_map(|key| shared.release(key)));
    if shared.held.is_empty() {
        shared.device.release_all();
    }
}

fn send_inputs(batch: &[INPUT], last_send_warn: &mut Option<Instant>) {
    if batch.is_empty() {
        return;
    }
    let cb = std::mem::size_of::<INPUT>() as i32;
    let mut failed: Option<(usize, u32, std::io::Error)> = None;
    crate::host::dpi_aware(|| {
        for chunk in batch.chunks(256) {
            unsafe {
                let sent = SendInput(chunk, cb);
                if sent != chunk.len() as u32 && failed.is_none() {
                    failed = Some((chunk.len(), sent, std::io::Error::last_os_error()));
                }
            }
        }
    });
    if let Some((requested, sent, err)) = failed {
        let now = Instant::now();
        let should_warn =
            last_send_warn.is_none_or(|prev| now.duration_since(prev) >= SEND_WARN_INTERVAL);
        if should_warn {
            *last_send_warn = Some(now);
            warn!(
                requested,
                sent,
                desktop = ?crate::host::desktop::current_name(),
                secure = crate::host::desktop::input_is_secure(),
                agent = crate::winsvc::is_agent(),
                error = %err,
                "SendInput did not deliver all events"
            );
        }
    }
}

fn flush_batch(
    device: &KeyboardMouse,
    follow: FollowOutcome,
    batch: &mut Vec<INPUT>,
    fallback_worker: &mut Option<CleanWorker>,
    last_respawn: &mut Option<Instant>,
    last_send_warn: &mut Option<Instant>,
) {
    if batch.is_empty() {
        return;
    }
    // 不让文字等软件事件抢在还排着的 USB 按键之前。
    device.wait_idle(Duration::from_millis(20));
    if let Some(worker) = fallback_worker.as_ref()
        && worker.needs_respawn()
    {
        *fallback_worker = None;
        if last_respawn.is_none_or(|prev| prev.elapsed() >= RESPAWN_COOLDOWN) {
            *last_respawn = Some(Instant::now());
            match CleanWorker::spawn() {
                Ok(fresh) => {
                    warn!("clean input worker hit ERROR_BUSY; respawned clean input worker");
                    *fallback_worker = Some(fresh);
                }
                Err(e) => {
                    warn!("failed to respawn clean input worker: {e}");
                }
            }
        }
    }
    if let Some(worker) = fallback_worker.as_ref() {
        let ops = std::mem::take(batch);
        match worker.send(ops) {
            Ok(()) => return,
            Err(ops) => {
                *fallback_worker = None;
                *batch = ops;
            }
        }
    }
    if matches!(follow, FollowOutcome::SetFailed { busy: true })
        && last_respawn.is_none_or(|prev| prev.elapsed() >= RESPAWN_COOLDOWN)
    {
        *last_respawn = Some(Instant::now());
        match CleanWorker::spawn() {
            Ok(worker) => {
                warn!(
                    "input thread hit ERROR_BUSY switching desktops; delegating to a clean input worker thread"
                );
                let ops = std::mem::take(batch);
                if let Err(ops) = worker.send(ops) {
                    *batch = ops;
                } else {
                    *fallback_worker = Some(worker);
                    return;
                }
            }
            Err(e) => {
                warn!("failed to spawn clean input worker: {e}");
            }
        }
    }
    send_inputs(batch, last_send_warn);
    batch.clear();
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECTED,
            },
        },
    }
}

fn keybd(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECTED,
            },
        },
    }
}

// The foreground controller held Win back until the local shortcut was identified.
// Deliver one balanced local chord, never through the host's USB device.
pub(crate) fn local_win_chord(vk: u16, extended: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_LWIN;
    let flags = if extended { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
    let chord = [
        keybd(VK_LWIN.0, 0, KEYEVENTF_EXTENDEDKEY),
        keybd(vk, 0, flags),
        keybd(vk, 0, flags | KEYEVENTF_KEYUP),
        keybd(VK_LWIN.0, 0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
    ];
    send(None, &chord);
}

fn send(device: Option<&KeyboardMouse>, batch: &[INPUT]) -> usize {
    // 不让文字等软件事件抢在还排着的 USB 按键之前。
    if let Some(device) = device {
        device.wait_idle(Duration::from_millis(20));
    }
    crate::host::dpi_aware(|| unsafe {
        SendInput(batch, std::mem::size_of::<INPUT>() as i32) as usize
    })
}

fn caps_lock_on() -> bool {
    unsafe {
        let _ = PeekMessageW(&mut MSG::default(), None, WM_KEYFIRST, WM_KEYLAST, PM_NOREMOVE);
        GetKeyState(VK_CAPITAL.0.into()) & 1 != 0
    }
}

/// 显示器内的归一化坐标 → 虚拟桌面绝对坐标（0..=65535），以及是否只有一块屏。
fn to_absolute(d: &DisplayInfo, x: f32, y: f32) -> (u16, u16, bool) {
    let (vx, vy, vw, vh, single) = crate::host::dpi_aware(|| unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2),
            GetSystemMetrics(SM_CMONITORS) == 1,
        )
    });
    let px = d.x as f64 + x.clamp(0.0, 1.0) as f64 * (d.width.max(1) - 1) as f64;
    let py = d.y as f64 + y.clamp(0.0, 1.0) as f64 * (d.height.max(1) - 1) as f64;
    let nx = ((px - vx as f64) * 65535.0 / (vw - 1) as f64).round() as u16;
    let ny = ((py - vy as f64) * 65535.0 / (vh - 1) as f64).round() as u16;
    (nx, ny, single)
}

#[cfg(test)]
mod tests {

    use super::*;

    /// 不往本机注入。直接读虚拟设备的中断端点，兼容路径只检查 SendInput 将收到的参数。
    fn output() -> Shared {
        Shared {
            device: KeyboardMouse::new(),
            held: HashMap::new(),
            pending_caps: None,
            keep: Some(mpsc::channel().0),
        }
    }

    fn read(shared: &Shared) -> Option<Vec<u8>> {
        poll(&shared.device)
    }

    fn wait_report(device: &KeyboardMouse) -> Vec<u8> {
        let start = Instant::now();
        loop {
            if let Some(report) = poll(device) {
                return report;
            }
            assert!(start.elapsed() < Duration::from_secs(2), "no HID report");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn caps_sync_tracks_real_changes_but_does_not_repeat_in_flight_taps() {
        let mut out = output();
        let mut own = HashSet::new();
        let mut taps = 0;
        let mut tap = |_: Option<&KeyboardMouse>, batch: &[INPUT]| {
            assert_eq!(batch.len(), 2);
            for (i, input) in batch.iter().enumerate() {
                assert_eq!(input.r#type, INPUT_KEYBOARD);
                let k = unsafe { input.Anonymous.ki };
                assert_eq!((k.wScan, k.dwExtraInfo), (0x3a, INJECTED));
                assert_eq!(k.dwFlags.contains(KEYEVENTF_KEYUP), i == 1);
            }
            taps += 1;
            batch.len()
        };
        let never = |_: Option<&KeyboardMouse>, _: &[INPUT]| panic!("unexpected Caps Lock");
        out.sync_caps(&mut own, true, false, true, never); // 本来就一致
        out.sync_caps(&mut own, true, false, false, &mut tap); // 首键前打开
        out.sync_caps(&mut own, true, false, false, never); // 读回仍是旧值
        out.sync_caps(&mut own, false, false, false, &mut tap); // 快速按第二次
        out.sync_caps(&mut own, false, false, false, never);
        out.sync_caps(&mut own, false, false, true, &mut tap); // 被控端本机用户打开了
        out.pending_caps.as_mut().unwrap().1 -= Duration::from_secs(1);
        out.sync_caps(&mut own, false, false, true, &mut tap); // 未生效，不能永久相信旧值
        assert_eq!(taps, 4);
        assert!(out.held.is_empty() && own.is_empty());
    }

    #[test]
    fn caps_sync_respects_other_sessions_and_failed_injection() {
        let mut out = output();
        let mut own = HashSet::new();
        let mut other = HashSet::new();
        let key = Control::Key(keymap::lookup("CapsLock").unwrap());
        assert!(out.key(&mut other, "CapsLock", true, None, false).is_some());
        assert!(other.contains(&key));
        // 带状态的按下（包括自动重复）不是另一次物理按下，不能占用这个键。
        for on in [false, true] {
            assert!(
                out.key(&mut own, "CapsLock", true, Some(on), false)
                    .is_none()
            );
            assert!(own.is_empty());
        }
        out.sync_caps(&mut own, true, false, false, |_, _| {
            panic!("held by another session")
        });
        assert!(
            out.key(&mut other, "CapsLock", false, None, false)
                .is_some()
        );
        out.sync_caps(&mut own, true, false, false, |_, _| 0);
        assert!(out.pending_caps.is_none());
        let mut calls = 0;
        out.sync_caps(&mut own, true, false, false, |_, batch| {
            // SendInput 只接受了按下时，补松开而不是再按一次。
            assert_eq!(batch.len(), 2 - calls);
            calls += 1;
            1
        });
        assert_eq!(calls, 2);
        assert!(out.pending_caps.is_some());
        assert!(out.held.is_empty() && own.is_empty());
    }

    #[test]
    fn caps_sync_uses_one_usb_tap_and_only_releases_on_stall() {
        let mut out = output();
        let mut own = HashSet::new();
        assert_eq!(read(&out), None);
        let device = out.device.clone();
        let reader = std::thread::spawn(move || [wait_report(&device), wait_report(&device)]);
        out.sync_caps(&mut own, true, true, false, |_, _| {
            panic!("also sent software input")
        });
        let [down, up] = reader.join().unwrap();
        // 第 1 号报告，Caps Lock（usage 0x39）是键盘位图的第 61 位。
        assert_eq!((down[0], down[8], up[8]), (1, 1 << 5, 0));
        assert_eq!(read(&out), None);
        out.sync_caps(&mut own, false, true, true, |_, batch| {
            assert_eq!(batch.len(), 1);
            assert!(
                unsafe { batch[0].Anonymous.ki }
                    .dwFlags
                    .contains(KEYEVENTF_KEYUP)
            );
            1
        });
        assert!(out.keep.is_none() && out.pending_caps.is_none());
        assert!(out.held.is_empty() && own.is_empty());
    }

    fn read_next(shared: &Shared) -> std::thread::JoinHandle<Vec<u8>> {
        let device = shared.device.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            loop {
                if let Some(report) = poll(&device) {
                    return report;
                }
                assert!(start.elapsed() < Duration::from_secs(2));
                std::thread::yield_now();
            }
        })
    }

    fn poll(device: &KeyboardMouse) -> Option<Vec<u8>> {
        let mut data = [0; 32];
        device
            .device()
            .device()
            .poll_in(0x81, &mut data)
            .map(|n| data[..n].to_vec())
    }

    #[test]
    #[ignore = "requires usbip-win2; attaches an idle keyboard and mouse, sends no input"]
    fn plugs_one_keyboard_and_mouse_until_the_last_session_ends() {
        use std::time::Instant;
        let mut a = WinInjector::default();
        let mut b = WinInjector::default();
        a.prepare();
        b.prepare();
        let device = a.shared.as_ref().unwrap().lock().unwrap().device.clone();
        assert!(Arc::ptr_eq(
            a.shared.as_ref().unwrap(),
            b.shared.as_ref().unwrap()
        ));
        let start = Instant::now();
        while !device.is_ready() {
            assert!(start.elapsed() < Duration::from_secs(15), "no HID reader");
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("keyboard and mouse ready after {:?}", start.elapsed());
        assert_eq!(usb_ready(), usb::active_console());
        drop(a);
        assert!(device.is_ready());
        drop(b);
        assert!(!usb_ready());
        let end = Instant::now();
        while device.device().is_connected() {
            assert!(end.elapsed() < Duration::from_secs(5), "still attached");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn sessions_share_a_keyboard_but_only_release_their_own_controls() {
        let mut out = output();
        let mut a = HashSet::new();
        let mut b = HashSet::new();
        let ctrl = Control::Key(keymap::lookup("ControlRight").unwrap());
        let button = Control::Button(MouseButton::Back);
        assert_eq!(read(&out), None);
        for own in [&mut a, &mut b] {
            assert!(out.change(own, ctrl, true, true).is_none());
        }
        assert!(out.change(&mut b, ctrl, true, true).is_none()); // 自动重复不是另一个按下
        assert!(out.change(&mut a, button, true, true).is_none());
        assert_eq!(&read(&out).unwrap()[..2], &[1, 16]);
        assert_eq!(&read(&out).unwrap()[..2], &[3, 8]);
        let mut batch = Vec::new();
        let next = read_next(&out);
        release(&mut out, &mut a, &mut batch);
        assert_eq!(&next.join().unwrap()[..2], &[3, 0]);
        assert_eq!(read(&out), None);
        assert!(out.change(&mut a, ctrl, false, false).is_none());
        // 中间开启了防窥，原先 USB 按下的键仍在 USB 上松开。
        let next = read_next(&out);
        assert!(out.change(&mut b, ctrl, false, false).is_none());
        assert_eq!(&next.join().unwrap()[..2], &[1, 0]);
        assert!(out.held.is_empty() && batch.is_empty());
    }

    #[test]
    fn stalled_release_uses_tagged_key_up_and_never_replays_the_backlog() {
        let mut out = output();
        let device = out.device.clone();
        let mut a = HashSet::new();
        let mut b = HashSet::new();
        let key = Control::Key(keymap::lookup("KeyA").unwrap());
        let left = Control::Button(MouseButton::Left);
        assert_eq!(read(&out), None);
        assert!(out.change(&mut a, key, true, true).is_none());
        assert!(out.change(&mut b, key, true, true).is_none());
        assert!(out.change(&mut b, left, true, true).is_none());
        assert_eq!(read(&out).unwrap()[0], 1);
        assert_eq!(&read(&out).unwrap()[..2], &[3, 1]);

        // 设备仍就绪，但 Windows 不再提交读请求，积压的移动和松开都不能晚些时候重放。
        assert!(device.move_relative(1, 2));
        assert!(device.is_ready());
        assert!(out.change(&mut a, key, false, true).is_none());
        let up = out.change(&mut b, key, false, true).unwrap();
        let ki = unsafe { up.Anonymous.ki };
        assert!(ki.dwFlags.contains(KEYEVENTF_KEYUP));
        assert_eq!(ki.dwExtraInfo, INJECTED);
        assert!(out.keep.is_none());
        assert_eq!(poll(&device), None);
        let up = out.change(&mut b, left, false, true).unwrap();
        assert_eq!(unsafe { up.Anonymous.mi }.dwFlags, MOUSEEVENTF_LEFTUP);
        // 即使旧读端恢复，新输入仍只走兼容路径。
        assert!(device.is_ready());
        assert!(out.change(&mut a, key, true, true).is_some());
        assert!(out.change(&mut a, key, false, true).is_some());
        assert_eq!(poll(&device), None);
        assert!(out.held.is_empty());
    }

    #[test]
    fn privacy_usb_prefers_ready_hid_and_releases_on_the_original_path() {
        let mut out = output();
        let mut own = HashSet::new();
        let key = Control::Key(keymap::lookup("KeyA").unwrap());
        let button = Control::Button(MouseButton::Left);
        // 未就绪，屏保仍拦截本机输入。
        assert!(out.change(&mut own, key, true, false).is_some());
        assert_eq!(read(&out), None);
        assert!(out.device.is_ready());
        // 改用 USB 后，之前的软件按键仍在原路松开；新按键、鼠标不重复发 SendInput。
        assert!(out.change(&mut own, key, false, true).is_some());
        assert!(out.change(&mut own, key, true, true).is_none());
        assert!(out.change(&mut own, button, true, true).is_none());
        assert_eq!(read(&out).unwrap()[0], 1);
        assert_eq!(&read(&out).unwrap()[..2], &[3, 1]);
        out.device
            .device()
            .device()
            .on_link(LinkEvent::Disconnected);
        assert!(!out.device.is_ready());
        let mut batch = Vec::new();
        release(&mut out, &mut own, &mut batch);
        assert_eq!(batch.len(), 2);
        assert!(own.is_empty() && out.held.is_empty());
    }

    #[test]
    fn startup_privacy_and_device_loss_keep_the_fallback_tag_and_key_up() {
        let mut out = output();
        let mut own = HashSet::new();
        let key = Control::Key(keymap::lookup("NumpadEnter").unwrap());
        let down = out.change(&mut own, key, true, true).unwrap(); // 还没有中断读
        assert_eq!(down.r#type, INPUT_KEYBOARD);
        let ki = unsafe { down.Anonymous.ki };
        assert_eq!((ki.wScan, ki.dwExtraInfo), (0x1c, INJECTED));
        assert!(ki.dwFlags.contains(KEYEVENTF_EXTENDEDKEY));
        assert_eq!(read(&out), None);
        let up = out.change(&mut own, key, false, true).unwrap(); // 插好后仍在原路松开
        assert!(unsafe { up.Anonymous.ki }.dwFlags.contains(KEYEVENTF_KEYUP));
        assert!(out.change(&mut own, key, true, false).is_some()); // 防窥
        assert!(out.change(&mut own, key, false, true).is_some());
        assert_eq!(read(&out), None);
        assert!(out.change(&mut own, key, true, true).is_none());
        assert_eq!(read(&out).unwrap()[0], 1);
        out.device.device().device().on_link(LinkEvent::Reset);
        assert_eq!(read(&out), None);
        assert!(out.change(&mut own, key, false, true).is_some());
        assert!(out.held.is_empty());
        assert!(!usb::allowed(false));
    }
}
