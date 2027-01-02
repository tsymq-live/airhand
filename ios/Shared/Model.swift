import Foundation

enum Codec: Int, CaseIterable, Codable, Identifiable {
    case h264 = 0, h265 = 1, av1 = 2, riv = 4

    var id: Int { rawValue }
    var wire: String {
        switch self {
        case .h264: return "h264"
        case .h265: return "h265"
        case .av1: return "av1"
        case .riv: return "riv"
        }
    }
    var label: String { self == .h265 ? "H.265 / HEVC" : short }
    var short: String {
        switch self {
        case .h264: return "H.264"
        case .h265: return "HEVC"
        case .av1: return "AV1"
        case .riv: return "RIV"
        }
    }
    var rivBit: UInt8 {
        switch self {
        case .av1: return 4
        case .h265: return 8
        case .h264: return 16
        case .riv: return 0
        }
    }

    static func fromWire(_ s: String?) -> Codec? {
        guard let s else { return nil }
        return allCases.first { $0.wire.caseInsensitiveCompare(s) == .orderedSame }
    }

    static let priority: [Codec] = [.riv, .av1, .h265, .h264]
}

struct Quality: Equatable, Codable {
    var fps: Int
    var kbps: Int
    var maxShort: Int
    var resolutionOverride: Int? = nil
    var adaptive = true
    var codec: Codec = .h264
    var rivVideoMask: UInt8 = 0

    enum CodingKeys: String, CodingKey {
        case fps
        case kbps = "bitrateKbps"
        case maxShort
        case resolutionOverride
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
        resolutionOverride = try? c.decode(Int.self, forKey: .resolutionOverride)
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
        try c.encodeIfPresent(resolutionOverride, forKey: .resolutionOverride)
        try c.encode(adaptive, forKey: .adaptive)
        try c.encode(codec.wire, forKey: .codec)
    }

    var json: JSON {
        var result: JSON = ["fps": fps, "bitrateKbps": kbps, "maxShort": maxShort, "adaptive": adaptive, "codec": codec.wire]
        if codec == .riv { result["rivVideoMask"] = Int(rivVideoMask) }
        return result
    }

    static func parse(_ o: JSON?) -> Quality? {
        guard let o,
              let fps = o.int("fps"), (1...120).contains(fps),
              let kbps = o.int("bitrateKbps"), (100...100_000).contains(kbps),
              let maxShort = o.int("maxShort"), maxShort >= 0
        else { return nil }
        let adaptive = o.optBool("adaptive") ?? true
        let codec = Codec.fromWire(o.str("codec")) ?? .h264
        var q = Quality(fps: fps, kbps: kbps, maxShort: maxShort, adaptive: adaptive, codec: codec)
        if let n = o.int("resolution"), (-1...0).contains(n) || (64...65535).contains(n) { q.resolutionOverride = n }
        return q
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
        "kicked", "codeChanged", "guestRelayDisabled", "sessionLimitReached", "hostKeyChanged", "pairingRequired", "pairingFailed", "pairingUnavailable", "peerIncompatible",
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
        if s.contains("android") { return .android }
        if s.hasPrefix("ios") || s.hasPrefix("ipados") || s.contains("iphone") || s.contains("ipad")
            || s.range(of: #"\bios\b|\bios\d"#, options: .regularExpression) != nil {
            return .ios
        }
        if s.contains("windows") { return .windows }
        if s.contains("mac") || s.contains("os x") || s.contains("darwin") { return .mac }
        return s.trimmingCharacters(in: .whitespaces).isEmpty ? .unknown : .linux
    }

    var isPhone: Bool { self == .android || self == .ios }

    var symbol: String {
        switch self {
        case .windows: return "pc"
        case .mac: return "laptopcomputer"
        case .linux: return "desktopcomputer"
        case .android: return "iphone"
        case .ios: return "iphone"
        case .unknown: return "display"
        }
    }
}

enum DeviceForm: String, Equatable, CaseIterable {
    case desktop, laptop, phone, tablet, tv, server

    var symbol: String {
        switch self {
        case .desktop: return "desktopcomputer"
        case .laptop: return "laptopcomputer"
        case .phone: return "iphone"
        case .tablet: return "ipad"
        case .tv: return "tv"
        case .server: return "server.rack"
        }
    }
}

enum OsBrand: String, Equatable, CaseIterable {
    case windows, apple, android, ubuntu, linux, harmony, none
}

struct DeviceIconSpec: Equatable {
    let form: DeviceForm
    let brand: OsBrand

    private static let osAndroid = try! NSRegularExpression(pattern: #"android"#)
    private static let osHarmony = try! NSRegularExpression(pattern: #"harmonyos|openharmony|鸿蒙"#)
    private static let osIos = try! NSRegularExpression(pattern: #"ipados|iphone|ipad|\bios\b|\bios\d"#)
    private static let osWindows = try! NSRegularExpression(pattern: #"windows|\bwin(?:10|11|7|8|xp|nt|32|64)\b"#)
    private static let osMacos = try! NSRegularExpression(pattern: #"macos|mac\s*os|\bos\s*x\b|darwin"#)
    private static let osUbuntu = try! NSRegularExpression(pattern: #"ubuntu"#)
    private static let osLinux = try! NSRegularExpression(
        pattern: #"linux|debian|fedora|arch|centos|rhel|red\s*hat|rocky|alma|alpine|opensuse|suse|manjaro|mint|kali|pop!?_?os|gentoo|nixos|deepin|uos|kylin|elementary|zorin|raspbian|armbian|openwrt|freebsd|unix"#
    )

    private static let hintAndroid = try! NSRegularExpression(
        pattern: #"\bandroid\b|\bpixel\b|\bredmi\b|\bxiaomi\b|\bhuawei\b|\boppo\b|\bvivo\b|\boneplus\b|\brealme\b|\bhonor\b|\bmeizu\b|\biqoo\b|galaxy\s*(?:s|a|z|note|fold|flip|tab)|小米|红米|华为|荣耀|魅族|一加"#
    )
    private static let hintHarmony = try! NSRegularExpression(pattern: #"harmonyos|openharmony|鸿蒙"#)
    private static let hintApple = try! NSRegularExpression(pattern: #"iphone|ipad|ipados|\bios\b|macbook|\bimac\b|\bmac\s*(?:mini|studio|pro)\b|\bmacos\b"#)
    private static let hintWindows = try! NSRegularExpression(pattern: #"\bwindows\b|\bwin(?:10|11)\b|\bsurface\b"#)
    private static let hintUbuntu = try! NSRegularExpression(pattern: #"\bubuntu\b"#)
    private static let hintLinux = try! NSRegularExpression(pattern: #"\blinux\b|\bdebian\b|\bfedora\b|\barchlinux\b|\bcentos\b|\bmanjaro\b|\bnixos\b|\bpve\b|\bproxmox\b|\braspberry\b"#)

    private static let tvHint = try! NSRegularExpression(
        pattern: #"\btv\b|television|google\s*tv|apple\s*tv|smart\s*tv|fire\s*tv|chromecast|shield|mi\s*box|智慧屏|电视|机顶盒|盒子"#
    )
    private static let tabletHint = try! NSRegularExpression(pattern: #"ipad|ipados|\btablet\b|matepad|galaxy\s*tab|mi\s*pad|\bpad\b|\btab\b|平板"#)
    private static let serverOs = try! NSRegularExpression(pattern: #"server|\bnas\b|truenas|unraid|synology|proxmox|esxi|openwrt|fnos"#)
    private static let serverHint = try! NSRegularExpression(pattern: #"\bnas\b|\bserver\b|\bsrv\b|\brack\b|\bpve\b|proxmox|synology|truenas|unraid|qnap|群晖|威联通|飞牛|节点|服务器"#)
    private static let laptopHint = try! NSRegularExpression(
        pattern: #"macbook|laptop|notebook|thinkpad|ideapad|thinkbook|zenbook|vivobook|zephyrus|matebook|magicbook|redmibook|xiaomibook|surface\s*(?:laptop|book)|xps\s*1[34567]|elitebook|probook|spectre|envy|latitude|\bgram\b|ultrabook|笔记本|轻薄本|游戏本"#
    )
    private static let phoneHint = try! NSRegularExpression(pattern: #"iphone|\bphone\b|\bandroid\b|\bpixel\b|手机"#)
    private static let androidTabletOs = try! NSRegularExpression(pattern: #"tablet|\bpad\b"#)
    private static let ipadOs = try! NSRegularExpression(pattern: #"ipados|ipad"#)
    private static let iosOrIphoneOs = try! NSRegularExpression(pattern: #"\bios\b|\bios\d|iphone"#)

    private static func matches(_ re: NSRegularExpression, _ text: String) -> Bool {
        re.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) != nil
    }

    static func resolve(os: String?, hostname: String? = nil, name: String? = nil, fallbackPlatform: OsKind = .unknown) -> DeviceIconSpec {
        let osLower = (os ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let hintText = "\(hostname ?? "") \(name ?? "")".lowercased()

        var osIsDesktop = false
        var brand: OsBrand
        if matches(osAndroid, osLower) {
            brand = .android
        } else if matches(osHarmony, osLower) {
            brand = .harmony
        } else if matches(osIos, osLower) {
            brand = .apple
        } else if matches(osWindows, osLower) {
            osIsDesktop = true
            brand = .windows
        } else if matches(osMacos, osLower) {
            osIsDesktop = true
            brand = .apple
        } else if matches(osUbuntu, osLower) {
            osIsDesktop = true
            brand = .ubuntu
        } else if matches(osLinux, osLower) {
            osIsDesktop = true
            brand = .linux
        } else if matches(hintAndroid, hintText) {
            brand = .android
        } else if matches(hintHarmony, hintText) {
            brand = .harmony
        } else if matches(hintApple, hintText) {
            brand = .apple
        } else if matches(hintWindows, hintText) {
            brand = .windows
        } else if matches(hintUbuntu, hintText) {
            brand = .ubuntu
        } else if matches(hintLinux, hintText) {
            brand = .linux
        } else {
            switch fallbackPlatform {
            case .windows: brand = .windows
            case .mac, .ios: brand = .apple
            case .android: brand = .android
            case .linux: brand = .linux
            case .unknown: brand = .none
            }
        }

        let form: DeviceForm
        if matches(ipadOs, osLower) {
            form = .tablet
        } else if matches(osAndroid, osLower) {
            if matches(tvHint, osLower) || matches(tvHint, hintText) {
                form = .tv
            } else if matches(androidTabletOs, osLower) || matches(tabletHint, hintText) {
                form = .tablet
            } else {
                form = .phone
            }
        } else if matches(iosOrIphoneOs, osLower) {
            form = hintText.contains("ipad") ? .tablet : .phone
        } else if matches(osHarmony, osLower) {
            if matches(tabletHint, osLower) || matches(tabletHint, hintText) {
                form = .tablet
            } else if matches(tvHint, osLower) || matches(tvHint, hintText) {
                form = .tv
            } else {
                form = .phone
            }
        } else if matches(serverOs, osLower) || matches(serverHint, hintText) {
            form = .server
        } else if matches(laptopHint, hintText) {
            form = .laptop
        } else if !osIsDesktop {
            if matches(tvHint, hintText) {
                form = .tv
            } else if matches(tabletHint, hintText) {
                form = .tablet
            } else if matches(phoneHint, hintText) {
                form = .phone
            } else if fallbackPlatform == .android || fallbackPlatform == .ios {
                form = .phone
            } else {
                form = .desktop
            }
        } else {
            form = .desktop
        }

        return DeviceIconSpec(form: form, brand: brand)
    }
}

enum PrivacyState: String, CaseIterable {
    case unavailable
    case notAllowed
    case off
    case starting
    case on
    case failed
    case screenOnly

    static func fromWire(_ s: String?) -> PrivacyState { s.flatMap(PrivacyState.init(rawValue:)) ?? .unavailable }

    var protected: Bool { self == .on || self == .screenOnly }
    var active: Bool { protected || self == .starting }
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

    var scale: Int = 0
    var position: Int = 0

    var json: JSON {
        var value: JSON = ["on": on, "width": width, "height": height]
        if on && position > 0 { value["position"] = position }
        if on && scale > 0 { value["scale"] = scale }
        return value
    }
}

enum PhoneScreenMode: String, Codable, CaseIterable, Equatable {
    case off
    case landscape
    case portrait

    var enabled: Bool { self != .off }
    var landscape: Bool { self == .landscape }

    static func fromWire(_ raw: Any?) -> PhoneScreenMode? {
        if let s = raw as? String {
            switch s.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "off": return .off
            case "landscape": return .landscape
            case "portrait": return .portrait
            default: return nil
            }
        }
        if let b = raw as? Bool {
            return b ? .landscape : .off
        }
        return nil
    }
}

struct ScreenResolution: Equatable {
    var width: Int
    var height: Int
}

enum VirtualDisplayRes {
    static func needsPortraitPrivacy(width: Int, height: Int, overrideOn: Bool?, state: PrivacyState?) -> Bool {
        width > 0 && height > width && overrideOn != false && (state.map { $0.usable && !$0.active } ?? true)
    }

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

    static func orient(width: Int, height: Int, landscape: Bool) -> ScreenResolution {
        let longSide = max(width, height)
        let shortSide = min(width, height)
        return landscape
            ? ScreenResolution(width: longSide, height: shortSide)
            : ScreenResolution(width: shortSide, height: longSide)
    }

    static func fitScreen(width: Int, height: Int) -> ScreenResolution? {
        guard width > 0, height > 0 else { return nil }
        var w = Double(width)
        var h = Double(height)
        if w < Double(minWidth) || h < Double(minHeight) {
            let up = max(Double(minWidth) / w, Double(minHeight) / h)
            w *= up
            h *= up
        }
        if w > Double(maxWidth) || h > Double(maxHeight) {
            let down = min(Double(maxWidth) / w, Double(maxHeight) / h)
            w *= down
            h *= down
        }
        guard let s = sanitize(width: Int(w.rounded()), height: Int(h.rounded())) else { return nil }
        return ScreenResolution(width: s.width, height: s.height)
    }
}

struct PortraitAutoEffect: Equatable {
    var virtualDisplayOn: Bool? = nil
    var privacyOn: Bool? = nil
}

struct PortraitAutoState: Equatable {
    var inPortrait: Bool = false
    var active: Bool = false
    var restoreVirtualActive: Bool = false
    var restorePrivacyActive: Bool = false
    var ownsVirtualEnable: Bool = false
    var ownsVirtualResolution: Bool = false
    var ownsPrivacyEnable: Bool = false
    var pendingVirtualSync: Bool = false
    var pendingPrivacySync: Bool = false

    func effectiveMatchMode(base: PhoneScreenMode) -> PhoneScreenMode {
        (active && ownsVirtualResolution) ? .portrait : base
    }

    func wantsVirtualOnConnect(baseVirtualWanted: Bool) -> Bool {
        baseVirtualWanted || (active && (ownsVirtualEnable || restoreVirtualActive))
    }

    func wantsPrivacyOnConnect(basePrivacyWanted: Bool) -> Bool {
        basePrivacyWanted || (active && (ownsPrivacyEnable || restorePrivacyActive))
    }

    func onOrientationChanged(
        portrait: Bool,
        eligible: Bool,
        currentVirtualActive: Bool,
        currentPrivacyActive: Bool,
        baseMatchMode: PhoneScreenMode,
        virtualState: VirtualDisplayState?,
        privacyState: PrivacyState?
    ) -> (PortraitAutoState, PortraitAutoEffect) {
        guard eligible else {
            return (PortraitAutoState(inPortrait: portrait), PortraitAutoEffect())
        }
        if portrait {
            if inPortrait { return (self, PortraitAutoEffect()) }
            if virtualState == .unavailable {
                return (PortraitAutoState(inPortrait: true), PortraitAutoEffect())
            }
            let ownsVd = !currentVirtualActive
            let ownsRes = !currentVirtualActive || baseMatchMode != .portrait
            let privacyBlocked = privacyState != nil && privacyState?.usable == false
            let ownsPriv = !currentPrivacyActive && !privacyBlocked
            let needVdCmd = ownsVd || ownsRes
            let vdOn: Bool?
            let pendingVd: Bool
            if needVdCmd {
                if virtualState != nil {
                    vdOn = true
                    pendingVd = false
                } else {
                    vdOn = nil
                    pendingVd = true
                }
            } else {
                vdOn = nil
                pendingVd = false
            }
            let privOn: Bool?
            let pendingPriv: Bool
            if ownsPriv {
                if virtualState != nil && privacyState != nil {
                    privOn = true
                    pendingPriv = false
                } else {
                    privOn = nil
                    pendingPriv = true
                }
            } else {
                privOn = nil
                pendingPriv = false
            }
            let next = PortraitAutoState(
                inPortrait: true,
                active: ownsVd || ownsRes || ownsPriv,
                restoreVirtualActive: currentVirtualActive,
                restorePrivacyActive: currentPrivacyActive,
                ownsVirtualEnable: ownsVd,
                ownsVirtualResolution: ownsRes,
                ownsPrivacyEnable: ownsPriv,
                pendingVirtualSync: pendingVd,
                pendingPrivacySync: pendingPriv
            )
            return (next, PortraitAutoEffect(virtualDisplayOn: vdOn, privacyOn: privOn))
        } else {
            guard active else {
                return (PortraitAutoState(inPortrait: false), PortraitAutoEffect())
            }
            // Rotation never releases a privacy lease.
            let privacyStaysOn = currentPrivacyActive
            let vdOn: Bool?
            if ownsVirtualEnable && !privacyStaysOn {
                vdOn = currentVirtualActive ? false : nil
            } else if ownsVirtualResolution {
                vdOn = currentVirtualActive ? true : nil
            } else {
                vdOn = nil
            }
            return (
                PortraitAutoState(inPortrait: false),
                PortraitAutoEffect(virtualDisplayOn: vdOn)
            )
        }
    }

    func onConnectPrepared(sentVirtual: Bool, sentPrivacy: Bool) -> PortraitAutoState {
        guard active else { return self }
        var next = self
        if sentVirtual { next.pendingVirtualSync = false }
        if sentPrivacy { next.pendingPrivacySync = false }
        return next
    }

    func onHostStatus(
        eligible: Bool,
        virtualState: VirtualDisplayState?,
        privacyState: PrivacyState?
    ) -> (PortraitAutoState, PortraitAutoEffect) {
        guard active, eligible else { return (self, PortraitAutoEffect()) }
        if virtualState == .unavailable {
            return (PortraitAutoState(inPortrait: inPortrait), PortraitAutoEffect())
        }
        var next = self
        if virtualState == .failed {
            next.pendingVirtualSync = false
            next.pendingPrivacySync = false
        }
        if privacyState == .failed || (privacyState == .off && !next.pendingPrivacySync) {
            next.ownsPrivacyEnable = false
            next.restorePrivacyActive = false
            next.pendingPrivacySync = false
        }
        if let privacyState, !privacyState.usable {
            next.ownsPrivacyEnable = false
            next.pendingPrivacySync = false
        }
        var vdOn: Bool? = nil
        var privOn: Bool? = nil
        if next.pendingVirtualSync, let virtualState, virtualState.usable {
            next.pendingVirtualSync = false
            if next.ownsVirtualEnable || next.ownsVirtualResolution {
                vdOn = true
            }
        }
        if next.pendingPrivacySync, let virtualState, virtualState.usable, let privacyState {
            next.pendingPrivacySync = false
            if next.ownsPrivacyEnable && privacyState.usable {
                if !privacyState.active { privOn = true }
            } else {
                next.ownsPrivacyEnable = false
            }
        }
        next.active = next.ownsVirtualEnable || next.ownsVirtualResolution || next.ownsPrivacyEnable
        return (next, PortraitAutoEffect(virtualDisplayOn: vdOn, privacyOn: privOn))
    }

    func onIneligible() -> PortraitAutoState {
        PortraitAutoState(inPortrait: inPortrait)
    }

    func onCloudPrefsRefreshed(
        baseVirtualActive: Bool,
        basePrivacyActive: Bool,
        baseMatchMode: PhoneScreenMode
    ) -> PortraitAutoState {
        guard active else { return self }
        let ownsVd = !baseVirtualActive
        let ownsRes = !baseVirtualActive || baseMatchMode != .portrait
        let ownsPriv = !basePrivacyActive
        var next = self
        next.active = ownsVd || ownsRes || ownsPriv
        next.restoreVirtualActive = baseVirtualActive
        next.restorePrivacyActive = basePrivacyActive
        next.ownsVirtualEnable = ownsVd
        next.ownsVirtualResolution = ownsRes
        next.ownsPrivacyEnable = ownsPriv
        next.pendingVirtualSync = pendingVirtualSync && (ownsVd || ownsRes)
        next.pendingPrivacySync = pendingPrivacySync && ownsPriv
        return next
    }

    func onManualPrivacy(on: Bool) -> PortraitAutoState {
        guard active else { return self }
        let nextOwnsVd = on ? false : ownsVirtualEnable
        let nextActive = nextOwnsVd || ownsVirtualResolution
        var next = self
        next.active = nextActive
        next.restorePrivacyActive = on
        next.ownsVirtualEnable = nextOwnsVd
        next.ownsPrivacyEnable = false
        next.pendingPrivacySync = false
        return next
    }

    func onManualVirtualDisplay(on: Bool, hasExplicitSize: Bool) -> PortraitAutoState {
        guard active else { return self }
        if !on { return PortraitAutoState(inPortrait: inPortrait) }
        let nextOwnsRes = hasExplicitSize ? false : ownsVirtualResolution
        var next = self
        next.active = nextOwnsRes || ownsPrivacyEnable
        next.ownsVirtualEnable = false
        next.ownsVirtualResolution = nextOwnsRes
        next.pendingVirtualSync = false
        return next
    }

    func onManualVirtualResolution() -> PortraitAutoState {
        guard active else { return self }
        var next = self
        next.active = ownsPrivacyEnable
        next.ownsVirtualEnable = false
        next.ownsVirtualResolution = false
        next.pendingVirtualSync = false
        return next
    }

    func onManualMatchScreenMode(activate: Bool) -> PortraitAutoState {
        guard active else { return self }
        let nextOwnsVd = activate ? false : ownsVirtualEnable
        var next = self
        next.active = nextOwnsVd || ownsPrivacyEnable
        next.ownsVirtualEnable = nextOwnsVd
        next.ownsVirtualResolution = false
        next.pendingVirtualSync = false
        return next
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
