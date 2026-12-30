import Foundation
import Observation
import UIKit

struct OAuthProviders: Equatable {
    var google = false
    var github = false
    var wechat = false

    var any: Bool { google || github || wechat }

    static func parse(_ o: JSON?) -> OAuthProviders {
        guard let o else { return OAuthProviders() }
        return OAuthProviders(google: o.bool("google"), github: o.bool("github"), wechat: o.bool("wechat"))
    }
}

struct EmailAuthStatus: Equatable {
    var configured = false
    var verifyOnRegister = false
    var verifyOnLogin = false
    var passwordResetEnabled = false

    static func parse(_ o: JSON?) -> EmailAuthStatus {
        guard let o else { return EmailAuthStatus() }
        return EmailAuthStatus(
            configured: o.bool("configured"),
            verifyOnRegister: o.bool("verifyOnRegister"),
            verifyOnLogin: o.bool("verifyOnLogin"),
            passwordResetEnabled: o.bool("passwordResetEnabled")
        )
    }
}

struct LoginChallenge: Equatable {
    var challengeToken: String
    var maskedEmail: String
    var needsEmailBinding: Bool
    var expiresInSecs: Int
    var cooldownSecs: Int

    static func parse(_ o: JSON) -> LoginChallenge {
        LoginChallenge(
            challengeToken: o.str("challengeToken") ?? "",
            maskedEmail: o.str("maskedEmail") ?? "",
            needsEmailBinding: o.bool("needsEmailBinding"),
            expiresInSecs: o.int("expiresInSecs") ?? 600,
            cooldownSecs: o.int("cooldownSecs") ?? 60
        )
    }
}

enum LoginResult: Equatable {
    case signedIn
    case challenge(LoginChallenge)
}

struct SendEmailCodeResult: Equatable {
    var ok = false
    var expiresInSecs: Int = 600
    var cooldownSecs: Int = 60

    static func parse(_ o: JSON) -> SendEmailCodeResult {
        SendEmailCodeResult(
            ok: o.bool("ok"),
            expiresInSecs: o.int("expiresInSecs") ?? 600,
            cooldownSecs: o.int("cooldownSecs") ?? 60
        )
    }
}

struct ServerInfo: Equatable {
    var needsSetup = false
    var registrationMode = "open"
    var guestRelayKbps: Int = 0
    var publicApiUrl: String?
    var oauth = OAuthProviders()
    var email = EmailAuthStatus()

    static func parse(_ o: JSON) -> ServerInfo {
        ServerInfo(
            needsSetup: o.bool("needsSetup"),
            registrationMode: o.str("registrationMode").flatMap { $0.isEmpty ? nil : $0 } ?? "open",
            guestRelayKbps: o.int("guestRelayKbps") ?? 0,
            publicApiUrl: o.str("publicApiUrl").flatMap { $0.isEmpty ? nil : $0 },
            oauth: OAuthProviders.parse(o.obj("oauth")),
            email: EmailAuthStatus.parse(o.obj("email"))
        )
    }
}

struct BrowserLoginStart: Equatable {
    var ticketId: String
    var pollSecret: String
    var expiresInSecs: Int
    var loginUrl: String
    var resolvedApiUrl: String?
}

struct ServerAccountMeta: Equatable {
    var userId: String
    var username: String
}

struct OwnedDevice: Identifiable, Equatable {
    var id: String
    var code: String
    var hostName: String
    var hostOs: String
    var alias: String?
    var groupId: String?
    var hostKey: String?
    var online: Bool
    var activeSessions: Int
    var liveName: String?
    var liveOs: String?
    var lastSeenAt: Double
    var prefsData: Data? = nil

    var prefsJson: JSON? { prefsData.flatMap { Json.parse($0) } }
    var parsedPrefs: DevicePrefs? { DevicePrefs.parse(prefsJson) }

    var label: String {
        if let alias, !alias.isEmpty { return alias }
        if let liveName, !liveName.isEmpty { return liveName }
        if !hostName.isEmpty { return hostName }
        return Code.format(code)
    }

    var displayOs: String {
        if let liveOs, !liveOs.isEmpty { return liveOs }
        return hostOs
    }

    var os: OsKind { OsKind.of(displayOs) }

    static func parse(_ o: JSON) -> OwnedDevice {
        let prefsData: Data?
        if let prefsObj = o.obj("prefs"), JSONSerialization.isValidJSONObject(prefsObj) {
            prefsData = try? JSONSerialization.data(withJSONObject: prefsObj, options: [.sortedKeys])
        } else {
            prefsData = nil
        }
        return OwnedDevice(
            id: o.str("id") ?? "",
            code: parseCode(o),
            hostName: o.str("hostname") ?? "",
            hostOs: o.str("os") ?? "",
            alias: o.str("alias").flatMap { $0.isEmpty ? nil : $0 },
            groupId: o.str("groupId").flatMap { $0.isEmpty ? nil : $0 },
            hostKey: o.str("hostKey").flatMap { $0.isEmpty ? nil : $0 },
            online: o.bool("online"),
            activeSessions: o.int("activeSessions") ?? 0,
            liveName: o.str("liveName").flatMap { $0.isEmpty ? nil : $0 },
            liveOs: o.str("liveOs").flatMap { $0.isEmpty ? nil : $0 },
            lastSeenAt: o.dbl("lastSeenAt") ?? 0,
            prefsData: prefsData,
        )
    }
}

struct CloudSavedDevice: Identifiable, Equatable {
    var id: String
    var groupId: String?
    var code: String
    var alias: String
    var hostName: String
    var hostOs: String
    var hostKey: String
    var resume: String?
    var updatedAt: Double
    var prefsData: Data? = nil

    var prefsJson: JSON? { prefsData.flatMap { Json.parse($0) } }
    var parsedPrefs: DevicePrefs? { DevicePrefs.parse(prefsJson) }

    var label: String {
        if !alias.isEmpty { return alias }
        if !hostName.isEmpty { return hostName }
        return Code.format(code)
    }

    var os: OsKind { OsKind.of(hostOs) }

    static func parse(_ o: JSON) -> CloudSavedDevice {
        let prefsData: Data?
        if let prefsObj = o.obj("prefs"), JSONSerialization.isValidJSONObject(prefsObj) {
            prefsData = try? JSONSerialization.data(withJSONObject: prefsObj, options: [.sortedKeys])
        } else {
            prefsData = nil
        }
        return CloudSavedDevice(
            id: o.str("id") ?? "",
            groupId: o.str("groupId").flatMap { $0.isEmpty ? nil : $0 },
            code: parseCode(o),
            alias: o.str("alias") ?? "",
            hostName: o.str("hostName") ?? "",
            hostOs: o.str("hostOs") ?? "",
            hostKey: o.str("hostKey") ?? "",
            resume: Resume.fromJson(o.arr("resumeToken")),
            updatedAt: o.dbl("updatedAt") ?? 0,
            prefsData: prefsData,
        )
    }
}

struct DeviceGroup: Identifiable, Equatable, Hashable {
    var id: String
    var name: String
    var sortOrder: Int
    var createdAt: Double

    static func parse(_ o: JSON) -> DeviceGroup {
        DeviceGroup(
            id: o.str("id") ?? "",
            name: o.str("name") ?? "",
            sortOrder: o.int("sortOrder") ?? 0,
            createdAt: o.dbl("createdAt") ?? 0,
        )
    }
}

struct CloudSnapshot: Equatable {
    var ownedDevices: [OwnedDevice] = []
    var savedDevices: [CloudSavedDevice] = []
    var groups: [DeviceGroup] = []

    mutating func applyDeviceStatus(deviceId: String, code: String, online: Bool, name: String, os: String) {
        let normCode = Code.parse(code) ?? code
        for i in ownedDevices.indices {
            let d = ownedDevices[i]
            let matches = (!deviceId.isEmpty && d.id == deviceId) || (!normCode.isEmpty && d.code == normCode)
            if matches {
                ownedDevices[i].online = online
                ownedDevices[i].liveName = (online && !name.isEmpty) ? name : nil
                ownedDevices[i].liveOs = (online && !os.isEmpty) ? os : nil
                if !online { ownedDevices[i].activeSessions = 0 }
            }
        }
    }

    static func parse(_ o: JSON) -> CloudSnapshot {
        let owned = (o.arr("ownedDevices") ?? []).compactMap { $0 as? JSON }.map(OwnedDevice.parse)
        let saved = (o.arr("savedDevices") ?? []).compactMap { $0 as? JSON }.map(CloudSavedDevice.parse)
        let groups = (o.arr("groups") ?? []).compactMap { $0 as? JSON }
            .map(DeviceGroup.parse)
            .sorted { a, b in a.sortOrder != b.sortOrder ? a.sortOrder < b.sortOrder : a.createdAt < b.createdAt }
        return CloudSnapshot(ownedDevices: owned, savedDevices: saved, groups: groups)
    }
}

enum UnifiedDevice: Identifiable, Equatable {
    static let ungroupedFilter = "__ungrouped__"

    case owned(OwnedDevice)
    case cloudSaved(CloudSavedDevice)
    case local(SavedDevice)

    var id: String {
        switch self {
        case .owned(let d): return "owned-\(d.id)"
        case .cloudSaved(let d): return "csaved-\(d.id)"
        case .local(let d): return "local-\(d.code)"
        }
    }

    var code: String {
        switch self {
        case .owned(let d): return d.code
        case .cloudSaved(let d): return d.code
        case .local(let d): return d.code
        }
    }

    var groupId: String? {
        switch self {
        case .owned(let d): return d.groupId
        case .cloudSaved(let d): return d.groupId
        case .local: return nil
        }
    }

    func matchesGroupFilter(_ selectedGroup: String?) -> Bool {
        switch selectedGroup {
        case nil: return true
        case Self.ungroupedFilter: return groupId == nil || groupId?.isEmpty == true
        case let target?: return groupId == target
        }
    }

    static func merge(
        signedIn: Bool,
        cloud: CloudSnapshot,
        localDevices: [SavedDevice],
        localIdentity: LocalDeviceIdentity
    ) -> [UnifiedDevice] {
        let normKey: (String?) -> String = { raw in
            raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        }
        var seenCodes = Set<String>()
        var seenHostKeys = Set<String>()
        var out: [UnifiedDevice] = []

        if signedIn {
            for d in cloud.ownedDevices {
                let hk = normKey(d.hostKey)
                if !d.code.isEmpty { seenCodes.insert(d.code) }
                if !hk.isEmpty { seenHostKeys.insert(hk) }
                if localIdentity.matches(deviceId: d.id, code: d.code, hostKey: d.hostKey) { continue }
                out.append(.owned(d))
            }
            for d in cloud.savedDevices {
                let hk = normKey(d.hostKey)
                if localIdentity.matches(code: d.code, hostKey: d.hostKey) {
                    if !d.code.isEmpty { seenCodes.insert(d.code) }
                    if !hk.isEmpty { seenHostKeys.insert(hk) }
                    continue
                }
                if (!d.code.isEmpty && seenCodes.contains(d.code)) || (!hk.isEmpty && seenHostKeys.contains(hk)) {
                    continue
                }
                if !d.code.isEmpty { seenCodes.insert(d.code) }
                if !hk.isEmpty { seenHostKeys.insert(hk) }
                out.append(.cloudSaved(d))
            }
        }

        for d in localDevices {
            let hk = normKey(d.hostKey)
            if localIdentity.matches(code: d.code, hostKey: d.hostKey)
                || (!d.code.isEmpty && seenCodes.contains(d.code))
                || (!hk.isEmpty && seenHostKeys.contains(hk)) {
                continue
            }
            if !d.code.isEmpty { seenCodes.insert(d.code) }
            if !hk.isEmpty { seenHostKeys.insert(hk) }
            out.append(.local(d))
        }

        return out
    }
}

struct AccountError: LocalizedError, Equatable {
    var code: String
    var message: String
    var errorDescription: String? { message }
}

private func parseCode(_ o: JSON) -> String {
    if let i = o.int("code"), i > 0 { return String(format: "%06d", i) }
    if let s = o.str("code") { return s }
    return ""
}

private func parseUser(_ o: JSON) -> AccountUser {
    AccountUser(
        id: o.str("id") ?? "",
        username: o.str("username") ?? "",
        displayName: o.str("displayName") ?? "",
        email: o.str("email") ?? "",
        emailVerified: o.bool("emailVerified"),
        role: o.str("role").flatMap { $0.isEmpty ? nil : $0 } ?? "user",
        disabled: o.bool("disabled"),
        hasPassword: (o["hasPassword"] as? Bool) ?? true
    )
}

@Observable
final class AccountManager {
    private(set) var loading = false
    private(set) var session: AccountSession?
    private(set) var serverInfo: ServerInfo?
    private(set) var hostBinding: HostBinding?
    private(set) var hostKey: String?
    private(set) var cloud = CloudSnapshot()

    private static var deviceCache: URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("account-device-list.json")
    }

    private static func cachedDevices(_ owner: String, server: String) -> CloudSnapshot {
        guard let data = try? Data(contentsOf: deviceCache),
              let obj = (try? JSONSerialization.jsonObject(with: data)) as? JSON,
              obj.str("owner") == owner, obj.str("server") == server,
              let saved = obj["savedAt"] as? Double,
              (0...86400).contains(Date().timeIntervalSince1970 - saved) else { return CloudSnapshot() }
        return CloudSnapshot.parse(obj)
    }

    private static func cacheDevices(_ obj: JSON, owner: String, server: String) {
        var display: JSON = ["owner": owner, "server": server, "savedAt": Date().timeIntervalSince1970]
        let fields: Set<String> = ["id", "code", "hostname", "os", "hostName", "hostOs", "alias", "groupId", "hostKey",
                                   "lastSeenAt", "updatedAt", "name", "sortOrder"]
        for key in ["ownedDevices", "savedDevices", "groups"] {
            let rows = obj[key] as? [JSON] ?? []
            display[key] = rows.map { row in row.filter { fields.contains($0.key) } }
        }
        guard let data = try? JSONSerialization.data(withJSONObject: display) else { return }
        try? data.write(to: deviceCache, options: [.atomic, .completeFileProtection])
    }
    private(set) var apiUrl: String?
    private(set) var serverAccount: ServerAccountMeta?
    private(set) var browserLoginPending = false
    private(set) var error: String?

    var signedIn: Bool { session != nil }

    @ObservationIgnored private let settings: () -> AppSettings
    @ObservationIgnored private let learnTrust: ((String, String) -> Void)?
    @ObservationIgnored private let tokenLock = NSLock()
    @ObservationIgnored private var _cachedToken: String?
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private var activeBindTask: Task<Void, Never>?
    @ObservationIgnored private var bindSeq: UInt64 = 0
    @ObservationIgnored private var loggingOut = false
    @ObservationIgnored var onAuthTokenForController: ((String?) -> Void)?
    @ObservationIgnored var onHostBindingChanged: ((HostBinding?) -> Void)?

    static func shouldAutoBind(
        session: AccountSession?,
        hostBinding: HostBinding?,
        currentServer: String,
        force: Bool
    ) -> Bool {
        guard let session else { return false }
        if !session.server.isEmpty && session.server != currentServer { return false }
        if force { return true }
        guard let binding = hostBinding, !binding.deviceId.isEmpty else { return true }
        if binding.ownerUserId != session.user.id { return true }
        if !binding.server.isEmpty && binding.server != currentServer { return true }
        return false
    }

    var currentToken: String? {
        tokenLock.lock()
        defer { tokenLock.unlock() }
        return _cachedToken
    }

    private func setCachedToken(_ token: String?) {
        tokenLock.lock()
        _cachedToken = token
        tokenLock.unlock()
    }

    init(settings: @escaping () -> AppSettings, learnTrust: ((String, String) -> Void)? = nil) {
        self.settings = settings
        self.learnTrust = learnTrust
        let curServer = settings().server
        if let saved = AccountSession.load(), saved.server.isEmpty || saved.server == curServer {
            self.session = saved
            self.cloud = Self.cachedDevices(saved.user.id, server: curServer)
            self.apiUrl = saved.apiUrl
            setCachedToken(saved.token)
        } else {
            AccountSession.clear()
        }
        if let binding = HostBinding.load(), binding.server.isEmpty || binding.server == curServer {
            self.hostBinding = binding
            self.hostKey = binding.hostKey.isEmpty ? nil : binding.hostKey
        } else {
            HostBinding.clear()
        }
    }

    private func rpc(
        _ op: String,
        params: JSON = [:],
        tokenOverride: String? = nil,
        explicitToken: Bool = false,
        apiOverride: String? = nil,
    ) async throws -> Any {
        let s = settings()
        var req = params
        req["server"] = s.server
        req["fingerprint"] = s.fingerprint
        req["trusts"] = s.trustsJson
        req["apiUrl"] = apiOverride ?? apiUrl ?? session?.apiUrl ?? serverInfo?.publicApiUrl ?? NSNull()
        req["token"] = (explicitToken ? tokenOverride : currentToken) ?? NSNull()
        req["op"] = op
        let raw = Json.string(req)
        let respStr: String = try await withCheckedThrowingContinuation { cont in
            let doneLock = UnfairLock()
            var finished = false
            let timeoutWork = DispatchWorkItem {
                doneLock.lock()
                let win = !finished
                if win { finished = true }
                doneLock.unlock()
                if win {
                    cont.resume(throwing: AccountError(code: "timeout", message: "Account request timed out"))
                }
            }
            DispatchQueue.global(qos: .userInitiated).asyncAfter(deadline: .now() + 35, execute: timeoutWork)
            DispatchQueue.global(qos: .userInitiated).async {
                let res = Native.accountCall(raw)
                doneLock.lock()
                let win = !finished
                if win { finished = true }
                doneLock.unlock()
                timeoutWork.cancel()
                if win {
                    cont.resume(returning: res)
                }
            }
        }
        guard let parsed = Json.parse(respStr) else {
            throw AccountError(code: "invalid_response", message: "Invalid native account response")
        }
        if let lt = parsed.obj("learnedTrust"),
           let srv = lt.str("server")?.trimmingCharacters(in: .whitespaces), !srv.isEmpty,
           let fp = lt.str("fp")?.trimmingCharacters(in: .whitespaces), !fp.isEmpty {
            DispatchQueue.main.async { self.learnTrust?(srv, fp) }
        }
        if let err = parsed.obj("err") {
            throw AccountError(
                code: err.str("code") ?? "account_error",
                message: err.str("message") ?? "Account request failed",
            )
        }
        return parsed["ok"] ?? NSNull()
    }

    func payment(_ action: String, fields: JSON = [:]) async throws -> JSON {
        var request = fields
        request["action"] = action
        return try await rpcObj("payment", params: ["request": request])
    }

    private func rpcObj(
        _ op: String,
        params: JSON = [:],
        tokenOverride: String? = nil,
        explicitToken: Bool = false,
        apiOverride: String? = nil,
    ) async throws -> JSON {
        let v = try await rpc(op, params: params, tokenOverride: tokenOverride, explicitToken: explicitToken, apiOverride: apiOverride)
        guard let obj = v as? JSON else {
            throw AccountError(code: "invalid_response", message: "Expected object response for \(op)")
        }
        return obj
    }

    @MainActor
    private func applySession(token: String, user: AccountUser, resolvedApi: String? = nil) {
        let api = resolvedApi ?? apiUrl ?? serverInfo?.publicApiUrl
        let next = AccountSession(token: token, apiUrl: api, server: settings().server, user: user)
        next.save()
        setCachedToken(token)
        if session?.user.id != user.id || session?.server != next.server { cloud = CloudSnapshot() }
        session = next
        if let api { apiUrl = api }
        error = nil
        onAuthTokenForController?(token)
    }

    @MainActor
    private func clearLocalSession(_ msg: String? = nil) {
        pollTask?.cancel()
        pollTask = nil
        pendingPrefs.values.forEach { $0.task?.cancel() }
        pendingPrefs.removeAll()
        AccountSession.clear()
        setCachedToken(nil)
        loading = false
        session = nil
        try? FileManager.default.removeItem(at: Self.deviceCache)
        cloud = CloudSnapshot()
        browserLoginPending = false
        error = msg
        onAuthTokenForController?(nil)
    }

    @MainActor
    private func handleError(_ e: Error, clearOnUnauthorized: Bool = true) {
        loading = false
        if let ae = e as? AccountError {
            if clearOnUnauthorized && ae.code == "unauthorized" {
                clearLocalSession(ae.message)
                return
            }
            error = ae.message
        } else {
            error = e.localizedDescription
        }
    }

    @MainActor
    func resolveApiUrl() async -> String? {
        if let obj = try? await rpcObj("resolveApiUrl"), let url = obj.str("url"), !url.isEmpty {
            if apiUrl == nil { apiUrl = url }
            if var s = session, s.apiUrl == nil {
                s.apiUrl = url
                s.save()
                session = s
            }
            return url
        }
        return apiUrl
    }

    @MainActor
    @discardableResult
    func resolveHostKey() async -> String? {
        if let hk = hostKey, !hk.isEmpty { return hk }
        if let bhk = hostBinding?.hostKey, !bhk.isEmpty {
            hostKey = bhk
            return bhk
        }
        let identity = IdentityStore.ensure()
        if let obj = try? await rpcObj("publicKey", params: ["identity": identity]),
           let hk = obj.str("hostKey"), !hk.isEmpty
        {
            hostKey = hk
            return hk
        }
        return nil
    }

    @MainActor
    @discardableResult
    func refreshServerInfo() async throws -> ServerInfo {
        let obj = try await rpcObj("serverInfo", explicitToken: true)
        let info = ServerInfo.parse(obj)
        serverInfo = info
        if apiUrl == nil { apiUrl = info.publicApiUrl }
        return info
    }

    @MainActor
    func restore() async {
        _ = await resolveHostKey()
        _ = try? await refreshServerInfo()
        guard let current = session else { return }
        if !current.server.isEmpty && current.server != settings().server {
            clearLocalSession()
            return
        }
        loading = true
        error = nil
        do {
            let me = try await rpcObj("me", tokenOverride: current.token, explicitToken: true, apiOverride: current.apiUrl)
            guard let uObj = me.obj("user") else {
                throw AccountError(code: "invalid_response", message: "Missing user in /me")
            }
            let updated = AccountSession(
                token: current.token,
                apiUrl: apiUrl ?? current.apiUrl,
                server: current.server.isEmpty ? settings().server : current.server,
                user: parseUser(uObj),
            )
            updated.save()
            setCachedToken(updated.token)
            session = updated
            loading = false
            onAuthTokenForController?(updated.token)
            await autoBindThisDevice(force: false)
            try await refreshDevices()
        } catch {
            handleError(error)
        }
    }

    static let usernamePattern = "^[A-Za-z0-9][A-Za-z0-9_.-]{2,31}$"

    static func isValidUsername(_ value: String) -> Bool {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.range(of: usernamePattern, options: .regularExpression) != nil
    }

    static func isValidPassword(_ value: String) -> Bool {
        value.count >= 8 && value.count <= 128
    }

    static func isValidEmail(_ value: String) -> Bool {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 254 else { return false }
        if trimmed.rangeOfCharacter(from: .whitespacesAndNewlines) != nil { return false }
        let parts = trimmed.split(separator: "@", omittingEmptySubsequences: false)
        guard parts.count == 2 else { return false }
        let local = parts[0]
        let domain = parts[1]
        guard !local.isEmpty, !domain.isEmpty else { return false }
        return domain.contains(".") && !domain.hasPrefix(".") && !domain.hasSuffix(".")
    }

    static func normalizedRegistrationMode(_ raw: String?) -> String {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "invite", "invite_only": return "invite"
        case "admin_only", "closed": return "admin_only"
        default: return "open"
        }
    }

    @MainActor
    private func finishAuthResponse(_ res: JSON) async throws {
        guard let tok = res.str("sessionToken"), !tok.isEmpty, let uObj = res.obj("user") else {
            throw AccountError(code: "invalid_response", message: "Invalid authentication response")
        }
        let api = await resolveApiUrl()
        applySession(token: tok, user: parseUser(uObj), resolvedApi: api)
        await autoBindThisDevice(force: true)
        loading = false
        try await refreshDevices()
    }

    @MainActor
    func loginPassword(username: String, password: String, lang: String? = nil) async throws -> LoginResult {
        cancelBrowserLogin()
        loading = true
        error = nil
        do {
            var params: JSON = [
                "username": username.trimmingCharacters(in: .whitespacesAndNewlines),
                "password": password,
                "clientType": "ios",
                "clientName": AppModel.deviceName(settings()),
            ]
            if let lang = lang?.trimmingCharacters(in: .whitespacesAndNewlines), !lang.isEmpty {
                params["lang"] = lang
            }
            let res = try await rpcObj(
                "loginPassword",
                params: params,
                explicitToken: true
            )
            if res.bool("requiresEmailVerification") {
                loading = false
                return .challenge(LoginChallenge.parse(res))
            }
            try await finishAuthResponse(res)
            return .signedIn
        } catch {
            handleError(error, clearOnUnauthorized: false)
            throw error
        }
    }

    @MainActor
    func sendEmailCode(
        purpose: String,
        email: String? = nil,
        challengeToken: String? = nil,
        lang: String? = nil
    ) async throws -> SendEmailCodeResult {
        error = nil
        do {
            var params: JSON = [
                "purpose": purpose.trimmingCharacters(in: .whitespacesAndNewlines),
            ]
            if let email = email?.trimmingCharacters(in: .whitespacesAndNewlines), !email.isEmpty {
                params["email"] = email
            }
            if let token = challengeToken?.trimmingCharacters(in: .whitespacesAndNewlines), !token.isEmpty {
                params["challengeToken"] = token
            }
            if let lang = lang?.trimmingCharacters(in: .whitespacesAndNewlines), !lang.isEmpty {
                params["lang"] = lang
            }
            let res = try await rpcObj("sendEmailCode", params: params, explicitToken: true)
            return SendEmailCodeResult.parse(res)
        } catch {
            handleError(error, clearOnUnauthorized: false)
            throw error
        }
    }

    @MainActor
    func verifyLoginEmail(challengeToken: String, code: String, email: String? = nil) async throws {
        cancelBrowserLogin()
        loading = true
        error = nil
        do {
            var params: JSON = [
                "challengeToken": challengeToken.trimmingCharacters(in: .whitespacesAndNewlines),
                "code": code.trimmingCharacters(in: .whitespacesAndNewlines),
            ]
            if let email = email?.trimmingCharacters(in: .whitespacesAndNewlines), !email.isEmpty {
                params["email"] = email
            }
            let res = try await rpcObj("verifyLoginEmail", params: params, explicitToken: true)
            try await finishAuthResponse(res)
        } catch {
            handleError(error, clearOnUnauthorized: false)
            throw error
        }
    }

    @MainActor
    func confirmPasswordReset(email: String, code: String, newPassword: String) async throws {
        loading = true
        error = nil
        do {
            let params: JSON = [
                "email": email.trimmingCharacters(in: .whitespacesAndNewlines),
                "code": code.trimmingCharacters(in: .whitespacesAndNewlines),
                "newPassword": newPassword,
            ]
            _ = try await rpcObj("confirmPasswordReset", params: params, explicitToken: true)
            loading = false
        } catch {
            handleError(error, clearOnUnauthorized: false)
            throw error
        }
    }

    @MainActor
    func registerPassword(
        username: String,
        password: String,
        displayName: String? = nil,
        inviteCode: String? = nil,
        email: String? = nil,
        emailCode: String? = nil
    ) async throws {
        cancelBrowserLogin()
        loading = true
        error = nil
        do {
            var params: JSON = [
                "username": username.trimmingCharacters(in: .whitespacesAndNewlines),
                "password": password,
                "clientType": "ios",
                "clientName": AppModel.deviceName(settings()),
            ]
            if let name = displayName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
                params["displayName"] = name
            }
            if let code = inviteCode?.trimmingCharacters(in: .whitespacesAndNewlines), !code.isEmpty {
                params["inviteCode"] = code
            }
            if let email = email?.trimmingCharacters(in: .whitespacesAndNewlines), !email.isEmpty {
                params["email"] = email
            }
            if let emailCode = emailCode?.trimmingCharacters(in: .whitespacesAndNewlines), !emailCode.isEmpty {
                params["emailCode"] = emailCode
            }
            let res = try await rpcObj("registerPassword", params: params, explicitToken: true)
            try await finishAuthResponse(res)
        } catch {
            handleError(error, clearOnUnauthorized: false)
            throw error
        }
    }

    @MainActor
    func completeSetup(username: String, password: String, displayName: String? = nil) async throws {
        cancelBrowserLogin()
        loading = true
        error = nil
        do {
            var params: JSON = [
                "username": username.trimmingCharacters(in: .whitespacesAndNewlines),
                "password": password,
            ]
            if let name = displayName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
                params["displayName"] = name
            }
            let res = try await rpcObj("completeSetup", params: params, explicitToken: true)
            try await finishAuthResponse(res)
            _ = try? await refreshServerInfo()
        } catch {
            handleError(error, clearOnUnauthorized: false)
            throw error
        }
    }

    @MainActor
    func startBrowserLogin() async throws -> BrowserLoginStart {
        cancelBrowserLogin()
        loading = true
        error = nil
        do {
            let api = await resolveApiUrl()
            let res = try await rpcObj(
                "startBrowserLogin",
                params: ["clientName": AppModel.deviceName(settings())],
                explicitToken: true,
                apiOverride: api,
            )
            let start = BrowserLoginStart(
                ticketId: res.str("ticketId") ?? "",
                pollSecret: res.str("pollSecret") ?? "",
                expiresInSecs: res.int("expiresInSecs") ?? 300,
                loginUrl: res.str("loginUrl") ?? "",
                resolvedApiUrl: api,
            )
            loading = false
            browserLoginPending = true
            startPollLoop(start)
            return start
        } catch {
            handleError(error, clearOnUnauthorized: false)
            browserLoginPending = false
            throw error
        }
    }

    static func buildOauthUrl(base: String, provider: String, ticketId: String) -> String {
        var trimmed = base
        while trimmed.hasSuffix("/") { trimmed.removeLast() }
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-._~"))
        let p = provider.addingPercentEncoding(withAllowedCharacters: allowed) ?? provider
        let t = ticketId.addingPercentEncoding(withAllowedCharacters: allowed) ?? ticketId
        return "\(trimmed)/api/auth/oauth/\(p)/start?ticketId=\(t)"
    }

    func oauthUrl(_ provider: String, start: BrowserLoginStart) -> String {
        let fallbackBase = start.loginUrl.contains("/manage/login")
            ? start.loginUrl.components(separatedBy: "/manage/login").first
            : start.loginUrl.components(separatedBy: "/login").first
        let baseRaw = start.resolvedApiUrl ?? apiUrl ?? fallbackBase ?? ""
        return Self.buildOauthUrl(base: baseRaw, provider: provider, ticketId: start.ticketId)
    }

    private func startPollLoop(_ start: BrowserLoginStart) {
        pollTask?.cancel()
        pollTask = Task { @MainActor [weak self] in
            guard let self else { return }
            let deadline = Date().addingTimeInterval(Double(max(start.expiresInSecs, 30)))
            while !Task.isCancelled && Date() < deadline {
                try? await Task.sleep(for: .seconds(2))
                if Task.isCancelled { return }
                do {
                    let res = try await self.rpcObj(
                        "pollBrowserLogin",
                        params: ["ticketId": start.ticketId, "pollSecret": start.pollSecret],
                        explicitToken: true,
                        apiOverride: start.resolvedApiUrl,
                    )
                    switch res.str("status") {
                    case "approved":
                        if let tok = res.str("token"), !tok.isEmpty, let uObj = res.obj("user") {
                            self.applySession(token: tok, user: parseUser(uObj), resolvedApi: start.resolvedApiUrl)
                            self.browserLoginPending = false
                            await self.autoBindThisDevice(force: true)
                            _ = try? await self.refreshDevices()
                            return
                        }
                    case "expired", "cancelled", "rejected":
                        self.browserLoginPending = false
                        self.error = res.str("status")
                        return
                    default:
                        break
                    }
                } catch {
                    self.browserLoginPending = false
                    self.handleError(error, clearOnUnauthorized: false)
                    return
                }
            }
            self.browserLoginPending = false
        }
    }

    @MainActor
    func cancelBrowserLogin() {
        pollTask?.cancel()
        pollTask = nil
        browserLoginPending = false
    }

    @MainActor
    func logout() async {
        loggingOut = true
        defer { loggingOut = false }
        while let prev = activeBindTask {
            await prev.value
        }
        let tok = session?.token
        let api = session?.apiUrl ?? apiUrl
        let boundDeviceId = hostBinding?.deviceId
        if let tok, !tok.isEmpty, let id = boundDeviceId, !id.isEmpty {
            _ = try? await rpc("unbindOwned", params: ["id": id], tokenOverride: tok, explicitToken: true, apiOverride: api)
        }
        if hostBinding != nil {
            HostBinding.clear()
            hostBinding = nil
            onHostBindingChanged?(nil)
        }
        clearLocalSession()
        if let tok, !tok.isEmpty {
            _ = try? await rpc("logout", tokenOverride: tok, explicitToken: true, apiOverride: api)
        }
    }

    @MainActor
    @discardableResult
    func refreshDevices() async throws -> CloudSnapshot {
        guard let owner = session else { return CloudSnapshot() }
        let server = settings().server
        do {
            let obj = try await rpcObj("listDevices")
            guard owner.token == session?.token, server == settings().server,
                  obj["ownedDevices"] != nil || obj["savedDevices"] != nil else { return cloud }
            Self.cacheDevices(obj, owner: owner.user.id, server: server)
            let snap = CloudSnapshot.parse(obj)
            cloud = snap
            error = nil
            return snap
        } catch {
            guard owner.token == session?.token, server == settings().server else { return cloud }
            handleError(error)
            throw error
        }
    }

    @MainActor
    private func autoBindThisDevice(force: Bool) async {
        while let prev = activeBindTask {
            await prev.value
        }
        bindSeq &+= 1
        let seq = bindSeq
        let task = Task<Void, Never> { @MainActor [weak self] in
            guard let self else { return }
            await self.performAutoBind(force: force)
        }
        activeBindTask = task
        await task.value
        if bindSeq == seq {
            activeBindTask = nil
        }
    }

    @MainActor
    private func performAutoBind(force: Bool) async {
        guard !loggingOut, let sess = session else { return }
        let curServer = settings().server
        guard Self.shouldAutoBind(
            session: sess,
            hostBinding: hostBinding,
            currentServer: curServer,
            force: force
        ) else {
            return
        }
        let hk = await resolveHostKey()
        let machineId = MachineIdStore.ensure(fallback: UIDevice.current.identifierForVendor?.uuidString)
        var params: JSON = [
            "hostname": AppModel.deviceName(settings()),
            "os": AppModel.osName,
            "identity": IdentityStore.ensure(),
        ]
        if let hk, !hk.isEmpty { params["hostKey"] = hk }
        let trimmedMachineId = machineId?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let mid = trimmedMachineId, !mid.isEmpty {
            params["machineId"] = mid
        } else if let hk, !hk.isEmpty {
            params["machineId"] = hk
        }
        let apiOverride = sess.apiUrl ?? apiUrl ?? serverInfo?.publicApiUrl
        guard let res = try? await rpcObj(
            "bindHost",
            params: params,
            tokenOverride: sess.token,
            explicitToken: true,
            apiOverride: apiOverride
        ) else {
            return
        }
        guard !loggingOut, session?.user.id == sess.user.id, settings().server == curServer else {
            return
        }
        guard let token = res.str("deviceToken"), !token.isEmpty, let devObj = res.obj("device") else {
            return
        }
        let dev = OwnedDevice.parse(devObj)
        let binding = HostBinding(
            deviceId: dev.id,
            deviceToken: token,
            ownerUserId: sess.user.id,
            hostKey: dev.hostKey ?? hk ?? "",
            server: curServer,
        )
        binding.save()
        hostBinding = binding
        if !binding.hostKey.isEmpty { hostKey = binding.hostKey }
        onHostBindingChanged?(binding)
    }

    @MainActor
    func unbindOwnedDevice(_ id: String) async throws {
        loading = true
        error = nil
        do {
            _ = try await rpc("unbindOwned", params: ["id": id])
            let wasThis = hostBinding?.deviceId == id
            if wasThis {
                HostBinding.clear()
                hostBinding = nil
            }
            cloud.ownedDevices.removeAll { $0.id == id }
            loading = false
            if wasThis { onHostBindingChanged?(nil) }
            _ = try? await refreshDevices()
        } catch {
            handleError(error)
            throw error
        }
    }

    @MainActor
    private func rpcRefresh(_ op: String, params: JSON, requireObj: Bool = true, bestEffortRefresh: Bool = false) async throws {
        do {
            if requireObj { _ = try await rpcObj(op, params: params) } else { _ = try await rpc(op, params: params) }
            if bestEffortRefresh { _ = try? await refreshDevices() } else { _ = try await refreshDevices() }
        } catch {
            handleError(error)
            throw error
        }
    }

    private func trimmed(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }

    @MainActor
    func renameOwnedDevice(_ id: String, alias: String) async throws {
        try await rpcRefresh("updateOwned", params: ["id": id, "alias": trimmed(alias)])
    }

    @MainActor
    func moveOwnedDevice(_ id: String, groupId: String?) async throws {
        try await rpcRefresh("updateOwned", params: ["id": id, "groupId": groupId ?? NSNull()])
    }

    @MainActor
    func renameSavedDevice(_ id: String, alias: String) async throws {
        try await rpcRefresh("updateSaved", params: ["id": id, "alias": trimmed(alias)])
    }

    @MainActor
    func moveSavedDevice(_ id: String, groupId: String?) async throws {
        try await rpcRefresh("updateSaved", params: ["id": id, "groupId": groupId ?? NSNull()])
    }

    @MainActor
    func deleteSavedDevice(_ id: String) async throws {
        do {
            _ = try await rpc("deleteSaved", params: ["id": id])
            cloud.savedDevices.removeAll { $0.id == id }
            _ = try? await refreshDevices()
        } catch {
            handleError(error)
            throw error
        }
    }

    @MainActor
    func createGroup(_ name: String) async throws {
        try await rpcRefresh("createGroup", params: ["name": trimmed(name)])
    }

    @MainActor
    func renameGroup(_ id: String, name: String) async throws {
        try await rpcRefresh("updateGroup", params: ["id": id, "name": trimmed(name)])
    }

    @MainActor
    func deleteGroup(_ id: String) async throws {
        try await rpcRefresh("deleteGroup", params: ["id": id], requireObj: false)
    }

    private struct PendingPrefs {
        let id = UUID()
        let code: String
        let hostName: String
        let hostOs: String
        let hostKey: String?
        let resume: String?
        let prefs: DevicePrefs
        var task: Task<Void, Never>?
    }

    @ObservationIgnored private var pendingPrefs: [String: PendingPrefs] = [:]

    private func normalizeCode(_ code: String) -> String {
        Code.parse(code) ?? code
    }

    private func findOwned(code: String, hostKey: String?) -> OwnedDevice? {
        if let key = hostKey, !key.isEmpty, let matched = cloud.ownedDevices.first(where: { $0.hostKey == key }) {
            return matched
        }
        return cloud.ownedDevices.first { !code.isEmpty && $0.code == code }
    }

    private func findSaved(code: String, hostKey: String?) -> CloudSavedDevice? {
        if let key = hostKey, !key.isEmpty, let matched = cloud.savedDevices.first(where: { $0.hostKey == key }) {
            return matched
        }
        return cloud.savedDevices.first { !code.isEmpty && $0.code == code }
    }

    private func encodePrefsData(_ o: JSON) -> Data? {
        guard JSONSerialization.isValidJSONObject(o) else { return nil }
        return try? JSONSerialization.data(withJSONObject: o, options: [.sortedKeys])
    }

    func resolveCloudPrefs(code: String, hostKey: String?) -> DevicePrefs? {
        let normCode = normalizeCode(code)
        let key = hostKey.flatMap { $0.isEmpty ? nil : $0 }
        if let owned = findOwned(code: normCode, hostKey: key) {
            return owned.parsedPrefs
        }
        return findSaved(code: normCode, hostKey: key)?.parsedPrefs
    }

    @MainActor
    func syncDevicePrefs(code: String, hostName: String, hostOs: String, hostKey: String?, resume: String?, prefs: DevicePrefs) {
        guard session != nil else { return }
        let normCode = normalizeCode(code)
        let key = hostKey.flatMap { $0.isEmpty ? nil : $0 }

        if let idx = findOwned(code: normCode, hostKey: key).flatMap({ m in cloud.ownedDevices.firstIndex(where: { $0.id == m.id }) }) {
            let patched = DevicePrefs.patchCloudJson(existing: cloud.ownedDevices[idx].prefsJson, next: prefs)
            cloud.ownedDevices[idx].prefsData = encodePrefsData(patched)
        } else if let idx = findSaved(code: normCode, hostKey: key).flatMap({ m in cloud.savedDevices.firstIndex(where: { $0.id == m.id }) }) {
            let patched = DevicePrefs.patchCloudJson(existing: cloud.savedDevices[idx].prefsJson, next: prefs)
            cloud.savedDevices[idx].prefsData = encodePrefsData(patched)
        }

        pendingPrefs[normCode]?.task?.cancel()
        var entry = PendingPrefs(
            code: normCode,
            hostName: hostName,
            hostOs: hostOs,
            hostKey: key,
            resume: resume,
            prefs: prefs,
            task: nil,
        )
        let token = entry.id
        let task = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 400_000_000)
            guard let self, !Task.isCancelled else { return }
            if self.pendingPrefs[normCode]?.id == token {
                let current = self.pendingPrefs.removeValue(forKey: normCode)
                if let current {
                    await self.pushDevicePrefs(current)
                }
            }
        }
        entry.task = task
        pendingPrefs[normCode] = entry
    }

    @MainActor
    func flushDevicePrefs(code: String) {
        let normCode = normalizeCode(code)
        guard let pending = pendingPrefs.removeValue(forKey: normCode) else { return }
        pending.task?.cancel()
        Task { @MainActor [weak self] in
            await self?.pushDevicePrefs(pending)
        }
    }

    @MainActor
    private func pushDevicePrefs(_ p: PendingPrefs) async {
        guard let sess = session else { return }
        let token = sess.token
        let api = sess.apiUrl

        if let owned = findOwned(code: p.code, hostKey: p.hostKey) {
            let body = DevicePrefs.patchCloudJson(existing: owned.prefsJson, next: p.prefs)
            if let updated = try? await rpcObj(
                "updateOwned",
                params: ["id": owned.id, "prefs": body],
                tokenOverride: token,
                explicitToken: true,
                apiOverride: api,
            ),
               let idx = cloud.ownedDevices.firstIndex(where: { $0.id == owned.id }) {
                cloud.ownedDevices[idx].prefsData = encodePrefsData(updated.obj("prefs") ?? body)
            }
            return
        }

        if let saved = findSaved(code: p.code, hostKey: p.hostKey) {
            let body = DevicePrefs.patchCloudJson(existing: saved.prefsJson, next: p.prefs)
            if let updated = try? await rpcObj(
                "updateSaved",
                params: ["id": saved.id, "prefs": body],
                tokenOverride: token,
                explicitToken: true,
                apiOverride: api,
            ),
               let idx = cloud.savedDevices.firstIndex(where: { $0.id == saved.id }) {
                cloud.savedDevices[idx].prefsData = encodePrefsData(updated.obj("prefs") ?? body)
            }
            return
        }

        guard let key = p.hostKey, !key.isEmpty, let codeInt = Int(p.code), codeInt > 0 else { return }
        let body = DevicePrefs.patchCloudJson(existing: nil, next: p.prefs)
        var params: JSON = [
            "code": codeInt,
            "alias": "",
            "hostName": p.hostName,
            "hostOs": p.hostOs,
            "hostKey": key,
            "prefs": body,
        ]
        let resumeArr = Resume.toJson(p.resume)
        if !(resumeArr is NSNull) { params["resumeToken"] = resumeArr }
        if (try? await rpcObj("upsertSaved", params: params, tokenOverride: token, explicitToken: true, apiOverride: api)) != nil {
            _ = try? await refreshDevices()
        }
    }

    @MainActor
    func syncSavedToCloud(code: String, hostName: String, hostOs: String, hostKey: String?, resume: String?, prefs: DevicePrefs? = nil) {
        guard let sess = session, let key = hostKey, !key.isEmpty else { return }
        guard let codeInt = Int(Code.parse(code) ?? ""), codeInt > 0 else { return }
        let codeStr = String(format: "%06d", codeInt)
        let ownedMatch = findOwned(code: codeStr, hostKey: key)
        let savedMatch = findSaved(code: codeStr, hostKey: key)
        let token = sess.token
        let api = sess.apiUrl

        if let ownedMatch, savedMatch == nil {
            if let prefs, !prefs.isEmpty, (prefs.updatedAt ?? 0) > (ownedMatch.parsedPrefs?.updatedAt ?? 0) {
                let patched = DevicePrefs.patchCloudJson(existing: ownedMatch.prefsJson, next: prefs)
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    if (try? await self.rpcObj(
                        "updateOwned",
                        params: ["id": ownedMatch.id, "prefs": patched],
                        tokenOverride: token,
                        explicitToken: true,
                        apiOverride: api,
                    )) != nil {
                        _ = try? await self.refreshDevices()
                    }
                }
            }
            return
        }

        var params: JSON = [
            "code": codeInt,
            "alias": savedMatch?.alias ?? "",
            "hostName": hostName,
            "hostOs": hostOs,
            "hostKey": key,
        ]
        if let gid = savedMatch?.groupId { params["groupId"] = gid }
        let resumeArr = Resume.toJson(resume)
        if !(resumeArr is NSNull) { params["resumeToken"] = resumeArr }
        if let prefs, !prefs.isEmpty {
            let cloudTs = savedMatch?.parsedPrefs?.updatedAt ?? 0
            if savedMatch?.prefsJson == nil || (prefs.updatedAt ?? 0) > cloudTs {
                params["prefs"] = DevicePrefs.patchCloudJson(existing: savedMatch?.prefsJson, next: prefs)
            }
        }
        Task { @MainActor [weak self] in
            guard let self else { return }
            if (try? await self.rpcObj("upsertSaved", params: params, tokenOverride: token, explicitToken: true, apiOverride: api)) != nil {
                _ = try? await self.refreshDevices()
            }
        }
    }

    @MainActor
    func onServerMeta(apiUrl: String?, userId: String?, username: String?) {
        if let apiUrl, !apiUrl.isEmpty {
            self.apiUrl = apiUrl
            if var s = session, s.apiUrl == nil {
                s.apiUrl = apiUrl
                s.save()
                session = s
            }
        }
        if userId != nil || username != nil {
            serverAccount = ServerAccountMeta(userId: userId ?? "", username: username ?? "")
        }
    }

    @MainActor
    func onDeviceStatus(deviceId: String, code: String, online: Bool, name: String, os: String) {
        cloud.applyDeviceStatus(deviceId: deviceId, code: code, online: online, name: name, os: os)
    }

    @MainActor
    func onHostLiveUpdated(_ live: HostLive?) {
        guard let live else { return }
        if let hk = live.hostKey, !hk.isEmpty, hostKey != hk {
            hostKey = hk
        }
        if live.unbound == true, let binding = hostBinding {
            HostBinding.clear()
            hostBinding = nil
            cloud.ownedDevices.removeAll { $0.id == binding.deviceId }
            if session != nil {
                Task { _ = try? await refreshDevices() }
            }
        }
    }

    @MainActor
    func onServerSwitched(_ newServer: String) {
        if session?.server != newServer {
            clearLocalSession()
        }
        if let b = hostBinding, b.server != newServer {
            HostBinding.clear()
            hostBinding = nil
            onHostBindingChanged?(nil)
        }
        hostKey = nil
        serverInfo = nil
        apiUrl = nil
        serverAccount = nil
        Task { @MainActor in
            _ = await resolveHostKey()
            _ = try? await refreshServerInfo()
        }
    }
}
