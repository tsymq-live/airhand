import Foundation

enum Codec: Int, CaseIterable, Codable, Identifiable {
    case h264 = 0, h265 = 1, av1 = 2

    var id: Int { rawValue }
    var wire: String { ["h264", "h265", "av1"][rawValue] }
    var label: String { ["H.264", "H.265 / HEVC", "AV1"][rawValue] }
    var short: String { ["H.264", "HEVC", "AV1"][rawValue] }

    static func fromWire(_ s: String?) -> Codec? {
        guard let s else { return nil }
        return allCases.first { $0.wire.caseInsensitiveCompare(s) == .orderedSame }
    }

    static let priority: [Codec] = [.av1, .h265, .h264]
}

struct Quality: Equatable, Codable {
    var fps: Int
    var kbps: Int
    var maxShort: Int
    var adaptive = true
    var codec: Codec = .h264

    enum CodingKeys: String, CodingKey {
        case fps
        case kbps = "bitrateKbps"
        case maxShort
        case adaptive
        case codec
    }

    init(fps: Int, kbps: Int, maxShort: Int, adaptive: Bool = true, codec: Codec = .h264) {
        self.fps = fps
        self.kbps = kbps
        self.maxShort = maxShort
        self.adaptive = adaptive
        self.codec = codec
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        fps = try c.decode(Int.self, forKey: .fps)
        kbps = try c.decode(Int.self, forKey: .kbps)
        maxShort = try c.decode(Int.self, forKey: .maxShort)
        adaptive = (try? c.decode(Bool.self, forKey: .adaptive)) ?? true
        if let s = try? c.decode(String.self, forKey: .codec), let parsed = Codec.fromWire(s) {
            codec = parsed
        } else if let n = try? c.decode(Int.self, forKey: .codec), let parsed = Codec(rawValue: n) {
            codec = parsed
        } else {
            codec = .h264
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(fps, forKey: .fps)
        try c.encode(kbps, forKey: .kbps)
        try c.encode(maxShort, forKey: .maxShort)
        try c.encode(adaptive, forKey: .adaptive)
        try c.encode(codec.wire, forKey: .codec)
    }

    var json: JSON {
        ["fps": fps, "bitrateKbps": kbps, "maxShort": maxShort, "adaptive": adaptive, "codec": codec.wire]
    }

    static func parse(_ o: JSON?) -> Quality? {
        guard let o,
              let fps = o.int("fps"), (1...120).contains(fps),
              let kbps = o.int("bitrateKbps"), (100...100_000).contains(kbps),
              let maxShort = o.int("maxShort"), maxShort >= 0
        else { return nil }
        let adaptive = o.optBool("adaptive") ?? true
        let codec = Codec.fromWire(o.str("codec")) ?? .h264
        return Quality(fps: fps, kbps: kbps, maxShort: maxShort, adaptive: adaptive, codec: codec)
    }
}

enum Preset: String, CaseIterable, Identifiable {
    case saver, balanced, smooth, hd, native

    var id: String { rawValue }
    var fps: Int { [24, 30, 60, 60, 60][index] }
    var kbps: Int { [1200, 4000, 8000, 16000, 30000][index] }
    var maxShort: Int { [720, 1080, 1080, 1440, 0][index] }
    private var index: Int { Preset.allCases.firstIndex(of: self)! }

    func quality(_ codec: Codec) -> Quality { Quality(fps: fps, kbps: kbps, maxShort: maxShort, adaptive: true, codec: codec) }

    static let `default` = Preset.balanced
    static func of(_ id: String?) -> Preset { Preset(rawValue: id ?? "") ?? .default }
    static func match(_ q: Quality) -> Preset? { allCases.first { $0.fps == q.fps && $0.kbps == q.kbps && $0.maxShort == q.maxShort } }
}

struct Problem: Equatable, Error {
    var kind: String
    var detail: String? = nil
    var server: Int? = nil
    var client: Int? = nil
    var peer: Int? = nil
    var ours: Int? = nil

    var isFinal: Bool { Problem.final.contains(kind) }

    var needsPairing: Bool {
        ["pairingRequired", "pairingFailed", "pairingUnavailable", "hostKeyChanged"].contains(kind)
    }

    static let final: Set<String> = [
        "kicked", "codeChanged", "guestRelayDisabled", "hostKeyChanged", "pairingRequired", "pairingFailed", "pairingUnavailable", "peerIncompatible",
    ]

    static func parse(_ o: JSON?) -> Problem {
        guard let o else { return Problem(kind: "failed", detail: "?") }
        return Problem(kind: o.str("kind") ?? "failed", detail: o.str("detail"), server: o.int("server"),
                       client: o.int("client"), peer: o.int("peer"), ours: o.int("ours"))
    }
}

enum ServerState: Equatable {
    case connecting, connected, disconnected(Problem)

    static func parse(_ o: JSON?) -> ServerState {
        switch o?.str("state") {
        case "connected": return .connected
        case "disconnected": return .disconnected(Problem.parse(o?.obj("reason")))
        default: return .connecting
        }
    }

    var isConnected: Bool { if case .connected = self { return true } else { return false } }
}

struct DisplayInfo: Equatable, Identifiable {
    var index: Int
    var name: String
    var width: Int
    var height: Int
    var primary: Bool
    var id: Int { index }

    var json: JSON { ["index": index, "name": name, "x": 0, "y": 0, "width": width, "height": height, "primary": primary] }

    static func parse(_ o: JSON) -> DisplayInfo {
        DisplayInfo(index: o.int("index") ?? 0, name: o.str("name") ?? "", width: o.int("width") ?? 0,
                    height: o.int("height") ?? 0, primary: o.bool("primary"))
    }

    static func parseList(_ a: [Any]?) -> [DisplayInfo] { (a ?? []).compactMap { $0 as? JSON }.map(parse) }
}

enum SystemAction: String, CaseIterable {
    case back, home, recents, notifications, quickSettings, screenshot, lockScreen, powerMenu, volumeUp, volumeDown
}

enum OsKind: String {
    case windows, mac, linux, android, ios, unknown = ""

    static func fromWire(_ s: String?) -> OsKind {
        guard let s, !s.isEmpty else { return .unknown }
        return OsKind(rawValue: s) ?? .unknown
    }

    static func of(_ os: String?) -> OsKind {
        let s = (os ?? "").lowercased()
        if s.hasPrefix("android") { return .android }
        if s.hasPrefix("ios") || s.hasPrefix("ipados") || s.contains("iphone") || s.contains("ipad") { return .ios }
        if s.contains("windows") { return .windows }
        if s.contains("mac") || s.contains("os x") { return .mac }
        return s.trimmingCharacters(in: .whitespaces).isEmpty ? .unknown : .linux
    }

    var isPhone: Bool { self == .android || self == .ios }

    var symbol: String {
        switch self {
        case .windows: return "pc"
        case .mac: return "laptopcomputer"
        case .linux: return "desktopcomputer"
        case .android: return "smartphone"
        case .ios: return "iphone"
        case .unknown: return "display"
        }
    }
}

enum PrivacyState: String, CaseIterable {
    case unavailable
    case notAllowed
    case off
    case starting
    case on
    case failed

    static func fromWire(_ s: String?) -> PrivacyState { s.flatMap(PrivacyState.init(rawValue:)) ?? .unavailable }

    var active: Bool { self == .on || self == .starting }
    var usable: Bool { self != .unavailable && self != .notAllowed }
}

enum VirtualDisplayState: String, CaseIterable {
    case unavailable
    case off
    case starting
    case on
    case failed

    static func fromWire(_ s: String?) -> VirtualDisplayState {
        s.flatMap(VirtualDisplayState.init(rawValue:)) ?? .unavailable
    }

    var active: Bool { self == .on || self == .starting }
    var usable: Bool { self != .unavailable }
}

struct VirtualDisplayConfig: Equatable {
    var on: Bool = true
    var width: Int = 0
    var height: Int = 0

    var json: JSON {
        ["on": on, "width": width, "height": height]
    }
}

enum VirtualDisplayRes {
    static let minWidth = 640
    static let maxWidth = 7680
    static let minHeight = 480
    static let maxHeight = 4320

    static let presets: [(width: Int, height: Int)] = [
        (0, 0),
        (1280, 720),
        (1600, 900),
        (1920, 1080),
        (1920, 1200),
        (2560, 1440),
        (2560, 1600),
        (3440, 1440),
        (3840, 2160)
    ]

    static func sanitize(width: Int?, height: Int?) -> (width: Int, height: Int)? {
        guard let width, let height, width > 0, height > 0 else { return nil }
        let w = min(max(width, minWidth), maxWidth) & ~1
        let h = min(max(height, minHeight), maxHeight) & ~1
        return (w, h)
    }

    static func clamp(width: Int, height: Int) -> (width: Int, height: Int) {
        sanitize(width: width, height: height) ?? (0, 0)
    }
}

enum GamepadSupport: String, CaseIterable {
    case unsupported
    case noDriver
    case noPermission
    case ready
    case failed

    static func fromWire(_ s: String?) -> GamepadSupport { s.flatMap(GamepadSupport.init(rawValue:)) ?? .unsupported }

    var usable: Bool { self == .ready || self == .failed }
}

struct HostHello {
    var hostname: String
    var os: String
    var version: String
    var displays: [DisplayInfo]
    var current: Int
    var codecs: [Codec]
    var platform: OsKind
    var touch: Bool
    var actions: [SystemAction]
}

struct EncoderInfo: Equatable {
    var codec: Codec
    var name: String
    var hardware: Bool
    var width: Int
    var height: Int
}

struct Notice: Equatable {
    var kind: String
    var detail: String?
    var screen = false
    var input = false
    var active = false
}

struct Stats: Equatable {
    var fps: Double
    var kbps: Double
    var rttMs: Double?
    var width: Int
    var height: Int
    var direct: Bool
}

enum Code {
    static func parse(_ input: String) -> String? {
        let digits = input.filter { !$0.isWhitespace && $0 != "-" }
        guard digits.count == 6, digits.allSatisfy({ $0.isASCII && $0.isNumber }), digits.first != "0" else { return nil }
        return digits
    }

    static func find(_ text: String?) -> String? {
        guard let text, text.count <= 200 else { return nil }
        let re = try! NSRegularExpression(pattern: #"(?<!\d)([1-9]\d{2})[\s-]?(\d{3})(?!\d)"#)
        let ns = text as NSString
        guard let m = re.firstMatch(in: text, range: NSRange(location: 0, length: ns.length)) else { return nil }
        return ns.substring(with: m.range(at: 1)) + ns.substring(with: m.range(at: 2))
    }

    static func format(_ code: String) -> String {
        code.count == 6 ? "\(code.prefix(3)) \(code.suffix(3))" : code
    }
}
