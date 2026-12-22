import Foundation

enum Media {
    static let header = 24
    static let videoHeader = 28
    static let video: UInt8 = 1
    static let cursor: UInt8 = 2
    static let audio: UInt8 = 3

    struct Video {
        var seq: UInt32
        var key: Bool
        var codec: Codec
        var width: Int
        var height: Int
        var captureUs: Int64
        var stream: UInt8 = 0
    }

    struct Cursor {
        var visible: Bool
        var shape: (w: Int, h: Int, hx: Int, hy: Int)?
        var slot: Int
        var cached: Bool
        var inFrame: Bool
    }

    static func headerLen(_ b: UnsafeRawBufferPointer) -> Int {
        let min = !b.isEmpty && b[0] == video ? videoHeader : header
        guard b.count >= min else { return 0 }
        let n = Int(b[3])
        return n >= min && n <= b.count ? n : 0
    }

    static func kind(_ b: UnsafeRawBufferPointer) -> UInt8 { headerLen(b) == 0 ? 0 : b[0] }

    static func u16(_ b: UnsafeRawBufferPointer, _ i: Int) -> Int { Int(b[i]) | Int(b[i + 1]) << 8 }
    static func u32(_ b: UnsafeRawBufferPointer, _ i: Int) -> UInt32 { b.loadUnaligned(fromByteOffset: i, as: UInt32.self).littleEndian }
    static func u64(_ b: UnsafeRawBufferPointer, _ i: Int) -> UInt64 { b.loadUnaligned(fromByteOffset: i, as: UInt64.self).littleEndian }

    static func seq(_ b: UnsafeRawBufferPointer) -> UInt32 {
        guard b.count >= header else { return 0 }
        return u32(b, 4)
    }

    static func stream(_ b: UnsafeRawBufferPointer) -> UInt8 {
        guard b.count >= header else { return 0 }
        return b[12]
    }

    static func video(_ b: UnsafeRawBufferPointer) -> Video? {
        guard headerLen(b) > 0, let c = Codec(rawValue: Int(b[2])) else { return nil }
        return Video(seq: u32(b, 4), key: b[1] & 1 != 0, codec: c, width: u16(b, 8), height: u16(b, 10),
                     captureUs: Int64(bitPattern: u64(b, 16)), stream: b[12])
    }

    static func cursor(_ b: UnsafeRawBufferPointer) -> Cursor {
        let f = b[1]
        return Cursor(visible: f & 1 != 0,
                      shape: f & 2 != 0 ? (u16(b, 8), u16(b, 10), u16(b, 12), u16(b, 14)) : nil,
                      slot: Int(b[2]), cached: f & 4 != 0, inFrame: f & 8 != 0)
    }

    static func audioPacket(seq: UInt32, start: Bool, captureUs: UInt64, opus: Data) -> Data {
        var h = [UInt8](repeating: 0, count: header)
        h[0] = audio
        h[1] = start ? 1 : 0
        h[3] = UInt8(header)
        withUnsafeBytes(of: seq.littleEndian) { for i in 0..<4 { h[4 + i] = $0[i] } }
        withUnsafeBytes(of: captureUs.littleEndian) { for i in 0..<8 { h[16 + i] = $0[i] } }
        var d = Data(h)
        d.append(opus)
        return d
    }
}

enum Commands {
    private static func cmd(_ name: String, _ sid: UInt32) -> JSON { ["cmd": name, "sid": sid] }

    static func connect(code: String, resume: String?, settings: Quality, hostKey: String?, pairing: String?, audio: Bool,
                        privacy: Bool = false, terminal: Bool = false, virtualDisplay: VirtualDisplayConfig? = nil,
                        viewOnly: Bool = false) -> JSON {
        var c: JSON = ["cmd": "connect", "code": code, "resume": Resume.toJson(resume), "hostKey": hostKey ?? NSNull(),
                       "pairing": pairing ?? NSNull(), "settings": settings.json, "audio": audio, "privacy": privacy]
        if terminal { c["terminal"] = true }
        if viewOnly { c["viewOnly"] = true }
        if let virtualDisplay { c["virtualDisplay"] = virtualDisplay.json }
        return c
    }

    static func input(_ sid: UInt32, _ events: [JSON]) -> JSON { var c = cmd("input", sid); c["events"] = events; return c }
    static func settings(_ sid: UInt32, _ q: Quality) -> JSON { var c = cmd("settings", sid); c["settings"] = q.json; return c }
    static func keyframe(_ sid: UInt32) -> JSON { cmd("keyframe", sid) }
    static func display(_ sid: UInt32, _ index: Int) -> JSON { var c = cmd("display", sid); c["index"] = index; return c }
    static func audio(_ sid: UInt32, _ on: Bool) -> JSON { var c = cmd("audio", sid); c["enabled"] = on; return c }
    static func hostMute(_ sid: UInt32, _ on: Bool) -> JSON { var c = cmd("hostMute", sid); c["on"] = on; return c }
    static func mic(_ sid: UInt32, _ on: Bool) -> JSON { var c = cmd("mic", sid); c["enabled"] = on; return c }
    static func privacy(_ sid: UInt32, _ on: Bool) -> JSON { var c = cmd("privacy", sid); c["on"] = on; return c }
    static func virtualDisplay(_ sid: UInt32, on: Bool, width: Int = 0, height: Int = 0, scale: Int = 0, position: Int = 0) -> JSON {
        var c = cmd("virtualDisplay", sid)
        if on && position > 0 { c["position"] = position }
        if on && scale > 0 { c["scale"] = scale }
        c["on"] = on
        c["width"] = width
        c["height"] = height
        return c
    }
    static func clipboard(_ sid: UInt32, _ text: String) -> JSON { var c = cmd("clipboard", sid); c["text"] = text; return c }
    static func clipboardSync(_ sid: UInt32, _ enabled: Bool) -> JSON {
        var c = cmd("clipboardSync", sid)
        c["enabled"] = enabled
        return c
    }
    static func disconnect(_ sid: UInt32) -> JSON { cmd("disconnect", sid) }

    static func terminalOpen(_ sid: UInt32, _ term: Int, cols: Int, rows: Int, resume: (token: String, offset: Int64)?, screen: Int64? = nil) -> JSON {
        var c = cmd(screen == nil ? "terminalOpen" : "openScreen", sid)
        if let screen { c["screen"] = screen }
        c["term"] = term
        c["size"] = ["cols": cols, "rows": rows]
        c["resume"] = resume.map { ["token": $0.token, "offset": $0.offset] as JSON } ?? NSNull()
        return c
    }

    static func terminalInput(_ sid: UInt32, _ term: Int, _ data: String) -> JSON {
        var c = cmd("terminalInput", sid); c["term"] = term; c["data"] = data; return c
    }

    static func terminalResize(_ sid: UInt32, _ term: Int, cols: Int, rows: Int) -> JSON {
        var c = cmd("terminalResize", sid); c["term"] = term; c["size"] = ["cols": cols, "rows": rows]; return c
    }

    static func terminalAck(_ sid: UInt32, _ term: Int, _ offset: Int64) -> JSON {
        var c = cmd("terminalAck", sid); c["term"] = term; c["offset"] = offset; return c
    }

    static func terminalClose(_ sid: UInt32, _ term: Int) -> JSON { var c = cmd("terminalClose", sid); c["term"] = term; return c }
}

enum Resume {
    static func toJson(_ hex: String?) -> Any {
        guard let hex, hex.count == 32 else { return NSNull() }
        var a: [Int] = []
        var i = hex.startIndex
        for _ in 0..<16 {
            let j = hex.index(i, offsetBy: 2)
            guard let v = Int(hex[i..<j], radix: 16) else { return NSNull() }
            a.append(v)
            i = j
        }
        return a
    }

    static func fromJson(_ a: [Any]?) -> String? {
        guard let a, a.count == 16 else { return nil }
        return a.map { String(format: "%02x", (($0 as? NSNumber)?.intValue ?? 0) & 0xff) }.joined()
    }
}

enum Input {
    static func move(_ x: Double, _ y: Double) -> JSON { ["type": "mouseMove", "x": min(max(x, 0), 1), "y": min(max(y, 0), 1)] }
    static func delta(_ dx: Int, _ dy: Int) -> JSON { ["type": "mouseDelta", "dx": dx, "dy": dy] }
    static func button(_ b: String, _ down: Bool) -> JSON { ["type": "mouseButton", "button": b, "down": down] }
    static func wheel(_ dx: Int, _ dy: Int) -> JSON {
        ["type": "wheel", "dx": min(max(dx, -32000), 32000), "dy": min(max(dy, -32000), 32000)]
    }
    static func key(_ code: String, _ down: Bool) -> JSON { ["type": "key", "code": code, "down": down] }
    static func text(_ s: String) -> JSON { ["type": "text", "text": s] }
    static func touch(_ id: Int, _ phase: String, _ x: Double, _ y: Double) -> JSON {
        ["type": "touch", "id": id, "phase": phase, "x": min(max(x, 0), 1), "y": min(max(y, 0), 1)]
    }
    static func system(_ a: SystemAction) -> JSON { ["type": "system", "action": a.rawValue] }
    static func releaseAll() -> JSON { ["type": "releaseAll"] }
    static func gamepad(_ pad: Int, _ s: PadState) -> JSON {
        ["type": "gamepad", "pad": pad, "buttons": s.buttons, "leftTrigger": s.leftTrigger, "rightTrigger": s.rightTrigger,
         "leftX": s.leftX, "leftY": s.leftY, "rightX": s.rightX, "rightY": s.rightY]
    }
    static func gamepadRemoved(_ pad: Int) -> JSON { ["type": "gamepadRemoved", "pad": pad] }

    static func chord(_ codes: [String]) -> [JSON] { codes.map { key($0, true) } + codes.reversed().map { key($0, false) } }

    static func append(_ pending: inout [JSON], _ e: JSON) {
        if let last = pending.last, let t = e.str("type"), t == last.str("type") {
            if t == "mouseMove" { pending[pending.count - 1] = e; return }
            if t == "gamepad", last.int("pad") == e.int("pad"), last.int("buttons") == e.int("buttons") {
                pending[pending.count - 1] = e
                return
            }
            if t == "mouseDelta" {
                pending[pending.count - 1] = delta((last.int("dx") ?? 0) + (e.int("dx") ?? 0), (last.int("dy") ?? 0) + (e.int("dy") ?? 0))
                return
            }
        }
        pending.append(e)
    }
}

final class InputSender {
    private let queue = DispatchQueue(label: "airhand.input", qos: .userInteractive)
    private let lock = NSLock()
    private var pending: [JSON] = []
    private var scheduled = false
    private let deliver: ([JSON]) -> Void

    init(_ deliver: @escaping ([JSON]) -> Void) { self.deliver = deliver }

    func send(_ events: [JSON], now: Bool = true) {
        guard !events.isEmpty else { return }
        lock.lock()
        for e in events { Input.append(&pending, e) }
        let schedule = !scheduled
        scheduled = true
        lock.unlock()
        if now {
            queue.async { self.flush() }
        } else if schedule {
            queue.asyncAfter(deadline: .now() + .milliseconds(8)) { self.flush() }
        }
    }

    private func flush() {
        lock.lock()
        scheduled = false
        let batch = pending
        pending = []
        lock.unlock()
        if !batch.isEmpty { deliver(batch) }
    }
}

enum KeyMap {
    static func code(hid: Int) -> String? {
        switch hid {
        case 0x04...0x1d: return "Key" + String(UnicodeScalar(UInt8(65 + hid - 0x04)))
        case 0x1e...0x26: return "Digit\(hid - 0x1e + 1)"
        case 0x27: return "Digit0"
        case 0x28: return "Enter"
        case 0x29: return "Escape"
        case 0x2a: return "Backspace"
        case 0x2b: return "Tab"
        case 0x2c: return "Space"
        case 0x2d: return "Minus"
        case 0x2e: return "Equal"
        case 0x2f: return "BracketLeft"
        case 0x30: return "BracketRight"
        case 0x31, 0x32: return "Backslash"
        case 0x33: return "Semicolon"
        case 0x34: return "Quote"
        case 0x35: return "Backquote"
        case 0x36: return "Comma"
        case 0x37: return "Period"
        case 0x38: return "Slash"
        case 0x39: return "CapsLock"
        case 0x3a...0x45: return "F\(hid - 0x3a + 1)"
        case 0x46: return "PrintScreen"
        case 0x47: return "ScrollLock"
        case 0x48: return "Pause"
        case 0x49: return "Insert"
        case 0x4a: return "Home"
        case 0x4b: return "PageUp"
        case 0x4c: return "Delete"
        case 0x4d: return "End"
        case 0x4e: return "PageDown"
        case 0x4f: return "ArrowRight"
        case 0x50: return "ArrowLeft"
        case 0x51: return "ArrowDown"
        case 0x52: return "ArrowUp"
        case 0x53: return "NumLock"
        case 0x54: return "NumpadDivide"
        case 0x55: return "NumpadMultiply"
        case 0x56: return "NumpadSubtract"
        case 0x57: return "NumpadAdd"
        case 0x58: return "NumpadEnter"
        case 0x59...0x61: return "Numpad\(hid - 0x59 + 1)"
        case 0x62: return "Numpad0"
        case 0x63: return "NumpadDecimal"
        case 0x64: return "IntlBackslash"
        case 0x65: return "ContextMenu"
        case 0x67: return "NumpadEqual"
        case 0x68...0x73: return "F\(hid - 0x68 + 13)"
        case 0xe0: return "ControlLeft"
        case 0xe1: return "ShiftLeft"
        case 0xe2: return "AltLeft"
        case 0xe3: return "MetaLeft"
        case 0xe4: return "ControlRight"
        case 0xe5: return "ShiftRight"
        case 0xe6: return "AltRight"
        case 0xe7: return "MetaRight"
        default: return nil
        }
    }

    static func forChar(_ c: Character) -> (String, Bool)? {
        if let a = c.asciiValue {
            switch a {
            case 97...122: return ("Key" + String(c).uppercased(), false)
            case 65...90: return ("Key" + String(c), true)
            case 48...57: return ("Digit" + String(c), false)
            case 32: return ("Space", false)
            case 10, 13: return ("Enter", false)
            case 9: return ("Tab", false)
            default: break
            }
        }
        return symbols[c]
    }

    private static let symbols: [Character: (String, Bool)] = [
        "`": ("Backquote", false), "~": ("Backquote", true), "-": ("Minus", false), "_": ("Minus", true),
        "=": ("Equal", false), "+": ("Equal", true), "[": ("BracketLeft", false), "{": ("BracketLeft", true),
        "]": ("BracketRight", false), "}": ("BracketRight", true), "\\": ("Backslash", false), "|": ("Backslash", true),
        ";": ("Semicolon", false), ":": ("Semicolon", true), "'": ("Quote", false), "\"": ("Quote", true),
        ",": ("Comma", false), "<": ("Comma", true), ".": ("Period", false), ">": ("Period", true),
        "/": ("Slash", false), "?": ("Slash", true), "!": ("Digit1", true), "@": ("Digit2", true), "#": ("Digit3", true),
        "$": ("Digit4", true), "%": ("Digit5", true), "^": ("Digit6", true), "&": ("Digit7", true), "*": ("Digit8", true),
        "(": ("Digit9", true), ")": ("Digit0", true),
    ]

    static func label(_ code: String, os: OsKind = .windows) -> String {
        if code.hasPrefix("Key") { return String(code.dropFirst(3)) }
        if code.hasPrefix("Digit") { return String(code.dropFirst(5)) }
        if code.hasPrefix("Numpad"), code.count == 7 { return "Num" + String(code.dropFirst(6)) }
        let mac = os == .mac
        switch code {
        case "ControlLeft", "ControlRight": return mac ? "⌃" : "Ctrl"
        case "ShiftLeft", "ShiftRight": return mac ? "⇧" : "Shift"
        case "AltLeft", "AltRight": return mac ? "⌥" : "Alt"
        case "MetaLeft", "MetaRight": return mac ? "⌘" : "Win"
        case "Escape": return "Esc"
        case "Enter": return "↵"
        case "Backspace": return "⌫"
        case "Delete": return "Del"
        case "Space": return L.zh ? "空格" : "Space"
        case "ArrowUp": return "↑"
        case "ArrowDown": return "↓"
        case "ArrowLeft": return "←"
        case "ArrowRight": return "→"
        case "PageUp": return "PgUp"
        case "PageDown": return "PgDn"
        case "Backquote": return "`"
        case "Minus": return "-"
        case "Equal": return "="
        case "BracketLeft": return "["
        case "BracketRight": return "]"
        case "Backslash": return "\\"
        case "Semicolon": return ";"
        case "Quote": return "'"
        case "Comma": return ","
        case "Period": return "."
        case "Slash": return "/"
        case "PrintScreen": return "PrtSc"
        case "CapsLock": return "Caps"
        default: return code
        }
    }
}
