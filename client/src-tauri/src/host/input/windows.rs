use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use airhand_proto::session::{DisplayInfo, InputEvent, MouseButton};
use tracing::warn;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use super::keymap::{self, Key};
use crate::host::desktop::FollowOutcome;

pub(crate) const INJECTED: usize = 0x4169_7248;
const SEND_WARN_INTERVAL: Duration = Duration::from_secs(5);
const RESPAWN_COOLDOWN: Duration = Duration::from_secs(2);

enum WinOp {
    AbsMove {
        display: DisplayInfo,
        x: f32,
        y: f32,
    },
    Raw(INPUT),
}

struct CleanWorker {
    tx: Option<mpsc::Sender<Vec<WinOp>>>,
    busy: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl CleanWorker {
    fn spawn() -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Vec<WinOp>>();
        let busy = Arc::new(AtomicBool::new(false));
        let worker_busy = busy.clone();
        let handle = std::thread::Builder::new()
            .name("airhand-input-clean".into())
            .spawn(move || {
                let mut batch = Vec::new();
                let mut last_send_warn = None;
                while let Ok(ops) = rx.recv() {
                    if let FollowOutcome::SetFailed { busy: true } =
                        crate::host::desktop::follow_detailed()
                    {
                        worker_busy.store(true, Ordering::Release);
                        break;
                    }
                    resolve_ops(ops, &mut batch);
                    send_inputs(&batch, &mut last_send_warn);
                    batch.clear();
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            busy,
            handle: Some(handle),
        })
    }

    fn needs_respawn(&self) -> bool {
        self.busy.load(Ordering::Acquire)
            || self.handle.as_ref().is_some_and(|h| h.is_finished())
    }

    fn send(&self, ops: Vec<WinOp>) -> Result<(), Vec<WinOp>> {
        match &self.tx {
            Some(tx) => tx.send(ops).map_err(|e| e.0),
            None => Err(ops),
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

#[derive(Default)]
pub struct WinInjector {
    keys: HashSet<Key>,
    buttons: HashSet<MouseButton>,
    ops: Vec<WinOp>,
    batch: Vec<INPUT>,
    last_send_warn: Option<Instant>,
    fallback_worker: Option<CleanWorker>,
    last_respawn: Option<Instant>,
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

fn key_input(k: Key, down: bool) -> INPUT {
    let up = if down {
        KEYBD_EVENT_FLAGS(0)
    } else {
        KEYEVENTF_KEYUP
    };
    match k {
        Key::Scan(sc, ext) => {
            let ext = if ext {
                KEYEVENTF_EXTENDEDKEY
            } else {
                KEYBD_EVENT_FLAGS(0)
            };
            keybd(0, sc, KEYEVENTF_SCANCODE | ext | up)
        }
        Key::Vk(vk) => keybd(vk, 0, up),
    }
}

fn button_flags(b: MouseButton, down: bool) -> (MOUSE_EVENT_FLAGS, u32) {
    match (b, down) {
        (MouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (MouseButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
        (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (MouseButton::Back, true) => (MOUSEEVENTF_XDOWN, 1),
        (MouseButton::Back, false) => (MOUSEEVENTF_XUP, 1),
        (MouseButton::Forward, true) => (MOUSEEVENTF_XDOWN, 2),
        (MouseButton::Forward, false) => (MOUSEEVENTF_XUP, 2),
        (MouseButton::Unknown(_), _) => (MOUSE_EVENT_FLAGS(0), 0),
    }
}

fn to_absolute(d: &DisplayInfo, x: f32, y: f32) -> (i32, i32) {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
    let y = if y.is_finite() { y.clamp(0.0, 1.0) } else { 0.0 };
    let (vx, vy, vw, vh) = crate::host::dpi_aware(|| unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2),
        )
    });
    let px = d.x as f64 + x as f64 * (d.width.max(1) - 1) as f64;
    let py = d.y as f64 + y as f64 * (d.height.max(1) - 1) as f64;
    let nx = ((px - vx as f64) * 65535.0 / (vw - 1) as f64).round() as i32;
    let ny = ((py - vy as f64) * 65535.0 / (vh - 1) as f64).round() as i32;
    (nx.clamp(0, 65535), ny.clamp(0, 65535))
}

fn resolve_ops(ops: impl IntoIterator<Item = WinOp>, batch: &mut Vec<INPUT>) {
    batch.clear();
    for op in ops {
        match op {
            WinOp::AbsMove { display, x, y } => {
                let (nx, ny) = to_absolute(&display, x, y);
                batch.push(mouse(
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    nx,
                    ny,
                    0,
                ));
            }
            WinOp::Raw(input) => batch.push(input),
        }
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

impl WinInjector {
    pub fn handle(&mut self, events: &[InputEvent], display: &DisplayInfo) {
        self.ops.clear();
        for ev in events {
            match ev {
                InputEvent::MouseMove { x, y, .. } => {
                    if !x.is_finite() || !y.is_finite() {
                        continue;
                    }
                    self.ops.push(WinOp::AbsMove {
                        display: display.clone(),
                        x: *x,
                        y: *y,
                    });
                }
                InputEvent::MouseDelta { dx, dy } => {
                    self.ops.push(WinOp::Raw(mouse(MOUSEEVENTF_MOVE, *dx, *dy, 0)));
                }
                InputEvent::MouseButton { button, down } => {
                    if !button.is_known() {
                        continue;
                    }
                    if *down {
                        self.buttons.insert(*button);
                    } else {
                        self.buttons.remove(button);
                    }
                    let (f, data) = button_flags(*button, *down);
                    self.ops.push(WinOp::Raw(mouse(f, 0, 0, data)));
                }
                InputEvent::Wheel { dx, dy } => {
                    if *dy != 0 {
                        self.ops
                            .push(WinOp::Raw(mouse(MOUSEEVENTF_WHEEL, 0, 0, *dy as i32 as u32)));
                    }
                    if *dx != 0 {
                        self.ops.push(WinOp::Raw(mouse(
                            MOUSEEVENTF_HWHEEL,
                            0,
                            0,
                            *dx as i32 as u32,
                        )));
                    }
                }
                InputEvent::Key { code, down } => {
                    let Some(k) = keymap::lookup(code) else {
                        continue;
                    };
                    if *down {
                        self.keys.insert(k);
                    } else if !self.keys.remove(&k) {
                        continue;
                    }
                    self.ops.push(WinOp::Raw(key_input(k, *down)));
                }
                InputEvent::Text { text } => {
                    for unit in text.encode_utf16() {
                        self.ops.push(WinOp::Raw(keybd(0, unit, KEYEVENTF_UNICODE)));
                        self.ops.push(WinOp::Raw(keybd(
                            0,
                            unit,
                            KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        )));
                    }
                }
                InputEvent::ReleaseAll => self.push_release_all(),
                InputEvent::Touch { .. }
                | InputEvent::System { .. }
                | InputEvent::Gamepad { .. }
                | InputEvent::GamepadRemoved { .. } => {}
            }
        }
        self.flush();
    }

    fn push_release_all(&mut self) {
        for k in std::mem::take(&mut self.keys) {
            self.ops.push(WinOp::Raw(key_input(k, false)));
        }
        for b in std::mem::take(&mut self.buttons) {
            let (f, data) = button_flags(b, false);
            self.ops.push(WinOp::Raw(mouse(f, 0, 0, data)));
        }
    }

    pub fn release_all(&mut self) {
        self.ops.clear();
        self.push_release_all();
        self.flush();
    }

    fn flush(&mut self) {
        if self.ops.is_empty() {
            return;
        }
        if let Some(worker) = self.fallback_worker.as_ref()
            && worker.needs_respawn()
        {
            self.fallback_worker = None;
            if self
                .last_respawn
                .is_none_or(|prev| prev.elapsed() >= RESPAWN_COOLDOWN)
            {
                self.last_respawn = Some(Instant::now());
                match CleanWorker::spawn() {
                    Ok(fresh) => {
                        warn!("clean input worker hit ERROR_BUSY; respawned clean input worker");
                        self.fallback_worker = Some(fresh);
                    }
                    Err(e) => {
                        warn!("failed to respawn clean input worker: {e}");
                    }
                }
            }
        }
        if let Some(worker) = self.fallback_worker.as_ref() {
            let ops = std::mem::take(&mut self.ops);
            match worker.send(ops) {
                Ok(()) => return,
                Err(ops) => {
                    self.fallback_worker = None;
                    self.ops = ops;
                }
            }
        }
        if matches!(
            crate::host::desktop::follow_detailed(),
            FollowOutcome::SetFailed { busy: true }
        ) && self
            .last_respawn
            .is_none_or(|prev| prev.elapsed() >= RESPAWN_COOLDOWN)
        {
            self.last_respawn = Some(Instant::now());
            match CleanWorker::spawn() {
                Ok(worker) => {
                    warn!(
                        "input thread hit ERROR_BUSY switching desktops; delegating to a clean input worker thread"
                    );
                    let ops = std::mem::take(&mut self.ops);
                    if let Err(ops) = worker.send(ops) {
                        self.ops = ops;
                    } else {
                        self.fallback_worker = Some(worker);
                        return;
                    }
                }
                Err(e) => {
                    warn!("failed to spawn clean input worker: {e}");
                }
            }
        }
        resolve_ops(self.ops.drain(..), &mut self.batch);
        send_inputs(&self.batch, &mut self.last_send_warn);
        self.batch.clear();
    }
}
