import Foundation
import Observation

struct DevicePrefs: Codable, Equatable {
    var privacy: Bool? = nil
    var audio: Bool? = nil
    var avSync: Bool? = nil
    var mic: Bool? = nil
    var gamepad: Bool? = nil
    var quality: Quality? = nil
    var codec: String? = nil
    var displayName: String? = nil
    var touchMode: String? = nil
    var updatedAt: Int64? = nil

    var isEmpty: Bool {
        privacy == nil &&
            audio == nil &&
            avSync == nil &&
            mic == nil &&
            gamepad == nil &&
            quality == nil &&
            codec == nil &&
            displayName == nil &&
            touchMode == nil
    }

    var json: JSON {
        var o: JSON = [:]
        if let privacy { o["privacy"] = privacy }
        if let audio { o["audio"] = audio }
        if let avSync { o["avSync"] = avSync }
        if let mic { o["mic"] = mic }
        if let gamepad { o["gamepad"] = gamepad }
        if let quality { o["quality"] = quality.json }
        if let codec { o["codec"] = codec }
        if let displayName { o["displayName"] = displayName }
        if let touchMode { o["touchMode"] = touchMode }
        if let updatedAt, updatedAt > 0 { o["updatedAt"] = updatedAt }
        return o
    }

    static func parse(_ o: JSON?) -> DevicePrefs? {
        guard let o else { return nil }
        let codec: String?
        if let raw = o.str("codec") {
            codec = raw.isEmpty ? "" : Codec.fromWire(raw)?.wire
        } else {
            codec = nil
        }
        let displayName: String? = o.str("displayName").flatMap {
            let trimmed = $0.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : String(trimmed.prefix(128))
        }
        let touchMode: String? = o.str("touchMode").flatMap {
            let lower = $0.lowercased()
            return (lower == "trackpad" || lower == "touch") ? lower : nil
        }
        let updatedAt = o.int64("updatedAt").flatMap { $0 > 0 ? $0 : nil }
        let p = DevicePrefs(
            privacy: o.optBool("privacy"),
            audio: o.optBool("audio"),
            avSync: o.optBool("avSync"),
            mic: o.optBool("mic"),
            gamepad: o.optBool("gamepad"),
            quality: Quality.parse(o.obj("quality")),
            codec: codec,
            displayName: displayName,
            touchMode: touchMode,
            updatedAt: updatedAt,
        )
        return p.isEmpty ? nil : p
    }

    static func merge(local: DevicePrefs?, cloud: DevicePrefs?) -> DevicePrefs? {
        guard let local, !local.isEmpty else { return cloud?.isEmpty == false ? cloud : nil }
        guard let cloud, !cloud.isEmpty else { return local }
        let lt = local.updatedAt ?? 0
        let ct = cloud.updatedAt ?? 0
        let primary = lt > ct ? local : cloud
        let secondary = lt > ct ? cloud : local
        let ts = max(lt, ct)
        let merged = DevicePrefs(
            privacy: primary.privacy ?? secondary.privacy,
            audio: primary.audio ?? secondary.audio,
            avSync: primary.avSync ?? secondary.avSync,
            mic: primary.mic ?? secondary.mic,
            gamepad: primary.gamepad ?? secondary.gamepad,
            quality: primary.quality ?? secondary.quality,
            codec: primary.codec ?? secondary.codec,
            displayName: primary.displayName ?? secondary.displayName,
            touchMode: primary.touchMode ?? secondary.touchMode,
            updatedAt: ts > 0 ? ts : nil,
        )
        return merged.isEmpty ? nil : merged
    }

    static func patchCloudJson(existing: JSON?, next: DevicePrefs) -> JSON {
        var out = existing ?? [:]
        if let privacy = next.privacy { out["privacy"] = privacy }
        if let audio = next.audio { out["audio"] = audio }
        if let avSync = next.avSync { out["avSync"] = avSync }
        if let mic = next.mic { out["mic"] = mic }
        if let gamepad = next.gamepad { out["gamepad"] = gamepad }
        if let quality = next.quality { out["quality"] = quality.json }
        if let codec = next.codec { out["codec"] = codec }
        if let displayName = next.displayName { out["displayName"] = displayName }
        if let touchMode = next.touchMode { out["touchMode"] = touchMode }
        if let updatedAt = next.updatedAt, updatedAt > 0 { out["updatedAt"] = updatedAt }
        return out
    }
}

struct SavedDevice: Codable, Equatable, Identifiable {
    var code: String
    var name: String
    var alias: String = ""
    var hostOs: String = ""
    var lastConnected: Double = 0
    var resume: String = ""
    var hostKey: String? = nil
    var prefs: DevicePrefs? = nil

    var id: String { code }
    var title: String { !alias.isEmpty ? alias : (!name.isEmpty ? name : Code.format(code)) }
    var os: OsKind { OsKind.of(hostOs) }
}

@Observable
final class DeviceStore {
    private(set) var list: [SavedDevice] = []
    private let file = "devices.json"

    init() {
        list = SharedStore.read(file, as: [SavedDevice].self) ?? []
        sort()
    }

    func get(_ code: String) -> SavedDevice? { list.first { $0.code == code } }

    func connected(code: String, name: String, os: String, resume: String, hostKey: String?, prefs: DevicePrefs? = nil) {
        var d = get(code) ?? SavedDevice(code: code, name: name)
        if !name.isEmpty { d.name = name }
        if !os.isEmpty { d.hostOs = os }
        if !resume.isEmpty { d.resume = resume }
        if let hostKey, !hostKey.isEmpty { d.hostKey = hostKey }
        if let prefs, !prefs.isEmpty { d.prefs = prefs }
        d.lastConnected = Date().timeIntervalSince1970
        list.removeAll { $0.code == code }
        list.append(d)
        save()
    }

    func savePrefs(code: String, prefs: DevicePrefs, name: String = "", os: String = "", hostKey: String? = nil) {
        var d = get(code) ?? SavedDevice(code: code, name: name, hostOs: os, lastConnected: Date().timeIntervalSince1970, hostKey: hostKey)
        if d.name.isEmpty && !name.isEmpty { d.name = name }
        if d.hostOs.isEmpty && !os.isEmpty { d.hostOs = os }
        if d.hostKey == nil || d.hostKey?.isEmpty == true, let hostKey, !hostKey.isEmpty { d.hostKey = hostKey }
        d.prefs = prefs.isEmpty ? nil : prefs
        list.removeAll { $0.code == code }
        list.append(d)
        save()
    }

    func rename(_ code: String, to alias: String) {
        guard let i = list.firstIndex(where: { $0.code == code }) else { return }
        list[i].alias = alias.trimmingCharacters(in: .whitespacesAndNewlines)
        save()
    }

    func remove(_ code: String) {
        list.removeAll { $0.code == code }
        save()
    }

    func restore(_ d: SavedDevice) {
        list.removeAll { $0.code == d.code }
        list.append(d)
        save()
    }

    func clear() {
        list = []
        save()
    }

    private func sort() { list.sort { $0.lastConnected > $1.lastConnected } }

    private func save() {
        sort()
        SharedStore.write(file, list)
    }
}

struct LocalDeviceIdentity: Equatable {
    var deviceId: String? = nil
    var code: String? = nil
    var hostKey: String? = nil

    private static func normalizeCode(_ raw: String?) -> String {
        guard let s = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              s.count == 6, s.allSatisfy(\.isNumber), s != "000000" else { return "" }
        return s
    }

    func matches(deviceId: String? = nil, code: String? = nil, hostKey: String? = nil) -> Bool {
        let localId = self.deviceId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let candId = deviceId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !localId.isEmpty && !candId.isEmpty && candId == localId { return true }

        let localKey = self.hostKey?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        let candKey = hostKey?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        if !localKey.isEmpty && !candKey.isEmpty && candKey == localKey { return true }

        let localCode = Self.normalizeCode(self.code)
        let candCode = Self.normalizeCode(code)
        if !localCode.isEmpty && !candCode.isEmpty && candCode == localCode { return true }

        return false
    }
}
