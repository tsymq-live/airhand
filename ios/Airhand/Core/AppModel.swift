import Foundation
import Observation
import UIKit

@Observable
final class AppModel {
    static let shared = AppModel()

    var settings: AppSettings {
        didSet { if settings != oldValue { settings.save() } }
    }

    let devices = DeviceStore()
    let games = GameStore()
    let updater = Updater()
    @ObservationIgnored private(set) var controller: ControllerClient!
    @ObservationIgnored let account: AccountManager

    var session: RemoteSession?
    var showingSession = false {
        didSet {
            session?.setHidden(!showingSession)
            DispatchQueue.main.async { [self] in SessionPresenter.sync(self) }
        }
    }
    private(set) var terminals: [TerminalSession] = []
    private(set) var terminal: TerminalSession?
    var showingTerminal = false {
        didSet { DispatchQueue.main.async { [self] in TerminalPresenter.sync(self) } }
    }
    var connectingTerminalCode: String?
    var connectingCode: String?
    var connectError: String?
    var pairingFor: PairingRequest?
    var hostLive: HostLive? {
        didSet {
            let live = hostLive
            Task { @MainActor in self.account.onHostLiveUpdated(live) }
        }
    }
    var toast: Toast?
    var tab: Tab = .connect
    var authModal: AuthModalMode? = nil
    var pendingDeepLink: DeepLinkRequest? = nil

    enum Tab: Hashable { case connect, share, settings }

    struct DeepLinkRequest: Identifiable, Equatable {
        var code: String
        var pairing: String?
        var id: String { code + "/" + (pairing ?? "") }
    }

    enum AuthModalMode: String, Identifiable {
        case login
        case register
        case forgot
        var id: String { rawValue }
    }

    struct PairingRequest: Identifiable {
        var code: String
        var problem: Problem
        var terminal = false
        var viewOnly = false
        var id: String { code + problem.kind + (terminal ? "/terminal" : viewOnly ? "/viewOnly" : "") }
    }

    struct Toast: Equatable, Identifiable {
        var text: String
        var action: String? = nil
        var id = UUID()
        static func == (a: Toast, b: Toast) -> Bool { a.id == b.id }
    }

    @ObservationIgnored var toastAction: (() -> Void)?
    @ObservationIgnored private var phaseWatch: Timer?

    private init() {
        settings = AppSettings.load()
        account = AccountManager(settings: { AppModel.shared.settings }, learnTrust: { server, fp in
            let cur = AppModel.shared.settings
            let curServer = cur.server.trimmingCharacters(in: .whitespaces)
            guard curServer.caseInsensitiveCompare(server) == .orderedSame,
                  cur.fingerprint.trimmingCharacters(in: .whitespaces).isEmpty,
                  cur.learnedFp == nil else { return }
            AppModel.shared.settings.learnTrust(server: server, fp: fp)
        })
        controller = ControllerClient(settings: { AppModel.shared.settings }, learnTrust: { server, fp in
            AppModel.shared.settings.learnTrust(server: server, fp: fp)
        })
        controller.authTokenProvider = { AppModel.shared.account.currentToken }
        controller.onServerMeta = { apiUrl, userId, username in
            Task { @MainActor in
                AppModel.shared.account.onServerMeta(apiUrl: apiUrl, userId: userId, username: username)
            }
        }
        controller.onDeviceStatus = { deviceId, code, online, name, os in
            Task { @MainActor in
                AppModel.shared.account.onDeviceStatus(deviceId: deviceId, code: code, online: online, name: name, os: os)
            }
        }
        account.onAuthTokenForController = { tok in
            AppModel.shared.controller.setAuthToken(tok)
        }
        account.onHostBindingChanged = { _ in
            if AppModel.shared.sharing { HostCommand.send("refreshAuth") }
        }
        hostLive = HostLive.load()
        IPC.observe(IPC.hostLive) { [weak self] in self?.hostLive = HostLive.load() }
        Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in
            guard let self else { return }
            let live = HostLive.load()
            if live != self.hostLive { self.hostLive = live }
        }
    }

    static func deviceName(_ s: AppSettings) -> String {
        let n = s.deviceName.trimmingCharacters(in: .whitespaces)
        return n.isEmpty ? UIDevice.current.name : n
    }

    static var osName: String {
        let d = UIDevice.current
        let name = d.userInterfaceIdiom == .pad ? "iPadOS" : "iOS"
        return "\(name) \(d.systemVersion)"
    }

    static var version: String {
        if let full = Bundle.main.object(forInfoDictionaryKey: "AirhandVersion") as? String, !full.isEmpty, !full.hasPrefix("$(") {
            return full
        }
        return (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? "0"
    }

    func show(_ text: String, action: String? = nil, _ f: (() -> Void)? = nil) {
        toastAction = f
        toast = Toast(text: text, action: action)
    }

    func connect(code: String, pairing: String? = nil, forgetKey: Bool = false, hostKey: String? = nil, resume: String? = nil, viewOnly: Bool? = nil) {
        let only = viewOnly ?? settings.preferViewOnly
        if let s = session {
            if s.code == code, s.requestedViewOnly == only, pairing == nil, s.phase.isActive {
                if s.phase == .live { showingSession = true }
                return
            }
            s.close()
            session = nil
        }
        let saved = devices.get(code)
        let resolvedResume = resume ?? (saved?.resume.isEmpty == false ? saved?.resume : nil)
        let resolvedHostKey = forgetKey ? nil : (hostKey ?? saved?.hostKey)
        let initialPrefs = DevicePrefs.merge(
            local: saved?.prefs,
            cloud: account.resolveCloudPrefs(code: code, hostKey: resolvedHostKey),
        )
        let s = RemoteSession(
            app: self,
            code: code,
            resume: resolvedResume,
            hostKey: resolvedHostKey,
            pairing: pairing,
            initialPrefs: initialPrefs,
            viewOnly: only,
        )
        session = s
        connectingCode = code
        connectError = nil
        s.onPhase = { [weak self, weak s] phase in
            guard let self, let s, self.session === s else { return }
            self.onPhase(s, phase)
        }
        s.start()
    }

    private func onPhase(_ s: RemoteSession, _ phase: RemoteSession.Phase) {
        switch phase {
        case .live:
            connectingCode = nil
            showingSession = true
        case .waitingHost:
            connectingCode = nil
        case .failed(let p):
            connectingCode = nil
            session = nil
            showingSession = false
            if p.needsPairing {
                pairingFor = PairingRequest(code: s.code, problem: p, viewOnly: s.requestedViewOnly)
            } else {
                connectError = Messages.problem(p)
            }
        case .ended(let p):
            if !showingSession {
                session = nil
                connectError = Messages.problem(p)
            }
        case .closed:
            if session === s { session = nil }
            connectingCode = nil
        default: break
        }
    }

    func closeSession() {
        session?.close()
        session = nil
        showingSession = false
        connectingCode = nil
    }

    func showTerminal(_ t: TerminalSession) {
        guard terminals.contains(where: { $0 === t }) else { return }
        terminal = t
        t.presented = true
        showingTerminal = true
    }

    func openTerminal(code: String, pairing: String? = nil, hostKey: String? = nil, resume: String? = nil) {
        if let t = terminals.first(where: { $0.code == code }) {
            if pairing == nil, t.phase.isActive {
                if t.phase == .live || t.presented { showTerminal(t) }
                return
            }
            closeTerminal(t)
        }
        let s = TerminalSession(app: self, code: code, pairing: pairing, knownHostKey: hostKey, knownResume: resume)
        terminals.append(s)
        terminal = s
        connectingTerminalCode = code
        connectError = nil
        s.onPhase = { [weak self, weak s] phase in
            guard let self, let s, self.terminals.contains(where: { $0 === s }) else { return }
            self.onTerminalPhase(s, phase)
        }
        s.start()
    }

    private func onTerminalPhase(_ s: TerminalSession, _ phase: RemoteSession.Phase) {
        switch phase {
        case .live:
            if connectingTerminalCode == s.code { connectingTerminalCode = nil }
            if terminal === s, !s.presented { showTerminal(s) }
        case .waitingHost:
            if connectingTerminalCode == s.code { connectingTerminalCode = nil }
        case .failed(let p):
            closeTerminal(s)
            if p.needsPairing {
                pairingFor = PairingRequest(code: s.code, problem: p, terminal: true)
            } else {
                connectError = Messages.problem(p)
            }
        case .ended(let p):
            if !showingTerminal || terminal !== s {
                closeTerminal(s)
                connectError = Messages.problem(p)
            }
        case .closed:
            closeTerminal(s)
        default: break
        }
    }

    func closeTerminal(_ t: TerminalSession) {
        terminals.removeAll { $0 === t }
        t.close()
        if terminal === t {
            terminal = nil
            showingTerminal = false
        }
        if connectingTerminalCode == t.code { connectingTerminalCode = nil }
    }

    func closeTerminals() {
        for t in terminals { closeTerminal(t) }
    }

    func open(_ url: URL) {
        guard url.scheme == "airhandplus", url.host == "connect" || url.host == "c" else { return }
        let code = Code.parse(url.lastPathComponent) ?? Code.find(url.absoluteString)
        guard let code else { return }
        let pairing = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "pairing" }?.value
            .flatMap { $0.count == 6 && $0.allSatisfy(\.isNumber) ? $0 : nil }
        tab = .connect
        pendingDeepLink = DeepLinkRequest(code: code, pairing: pairing)
    }

    var sharing: Bool { hostLive?.isLive == true }

    func newHostCode() {
        if sharing {
            HostCommand.send("newCode")
        } else {
            SavedHostCode.clear()
            PairingFile.reset()
            show(L.t("settings_code_reset"))
        }
    }

    func forgetPaired() {
        if sharing { HostCommand.send("forgetPaired") } else { PairingFile.forgetPaired() }
    }
}
