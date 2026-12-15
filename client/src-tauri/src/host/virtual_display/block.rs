use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result};
use tracing::{info, warn};
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
    LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW,
    PostThreadMessageW, QS_ALLINPUT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_NULL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::host::input::INJECTED;

static PRESSED: AtomicBool = AtomicBool::new(false);
// USB HID 的事件和本机硬件一样，不带 INJECTED。装钩子之前切回有记号的输入，卸完才切回来。
static BLOCKING: AtomicBool = AtomicBool::new(false);

pub(crate) fn blocking_input() -> bool {
    BLOCKING.load(Ordering::Acquire)
}

pub(super) struct Blocker {
    stop: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl Blocker {
    pub fn start() -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_id = Arc::new(AtomicU32::new(0));
        let (s, t) = (stop.clone(), thread_id.clone());
        let mut blocker = Self {
            stop,
            thread_id,
            thread: None,
        };
        BLOCKING.store(true, Ordering::Release);
        // 两个钩子都装好才报告成功，失败由 Drop 恢复。
        let (tx, rx) = mpsc::channel();
        blocker.thread = Some(
            std::thread::Builder::new()
                .name("airhand-privacy-input".into())
                .spawn(move || run(&s, &t, tx))
                .context("starting the local input hooks")?,
        );
        rx.recv_timeout(Duration::from_secs(3))
            .context("installing the local input hooks")?;
        info!("blocking the local keyboard and mouse");
        Ok(blocker)
    }

    pub fn running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Blocker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let id = self.thread_id.load(Ordering::Acquire);
        if id != 0 {
            let _ = unsafe { PostThreadMessageW(id, WM_NULL, WPARAM(0), LPARAM(0)) };
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        BLOCKING.store(false, Ordering::Release);
        info!("the local keyboard and mouse work again");
    }
}

struct Hooks(Vec<HHOOK>);

impl Hooks {
    fn install() -> Result<Self> {
        let module = unsafe { GetModuleHandleW(None) }
            .ok()
            .map(|m| HINSTANCE(m.0));
        let mut hooks = Self(Vec::new());
        for (kind, proc) in [
            (
                WH_KEYBOARD_LL,
                keyboard as unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT,
            ),
            (
                WH_MOUSE_LL,
                mouse as unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT,
            ),
        ] {
            hooks.0.push(
                unsafe { SetWindowsHookExW(kind, Some(proc), module, 0) }
                    .with_context(|| format!("can't block the local input ({kind:?})"))?,
            );
        }
        Ok(hooks)
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for h in self.0.drain(..) {
            let _ = unsafe { UnhookWindowsHookEx(h) };
        }
    }
}

fn run(stop: &AtomicBool, thread_id: &AtomicU32, ready: mpsc::Sender<()>) {
    thread_id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    PRESSED.store(false, Ordering::Relaxed);
    let mut hooks: Option<Hooks> = None;
    let mut ready = Some(ready);
    while !stop.load(Ordering::Acquire) {
        if !crate::host::desktop::on_input_desktop() {
            hooks = None;
            crate::host::desktop::follow();
        }
        if hooks.is_none() {
            match Hooks::install() {
                Ok(h) => hooks = Some(h),
                Err(e) => {
                    warn!("{e:#}");
                    return;
                }
            }
            if let Some(tx) = ready.take() {
                let _ = tx.send(());
            }
        }
        let r = unsafe {
            MsgWaitForMultipleObjects(
                None,
                false,
                Duration::from_millis(250).as_millis() as u32,
                QS_ALLINPUT,
            )
        };
        if r != WAIT_TIMEOUT {
            let mut msg = MSG::default();
            while !stop.load(Ordering::Acquire)
                && unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool()
            {
                unsafe { DispatchMessageW(&msg) };
            }
        }
        if PRESSED.swap(false, Ordering::Relaxed) {
            crate::host::ending::local_input();
        }
    }
    drop(hooks);
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let ours = k.flags.contains(LLKHF_INJECTED) && k.dwExtraInfo == INJECTED;
        let release = matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);
        if !ours && !release {
            if matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
                PRESSED.store(true, Ordering::Relaxed);
            }
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let m = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let ours = m.flags & LLMHF_INJECTED != 0 && m.dwExtraInfo == INJECTED;
        let release = matches!(
            wparam.0 as u32,
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP
        );
        if !ours && !release {
            if matches!(
                wparam.0 as u32,
                WM_LBUTTONDOWN
                    | WM_RBUTTONDOWN
                    | WM_MBUTTONDOWN
                    | WM_XBUTTONDOWN
                    | WM_MOUSEWHEEL
                    | WM_MOUSEHWHEEL
            ) {
                PRESSED.store(true, Ordering::Relaxed);
            }
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
