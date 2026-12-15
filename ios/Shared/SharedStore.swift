import CryptoKit
import Foundation
import Security

enum SharedStore {
    static let group: String = (Bundle.main.object(forInfoDictionaryKey: "AirhandAppGroup") as? String)
        .flatMap { $0.isEmpty ? nil : $0 } ?? "group.app.airhandplus.ios"

    static let dir: URL = {
        let fm = FileManager.default
        let base = fm.containerURL(forSecurityApplicationGroupIdentifier: group)
            ?? fm.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let d = base.appendingPathComponent("AirhandPlus", isDirectory: true)
        try? fm.createDirectory(at: d, withIntermediateDirectories: true)
        var u = d
        var v = URLResourceValues()
        v.isExcludedFromBackup = true
        try? u.setResourceValues(v)
        return d
    }()

    static var hasGroup: Bool { FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group) != nil }

    static func url(_ name: String) -> URL { dir.appendingPathComponent(name) }

    static func read<T: Decodable>(_ name: String, as: T.Type) -> T? {
        guard let d = try? Data(contentsOf: url(name)) else { return nil }
        return try? JSONDecoder().decode(T.self, from: d)
    }

    static func write<T: Encodable>(_ name: String, _ v: T) {
        guard let d = try? JSONEncoder().encode(v) else { return }
        try? d.write(to: url(name), options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    static func readRaw(_ name: String) -> JSON? {
        guard let d = try? Data(contentsOf: url(name)) else { return nil }
        return Json.parse(d)
    }

    static func writeRaw(_ name: String, _ o: Any) {
        try? Json.string(o).data(using: .utf8)?.write(to: url(name), options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    static func remove(_ name: String) { try? FileManager.default.removeItem(at: url(name)) }

    static let settingsFile = "settings.json"
    static let identityFile = "identity.json"
    static let hostCodeFile = "host.json"
    static let pairingFile = "pairing.json"
    static let hostLiveFile = "host-live.json"
    static let hostCommandFile = "host-command.json"
    static let accountSessionFile = "account-session.json"
    static let hostBindingFile = "host-binding.json"
}

struct AppSettings: Codable, Equatable {
    var server: String = BuildDefaults.server
    var fingerprint: String = BuildDefaults.fingerprint
    var trustServer: String? = nil
    var trustFp: String? = nil
    var trustedHosts: [String: String] = [:]
    var deviceName: String = ""
    var preset: String = Preset.default.rawValue
    var codec: String = ""
    var touchMode: String = "auto"
    var audio: Bool = true
    var avSync: Bool = false
    var navKeys: Bool = true
    var localCursor: Bool = true
    var tipsShown: Bool = false
    var updateChannel: String = "stable"
    var checkUpdates: Bool = true
    var terminalFont: Int = 13
    var preferTerminal: Bool = false
    var preferViewOnly: Bool = false
    var floatingBall: Bool = false
    var virtualScrollbar: Bool = true
    var virtualMouseButtons: Bool = true
    var autoRotate: Bool = false
    var matchPhoneScreen: PhoneScreenMode = .off

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let d = AppSettings()
        server = (try? c.decode(String.self, forKey: .server)) ?? d.server
        fingerprint = (try? c.decode(String.self, forKey: .fingerprint)) ?? d.fingerprint
        trustServer = try? c.decode(String.self, forKey: .trustServer)
        trustFp = try? c.decode(String.self, forKey: .trustFp)
        if c.contains(.trustedHosts) {
            var norm: [String: String] = [:]
            if let raw = try? c.decode([String: String].self, forKey: .trustedHosts) {
                for (k, v) in raw {
                    let nk = k.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                    let nv = v.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !nk.isEmpty && !nv.isEmpty { norm[nk] = nv }
                }
            }
            trustedHosts = norm
        } else if let s = trustServer?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty,
                  let f = trustFp?.trimmingCharacters(in: .whitespacesAndNewlines), !f.isEmpty {
            trustedHosts = [s.lowercased(): f]
        } else {
            trustedHosts = [:]
        }
        deviceName = (try? c.decode(String.self, forKey: .deviceName)) ?? d.deviceName
        preset = (try? c.decode(String.self, forKey: .preset)) ?? d.preset
        codec = (try? c.decode(String.self, forKey: .codec)) ?? d.codec
        touchMode = (try? c.decode(String.self, forKey: .touchMode)) ?? d.touchMode
        audio = (try? c.decode(Bool.self, forKey: .audio)) ?? d.audio
        avSync = (try? c.decode(Bool.self, forKey: .avSync)) ?? d.avSync
        navKeys = (try? c.decode(Bool.self, forKey: .navKeys)) ?? d.navKeys
        localCursor = (try? c.decode(Bool.self, forKey: .localCursor)) ?? d.localCursor
        tipsShown = (try? c.decode(Bool.self, forKey: .tipsShown)) ?? d.tipsShown
        updateChannel = (try? c.decode(String.self, forKey: .updateChannel)).flatMap { ["stable", "prerelease"].contains($0) ? $0 : nil } ?? d.updateChannel
        checkUpdates = (try? c.decode(Bool.self, forKey: .checkUpdates)) ?? d.checkUpdates
        terminalFont = (try? c.decode(Int.self, forKey: .terminalFont)).flatMap { (8...28).contains($0) ? $0 : nil } ?? d.terminalFont
        preferTerminal = (try? c.decode(Bool.self, forKey: .preferTerminal)) ?? d.preferTerminal
        preferViewOnly = (try? c.decode(Bool.self, forKey: .preferViewOnly)) ?? d.preferViewOnly
        floatingBall = (try? c.decode(Bool.self, forKey: .floatingBall)) ?? d.floatingBall
        virtualScrollbar = (try? c.decode(Bool.self, forKey: .virtualScrollbar)) ?? d.virtualScrollbar
        virtualMouseButtons = (try? c.decode(Bool.self, forKey: .virtualMouseButtons)) ?? d.virtualMouseButtons
        autoRotate = (try? c.decode(Bool.self, forKey: .autoRotate)) ?? d.autoRotate
        if let mode = try? c.decode(PhoneScreenMode.self, forKey: .matchPhoneScreen) {
            matchPhoneScreen = mode
        } else if let legacy = try? c.decode(Bool.self, forKey: .matchPhoneScreen) {
            matchPhoneScreen = legacy ? .landscape : .off
        } else {
            matchPhoneScreen = d.matchPhoneScreen
        }
    }

    static func load() -> AppSettings { SharedStore.read(SharedStore.settingsFile, as: AppSettings.self) ?? AppSettings() }
    func save() { SharedStore.write(SharedStore.settingsFile, self) }

    var learnedFp: String? {
        let cur = server.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cur.isEmpty else { return nil }
        if let fp = trustedHosts[cur.lowercased()]?.trimmingCharacters(in: .whitespacesAndNewlines), !fp.isEmpty {
            return fp
        }
        if let s = trustServer?.trimmingCharacters(in: .whitespacesAndNewlines),
           s.caseInsensitiveCompare(cur) == .orderedSame,
           let f = trustFp?.trimmingCharacters(in: .whitespacesAndNewlines), !f.isEmpty {
            return f
        }
        return nil
    }

    var trustsJson: [String: String] {
        var out: [String: String] = [:]
        if let s = trustServer?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty,
           let f = trustFp?.trimmingCharacters(in: .whitespacesAndNewlines), !f.isEmpty {
            out[s.lowercased()] = f
        }
        for (k, v) in trustedHosts {
            let nk = k.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let nv = v.trimmingCharacters(in: .whitespacesAndNewlines)
            if !nk.isEmpty && !nv.isEmpty { out[nk] = nv }
        }
        return out
    }

    mutating func learnTrust(server: String, fp: String) {
        let srv = server.trimmingCharacters(in: .whitespacesAndNewlines)
        let f = fp.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !srv.isEmpty, !f.isEmpty else { return }
        trustServer = srv
        trustFp = f
        trustedHosts[srv.lowercased()] = f
    }
}

enum BuildDefaults {
    static var server: String { plist("AirhandServer") }
    static var fingerprint: String { plist("AirhandServerFingerprint") }

    private static func plist(_ k: String) -> String {
        let v = (Bundle.main.object(forInfoDictionaryKey: k) as? String) ?? ""
        return v.hasPrefix("$(") ? "" : v.trimmingCharacters(in: .whitespaces)
    }
}

enum IdentityStore {
    struct File: Codable { var key: String }

    static func load() -> String? { SharedStore.read(SharedStore.identityFile, as: File.self)?.key }

    static func save(_ key: String) {
        guard key.count == 64, load() == nil else { return }
        SharedStore.write(SharedStore.identityFile, File(key: key))
    }

    static func ensure() -> String {
        if let existing = load(), existing.count == 64 { return existing }
        var bytes = [UInt8](repeating: 0, count: 32)
        _ = SecRandomCopyBytes(kSecRandomDefault, 32, &bytes)
        let hex = bytes.map { String(format: "%02x", $0) }.joined()
        save(hex)
        return hex
    }
}

struct AccountUser: Codable, Equatable {
    var id: String
    var username: String
    var displayName: String
    var email: String = ""
    var emailVerified: Bool = false
    var role: String
    var disabled: Bool = false
    var hasPassword: Bool = true

    var label: String { displayName.isEmpty ? username : displayName }

    enum CodingKeys: String, CodingKey {
        case id, username, displayName, email, emailVerified, role, disabled, hasPassword
    }

    init(
        id: String,
        username: String,
        displayName: String,
        email: String = "",
        emailVerified: Bool = false,
        role: String,
        disabled: Bool = false,
        hasPassword: Bool = true
    ) {
        self.id = id
        self.username = username
        self.displayName = displayName
        self.email = email
        self.emailVerified = emailVerified
        self.role = role
        self.disabled = disabled
        self.hasPassword = hasPassword
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        username = try c.decode(String.self, forKey: .username)
        displayName = try c.decodeIfPresent(String.self, forKey: .displayName) ?? ""
        email = try c.decodeIfPresent(String.self, forKey: .email) ?? ""
        emailVerified = try c.decodeIfPresent(Bool.self, forKey: .emailVerified) ?? false
        role = try c.decodeIfPresent(String.self, forKey: .role) ?? "user"
        disabled = try c.decodeIfPresent(Bool.self, forKey: .disabled) ?? false
        hasPassword = try c.decodeIfPresent(Bool.self, forKey: .hasPassword) ?? true
    }
}

struct AccountSession: Codable, Equatable {
    var token: String
    var apiUrl: String?
    var server: String
    var user: AccountUser

    private static let keychainService = "app.airhandplus.account-session"
    private static let keychainAccount = "session"

    static func load() -> AccountSession? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: keychainService,
            kSecAttrAccount as String: keychainAccount,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecSuccess,
           let data = item as? Data,
           let decoded = try? JSONDecoder().decode(AccountSession.self, from: data) {
            SharedStore.remove(SharedStore.accountSessionFile)
            return decoded
        }
        if let legacy = SharedStore.read(SharedStore.accountSessionFile, as: AccountSession.self) {
            if saveKeychain(legacy) {
                SharedStore.remove(SharedStore.accountSessionFile)
            }
            return legacy
        }
        return nil
    }

    @discardableResult
    private static func saveKeychain(_ v: AccountSession) -> Bool {
        guard let data = try? JSONEncoder().encode(v) else { return false }
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: keychainService,
            kSecAttrAccount as String: keychainAccount
        ]
        let attrs: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        ]
        var status = SecItemUpdate(query as CFDictionary, attrs as CFDictionary)
        if status == errSecItemNotFound {
            var addQuery = query
            addQuery[kSecValueData as String] = data
            addQuery[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            status = SecItemAdd(addQuery as CFDictionary, nil)
        }
        return status == errSecSuccess
    }

    func save() {
        if Self.saveKeychain(self) {
            SharedStore.remove(SharedStore.accountSessionFile)
        } else {
            SharedStore.write(SharedStore.accountSessionFile, self)
        }
    }

    static func clear() {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: keychainService,
            kSecAttrAccount as String: keychainAccount
        ]
        _ = SecItemDelete(query as CFDictionary)
        SharedStore.remove(SharedStore.accountSessionFile)
    }
}

struct HostBinding: Codable, Equatable {
    var deviceId: String
    var deviceToken: String
    var ownerUserId: String
    var hostKey: String
    var server: String = ""

    static func load() -> HostBinding? { SharedStore.read(SharedStore.hostBindingFile, as: HostBinding.self) }
    func save() { SharedStore.write(SharedStore.hostBindingFile, self) }
    static func clear() { SharedStore.remove(SharedStore.hostBindingFile) }
}

struct SavedHostCode: Codable, Equatable {
    var code: Int
    var secret: String

    static func load() -> SavedHostCode? { SharedStore.read(SharedStore.hostCodeFile, as: SavedHostCode.self) }
    func save() { SharedStore.write(SharedStore.hostCodeFile, self) }
    static func clear() { SharedStore.remove(SharedStore.hostCodeFile) }
}

struct HostLive: Codable, Equatable {
    struct Viewer: Codable, Equatable, Identifiable {
        var id: String
        var key: String
        var name: String
        var ip: String
        var safety: String
        var justPaired: Bool
        var viewOnly: Bool = false

        init(id: String, key: String, name: String, ip: String, safety: String, justPaired: Bool, viewOnly: Bool = false) {
            self.id = id
            self.key = key
            self.name = name
            self.ip = ip
            self.safety = safety
            self.justPaired = justPaired
            self.viewOnly = viewOnly
        }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decode(String.self, forKey: .id)
            key = try c.decode(String.self, forKey: .key)
            name = try c.decode(String.self, forKey: .name)
            ip = try c.decode(String.self, forKey: .ip)
            safety = try c.decode(String.self, forKey: .safety)
            justPaired = try c.decode(Bool.self, forKey: .justPaired)
            viewOnly = (try? c.decodeIfPresent(Bool.self, forKey: .viewOnly)) ?? false
        }
    }

    var running = false
    var updated: Double = 0
    var server = "connecting"
    var serverProblem: String? = nil
    var code: Int? = nil
    var hostKey: String? = nil
    var unbound: Bool? = nil
    var pairingCode: String? = nil
    var pairingLocked = false
    var pairedCount = 0
    var viewers: [Viewer] = []
    var watching = false
    var audioActive = false
    var audioFailure: String? = nil

    var isLive: Bool { running && Date().timeIntervalSince1970 - updated < 6 }

    static func load() -> HostLive? { SharedStore.read(SharedStore.hostLiveFile, as: HostLive.self) }
    func save() { SharedStore.write(SharedStore.hostLiveFile, self) }
}

struct HostCommand: Codable {
    var id: String
    var op: String

    static func send(_ op: String) {
        SharedStore.write(SharedStore.hostCommandFile, HostCommand(id: UUID().uuidString, op: op))
        IPC.post(IPC.hostCommand)
    }
}

enum PairingFile {
    static func load() -> JSON? { SharedStore.readRaw(SharedStore.pairingFile) }
    static func save(_ state: Any) { SharedStore.writeRaw(SharedStore.pairingFile, state) }
    static var pairedCount: Int { (load()?.arr("paired") ?? []).count }

    static func forgetPaired() {
        guard var s = load() else { return }
        s["paired"] = [Any]()
        save(s)
    }

    static func reset() { SharedStore.remove(SharedStore.pairingFile) }
}

enum IPC {
    static let hostLive = "app.airhandplus.ios.host.live"
    static let hostCommand = "app.airhandplus.ios.host.command"

    private final class Box { let f: () -> Void; init(_ f: @escaping () -> Void) { self.f = f } }
    private static var boxes: [UUID: (name: String, box: Box)] = [:]
    private static let lock = NSLock()

    static func post(_ name: String) {
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName(name as CFString), nil, nil, true)
    }

    @discardableResult
    static func observe(_ name: String, _ f: @escaping () -> Void) -> UUID {
        let id = UUID()
        let box = Box(f)
        lock.lock()
        boxes[id] = (name, box)
        CFNotificationCenterAddObserver(CFNotificationCenterGetDarwinNotifyCenter(), Unmanaged.passUnretained(box).toOpaque(), { _, observer, _, _, _ in
            guard let observer else { return }
            let box = Unmanaged<Box>.fromOpaque(observer).takeUnretainedValue()
            DispatchQueue.main.async { box.f() }
        }, name as CFString, nil, .deliverImmediately)
        lock.unlock()
        return id
    }

    static func remove(_ id: UUID) {
        lock.lock()
        let entry = boxes.removeValue(forKey: id)
        if let entry {
            CFNotificationCenterRemoveObserver(CFNotificationCenterGetDarwinNotifyCenter(), Unmanaged.passUnretained(entry.box).toOpaque(),
                                               CFNotificationName(entry.name as CFString), nil)
        }
        lock.unlock()
    }
}

enum MachineIdStore {
    private static let service = "app.airhandplus.machine-id"
    private static let account = "machine-id"

    static func hash(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let input = Data(("airhand-machine-id:v1:ios:" + trimmed.lowercased()).utf8)
        let digest = SHA256.hash(data: input)
        return digest.map { String(format: "%02x", $0) }.joined()
    }

    private static func loadSeed() -> String? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        guard status == errSecSuccess,
              let data = item as? Data,
              let value = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !value.isEmpty else {
            return nil
        }
        return value
    }

    private static func saveSeed(_ seed: String) {
        guard let data = seed.data(using: .utf8) else { return }
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account
        ]
        let attrs: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        ]
        let status = SecItemUpdate(query as CFDictionary, attrs as CFDictionary)
        if status == errSecItemNotFound {
            var addQuery = query
            addQuery[kSecValueData as String] = data
            addQuery[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            _ = SecItemAdd(addQuery as CFDictionary, nil)
        }
    }

    static func ensure(fallback: String? = nil) -> String? {
        if let existing = loadSeed() {
            return hash(existing)
        }
        let trimmedFallback = fallback?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let seed = trimmedFallback.isEmpty ? UUID().uuidString : trimmedFallback
        saveSeed(seed)
        return hash(seed)
    }
}
