use std::collections::HashMap;

use serde::Serialize;

use crate::client_settings::KeyboardSettings;

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeKeyEvent {
    pub code: String,
    pub down: bool,
    pub repeat: bool,
    pub ctrl_key: bool,
    pub alt_key: bool,
    pub shift_key: bool,
    pub meta_key: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Modifiers {
    fn merged(self, other: Self) -> Self {
        Self {
            ctrl: self.ctrl || other.ctrl,
            alt: self.alt || other.alt,
            shift: self.shift || other.shift,
            meta: self.meta || other.meta,
        }
    }

    fn from_code(code: &str) -> Self {
        match code {
            "ControlLeft" | "ControlRight" => Self {
                ctrl: true,
                ..Self::default()
            },
            "AltLeft" | "AltRight" => Self {
                alt: true,
                ..Self::default()
            },
            "ShiftLeft" | "ShiftRight" => Self {
                shift: true,
                ..Self::default()
            },
            "MetaLeft" | "MetaRight" => Self {
                meta: true,
                ..Self::default()
            },
            _ => Self::default(),
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookAction {
    PassThrough,
    SwallowOnly,
    LocalWinChord,
    InterceptPair(NativeKeyEvent, NativeKeyEvent),
    Intercept(NativeKeyEvent),
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn dom_code_from_win(vk: u32, scan: u32, extended: bool) -> Option<&'static str> {
    if vk == 0 || vk == 0xE7 {
        return None;
    }

    match vk {
        0x5B => return Some("MetaLeft"),
        0x5C => return Some("MetaRight"),
        0xA0 => return Some("ShiftLeft"),
        0xA1 => return Some("ShiftRight"),
        0xA2 => return Some("ControlLeft"),
        0xA3 => return Some("ControlRight"),
        0xA4 => return Some("AltLeft"),
        0xA5 => return Some("AltRight"),
        0x2C => return Some("PrintScreen"),
        0x13 => return Some("Pause"),
        0x90 => return Some("NumLock"),
        _ => {}
    }

    let sc = scan & 0xFF;
    if sc != 0 {
        let code = match (sc, extended) {
            (0x01, false) => Some("Escape"),
            (0x02, false) => Some("Digit1"),
            (0x03, false) => Some("Digit2"),
            (0x04, false) => Some("Digit3"),
            (0x05, false) => Some("Digit4"),
            (0x06, false) => Some("Digit5"),
            (0x07, false) => Some("Digit6"),
            (0x08, false) => Some("Digit7"),
            (0x09, false) => Some("Digit8"),
            (0x0A, false) => Some("Digit9"),
            (0x0B, false) => Some("Digit0"),
            (0x0C, false) => Some("Minus"),
            (0x0D, false) => Some("Equal"),
            (0x0E, false) => Some("Backspace"),
            (0x0F, false) => Some("Tab"),
            (0x10, false) => Some("KeyQ"),
            (0x11, false) => Some("KeyW"),
            (0x12, false) => Some("KeyE"),
            (0x13, false) => Some("KeyR"),
            (0x14, false) => Some("KeyT"),
            (0x15, false) => Some("KeyY"),
            (0x16, false) => Some("KeyU"),
            (0x17, false) => Some("KeyI"),
            (0x18, false) => Some("KeyO"),
            (0x19, false) => Some("KeyP"),
            (0x1A, false) => Some("BracketLeft"),
            (0x1B, false) => Some("BracketRight"),
            (0x1C, false) => Some("Enter"),
            (0x1D, false) => Some("ControlLeft"),
            (0x1E, false) => Some("KeyA"),
            (0x1F, false) => Some("KeyS"),
            (0x20, false) => Some("KeyD"),
            (0x21, false) => Some("KeyF"),
            (0x22, false) => Some("KeyG"),
            (0x23, false) => Some("KeyH"),
            (0x24, false) => Some("KeyJ"),
            (0x25, false) => Some("KeyK"),
            (0x26, false) => Some("KeyL"),
            (0x27, false) => Some("Semicolon"),
            (0x28, false) => Some("Quote"),
            (0x29, false) => Some("Backquote"),
            (0x2A, false) => Some("ShiftLeft"),
            (0x2B, false) => Some("Backslash"),
            (0x2C, false) => Some("KeyZ"),
            (0x2D, false) => Some("KeyX"),
            (0x2E, false) => Some("KeyC"),
            (0x2F, false) => Some("KeyV"),
            (0x30, false) => Some("KeyB"),
            (0x31, false) => Some("KeyN"),
            (0x32, false) => Some("KeyM"),
            (0x33, false) => Some("Comma"),
            (0x34, false) => Some("Period"),
            (0x35, false) => Some("Slash"),
            (0x36, false) => Some("ShiftRight"),
            (0x37, false) => Some("NumpadMultiply"),
            (0x38, false) => Some("AltLeft"),
            (0x39, false) => Some("Space"),
            (0x3A, false) => Some("CapsLock"),
            (0x3B, false) => Some("F1"),
            (0x3C, false) => Some("F2"),
            (0x3D, false) => Some("F3"),
            (0x3E, false) => Some("F4"),
            (0x3F, false) => Some("F5"),
            (0x40, false) => Some("F6"),
            (0x41, false) => Some("F7"),
            (0x42, false) => Some("F8"),
            (0x43, false) => Some("F9"),
            (0x44, false) => Some("F10"),
            (0x46, false) => Some("ScrollLock"),
            (0x47, false) => Some("Numpad7"),
            (0x48, false) => Some("Numpad8"),
            (0x49, false) => Some("Numpad9"),
            (0x4A, false) => Some("NumpadSubtract"),
            (0x4B, false) => Some("Numpad4"),
            (0x4C, false) => Some("Numpad5"),
            (0x4D, false) => Some("Numpad6"),
            (0x4E, false) => Some("NumpadAdd"),
            (0x4F, false) => Some("Numpad1"),
            (0x50, false) => Some("Numpad2"),
            (0x51, false) => Some("Numpad3"),
            (0x52, false) => Some("Numpad0"),
            (0x53, false) => Some("NumpadDecimal"),
            (0x56, false) => Some("IntlBackslash"),
            (0x57, false) => Some("F11"),
            (0x58, false) => Some("F12"),
            (0x59, false) => Some("NumpadEqual"),
            (0x64, false) => Some("F13"),
            (0x65, false) => Some("F14"),
            (0x66, false) => Some("F15"),
            (0x67, false) => Some("F16"),
            (0x68, false) => Some("F17"),
            (0x69, false) => Some("F18"),
            (0x6A, false) => Some("F19"),
            (0x6B, false) => Some("F20"),
            (0x6C, false) => Some("F21"),
            (0x6D, false) => Some("F22"),
            (0x6E, false) => Some("F23"),
            (0x70, false) => Some("KanaMode"),
            (0x73, false) => Some("IntlRo"),
            (0x76, false) => Some("F24"),
            (0x79, false) => Some("Convert"),
            (0x7B, false) => Some("NonConvert"),
            (0x7D, false) => Some("IntlYen"),
            (0x7E, false) => Some("NumpadComma"),
            (0xF1, false) => Some("Lang2"),
            (0xF2, false) => Some("Lang1"),
            (0x10, true) => Some("MediaTrackPrevious"),
            (0x19, true) => Some("MediaTrackNext"),
            (0x1C, true) => Some("NumpadEnter"),
            (0x1D, true) => Some("ControlRight"),
            (0x20, true) => Some("AudioVolumeMute"),
            (0x21, true) => Some("LaunchApp2"),
            (0x22, true) => Some("MediaPlayPause"),
            (0x24, true) => Some("MediaStop"),
            (0x2E, true) => Some("AudioVolumeDown"),
            (0x30, true) => Some("AudioVolumeUp"),
            (0x32, true) => Some("BrowserHome"),
            (0x35, true) => Some("NumpadDivide"),
            (0x37, true) => Some("PrintScreen"),
            (0x38, true) => Some("AltRight"),
            (0x45, true) => Some("NumLock"),
            (0x47, true) => Some("Home"),
            (0x48, true) => Some("ArrowUp"),
            (0x49, true) => Some("PageUp"),
            (0x4B, true) => Some("ArrowLeft"),
            (0x4D, true) => Some("ArrowRight"),
            (0x4F, true) => Some("End"),
            (0x50, true) => Some("ArrowDown"),
            (0x51, true) => Some("PageDown"),
            (0x52, true) => Some("Insert"),
            (0x53, true) => Some("Delete"),
            (0x5B, true) => Some("MetaLeft"),
            (0x5C, true) => Some("MetaRight"),
            (0x5D, true) => Some("ContextMenu"),
            (0x5E, true) => Some("Power"),
            (0x5F, true) => Some("Sleep"),
            (0x63, true) => Some("WakeUp"),
            (0x65, true) => Some("BrowserSearch"),
            (0x66, true) => Some("BrowserFavorites"),
            (0x67, true) => Some("BrowserRefresh"),
            (0x68, true) => Some("BrowserStop"),
            (0x69, true) => Some("BrowserForward"),
            (0x6A, true) => Some("BrowserBack"),
            (0x6B, true) => Some("LaunchApp1"),
            (0x6C, true) => Some("LaunchMail"),
            (0x6D, true) => Some("MediaSelect"),
            _ => None,
        };
        if code.is_some() {
            return code;
        }
    }

    match vk {
        0x08 => Some("Backspace"),
        0x09 => Some("Tab"),
        0x0D => Some(if extended { "NumpadEnter" } else { "Enter" }),
        0x10 => Some("ShiftLeft"),
        0x11 => Some("ControlLeft"),
        0x12 => Some("AltLeft"),
        0x14 => Some("CapsLock"),
        0x1B => Some("Escape"),
        0x20 => Some("Space"),
        0x21 => Some("PageUp"),
        0x22 => Some("PageDown"),
        0x23 => Some("End"),
        0x24 => Some("Home"),
        0x25 => Some("ArrowLeft"),
        0x26 => Some("ArrowUp"),
        0x27 => Some("ArrowRight"),
        0x28 => Some("ArrowDown"),
        0x2D => Some("Insert"),
        0x2E => Some("Delete"),
        0x30 => Some("Digit0"),
        0x31 => Some("Digit1"),
        0x32 => Some("Digit2"),
        0x33 => Some("Digit3"),
        0x34 => Some("Digit4"),
        0x35 => Some("Digit5"),
        0x36 => Some("Digit6"),
        0x37 => Some("Digit7"),
        0x38 => Some("Digit8"),
        0x39 => Some("Digit9"),
        0x41 => Some("KeyA"),
        0x42 => Some("KeyB"),
        0x43 => Some("KeyC"),
        0x44 => Some("KeyD"),
        0x45 => Some("KeyE"),
        0x46 => Some("KeyF"),
        0x47 => Some("KeyG"),
        0x48 => Some("KeyH"),
        0x49 => Some("KeyI"),
        0x4A => Some("KeyJ"),
        0x4B => Some("KeyK"),
        0x4C => Some("KeyL"),
        0x4D => Some("KeyM"),
        0x4E => Some("KeyN"),
        0x4F => Some("KeyO"),
        0x50 => Some("KeyP"),
        0x51 => Some("KeyQ"),
        0x52 => Some("KeyR"),
        0x53 => Some("KeyS"),
        0x54 => Some("KeyT"),
        0x55 => Some("KeyU"),
        0x56 => Some("KeyV"),
        0x57 => Some("KeyW"),
        0x58 => Some("KeyX"),
        0x59 => Some("KeyY"),
        0x5A => Some("KeyZ"),
        0x5D => Some("ContextMenu"),
        0x5F => Some("Sleep"),
        0x60 => Some("Numpad0"),
        0x61 => Some("Numpad1"),
        0x62 => Some("Numpad2"),
        0x63 => Some("Numpad3"),
        0x64 => Some("Numpad4"),
        0x65 => Some("Numpad5"),
        0x66 => Some("Numpad6"),
        0x67 => Some("Numpad7"),
        0x68 => Some("Numpad8"),
        0x69 => Some("Numpad9"),
        0x6A => Some("NumpadMultiply"),
        0x6B => Some("NumpadAdd"),
        0x6D => Some("NumpadSubtract"),
        0x6E => Some("NumpadDecimal"),
        0x6F => Some("NumpadDivide"),
        0x70 => Some("F1"),
        0x71 => Some("F2"),
        0x72 => Some("F3"),
        0x73 => Some("F4"),
        0x74 => Some("F5"),
        0x75 => Some("F6"),
        0x76 => Some("F7"),
        0x77 => Some("F8"),
        0x78 => Some("F9"),
        0x79 => Some("F10"),
        0x7A => Some("F11"),
        0x7B => Some("F12"),
        0x7C => Some("F13"),
        0x7D => Some("F14"),
        0x7E => Some("F15"),
        0x7F => Some("F16"),
        0x80 => Some("F17"),
        0x81 => Some("F18"),
        0x82 => Some("F19"),
        0x83 => Some("F20"),
        0x84 => Some("F21"),
        0x85 => Some("F22"),
        0x86 => Some("F23"),
        0x87 => Some("F24"),
        0x91 => Some("ScrollLock"),
        0xBA => Some("Semicolon"),
        0xBB => Some("Equal"),
        0xBC => Some("Comma"),
        0xBD => Some("Minus"),
        0xBE => Some("Period"),
        0xBF => Some("Slash"),
        0xC0 => Some("Backquote"),
        0xDB => Some("BracketLeft"),
        0xDC => Some("Backslash"),
        0xDD => Some("BracketRight"),
        0xDE => Some("Quote"),
        0xDF => Some("Backquote"),
        0xE2 => Some("IntlBackslash"),
        _ => None,
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Default)]
pub struct HookEngine {
    armed: bool,
    settings: KeyboardSettings,
    pending_meta: Option<NativeKeyEvent>,
    intercepted_down: HashMap<&'static str, bool>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl HookEngine {
    pub fn set_armed(&mut self, armed: bool, clear_stale: bool) {
        if clear_stale || (armed && !self.armed) {
            self.intercepted_down.clear();
        }
        if !armed || clear_stale {
            self.pending_meta = None;
        }
        self.armed = armed;
    }

    pub fn set_settings(&mut self, settings: KeyboardSettings) {
        // Settings are normalized by config::parse_keyboard or the settings command.
        self.settings = settings;
    }

    pub fn intercepted_len(&self) -> usize {
        self.intercepted_down.len()
    }

    fn has_swallowed_meta(&self) -> bool {
        self.intercepted_down.contains_key("MetaLeft")
            || self.intercepted_down.contains_key("MetaRight")
    }

    fn swallowed_mods(&self) -> Modifiers {
        self.intercepted_down
            .keys()
            .fold(Modifiers::default(), |acc, &code| {
                acc.merged(Modifiers::from_code(code))
            })
    }

    fn event(code: &'static str, down: bool, repeat: bool, mods: Modifiers) -> NativeKeyEvent {
        NativeKeyEvent {
            code: code.to_string(),
            down,
            repeat,
            ctrl_key: mods.ctrl,
            alt_key: mods.alt,
            shift_key: mods.shift,
            meta_key: mods.meta,
        }
    }

    pub fn handle(
        &mut self,
        code: &'static str,
        down: bool,
        foreground_matches: bool,
        os_mods: Modifiers,
    ) -> HookAction {
        if !down {
            let Some(forwarded) = self.intercepted_down.remove(code) else {
                return HookAction::PassThrough;
            };
            if self.pending_meta.as_ref().is_some_and(|ev| ev.code == code) {
                let first = self.pending_meta.take().unwrap();
                if self.armed && foreground_matches {
                    let up = Self::event(code, false, false, self.swallowed_mods().merged(os_mods));
                    return HookAction::InterceptPair(first, up);
                }
            }
            if !forwarded || !self.armed || !foreground_matches {
                return HookAction::SwallowOnly;
            }
            let post_mods = self.swallowed_mods().merged(os_mods);
            return HookAction::Intercept(Self::event(code, false, false, post_mods));
        }

        if !self.armed || !foreground_matches {
            return HookAction::PassThrough;
        }

        if let Some(&forwarded) = self.intercepted_down.get(code) {
            if !forwarded {
                return HookAction::SwallowOnly;
            }
            let ev_mods = self
                .swallowed_mods()
                .merged(os_mods)
                .merged(Modifiers::from_code(code));
            return HookAction::Intercept(Self::event(code, true, true, ev_mods));
        }

        let ev_mods = self
            .swallowed_mods()
            .merged(os_mods)
            .merged(Modifiers::from_code(code));

        if code == "KeyM" && ev_mods.ctrl && ev_mods.alt && ev_mods.shift && !ev_mods.meta {
            return HookAction::PassThrough;
        }

        // Delay Win only when a local chord actually needs disambiguation.
        // A standalone tap is forwarded on release. A local chord sends neither edge remotely.
        let meta = matches!(code, "MetaLeft" | "MetaRight");
        if meta && !self.has_swallowed_meta() && self.settings.passthrough.enabled
            && self.settings.passthrough.meta_key
            && self.settings.custom_hotkeys.iter().any(|r| r.enabled && r.action == "local" && r.meta
                && !matches!(r.code.as_str(), "MetaLeft" | "MetaRight"))
            && !self.settings.custom_hotkeys.iter().any(|r| r.enabled && r.action == "local" && r.code == code)
        {
            self.pending_meta = Some(Self::event(code, true, false, ev_mods));
            self.intercepted_down.insert(code, false);
            return HookAction::SwallowOnly;
        }

        // Keep physical modifiers available to Windows for e.g. Win+Shift+S.
        // The corresponding DOM events already forward them for non-local chords.
        if self.pending_meta.is_some() && !meta && Modifiers::from_code(code) != Modifiers::default() {
            return HookAction::PassThrough;
        }

        for rule in &self.settings.custom_hotkeys {
            if !rule.enabled {
                continue;
            }
            if rule.code == code
                && rule.ctrl == ev_mods.ctrl
                && rule.alt == ev_mods.alt
                && rule.shift == ev_mods.shift
                && rule.meta == ev_mods.meta
            {
                return if rule.action == "local" {
                    if self.has_swallowed_meta() {
                        self.pending_meta = None;
                        self.intercepted_down.insert(code, false);
                        HookAction::LocalWinChord
                    } else {
                        HookAction::PassThrough
                    }
                } else {
                    self.intercepted_down.insert(code, true);
                    HookAction::Intercept(Self::event(code, true, false, ev_mods))
                };
            }
        }

        if self.has_swallowed_meta() {
            // After a local chord, another key may follow without releasing Win.
            let deferred = self.pending_meta.take().or_else(|| {
                ["MetaLeft", "MetaRight"].into_iter()
                    .find(|name| self.intercepted_down.get(name) == Some(&false))
                    .map(|name| Self::event(name, true, false, self.swallowed_mods()))
            });
            if let Some(first) = deferred {
                if let Some(forwarded) = self.intercepted_down.get_mut(first.code.as_str()) {
                    *forwarded = true;
                }
                self.intercepted_down.insert(code, true);
                return HookAction::InterceptPair(first, Self::event(code, true, false, ev_mods));
            }
            self.intercepted_down.insert(code, true);
            return HookAction::Intercept(Self::event(code, true, false, ev_mods));
        }

        let pt = &self.settings.passthrough;
        if !pt.enabled {
            return HookAction::PassThrough;
        }

        let intercept = (matches!(code, "MetaLeft" | "MetaRight") && pt.meta_key)
            || (code == "Tab" && ev_mods.alt && !ev_mods.ctrl && !ev_mods.meta && pt.alt_tab)
            || (code == "F4" && ev_mods.alt && !ev_mods.ctrl && !ev_mods.meta && pt.alt_f4)
            || (code == "PrintScreen" && pt.print_screen)
            || (code == "Escape"
                && ev_mods.ctrl
                && ev_mods.shift
                && !ev_mods.alt
                && !ev_mods.meta
                && pt.ctrl_shift_esc);

        if intercept {
            self.intercepted_down.insert(code, true);
            HookAction::Intercept(Self::event(code, true, false, ev_mods))
        } else {
            HookAction::PassThrough
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, mpsc};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use tauri::{AppHandle, Emitter, WebviewWindow};
    use tracing::warn;
    use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WAIT_TIMEOUT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VIRTUAL_KEY, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL,
        VK_RMENU, VK_RSHIFT, VK_RWIN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetForegroundWindow, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
        LLKHF_ALTDOWN, LLKHF_EXTENDED, LLKHF_INJECTED, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
        PeekMessageW, PostThreadMessageW, QS_ALLINPUT, SetWindowsHookExW, UnhookWindowsHookEx,
        WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_NULL, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    use super::{HookAction, HookEngine, Modifiers, NativeKeyEvent, dom_code_from_win};
    use crate::client_settings::KeyboardSettings;
    use crate::config;
    use crate::host::input::INJECTED;
    use crate::popout;

    static ARMED: AtomicBool = AtomicBool::new(false);
    static INTERCEPTED_COUNT: AtomicUsize = AtomicUsize::new(0);
    static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);

    #[derive(Default)]
    struct RuntimeState {
        engine: HookEngine,
        emit_window: String,
        target_window_label: String,
        target_hwnd: isize,
        event_tx: Option<mpsc::Sender<(String, NativeKeyEvent)>>,
        stop: Option<Arc<AtomicBool>>,
        thread_id: Option<Arc<AtomicU32>>,
        hook_thread: Option<JoinHandle<()>>,
        dispatch_thread: Option<JoinHandle<()>>,
    }

    fn runtime() -> &'static Mutex<RuntimeState> {
        static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();
        STATE.get_or_init(|| Mutex::new(RuntimeState::default()))
    }

    struct HookGuard(HHOOK);

    impl Drop for HookGuard {
        fn drop(&mut self) {
            let _ = unsafe { UnhookWindowsHookEx(self.0) };
        }
    }

    fn install_hook() -> Option<HookGuard> {
        let module = unsafe { GetModuleHandleW(None) }
            .ok()
            .map(|m| HINSTANCE(m.0));
        match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0) } {
            Ok(h) => Some(HookGuard(h)),
            Err(e) => {
                warn!("can't install the local keyboard hook: {e}");
                None
            }
        }
    }

    fn run_hook_loop(stop: &AtomicBool, thread_id: &AtomicU32) {
        thread_id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
        let hook = install_hook();
        if hook.is_none() {
            return;
        }
        while !stop.load(Ordering::Acquire) {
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
        }
        drop(hook);
    }

    fn is_vk_down(vk: VIRTUAL_KEY) -> bool {
        unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
    }

    fn read_os_mods(k: &KBDLLHOOKSTRUCT, code: &str, down: bool) -> Modifiers {
        let check = |vk: VIRTUAL_KEY, name: &str| !(!down && code == name) && is_vk_down(vk);
        let alt_flag =
            k.flags.contains(LLKHF_ALTDOWN) && !(!down && matches!(code, "AltLeft" | "AltRight"));
        Modifiers {
            ctrl: check(VK_LCONTROL, "ControlLeft") || check(VK_RCONTROL, "ControlRight"),
            alt: alt_flag || check(VK_LMENU, "AltLeft") || check(VK_RMENU, "AltRight"),
            shift: check(VK_LSHIFT, "ShiftLeft") || check(VK_RSHIFT, "ShiftRight"),
            meta: check(VK_LWIN, "MetaLeft") || check(VK_RWIN, "MetaRight"),
        }
    }

    unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let ours = k.flags.contains(LLKHF_INJECTED) && k.dwExtraInfo == INJECTED;
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let up = matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);

            if !ours && (down || up) {
                let armed = ARMED.load(Ordering::Acquire);
                let held = INTERCEPTED_COUNT.load(Ordering::Acquire);
                if armed || held > 0 {
                    let extended = k.flags.contains(LLKHF_EXTENDED);
                    if let Some(dom_code) = dom_code_from_win(k.vkCode, k.scanCode, extended) {
                        let target_hwnd = TARGET_HWND.load(Ordering::Acquire);
                        let foreground_matches = target_hwnd != 0
                            && (unsafe { GetForegroundWindow() }.0 as isize) == target_hwnd;
                        let os_mods = read_os_mods(k, dom_code, down);

                        let (action, tx_target) = {
                            let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                            let action =
                                rt.engine
                                    .handle(dom_code, down, foreground_matches, os_mods);
                            INTERCEPTED_COUNT
                                .store(rt.engine.intercepted_len(), Ordering::Release);
                            let tx_target = match &action {
                                HookAction::Intercept(_) | HookAction::InterceptPair(_, _) => rt
                                    .event_tx
                                    .as_ref()
                                    .map(|tx| (tx.clone(), rt.emit_window.clone())),
                                _ => None,
                            };
                            (action, tx_target)
                        };

                        match action {
                            HookAction::PassThrough => {}
                            HookAction::SwallowOnly => return LRESULT(1),
                            HookAction::LocalWinChord => {
                                if foreground_matches && down && !k.flags.contains(LLKHF_INJECTED) {
                                    crate::host::input::local_win_chord(k.vkCode as u16, extended);
                                }
                                return LRESULT(1);
                            }
                            HookAction::InterceptPair(first, second) => {
                                if let Some((tx, emit_win)) = tx_target {
                                    let _ = tx.send((emit_win.clone(), first));
                                    let _ = tx.send((emit_win, second));
                                }
                                return LRESULT(1);
                            }
                            HookAction::Intercept(ev) => {
                                if let Some((tx, emit_win)) = tx_target {
                                    let _ = tx.send((emit_win, ev));
                                }
                                return LRESULT(1);
                            }
                        }
                    }
                }
            }
        }
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    fn ensure_started(rt: &mut RuntimeState, app: &AppHandle) {
        if rt.hook_thread.as_ref().is_some_and(JoinHandle::is_finished) {
            if let Some(t) = rt.hook_thread.take() {
                let _ = t.join();
            }
            rt.stop = None;
            rt.thread_id = None;
            rt.event_tx = None;
            rt.dispatch_thread = None;
        }
        if rt.hook_thread.is_some() && rt.dispatch_thread.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel::<(String, NativeKeyEvent)>();
        let app_handle = app.clone();
        let dispatch_thread = std::thread::Builder::new()
            .name("airhand-kbd-dispatch".into())
            .spawn(move || {
                while let Ok((emit_win, ev)) = rx.recv() {
                    let _ = app_handle.emit_to(&emit_win, "native-key", &ev);
                }
            })
            .map_err(|e| warn!("can't start keyboard hook dispatcher: {e}"))
            .ok();

        let stop = Arc::new(AtomicBool::new(false));
        let thread_id = Arc::new(AtomicU32::new(0));
        let stop_flag = Arc::clone(&stop);
        let tid = Arc::clone(&thread_id);
        let hook_thread = std::thread::Builder::new()
            .name("airhand-kbd-hook".into())
            .spawn(move || run_hook_loop(&stop_flag, &tid))
            .map_err(|e| warn!("can't start keyboard hook thread: {e}"))
            .ok();

        if hook_thread.is_some() && dispatch_thread.is_some() {
            rt.event_tx = Some(tx);
            rt.stop = Some(stop);
            rt.thread_id = Some(thread_id);
            rt.hook_thread = hook_thread;
            rt.dispatch_thread = dispatch_thread;
        } else {
            stop.store(true, Ordering::Release);
            let id = thread_id.load(Ordering::Acquire);
            if id != 0 {
                let _ = unsafe { PostThreadMessageW(id, WM_NULL, WPARAM(0), LPARAM(0)) };
            }
            if let Some(h) = hook_thread {
                let _ = h.join();
            }
            drop(tx);
            if let Some(d) = dispatch_thread {
                let _ = d.join();
            }
        }
    }

    pub fn set_capture(
        app: &AppHandle,
        window: &WebviewWindow,
        active: bool,
        target_label: Option<&str>,
    ) {
        if !active {
            // A late blur from the previous window must not disarm its successor.
            let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
            if rt.emit_window == window.label() && rt.target_window_label == target_label.unwrap_or(window.label()) {
                ARMED.store(false, Ordering::Release);
                rt.engine.set_armed(false, false);
                INTERCEPTED_COUNT.store(rt.engine.intercepted_len(), Ordering::Release);
            }
            return;
        }

        let target_win = match target_label {
            Some(label) => popout::window(app, label),
            None => Some(window.clone()),
        };
        let Some(target_win) = target_win else { return; };
        let hwnd = target_win.hwnd().map(|h| h.0 as isize).unwrap_or(0);
        if hwnd == 0 || (unsafe { GetForegroundWindow() }.0 as isize) != hwnd {
            return;
        }

        let settings = config::keyboard_settings();
        let emit_label = window.label().to_string();
        let target_label = target_win.label().to_string();

        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        ensure_started(&mut rt, app);
        let target_changed = rt.target_hwnd != hwnd || rt.target_window_label != target_label;
        rt.emit_window = emit_label;
        rt.target_window_label = target_label;
        rt.target_hwnd = hwnd;
        rt.engine.set_settings(settings);
        rt.engine.set_armed(true, target_changed);

        TARGET_HWND.store(hwnd, Ordering::Release);
        INTERCEPTED_COUNT.store(rt.engine.intercepted_len(), Ordering::Release);
        ARMED.store(rt.hook_thread.is_some(), Ordering::Release);
    }

    pub fn update_settings(settings: &KeyboardSettings) {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.engine.set_settings(settings.clone());
    }

    pub fn disarm() {
        ARMED.store(false, Ordering::Release);
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.engine.set_armed(false, false);
        INTERCEPTED_COUNT.store(rt.engine.intercepted_len(), Ordering::Release);
    }

    pub fn on_window_destroyed(label: &str) {
        let action = {
            let rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
            if !rt.emit_window.is_empty() && rt.emit_window == label {
                1
            } else if !rt.target_window_label.is_empty() && rt.target_window_label == label {
                2
            } else {
                0
            }
        };
        match action {
            1 => shutdown(),
            2 => disarm(),
            _ => {}
        }
    }

    pub fn shutdown() {
        ARMED.store(false, Ordering::Release);
        TARGET_HWND.store(0, Ordering::Release);
        INTERCEPTED_COUNT.store(0, Ordering::Release);

        let (stop, thread_id, hook_thread, _dispatch_thread) = {
            let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
            rt.engine.set_armed(false, true);
            rt.engine.set_settings(KeyboardSettings::default());
            rt.emit_window.clear();
            rt.target_window_label.clear();
            rt.target_hwnd = 0;
            rt.event_tx = None;
            (
                rt.stop.take(),
                rt.thread_id.take(),
                rt.hook_thread.take(),
                rt.dispatch_thread.take(),
            )
        };

        if let Some(stop) = stop {
            stop.store(true, Ordering::Release);
        }
        if let Some(tid) = thread_id {
            let id = tid.load(Ordering::Acquire);
            if id != 0 {
                let _ = unsafe { PostThreadMessageW(id, WM_NULL, WPARAM(0), LPARAM(0)) };
            }
        }
        if let Some(t) = hook_thread {
            let _ = t.join();
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use tauri::{AppHandle, WebviewWindow};

    use crate::client_settings::KeyboardSettings;

    pub fn set_capture(
        _app: &AppHandle,
        _window: &WebviewWindow,
        _active: bool,
        _target_label: Option<&str>,
    ) {
    }

    pub fn update_settings(_settings: &KeyboardSettings) {}

    pub fn disarm() {}

    pub fn on_window_destroyed(_label: &str) {}

    pub fn shutdown() {}
}

pub use imp::{disarm, on_window_destroyed, set_capture, shutdown, update_settings};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_settings::CustomHotkeyRule;

    fn expect_intercept(action: HookAction) -> NativeKeyEvent {
        match action {
            HookAction::Intercept(ev) => ev,
            other => panic!("expected Intercept, got {other:?}"),
        }
    }

    #[test]
    fn win_c_and_win_v_chord_and_repeated_pastes() {
        let mut eng = HookEngine::default();
        eng.set_armed(true, true);

        let ev = expect_intercept(eng.handle("MetaLeft", true, true, Modifiers::default()));
        assert_eq!(ev.code, "MetaLeft");
        assert!(ev.down);
        assert!(!ev.repeat);
        assert!(ev.meta_key);

        let ev = expect_intercept(eng.handle("KeyC", true, true, Modifiers::default()));
        assert_eq!(ev.code, "KeyC");
        assert!(ev.down);
        assert!(!ev.repeat);
        assert!(ev.meta_key);

        let ev = expect_intercept(eng.handle("KeyC", false, true, Modifiers::default()));
        assert_eq!(ev.code, "KeyC");
        assert!(!ev.down);
        assert!(ev.meta_key);

        let ev = expect_intercept(eng.handle("KeyV", true, true, Modifiers::default()));
        assert_eq!(ev.code, "KeyV");
        assert!(ev.down);
        assert!(ev.meta_key);

        let ev = expect_intercept(eng.handle("KeyV", true, true, Modifiers::default()));
        assert_eq!(ev.code, "KeyV");
        assert!(ev.down);
        assert!(ev.repeat);
        assert!(ev.meta_key);

        let ev = expect_intercept(eng.handle("KeyV", false, true, Modifiers::default()));
        assert!(!ev.down);
        assert!(ev.meta_key);

        let ev = expect_intercept(eng.handle("MetaLeft", false, true, Modifiers::default()));
        assert_eq!(ev.code, "MetaLeft");
        assert!(!ev.down);
        assert!(!ev.meta_key);
        assert_eq!(eng.intercepted_len(), 0);
    }

    #[test]
    fn releasing_win_before_letter_still_releases_letter_cleanly() {
        let mut eng = HookEngine::default();
        eng.set_armed(true, true);

        expect_intercept(eng.handle("MetaLeft", true, true, Modifiers::default()));
        expect_intercept(eng.handle("KeyC", true, true, Modifiers::default()));

        let meta_up = expect_intercept(eng.handle("MetaLeft", false, true, Modifiers::default()));
        assert_eq!(meta_up.code, "MetaLeft");
        assert!(!meta_up.down);
        assert!(!meta_up.meta_key);

        let c_up = expect_intercept(eng.handle("KeyC", false, true, Modifiers::default()));
        assert_eq!(c_up.code, "KeyC");
        assert!(!c_up.down);
        assert!(!c_up.meta_key);
        assert_eq!(eng.intercepted_len(), 0);
    }

    #[test]
    fn mixed_chords_never_swallow_prior_unintercepted_modifiers() {
        let mut eng = HookEngine::default();
        eng.set_armed(true, true);

        assert_eq!(
            eng.handle("ShiftLeft", true, true, Modifiers::default()),
            HookAction::PassThrough
        );
        let shift_os = Modifiers {
            shift: true,
            ..Modifiers::default()
        };

        let meta = expect_intercept(eng.handle("MetaLeft", true, true, shift_os));
        assert!(meta.shift_key && meta.meta_key);

        let z = expect_intercept(eng.handle("KeyZ", true, true, shift_os));
        assert_eq!(z.code, "KeyZ");
        assert!(z.shift_key && z.meta_key);

        let z_up = expect_intercept(eng.handle("KeyZ", false, true, shift_os));
        assert!(!z_up.down && z_up.shift_key && z_up.meta_key);

        let meta_up = expect_intercept(eng.handle("MetaLeft", false, true, shift_os));
        assert!(!meta_up.down && meta_up.shift_key && !meta_up.meta_key);

        assert_eq!(
            eng.handle("ShiftLeft", false, true, Modifiers::default()),
            HookAction::PassThrough
        );

        expect_intercept(eng.handle("MetaLeft", true, true, Modifiers::default()));
        let shift = expect_intercept(eng.handle("ShiftLeft", true, true, Modifiers::default()));
        assert!(shift.shift_key && shift.meta_key);
        let v = expect_intercept(eng.handle("KeyV", true, true, Modifiers::default()));
        assert!(v.shift_key && v.meta_key);

        let v_up = expect_intercept(eng.handle("KeyV", false, true, Modifiers::default()));
        assert!(!v_up.down && v_up.shift_key && v_up.meta_key);
        let shift_up =
            expect_intercept(eng.handle("ShiftLeft", false, true, Modifiers::default()));
        assert!(!shift_up.down && !shift_up.shift_key && shift_up.meta_key);
        let meta_up = expect_intercept(eng.handle("MetaLeft", false, true, Modifiers::default()));
        assert!(!meta_up.down && !meta_up.shift_key && !meta_up.meta_key);
    }

    #[test]
    fn disarm_drains_held_keyup_as_swallow_only_and_rearm_clears_stale() {
        let mut eng = HookEngine::default();
        eng.set_armed(true, true);

        expect_intercept(eng.handle("MetaLeft", true, true, Modifiers::default()));
        eng.set_armed(false, false);
        assert_eq!(eng.intercepted_len(), 1);

        assert_eq!(
            eng.handle("KeyC", true, true, Modifiers::default()),
            HookAction::PassThrough
        );
        assert_eq!(
            eng.handle("MetaLeft", false, true, Modifiers::default()),
            HookAction::SwallowOnly
        );
        assert_eq!(eng.intercepted_len(), 0);

        eng.set_armed(true, true);
        expect_intercept(eng.handle("MetaLeft", true, true, Modifiers::default()));
        eng.set_armed(false, true);
        assert_eq!(eng.intercepted_len(), 0);
        assert_eq!(
            eng.handle("MetaLeft", false, true, Modifiers::default()),
            HookAction::PassThrough
        );

        eng.set_armed(true, true);
        expect_intercept(eng.handle("MetaLeft", true, true, Modifiers::default()));
        eng.set_armed(false, false);
        eng.set_armed(true, false);
        assert_eq!(eng.intercepted_len(), 0);
        assert_eq!(
            eng.handle("KeyC", true, true, Modifiers::default()),
            HookAction::PassThrough
        );
        assert_eq!(
            eng.handle("MetaLeft", false, true, Modifiers::default()),
            HookAction::PassThrough
        );
    }

    #[test]
    fn passthrough_toggles_and_lock_shortcut_are_honored() {
        let mut eng = HookEngine::default();
        eng.set_armed(true, true);

        let lock_mods = Modifiers {
            ctrl: true,
            alt: true,
            shift: true,
            meta: false,
        };
        assert_eq!(
            eng.handle("KeyM", true, true, lock_mods),
            HookAction::PassThrough
        );

        let alt_os = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        assert!(matches!(
            eng.handle("Tab", true, true, alt_os),
            HookAction::Intercept(_)
        ));
        assert!(matches!(
            eng.handle("Tab", false, true, alt_os),
            HookAction::Intercept(_)
        ));
        assert!(matches!(
            eng.handle("F4", true, true, alt_os),
            HookAction::Intercept(_)
        ));
        assert!(matches!(
            eng.handle("F4", false, true, alt_os),
            HookAction::Intercept(_)
        ));
        assert!(matches!(
            eng.handle("PrintScreen", true, true, Modifiers::default()),
            HookAction::Intercept(_)
        ));
        assert!(matches!(
            eng.handle("PrintScreen", false, true, Modifiers::default()),
            HookAction::Intercept(_)
        ));
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        assert!(matches!(
            eng.handle("Escape", true, true, ctrl_shift),
            HookAction::Intercept(_)
        ));
        assert!(matches!(
            eng.handle("Escape", false, true, ctrl_shift),
            HookAction::Intercept(_)
        ));

        let mut cfg = KeyboardSettings::default();
        cfg.passthrough.meta_key = false;
        cfg.passthrough.alt_tab = false;
        cfg.passthrough.alt_f4 = false;
        cfg.passthrough.print_screen = false;
        cfg.passthrough.ctrl_shift_esc = false;
        eng.set_settings(cfg.clone());

        assert_eq!(
            eng.handle("MetaLeft", true, true, Modifiers::default()),
            HookAction::PassThrough
        );
        assert_eq!(
            eng.handle("Tab", true, true, alt_os),
            HookAction::PassThrough
        );
        assert_eq!(
            eng.handle("F4", true, true, alt_os),
            HookAction::PassThrough
        );
        assert_eq!(
            eng.handle("PrintScreen", true, true, Modifiers::default()),
            HookAction::PassThrough
        );
        assert_eq!(
            eng.handle("Escape", true, true, ctrl_shift),
            HookAction::PassThrough
        );

        cfg.passthrough.meta_key = true;
        cfg.passthrough.enabled = false;
        eng.set_settings(cfg);
        assert_eq!(
            eng.handle("MetaLeft", true, true, Modifiers::default()),
            HookAction::PassThrough
        );
    }

    #[test]
    fn custom_hotkeys_override_builtin_toggles() {
        let mut eng = HookEngine::default();
        eng.set_armed(true, true);

        let mut cfg = KeyboardSettings::default();
        cfg.passthrough.enabled = false;
        cfg.custom_hotkeys = vec![
            CustomHotkeyRule {
                id: "1".into(),
                code: "KeyV".into(),
                ctrl: false,
                alt: false,
                shift: false,
                meta: true,
                action: "passthrough".into(),
                enabled: true,
            },
            CustomHotkeyRule {
                id: "2".into(),
                code: "KeyL".into(),
                ctrl: false,
                alt: false,
                shift: false,
                meta: true,
                action: "local".into(),
                enabled: true,
            },
        ];
        eng.set_settings(cfg.clone());

        let meta_os = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        let ev = expect_intercept(eng.handle("KeyV", true, true, meta_os));
        assert_eq!(ev.code, "KeyV");
        assert!(ev.meta_key);
        expect_intercept(eng.handle("KeyV", false, true, meta_os));

        cfg.passthrough.enabled = true;
        eng.set_settings(cfg);
        assert_eq!(eng.handle("MetaLeft", true, true, Modifiers::default()), HookAction::SwallowOnly);
        assert_eq!(eng.handle("KeyL", true, true, meta_os), HookAction::LocalWinChord);
        assert_eq!(eng.handle("KeyL", false, true, meta_os), HookAction::SwallowOnly);
        assert_eq!(eng.handle("MetaLeft", false, true, Modifiers::default()), HookAction::SwallowOnly);
        assert_eq!(eng.handle("MetaLeft", true, true, Modifiers::default()), HookAction::SwallowOnly);
        assert!(matches!(eng.handle("KeyE", true, true, meta_os), HookAction::InterceptPair(a,b)
            if a.code == "MetaLeft" && a.down && b.code == "KeyE" && b.down));
        expect_intercept(eng.handle("KeyE", false, true, meta_os));
        expect_intercept(eng.handle("MetaLeft", false, true, Modifiers::default()));
        assert_eq!(eng.handle("MetaLeft", true, true, Modifiers::default()), HookAction::SwallowOnly);
        assert!(matches!(eng.handle("MetaLeft", false, true, Modifiers::default()), HookAction::InterceptPair(a,b)
            if a.code == "MetaLeft" && a.down && b.code == "MetaLeft" && !b.down));
    }

    #[test]
    fn pending_win_aborts_on_blur_and_preserves_shift_for_local_chords() {
        let mut eng = HookEngine::default();
        let mut cfg = KeyboardSettings::default();
        cfg.custom_hotkeys.push(CustomHotkeyRule {
            id: "local".into(), code: "KeyS".into(), action: "local".into(),
            enabled: true, ctrl: false, shift: true, alt: false, meta: true,
        });
        eng.set_settings(cfg);
        eng.set_armed(true, true);
        let none = Modifiers::default();
        assert_eq!(eng.handle("MetaLeft", true, true, none), HookAction::SwallowOnly);
        eng.set_armed(false, false);
        assert_eq!(eng.handle("MetaLeft", false, false, none), HookAction::SwallowOnly);
        eng.set_armed(true, true);
        assert_eq!(eng.handle("MetaLeft", true, true, none), HookAction::SwallowOnly);
        assert_eq!(eng.handle("ShiftLeft", true, true, none), HookAction::PassThrough);
        let shift = Modifiers { shift: true, ..none };
        assert_eq!(eng.handle("KeyS", true, true, shift), HookAction::LocalWinChord);
        assert_eq!(eng.handle("KeyS", false, true, shift), HookAction::SwallowOnly);
        assert_eq!(eng.handle("ShiftLeft", false, true, none), HookAction::PassThrough);
        assert!(matches!(eng.handle("KeyE", true, true, none), HookAction::InterceptPair(a, b)
            if a.code == "MetaLeft" && b.code == "KeyE"));
    }

    #[test]
    fn win_scancode_and_vk_mapping() {
        assert_eq!(dom_code_from_win(0x5B, 0x5B, true), Some("MetaLeft"));
        assert_eq!(dom_code_from_win(0x5C, 0x5C, true), Some("MetaRight"));
        assert_eq!(dom_code_from_win(0x43, 0x2E, false), Some("KeyC"));
        assert_eq!(dom_code_from_win(0x56, 0x2F, false), Some("KeyV"));
        assert_eq!(dom_code_from_win(0xA0, 0x2A, false), Some("ShiftLeft"));
        assert_eq!(dom_code_from_win(0xA1, 0x36, true), Some("ShiftRight"));
        assert_eq!(dom_code_from_win(0xA3, 0x1D, true), Some("ControlRight"));
        assert_eq!(dom_code_from_win(0xA5, 0x38, true), Some("AltRight"));
        assert_eq!(dom_code_from_win(0x2C, 0x37, true), Some("PrintScreen"));
        assert_eq!(dom_code_from_win(0x13, 0x45, false), Some("Pause"));
        assert_eq!(dom_code_from_win(0x90, 0x45, true), Some("NumLock"));
        assert_eq!(dom_code_from_win(0x26, 0x48, true), Some("ArrowUp"));
        assert_eq!(dom_code_from_win(0x43, 0, false), Some("KeyC"));
        assert_eq!(dom_code_from_win(0x56, 0, false), Some("KeyV"));
        assert_eq!(dom_code_from_win(0x7A, 0, false), Some("F11"));
        assert_eq!(dom_code_from_win(0xE7, 0x1234, false), None);
        assert_eq!(dom_code_from_win(0, 0, false), None);
    }
}
