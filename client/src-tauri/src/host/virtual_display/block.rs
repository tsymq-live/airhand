use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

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

pub(super) struct Blocker {
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl Blocker {
    pub fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let thread_id = Arc::new(AtomicU32::new(0));
        let (s, r, t) = (stop.clone(), ready.clone(), thread_id.clone());
        let thread = std::thread::Builder::new()
            .name("airhand-privacy-input".into())
            .spawn(move || run(&s, &t, &r))
            .map_err(|e| warn!("can't block the local input: {e}"))
            .ok();
        info!("blocking the local keyboard and mouse");
        Self {
            stop,
            ready,
            thread_id,
            thread,
        }
    }

    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }
}

impl Drop for Blocker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.ready.store(false, Ordering::Release);
        let id = self.thread_id.load(Ordering::Acquire);
        if id != 0 {
            let _ = unsafe { PostThreadMessageW(id, WM_NULL, WPARAM(0), LPARAM(0)) };
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        info!("the local keyboard and mouse work again");
    }
}

struct Hooks(Vec<HHOOK>);

impl Hooks {
    fn install() -> Option<Self> {
        let module = unsafe { GetModuleHandleW(None) }
            .ok()
            .map(|m| HINSTANCE(m.0));
        let kbd = unsafe {
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(keyboard as unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT),
                module,
                0,
            )
        };
        let kbd = match kbd {
            Ok(h) => h,
            Err(e) => {
                warn!("can't block the local keyboard: {e}");
                return None;
            }
        };
        let ptr = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0) };
        let ptr = match ptr {
            Ok(h) => h,
            Err(e) => {
                warn!("can't block the local mouse: {e}");
                let _ = unsafe { UnhookWindowsHookEx(kbd) };
                return None;
            }
        };
        Some(Self(vec![kbd, ptr]))
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for h in self.0.drain(..) {
            let _ = unsafe { UnhookWindowsHookEx(h) };
        }
    }
}

fn run(stop: &AtomicBool, thread_id: &AtomicU32, ready: &AtomicBool) {
    thread_id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    PRESSED.store(false, Ordering::Relaxed);
    let mut hooks: Option<Hooks> = None;
    while !stop.load(Ordering::Acquire) {
        if !crate::host::desktop::on_input_desktop() {
            hooks = None;
            ready.store(false, Ordering::Release);
            crate::host::desktop::follow();
        }
        if hooks.is_none() {
            hooks = Hooks::install();
            ready.store(hooks.is_some(), Ordering::Release);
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
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&msg) };
            }
        }
        if PRESSED.swap(false, Ordering::Relaxed) {
            crate::host::ending::local_input();
        }
    }
    ready.store(false, Ordering::Release);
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
