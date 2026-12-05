import Foundation
import Observation

struct GameItem: Codable, Identifiable, Equatable {
    enum Kind: String, Codable { case button, stick }

    var id = UUID()
    var kind: Kind
    var x: Double
    var y: Double
    var size: Double
    var keys: [String]
    var label: String = ""
    var toggle = false
    var look = false
    var sprint: String? = nil
    var floating = true
    var analog: String? = nil

    static let wasd = ["KeyW", "KeyA", "KeyS", "KeyD"]
    static let arrows = ["ArrowUp", "ArrowLeft", "ArrowDown", "ArrowRight"]
    static let dpad = ["pad:up", "pad:left", "pad:down", "pad:right"]

    static let padButtons = ["a", "b", "x", "y", "lb", "rb", "lt", "rt", "back", "start", "guide", "ls", "rs", "up", "down", "left", "right"]

    private static let padNames = [
        "a": "A", "b": "B", "x": "X", "y": "Y", "lb": "LB", "rb": "RB", "lt": "LT", "rt": "RT",
        "back": "Back", "start": "Start", "guide": "Xbox", "ls": "LS", "rs": "RS",
        "up": "D↑", "down": "D↓", "left": "D←", "right": "D→",
    ]

    static func padButton(_ k: String) -> String? {
        guard k.hasPrefix("pad:") else { return nil }
        let b = String(k.dropFirst(4))
        return padButtons.contains(b) ? b : nil
    }

    var usesPad: Bool {
        analog != nil || keys.contains { GameItem.padButton($0) != nil } || sprint.flatMap(GameItem.padButton) != nil
    }

    var sprintKeys: [String] { analog != nil ? ["pad:ls", "pad:rs"] : ["ShiftLeft", "ControlLeft", "AltLeft", "Space"] }

    var stickKind: String {
        get {
            if let analog { return analog }
            if keys == GameItem.dpad { return "dpad" }
            return keys == GameItem.arrows ? "arrows" : "wasd"
        }
        set {
            switch newValue {
            case "left", "right": analog = newValue; keys = GameItem.wasd
            case "dpad": analog = nil; keys = GameItem.dpad
            case "arrows": analog = nil; keys = GameItem.arrows
            default: analog = nil; keys = GameItem.wasd
            }
            if let s = sprint, !sprintKeys.contains(s) { sprint = nil }
        }
    }

    func title(os: OsKind) -> String {
        if !label.isEmpty { return label }
        if kind == .stick {
            switch stickKind {
            case "left": return L.t("game_pad_left_stick")
            case "right": return L.t("game_pad_right_stick")
            case "dpad": return L.t("game_pad_dpad")
            case "arrows": return "↑←↓→"
            default: return "WASD"
            }
        }
        return keys.map { GameItem.keyLabel($0, os: os) }.joined(separator: "+")
    }

    static func keyLabel(_ k: String, os: OsKind) -> String {
        if let b = padButton(k) { return padNames[b] ?? b }
        switch k {
        case "mouse:left": return L.t("game_mouse_left")
        case "mouse:right": return L.t("game_mouse_right")
        case "mouse:middle": return L.t("game_mouse_middle")
        case "mouse:back": return "M4"
        case "mouse:forward": return "M5"
        case "wheel:up": return L.t("game_wheel_up")
        case "wheel:down": return L.t("game_wheel_down")
        default: return KeyMap.label(k, os: os)
        }
    }
}

struct GameLayout: Codable, Identifiable, Equatable {
    var id = UUID()
    var name: String
    var opacity: Double = 0.65
    var lookSpeed: Double = 1.0
    var haptics = true
    var items: [GameItem] = []

    var usesPad: Bool { items.contains { $0.usesPad } }
}

struct GamePref: Codable, Equatable {
    var enabled = false
    var layout: UUID?
}

@Observable
final class GameStore {
    private(set) var layouts: [GameLayout] = []
    private(set) var prefs: [String: GamePref] = [:]
    var tipsShown = false

    private struct File: Codable {
        var layouts: [GameLayout]
        var prefs: [String: GamePref]
        var tipsShown: Bool?
    }

    private let file = "game.json"

    init() {
        if let f = SharedStore.read(file, as: File.self) {
            layouts = f.layouts
            prefs = f.prefs
            tipsShown = f.tipsShown ?? false
        }
    }

    private func save() { SharedStore.write(file, File(layouts: layouts, prefs: prefs, tipsShown: tipsShown)) }

    func markTipsShown() { tipsShown = true; save() }

    func pref(_ code: String) -> GamePref { prefs[code] ?? GamePref() }

    func active(_ code: String) -> GameLayout? {
        let p = pref(code)
        guard p.enabled else { return nil }
        return layouts.first { $0.id == p.layout } ?? layouts.first
    }

    func setEnabled(_ code: String, _ on: Bool) {
        var p = pref(code)
        p.enabled = on
        if on, p.layout == nil || !layouts.contains(where: { $0.id == p.layout }) {
            if layouts.isEmpty { layouts.append(GameTemplates.shooter()) }
            p.layout = layouts.first?.id
        }
        prefs[code] = p
        save()
    }

    func select(_ code: String, _ id: UUID) {
        var p = pref(code)
        p.layout = id
        prefs[code] = p
        save()
    }

    @discardableResult
    func add(_ l: GameLayout) -> GameLayout {
        layouts.append(l)
        save()
        return l
    }

    func update(_ l: GameLayout) {
        guard let i = layouts.firstIndex(where: { $0.id == l.id }) else { return }
        layouts[i] = l
        save()
    }

    func duplicate(_ l: GameLayout) -> GameLayout {
        var c = l
        c.id = UUID()
        c.name = L.t("game_copy_name", l.name)
        c.items = l.items.map { var i = $0; i.id = UUID(); return i }
        return add(c)
    }

    func delete(_ id: UUID) {
        layouts.removeAll { $0.id == id }
        save()
    }
}

enum GameTemplates {
    static func button(_ x: Double, _ y: Double, _ size: Double, _ keys: [String], label: String = "", toggle: Bool = false, look: Bool = false) -> GameItem {
        GameItem(kind: .button, x: x, y: y, size: size, keys: keys, label: label, toggle: toggle, look: look)
    }

    static func stick(_ x: Double, _ y: Double, _ keys: [String], sprint: String? = nil) -> GameItem {
        GameItem(kind: .stick, x: x, y: y, size: 150, keys: keys, sprint: sprint, floating: true)
    }

    static func shooter() -> GameLayout {
        let zh = L.zh
        return GameLayout(name: L.t("game_tpl_shooter"), items: [
            stick(0.15, 0.70, GameItem.wasd, sprint: "ShiftLeft"),
            button(0.86, 0.66, 86, ["mouse:left"], label: zh ? "开火" : "Fire", look: true),
            button(0.93, 0.27, 60, ["mouse:right"], label: zh ? "开镜" : "Aim"),
            button(0.93, 0.86, 62, ["Space"], label: zh ? "跳" : "Jump"),
            button(0.79, 0.88, 54, ["KeyC"], label: zh ? "蹲" : "Crouch"),
            button(0.74, 0.70, 50, ["KeyR"], label: zh ? "换弹" : "Reload"),
            button(0.70, 0.88, 46, ["KeyE"]),
            button(0.64, 0.75, 46, ["KeyQ"]),
            button(0.70, 0.12, 44, ["Digit1"]),
            button(0.77, 0.12, 44, ["Digit2"]),
            button(0.84, 0.12, 44, ["Digit3"]),
            button(0.06, 0.13, 44, ["Tab"]),
            button(0.13, 0.13, 44, ["Escape"]),
        ])
    }

    static func skills() -> GameLayout {
        GameLayout(name: L.t("game_tpl_skills"), items: [
            button(0.62, 0.86, 58, ["KeyQ"]),
            button(0.71, 0.86, 58, ["KeyW"]),
            button(0.80, 0.86, 58, ["KeyE"]),
            button(0.90, 0.80, 70, ["KeyR"]),
            button(0.92, 0.58, 50, ["KeyD"]),
            button(0.84, 0.64, 50, ["KeyF"]),
            button(0.06, 0.40, 42, ["Digit1"]),
            button(0.06, 0.52, 42, ["Digit2"]),
            button(0.06, 0.64, 42, ["Digit3"]),
            button(0.06, 0.76, 42, ["Digit4"]),
            button(0.06, 0.13, 44, ["KeyB"]),
            button(0.52, 0.88, 50, ["Space"]),
        ])
    }

    static func arrows() -> GameLayout {
        GameLayout(name: L.t("game_tpl_arrows"), items: [
            stick(0.16, 0.68, GameItem.arrows),
            button(0.72, 0.80, 64, ["KeyZ"]),
            button(0.82, 0.68, 64, ["KeyX"]),
            button(0.92, 0.56, 64, ["KeyC"]),
            button(0.84, 0.90, 56, ["Space"]),
            button(0.94, 0.86, 50, ["Enter"]),
            button(0.06, 0.13, 44, ["Escape"]),
        ])
    }

    static func gamepad() -> GameLayout {
        func pad(_ x: Double, _ y: Double, _ size: Double, _ b: String) -> GameItem { button(x, y, size, ["pad:" + b]) }
        func analog(_ x: Double, _ y: Double, _ size: Double, _ side: String) -> GameItem {
            GameItem(kind: .stick, x: x, y: y, size: size, keys: GameItem.wasd, floating: true, analog: side)
        }
        return GameLayout(name: L.t("game_tpl_gamepad"), items: [
            analog(0.12, 0.58, 140, "left"),
            GameItem(kind: .stick, x: 0.30, y: 0.80, size: 110, keys: GameItem.dpad, floating: false),
            analog(0.64, 0.80, 110, "right"),
            pad(0.875, 0.76, 54, "a"),
            pad(0.949, 0.60, 54, "b"),
            pad(0.801, 0.60, 54, "x"),
            pad(0.875, 0.44, 54, "y"),
            pad(0.06, 0.11, 50, "lt"),
            pad(0.15, 0.11, 50, "lb"),
            pad(0.82, 0.11, 50, "rb"),
            pad(0.91, 0.11, 50, "rt"),
            pad(0.42, 0.11, 40, "back"),
            pad(0.50, 0.11, 40, "guide"),
            pad(0.58, 0.11, 40, "start"),
            pad(0.27, 0.45, 42, "ls"),
            pad(0.52, 0.66, 42, "rs"),
        ])
    }

    static func blank() -> GameLayout { GameLayout(name: L.t("game_tpl_blank")) }
}
