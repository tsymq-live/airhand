/// X11 和 RemoteDesktop.NotifyKeyboardKeysym 共用：Latin-1 直接对应，其余用 Unicode keysym。
pub fn keysym(c: char) -> Option<u32> {
    Some(match c {
        '\r' | '\n' => 0xff0d, // Return
        '\t' => 0xff09,        // Tab
        '\u{8}' => 0xff08,     // BackSpace
        c if c.is_control() => return None,
        c if matches!(c as u32, 0x20..=0x7e | 0xa0..=0xff) => c as u32,
        c => 0x0100_0000 | c as u32,
    })
}

/// 一格 120；换方向时丢弃反方向的余量。
pub const WHEEL_STEP: i32 = 120;
const MAX_WHEEL_CLICKS: i32 = 32;
pub(super) const MAX_WHEEL_ACC: i32 = WHEEL_STEP * MAX_WHEEL_CLICKS;

pub fn button(button: airhand_proto::session::MouseButton) -> Option<u32> {
    use airhand_proto::session::MouseButton::*;
    Some(match button {
        Left => 0x110,
        Right => 0x111,
        Middle => 0x112,
        Back => 0x113,
        Forward => 0x114,
        Unknown(_) => return None,
    })
}

pub fn scroll(rest: &mut i32, delta: i32) -> i32 {
    let sum = accumulate(*rest, delta);
    *rest = sum % WHEEL_STEP;
    sum / WHEEL_STEP
}

pub fn accumulate(acc: i32, d: i32) -> i32 {
    let next = if acc.signum() * d.signum() < 0 {
        d
    } else {
        acc.saturating_add(d)
    };
    next.clamp(-MAX_WHEEL_ACC, MAX_WHEEL_ACC)
}

pub fn lookup(code: &str) -> Option<u16> {
    let k = match code {
        "Escape" => 1,
        "Digit1" => 2,
        "Digit2" => 3,
        "Digit3" => 4,
        "Digit4" => 5,
        "Digit5" => 6,
        "Digit6" => 7,
        "Digit7" => 8,
        "Digit8" => 9,
        "Digit9" => 10,
        "Digit0" => 11,
        "Minus" => 12,
        "Equal" => 13,
        "Backspace" => 14,
        "Tab" => 15,
        "KeyQ" => 16,
        "KeyW" => 17,
        "KeyE" => 18,
        "KeyR" => 19,
        "KeyT" => 20,
        "KeyY" => 21,
        "KeyU" => 22,
        "KeyI" => 23,
        "KeyO" => 24,
        "KeyP" => 25,
        "BracketLeft" => 26,
        "BracketRight" => 27,
        "Enter" => 28,
        "ControlLeft" => 29,
        "KeyA" => 30,
        "KeyS" => 31,
        "KeyD" => 32,
        "KeyF" => 33,
        "KeyG" => 34,
        "KeyH" => 35,
        "KeyJ" => 36,
        "KeyK" => 37,
        "KeyL" => 38,
        "Semicolon" => 39,
        "Quote" => 40,
        "Backquote" => 41,
        "ShiftLeft" => 42,
        "Backslash" => 43,
        "KeyZ" => 44,
        "KeyX" => 45,
        "KeyC" => 46,
        "KeyV" => 47,
        "KeyB" => 48,
        "KeyN" => 49,
        "KeyM" => 50,
        "Comma" => 51,
        "Period" => 52,
        "Slash" => 53,
        "ShiftRight" => 54,
        "NumpadMultiply" => 55,
        "AltLeft" => 56,
        "Space" => 57,
        "CapsLock" => 58,
        "F1" => 59,
        "F2" => 60,
        "F3" => 61,
        "F4" => 62,
        "F5" => 63,
        "F6" => 64,
        "F7" => 65,
        "F8" => 66,
        "F9" => 67,
        "F10" => 68,
        "NumLock" => 69,
        "ScrollLock" => 70,
        "Numpad7" => 71,
        "Numpad8" => 72,
        "Numpad9" => 73,
        "NumpadSubtract" => 74,
        "Numpad4" => 75,
        "Numpad5" => 76,
        "Numpad6" => 77,
        "NumpadAdd" => 78,
        "Numpad1" => 79,
        "Numpad2" => 80,
        "Numpad3" => 81,
        "Numpad0" => 82,
        "NumpadDecimal" => 83,
        "Lang5" => 85,
        "IntlBackslash" => 86,
        "F11" => 87,
        "F12" => 88,
        "IntlRo" => 89,
        "Lang3" => 90,
        "Lang4" => 91,
        "Convert" => 92,
        "KanaMode" => 93,
        "NonConvert" => 94,
        "NumpadEnter" => 96,
        "ControlRight" => 97,
        "NumpadDivide" => 98,
        "PrintScreen" => 99,
        "AltRight" => 100,
        "Home" => 102,
        "ArrowUp" => 103,
        "PageUp" => 104,
        "ArrowLeft" => 105,
        "ArrowRight" => 106,
        "End" => 107,
        "ArrowDown" => 108,
        "PageDown" => 109,
        "Insert" => 110,
        "Delete" => 111,
        "AudioVolumeMute" => 113,
        "AudioVolumeDown" => 114,
        "AudioVolumeUp" => 115,
        "Power" => 116,
        "NumpadEqual" => 117,
        "Pause" => 119,
        "NumpadComma" => 121,
        "Lang1" => 122,
        "Lang2" => 123,
        "IntlYen" => 124,
        "MetaLeft" | "OSLeft" => 125,
        "MetaRight" | "OSRight" => 126,
        "ContextMenu" => 127,
        "BrowserStop" => 128,
        "Again" => 129,
        "Props" => 130,
        "Undo" => 131,
        "Select" => 132,
        "Copy" => 133,
        "Open" => 134,
        "Paste" => 135,
        "Find" => 136,
        "Cut" => 137,
        "Help" => 138,
        "LaunchApp2" => 140,
        "Sleep" => 142,
        "WakeUp" => 143,
        "LaunchApp1" => 144,
        "LaunchMail" => 155,
        "BrowserFavorites" => 156,
        "BrowserBack" => 158,
        "BrowserForward" => 159,
        "Eject" => 161,
        "MediaTrackNext" => 163,
        "MediaPlayPause" => 164,
        "MediaTrackPrevious" => 165,
        "MediaStop" => 166,
        "BrowserHome" => 172,
        "BrowserRefresh" => 173,
        "F13" => 183,
        "F14" => 184,
        "F15" => 185,
        "F16" => 186,
        "F17" => 187,
        "F18" => 188,
        "F19" => 189,
        "F20" => 190,
        "F21" => 191,
        "F22" => 192,
        "F23" => 193,
        "F24" => 194,
        "BrowserSearch" => 217,
        "MediaSelect" => 226,
        _ => return None,
    };
    Some(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_keys() {
        assert_eq!(lookup("KeyA"), Some(30));
        assert_eq!(lookup("Enter"), Some(28));
        assert_eq!(lookup("ArrowUp"), Some(103));
        assert_eq!(lookup("MetaLeft"), Some(125));
        assert_eq!(lookup("Unidentified"), None);
        for c in ["F24", "BrowserSearch", "MediaSelect"] {
            assert!(lookup(c).unwrap() + 8 <= 255);
        }
    }
}
