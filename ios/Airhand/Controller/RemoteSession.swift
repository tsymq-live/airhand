import CoreGraphics
import Foundation
import Observation
import UIKit

struct CursorState {
    var visible = true
    var image: CGImage? = nil
    var hotX = 0
    var hotY = 0
    var inFrame = false
}

@Observable
final class RemoteSession {
    enum Phase: Equatable {
        case connecting, live, reconnecting(Problem), waitingHost(Problem?), failed(Problem), ended(Problem), closed

        var isActive: Bool {
            switch self {
            case .connecting, .live, .reconnecting, .waitingHost: return true
            default: return false
            }
        }
    }

    let code: String
    private(set) var phase: Phase = .connecting
    var hostName: String
    private(set) var hostOs: String
    private(set) var hello: HostHello?
    private(set) var displays: [DisplayInfo] = []
    private(set) var currentDisplay = 0
    private(set) var encoder: EncoderInfo?
    private(set) var stats: Stats?
    private(set) var notices: [String: Notice] = [:]
    private(set) var videoSize: CGSize?
    private(set) var audioOn: Bool
    private(set) var hostMute: Bool?
    private(set) var hostMuteFailed = false
    private(set) var autoHostMute = false
    private(set) var privacyOnConnect = false
    private(set) var virtualPosition = 0
    private(set) var virtualScale = 0
    @ObservationIgnored private var hostMuteWanted = false
    private(set) var avSyncOn: Bool
    var mouseLock = false
    private(set) var audioError: String?
    private(set) var quality: Quality
    private(set) var safety: String?
    private(set) var guestThrottled = false
    private(set) var micState: String?
    private(set) var micOn = false
    private(set) var privacyState: PrivacyState?
    private(set) var privacyDetail: String?
    private(set) var virtualDisplayState: VirtualDisplayState?
    private(set) var virtualDisplayIndex: Int?
    private(set) var virtualDisplayWidth = 0
    private(set) var virtualDisplayHeight = 0
    private(set) var virtualDisplayDetail: String?
    private(set) var virtualWidth = 0
    private(set) var virtualHeight = 0
    private(set) var matchScreenMode: PhoneScreenMode
    private(set) var activeMatchScreenMode: PhoneScreenMode
    private(set) var screenSizePx: ScreenResolution?
    private(set) var linkedScreenMode: PhoneScreenMode = .off
    private(set) var clipboardSync: Bool
    private(set) var gamepadState: GamepadSupport?
    private(set) var gamepadDetail: String?
    private(set) var gamepadEnabled: Bool
    private(set) var preferredCodec: String?
    private(set) var preferredTouchMode: String?
    @ObservationIgnored var onRumble: ((Int, Int, Int) -> Void)?
    @ObservationIgnored var onReleaseAll: (() -> Void)?
    @ObservationIgnored weak var gamepads: Gamepads?
    @ObservationIgnored var onCursor: ((CursorState) -> Void)?
    @ObservationIgnored var onPhase: ((Phase) -> Void)?
    @ObservationIgnored private(set) var cursor = CursorState()

    var os: OsKind {
        if let p = hello?.platform, p != .unknown { return p }
        return OsKind.of(hostOs)
    }

    let requestedViewOnly: Bool
    var viewOnly: Bool { requestedViewOnly || os == .ios }

    @ObservationIgnored private weak var app: AppModel?
    @ObservationIgnored private let client: ControllerClient
    @ObservationIgnored private let saved: SavedDevice?
    @ObservationIgnored private var resume: String?
    @ObservationIgnored private var hostKey: String?
    @ObservationIgnored private var pairing: String?
    @ObservationIgnored private let wake = NSCondition()
    @ObservationIgnored private var woken = false
    @ObservationIgnored private var closed = false
    @ObservationIgnored private var background = false
    @ObservationIgnored private var hidden = false
    @ObservationIgnored private var connectedOnce = false
    @ObservationIgnored private var handle: Int64 = 0
    @ObservationIgnored private var sid: Int64 = -1
    @ObservationIgnored private var loggedCursorState = false
    @ObservationIgnored private var loggedCursorImage = false
    @ObservationIgnored private var cursorSlots: [Int: CursorState] = [:]
    @ObservationIgnored let sync = AvSync()
    @ObservationIgnored private(set) var decoder: VideoDecoder!
    @ObservationIgnored private var audio: AudioPlayer?
    @ObservationIgnored private let audioLock = NSLock()
    @ObservationIgnored private var mic: MicCapture?
    @ObservationIgnored private var micRequest: UUID?
    @ObservationIgnored private var sender: InputSender!
    @ObservationIgnored private var sentSettings: Quality?
    @ObservationIgnored private var sentAudio = false
    @ObservationIgnored private var privacyPref = false
    @ObservationIgnored private var privacyWanted = false
    @ObservationIgnored private var privacyOverride: Bool?
    @ObservationIgnored private var privacyTimeout: DispatchWorkItem?

    private func watchPrivacy() {
        privacyTimeout?.cancel()
        let expected = privacyState
        let connection = sid
        guard expected == .starting || (expected == nil && privacyWanted) else { return }
        let work = DispatchWorkItem { [weak self] in
            guard let self, !self.closed, self.sid == connection, self.privacyState == expected else { return }
            self.privacyDetail = L.t("privacy_timeout")
            self.privacyState = .failed
            self.privacyWanted = false
            self.app?.show(L.t("privacy_timeout"))
        }
        privacyTimeout = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 15, execute: work)
    }
    @ObservationIgnored private var virtualDisplayPref = false
    @ObservationIgnored private var virtualDisplayTouched = false
    @ObservationIgnored private var virtualDisplayWanted = false
    @ObservationIgnored private var matchScreenPref: PhoneScreenMode?
    @ObservationIgnored private var matchScreenTouched = false
    @ObservationIgnored private var lastSentVirtualRes: ScreenResolution?
    @ObservationIgnored private var screenResWork: DispatchWorkItem?
    @ObservationIgnored private var portraitAuto = PortraitAutoState()
    @ObservationIgnored private var micPref = false
    @ObservationIgnored private var clipboardSyncPref = true
    @ObservationIgnored private var gamepadPref = true
    @ObservationIgnored private var swapCtrlCommandPref: Bool?
    @ObservationIgnored private var preferredDisplayName: String?
    @ObservationIgnored private var prefsUpdatedAt: Int64 = 0
    @ObservationIgnored private var prefsDirtyByUser = false
    @ObservationIgnored private var viewport: VideoFit.Viewport?
    @ObservationIgnored private var zoomWanted: VideoFit.Viewport?
    @ObservationIgnored private var zoomWork: DispatchWorkItem?
    @ObservationIgnored private var frameLimit: (Codec, Int)?
    @ObservationIgnored private var handlerIds: [UUID] = []
    @ObservationIgnored private var grantName = ""
    @ObservationIgnored private var grantOs = ""
    @ObservationIgnored var onClipboardFiles: ((Int64, [JSON]) -> Void)?

    init(app: AppModel, code: String, resume: String?, hostKey: String?, pairing: String?, initialPrefs: DevicePrefs? = nil, viewOnly: Bool = false) {
        self.requestedViewOnly = viewOnly
        self.app = app
        self.client = app.controller
        self.code = code
        self.resume = resume
        self.hostKey = hostKey
        self.pairing = pairing
        let savedDevice = app.devices.get(code)
        saved = savedDevice
        let merged = initialPrefs ?? savedDevice?.prefs
        let initialHostName = savedDevice?.title ?? Code.format(code)
        let initialHostOs = savedDevice?.hostOs ?? ""
        let initialOs = OsKind.of(initialHostOs)
        let isViewOnly = viewOnly || initialOs == .ios
        hostName = initialHostName
        hostOs = initialHostOs
        audioOn = merged?.audio ?? app.settings.audio
        avSyncOn = merged?.avSync ?? app.settings.avSync
        clipboardSyncPref = merged?.clipboardSync ?? true
        clipboardSync = viewOnly ? false : clipboardSyncPref
        gamepadPref = merged?.gamepad ?? true
        gamepadEnabled = viewOnly ? false : gamepadPref
        let initialPreferredCodec = merged?.codec ?? (app.settings.codec.isEmpty ? nil : app.settings.codec)
        preferredCodec = initialPreferredCodec
        preferredTouchMode = merged?.touchMode
        autoHostMute = merged?.autoHostMute == true
        hostMuteWanted = !isViewOnly && merged?.autoHostMute == true
        privacyPref = merged?.autoPrivacy ?? merged?.privacy ?? false
        privacyOnConnect = privacyPref
        virtualScale = merged?.virtualScale ?? 0
        privacyWanted = isViewOnly ? false : privacyPref
        let savedRes = VirtualDisplayRes.sanitize(width: merged?.virtualWidth, height: merged?.virtualHeight)
        virtualDisplayTouched = merged?.virtualDisplay != nil || savedRes != nil
        virtualDisplayPref = merged?.virtualDisplay ?? false
        matchScreenPref = merged?.virtualMatchScreen
        matchScreenTouched = matchScreenPref != nil
        let initialMatch: PhoneScreenMode = isViewOnly ? .off : (matchScreenPref ?? app.settings.matchPhoneScreen)
        matchScreenMode = initialMatch
        activeMatchScreenMode = initialMatch
        screenSizePx = isViewOnly ? nil : ScreenMetrics.initialSizePx()
        let autoStartFromGlobalMatch = matchScreenPref == nil && app.settings.matchPhoneScreen.enabled && !isViewOnly && !initialOs.isPhone
        virtualDisplayWanted = isViewOnly ? false : (virtualDisplayPref || autoStartFromGlobalMatch)
        linkedScreenMode = (!isViewOnly && !initialOs.isPhone && initialMatch.enabled && virtualDisplayWanted) ? initialMatch : .off
        virtualWidth = savedRes?.width ?? 0
        virtualHeight = savedRes?.height ?? 0
        micPref = merged?.mic ?? false
        swapCtrlCommandPref = merged?.swapCtrlCommand
        preferredDisplayName = merged?.displayName
        prefsUpdatedAt = merged?.updatedAt ?? 0
        let fallbackCodec = Self.preferredCodec(local: VideoDecoder.decodable, preferred: Codec.fromWire(initialPreferredCodec))
        if let savedQuality = merged?.quality {
            var q = savedQuality
            if !VideoDecoder.decodable.contains(q.codec) { q.codec = fallbackCodec }
            quality = q
        } else {
            quality = Preset.of(app.settings.preset).quality(fallbackCodec)
        }
        decoder = VideoDecoder(sync: sync, requestKeyframe: { [weak self] in
            self?.command { Commands.keyframe($0) }
        }, onTooLarge: { [weak self] c, w, h in self?.onTooLarge(c, w, h) },
           onRivError: { [weak self] layer in self?.rivError(layer) })
        decoder.onCodecFailed = { [weak self] c in self?.onCodecFailed(c) }
        sender = InputSender { [weak self] events in
            guard let self, !self.viewOnly else { return }
            self.command { Commands.input($0, events) }
        }
    }

    private func syncEffectiveMatchMode() {
        activeMatchScreenMode = portraitAuto.effectiveMatchMode(base: matchScreenMode)
    }

    private func syncLinkedScreenMode() {
        let active = !viewOnly && !os.isPhone && matchScreenMode.enabled &&
            (virtualDisplayState?.active ?? virtualDisplayWanted)
        linkedScreenMode = active ? matchScreenMode : .off
    }

    func phoneResolution(landscape: Bool) -> ScreenResolution? {
        guard let raw = screenSizePx else { return nil }
        let oriented = VirtualDisplayRes.orient(width: raw.width, height: raw.height, landscape: landscape)
        return VirtualDisplayRes.fitScreen(width: oriented.width, height: oriented.height)
    }

    func resolution(for mode: PhoneScreenMode) -> ScreenResolution? {
        switch mode {
        case .off: return nil
        case .landscape: return phoneResolution(landscape: true)
        case .portrait: return phoneResolution(landscape: false)
        }
    }

    func exportPrefs() -> DevicePrefs {
        let hasVirtual = virtualDisplayTouched || virtualDisplayPref || (virtualWidth > 0 && virtualHeight > 0)
        let vRes = hasVirtual ? VirtualDisplayRes.sanitize(width: virtualWidth, height: virtualHeight) : nil
        return DevicePrefs(
            privacy: privacyPref,
            autoHostMute: autoHostMute,
            autoPrivacy: privacyOnConnect,
            virtualScale: virtualScale,
            virtualDisplay: hasVirtual ? virtualDisplayPref : nil,
            virtualWidth: vRes?.width,
            virtualHeight: vRes?.height,
            virtualMatchScreen: matchScreenTouched ? (viewOnly ? matchScreenPref : matchScreenMode) : nil,
            audio: audioOn,
            avSync: avSyncOn,
            mic: micPref,
            clipboardSync: clipboardSyncPref,
            gamepad: gamepadPref,
            quality: quality,
            codec: preferredCodec ?? "",
            swapCtrlCommand: swapCtrlCommandPref,
            displayName: preferredDisplayName,
            touchMode: preferredTouchMode,
            updatedAt: prefsUpdatedAt > 0 ? prefsUpdatedAt : nil
        )
    }

    private func persistPrefs(bumpTimestamp: Bool = true) {
        if bumpTimestamp {
            prefsDirtyByUser = true
            let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
            prefsUpdatedAt = max(nowMs, prefsUpdatedAt + 1)
        }
        let p = exportPrefs()
        let c = code
        let n = grantName.isEmpty ? hostName : grantName
        let o = grantOs.isEmpty ? hostOs : grantOs
        let hk = hostKey
        let r = resume
        let app = self.app
        Task { @MainActor in
            guard let app else { return }
            app.devices.savePrefs(code: c, prefs: p, name: n, os: o, hostKey: hk)
            app.account.syncDevicePrefs(code: c, hostName: n, hostOs: o, hostKey: hk, resume: r, prefs: p)
        }
    }

    private func refreshCloudPrefsBeforeConnect() {
        let sem = DispatchSemaphore(value: 0)
        Task { @MainActor [weak self] in
            guard let self, let app = self.app else {
                sem.signal()
                return
            }
            if app.account.signedIn {
                _ = try? await app.account.refreshDevices()
            }
            self.applyRefreshedCloudPrefs()
            sem.signal()
        }
        _ = sem.wait(timeout: .now() + .milliseconds(800))
    }

    @MainActor
    private func applyRefreshedCloudPrefs() {
        guard !prefsDirtyByUser, !connectedOnce, handle == 0, sid < 0, let app else { return }
        let latest = DevicePrefs.merge(
            local: saved?.prefs,
            cloud: app.account.resolveCloudPrefs(code: code, hostKey: hostKey ?? saved?.hostKey)
        )
        guard let latest, (latest.updatedAt ?? 0) > prefsUpdatedAt else { return }
        prefsUpdatedAt = latest.updatedAt ?? prefsUpdatedAt
        if let mute = latest.autoHostMute {
            autoHostMute = mute
            hostMuteWanted = !viewOnly && mute
        }
        if let scale = latest.virtualScale { virtualScale = scale }
        if let priv = latest.autoPrivacy ?? latest.privacy {
            privacyOnConnect = priv
            privacyPref = priv
            if !viewOnly && privacyOverride == nil { privacyWanted = priv }
        }
        let latestRes = VirtualDisplayRes.sanitize(width: latest.virtualWidth, height: latest.virtualHeight)
        if latest.virtualDisplay != nil || latestRes != nil {
            virtualDisplayTouched = true
            virtualDisplayPref = latest.virtualDisplay ?? virtualDisplayPref
            virtualWidth = latestRes?.width ?? 0
            virtualHeight = latestRes?.height ?? 0
        }
        if let match = latest.virtualMatchScreen {
            matchScreenTouched = true
            matchScreenPref = match
            if !viewOnly { matchScreenMode = match }
        }
        let autoStartFromGlobalMatch = !matchScreenTouched && app.settings.matchPhoneScreen.enabled && !viewOnly && !os.isPhone
        let baseVirtualWanted = viewOnly ? false : (virtualDisplayPref || autoStartFromGlobalMatch)
        let basePrivacyWanted = viewOnly ? false : (privacyOverride ?? privacyPref)
        if portraitAuto.active {
            portraitAuto = portraitAuto.onCloudPrefsRefreshed(
                baseVirtualActive: baseVirtualWanted,
                basePrivacyActive: basePrivacyWanted,
                baseMatchMode: matchScreenMode
            )
            virtualDisplayWanted = portraitAuto.wantsVirtualOnConnect(baseVirtualWanted: baseVirtualWanted)
            privacyWanted = portraitAuto.wantsPrivacyOnConnect(basePrivacyWanted: basePrivacyWanted)
        } else {
            virtualDisplayWanted = baseVirtualWanted
            privacyWanted = basePrivacyWanted
        }
        syncEffectiveMatchMode()
        syncLinkedScreenMode()
        if let audio = latest.audio { audioOn = audio }
        if let avSync = latest.avSync { avSyncOn = avSync }
        if let mic = latest.mic { micPref = mic }
        if let cs = latest.clipboardSync {
            clipboardSyncPref = cs
            if !requestedViewOnly { clipboardSync = cs }
        }
        if let gp = latest.gamepad {
            gamepadPref = gp
            if !requestedViewOnly { gamepadEnabled = gp }
        }
        if let swap = latest.swapCtrlCommand { swapCtrlCommandPref = swap }
        if let codec = latest.codec { preferredCodec = codec }
        if let touch = latest.touchMode { preferredTouchMode = touch }
        if let disp = latest.displayName { preferredDisplayName = disp }
        if let q = latest.quality {
            let fallback = VideoDecoder.decodable.first { Codec.priority.contains($0) } ?? .h264
            var nextQ = q
            if !VideoDecoder.decodable.contains(nextQ.codec) { nextQ.codec = fallback }
            quality = nextQ
        }
    }

    func setTouchMode(_ mode: String) {
        let norm = mode.lowercased()
        guard norm == "trackpad" || norm == "touch" else { return }
        guard preferredTouchMode != norm else { return }
        preferredTouchMode = norm
        persistPrefs()
    }

    func start() {
        handlerIds.append(client.onHostOnline { [weak self] c in if c == self?.code { self?.signal() } })
        var was: ServerState?
        handlerIds.append(client.onServer { [weak self] s in
            if s.isConnected, was?.isConnected != true { self?.signal() }
            was = s
        })
        let t = Thread { [weak self] in self?.run() }
        t.name = "airhand-session"
        t.qualityOfService = .userInteractive
        t.start()
    }

    private func signal() {
        wake.lock()
        woken = true
        wake.broadcast()
        wake.unlock()
    }

    private func sleep(_ seconds: Double) {
        wake.lock()
        if !woken && !closed { _ = wake.wait(until: Date().addingTimeInterval(seconds)) }
        woken = false
        wake.unlock()
    }

    private func main(_ f: @escaping () -> Void) { DispatchQueue.main.async(execute: f) }

    private func setPhase(_ p: Phase) {
        main {
            guard self.phase != .closed || p == .closed else { return }
            self.phase = p
            self.onPhase?(p)
        }
    }

    private func run() {
        client.acquire()
        defer {
            stopAudio()
            client.release()
            if closed { setPhase(.closed) }
        }
        var attempts = 0
        while !closed {
            if let p = waitServer(connectedOnce ? .infinity : 12) {
                setPhase(.failed(p))
                break
            }
            if closed { break }
            if !connectedOnce {
                let signedIn = DispatchQueue.main.sync { self.app?.account.signedIn == true }
                if signedIn { refreshCloudPrefsBeforeConnect() }
            }
            let h = client.handle
            let (settings, privacy, vd, withAudio) = DispatchQueue.main.sync {
                let eligible = !self.viewOnly && !self.os.isPhone
                let wantVirtual = eligible && self.portraitAuto.wantsVirtualOnConnect(baseVirtualWanted: self.virtualDisplayWanted)
                let cfg: VirtualDisplayConfig?
                if wantVirtual {
                    let res = self.effectiveVirtualResolution()
                    self.lastSentVirtualRes = res
                    cfg = VirtualDisplayConfig(on: true, width: res.width, height: res.height, scale: self.virtualScale, position: self.virtualPosition)
                } else {
                    self.lastSentVirtualRes = nil
                    cfg = nil
                }
                let portraitPrivacy = cfg.map {
                    VirtualDisplayRes.needsPortraitPrivacy(width: $0.width, height: $0.height,
                        overrideOn: self.privacyOverride, state: self.privacyState)
                } ?? false
                let wantPriv = eligible && (self.privacyWanted || portraitPrivacy)
                self.portraitAuto = self.portraitAuto.onConnectPrepared(sentVirtual: cfg != nil, sentPrivacy: wantPriv)
                return (self.currentSettings(), wantPriv, cfg, self.audioOn && !self.background)
            }
            sentSettings = settings
            sentAudio = withAudio
            let cmd = Commands.connect(code: code, resume: resume, settings: settings, hostKey: hostKey, pairing: pairing, audio: withAudio,
                                       privacy: privacy, virtualDisplay: vd, viewOnly: requestedViewOnly)
            let r = Json.parse(Native.ctlCall(h, Json.string(cmd))) ?? ["err": ["kind": "failed", "detail": "bad reply"]]
            if closed {
                if let ok = r.obj("ok"), let s = ok.int("sid") { _ = Native.ctlCall(h, Json.string(Commands.disconnect(UInt32(s)))) }
                break
            }
            if let ok = r.obj("ok"), let s = ok.int("sid") {
                attempts = 0
                onConnected(h, ok, UInt32(s))
                guard let end = pump(h, UInt32(s)) else { break }
                sid = -1
                main {
                    self.lastSentVirtualRes = nil
                    self.stats = nil
                    self.stopMic()
                    self.hostMute = nil
                    self.hostMuteFailed = false
                    self.privacyTimeout?.cancel()
                    self.privacyState = nil
                    self.privacyDetail = nil
                    self.virtualDisplayState = nil
                    self.virtualDisplayIndex = nil
                    self.virtualDisplayWidth = 0
                    self.virtualDisplayHeight = 0
                    self.virtualDisplayDetail = nil
                    self.syncLinkedScreenMode()
                }
                decoder.resetStream()
                stopAudio()
                if closed { break }
                if !end.retry {
                    setPhase(connectedOnce ? .ended(end.problem) : .failed(end.problem))
                    break
                }
                setPhase(.reconnecting(end.problem))
                sleep(0.8)
                continue
            }
            let p = Problem.parse(r.obj("err"))
            attempts += 1
            switch p.kind {
            case "hostOffline":
                setPhase(.waitingHost(p))
                sleep(60)
            case "kicked":
                let retryPlain = resume != nil && !connectedOnce
                resume = nil
                if retryPlain { continue }
                setPhase(connectedOnce ? .ended(p) : .failed(p))
                return
            case "notConnected", "serverTimeout", "serverLost":
                if !connectedOnce && attempts >= 3 {
                    setPhase(.failed(p))
                    return
                }
                if connectedOnce { setPhase(.reconnecting(p)) }
                sleep(1.6)
            default:
                setPhase(connectedOnce ? .ended(p) : .failed(p))
                return
            }
        }
    }

    private func waitServer(_ limit: Double) -> Problem? {
        let start = Date()
        while !closed {
            let s = client.state
            switch s {
            case .connected:
                if client.handle != 0 { return nil }
            case .disconnected(let reason):
                if !connectedOnce && ["incompatible", "certMismatch", "failed"].contains(reason.kind) { return reason }
                if Date().timeIntervalSince(start) > limit { return reason }
            case .connecting:
                if Date().timeIntervalSince(start) > limit { return Problem(kind: "serverTimeout") }
            }
            Thread.sleep(forTimeInterval: 0.1)
        }
        return nil
    }

    private func onConnected(_ h: Int64, _ ok: JSON, _ s: UInt32) {
        handle = h
        sid = Int64(s)
        cursorSlots.removeAll()
        loggedCursorState = false
        loggedCursorImage = false
        resume = Resume.fromJson(ok.arr("resume")) ?? resume
        if let k = ok.str("hostKey"), !k.isEmpty { hostKey = k }
        let safety = ok.str("safety")
        let throttled = ok.bool("guestThrottled")
        pairing = nil
        grantName = ok.str("hostName") ?? ""
        grantOs = ok.str("hostOs") ?? ""
        main {
            self.cursor = CursorState()
            self.onCursor?(self.cursor)
            self.guestThrottled = throttled
            self.safety = safety?.isEmpty == false ? safety : nil
            if !self.grantName.isEmpty, self.saved?.alias.isEmpty != false { self.hostName = self.grantName }
            if !self.grantOs.isEmpty { self.hostOs = self.grantOs }
            self.micState = nil
            self.micOn = false
            self.hostMute = nil
            self.hostMuteFailed = false
            self.privacyTimeout?.cancel()
            self.privacyState = nil
            if !self.viewOnly && !self.os.isPhone { self.watchPrivacy() }
            self.privacyDetail = nil
            self.virtualDisplayState = nil
            self.virtualDisplayIndex = nil
            self.virtualDisplayWidth = 0
            self.virtualDisplayHeight = 0
            self.virtualDisplayDetail = nil
            self.gamepadState = nil
            self.gamepadDetail = nil
        }
        if audioOn && !background { startAudio(tell: !sentAudio) } else if sentAudio { command { Commands.audio($0, false) } }
        if background { applyBackground() }
        let syncClip = DispatchQueue.main.sync { self.clipboardSync }
        if !syncClip { command { Commands.clipboardSync($0, false) } }
        Log.info("connected to \(code) (\(grantName), \(grantOs))")
    }

    private func onHello() {
        let c = code
        let n = grantName
        let o = grantOs
        let hk = hostKey
        let r = resume
        Task { @MainActor [weak self] in
            guard let self, let app = self.app else { return }
            let p = self.prefsUpdatedAt > 0 ? self.exportPrefs() : nil
            app.devices.connected(code: c, name: n, os: o, resume: r ?? "", hostKey: hk, prefs: p)
            app.account.syncSavedToCloud(code: c, hostName: n, hostOs: o, hostKey: hk, resume: r, prefs: p)
        }
        connectedOnce = true
        setPhase(.live)
    }

    private func pump(_ h: Int64, _ s: UInt32) -> (problem: Problem, retry: Bool)? {
        while !closed {
            if client.handle != h { return (Problem(kind: "serverLost", detail: "connection restarted"), true) }
            switch Native.ctlPollSession(h, s, 250) {
            case .timeout: continue
            case .gone: return (Problem(kind: "sessionEnded"), true)
            case .data(let b):
                if b.first == UInt8(ascii: "{") {
                    guard let e = Json.parse(b) else { continue }
                    if e.str("type") == "closed" {
                        _ = Native.ctlCall(h, Json.string(Commands.disconnect(s)))
                        return (Problem.parse(e.obj("reason")), (e["retry"] as? Bool) ?? true)
                    }
                    handleEvent(e)
                } else {
                    handlePacket(h, s, b)
                }
            }
        }
        return nil
    }

    private func handlePacket(_ h: Int64, _ s: UInt32, _ b: Data) {
        b.withUnsafeBytes { raw in
            switch Media.kind(raw) {
            case Media.video:
                guard let v = Media.video(raw) else {
                    Native.ctlAckStream(h, s, Media.stream(raw), Media.seq(raw))
                    return
                }
                if v.stream != 0 {
                    Native.ctlAckStream(h, s, v.stream, v.seq)
                    return
                }
                let size = CGSize(width: v.width, height: v.height)
                if videoSizeCache != size {
                    videoSizeCache = size
                    main { self.videoSize = size }
                }
                decoder.submit(VideoPacket(seq: v.seq, key: v.key, codec: v.codec, width: v.width, height: v.height,
                                           ptsUs: v.captureUs, data: b, offset: Media.headerLen(raw)) {
                    Native.ctlAckStream(h, s, v.stream, v.seq)
                })
            case Media.cursor:
                let c = Media.cursor(raw)
                let shape: CursorState?
                if let sh = c.shape {
                    shape = Self.decodeCursor(raw, sh.w, sh.h, sh.hx, sh.hy)
                    cursorSlots[c.slot] = shape
                } else {
                    shape = c.cached ? cursorSlots[c.slot] : nil
                }
                if !loggedCursorState {
                    loggedCursorState = true
                    Log.info("remote cursor visible=\(c.visible) inFrame=\(c.inFrame)")
                }
                if !loggedCursorImage, let image = shape?.image {
                    loggedCursorImage = true
                    Log.info("remote cursor image \(image.width)x\(image.height) slot=\(c.slot)")
                }
                // Publish the image and its hotspot together on the UI thread.
                main {
                    var next = shape ?? (c.shape == nil && !c.cached ? self.cursor : CursorState())
                    next.visible = c.visible
                    next.inFrame = c.inFrame
                    self.cursor = next
                    self.onCursor?(next)
                }
            case Media.audio:
                let hl = Media.headerLen(raw)
                let start = raw[1] & 1 != 0
                let pts = Int64(bitPattern: Media.u64(raw, 16))
                audioLock.lock()
                let a = audio
                audioLock.unlock()
                a?.submit(AudioPacket(start: start, ptsUs: pts, data: b.dropFirst(hl), arrivedNs: Clock.nowNs))
            default: break
            }
        }
    }

    @ObservationIgnored private var videoSizeCache: CGSize?

    private func handleEvent(_ e: JSON) {
        switch e.str("type") {
        case "hello":
            let codecs = e.strings("codecs").compactMap(Codec.fromWire)
            let h = HostHello(hostname: e.str("hostname") ?? "", os: e.str("os") ?? "", version: e.str("version") ?? "",
                              displays: DisplayInfo.parseList(e.arr("displays")), current: e.int("current") ?? 0,
                              codecs: codecs, platform: OsKind.fromWire(e.str("platform")), touch: e.bool("touch"),
                              actions: e.strings("actions").compactMap { SystemAction(rawValue: $0) })
            main {
                self.hello = h
                self.displays = h.displays
                self.currentDisplay = h.current
                if h.platform.isPhone {
                    self.portraitAuto = self.portraitAuto.onIneligible()
                    self.virtualDisplayWanted = false
                    self.privacyWanted = self.privacyPref
                    self.lastSentVirtualRes = nil
                    self.syncEffectiveMatchMode()
                }
                self.syncLinkedScreenMode()
                if !h.hostname.isEmpty, self.saved?.alias.isEmpty != false { self.hostName = h.hostname }
                let best = self.pickCodec(codecs)
                if self.quality.codec != best {
                    var q = self.quality
                    q.codec = best
                    self.setQuality(q, fromUser: false)
                } else {
                    self.refreshSettings()
                }
                if !self.virtualDisplayWanted && self.virtualDisplayState?.active != true,
                   let wanted = self.preferredDisplayName, !wanted.isEmpty,
                   let match = h.displays.first(where: { $0.name == wanted }),
                   match.index != h.current {
                    self.command { Commands.display($0, match.index) }
                }
            }
            onHello()
        case "encoder":
            let info = EncoderInfo(codec: Codec.fromWire(e.str("codec")) ?? .h264, name: e.str("name") ?? "", hardware: e.bool("hardware"),
                                   width: e.int("width") ?? 0, height: e.int("height") ?? 0)
            main { self.encoder = info }
        case "displays":
            let list = DisplayInfo.parseList(e.arr("displays"))
            let cur = e.int("current") ?? 0
            main {
                self.displays = list
                self.currentDisplay = cur
                self.frameLimit = nil
                self.refreshSettings()
            }
        case "stats":
            let st = Stats(fps: e.dbl("fps") ?? 0, kbps: e.dbl("kbps") ?? 0, rttMs: e.dbl("rttMs"), width: e.int("width") ?? 0,
                           height: e.int("height") ?? 0, direct: e.bool("direct"))
            main { self.stats = st }
        case "notice":
            guard let o = e.obj("notice") else { return }
            let n = Notice(kind: o.str("kind") ?? "", detail: o.str("detail"), screen: o.bool("screen"), input: o.bool("input"),
                           active: o.bool("active"))
            main {
                var m = self.notices
                switch n.kind {
                case "captureRecovered": m["capture"] = nil
                case "audioRecovered": m["audio"] = nil
                case "captureFailed": m["capture"] = n
                case "audioFailed": m["audio"] = n
                case "missingPermissions": m["permissions"] = (!n.screen && !n.input) ? nil : n
                case "awdl": m["awdl"] = n.active ? n : nil
                default: m[n.kind] = n
                }
                self.notices = m
            }
        case "clipboard":
            guard !requestedViewOnly else { return }
            if let text = e.str("text"), !text.isEmpty {
                main {
                    guard self.clipboardSync else { return }
                    UIPasteboard.general.string = text
                    self.app?.show(L.t("clipboard_received"))
                }
            }
        case "clipboardFiles":
            guard !requestedViewOnly else { return }
            let items = (e.arr("items") ?? []).compactMap { $0 as? JSON }
            let clip = e.int("clip") ?? 0
            guard handle != 0, sid >= 0, !items.isEmpty else { return }
            guard DispatchQueue.main.sync(execute: { self.clipboardSync }) else { return }
            let r = Json.parse(Native.ctlCall(handle, Json.string(["cmd": "remoteFiles", "sid": sid, "clip": clip])))
            if let key = (r?["ok"] as? NSNumber)?.int64Value {
                main { ClipFiles.received(key: key, items: items) }
            }
        case "fileError":
            Log.warn("a clipboard file couldn't be transferred: \(e.str("name") ?? "") (\(e.str("error") ?? ""))")
        case "mic":
            guard !requestedViewOnly else { return }
            let state = e.str("state")
            main {
                self.micState = state
                if state == "ready" && self.micPref && !self.micOn && !self.background && !self.closed {
                    self.startMic(fromUser: false)
                } else if state != "ready" && state != "preparing" && self.micOn {
                    self.stopMic()
                }
            }
        case "hostMute":
            let on = e.bool("on"), failed = e.bool("failed")
            main {
                guard !self.viewOnly else { return }
                let first = self.hostMute == nil
                self.hostMute = on
                self.hostMuteFailed = failed
                if first && self.hostMuteWanted && !on { self.setHostMute(true) }
                else { self.hostMuteWanted = on }
            }
        case "privacy":
            guard !requestedViewOnly else { return }
            let state = PrivacyState.fromWire(e.str("state"))
            let detail = e.str("detail")
            main {
                let was = self.privacyState
                let previousDetail = self.privacyDetail
                self.privacyState = state
                self.watchPrivacy()
                self.privacyDetail = detail
                let (eff, pendingPriv) = self.applyPortraitHostStatus()
                if eff.privacyOn != true && !pendingPriv {
                    self.privacyWanted = state.active
                }
                if state == .screenOnly, was != state { self.app?.show(L.t("privacy_screen_only")) }
                if state == .failed, was != .failed { self.app?.show(L.t("privacy_failed", detail ?? "—")) }
                if state == .unavailable, detail != nil, was != state || previousDetail != detail {
                    self.app?.show(L.t(self.os == .mac ? "privacy_unavailable_mac" : "privacy_unavailable"))
                }
            }
        case "virtualDisplay":
            guard !requestedViewOnly else { return }
            let state = VirtualDisplayState.fromWire(e.str("state"))
            let disp = e.int("display")
            let w = e.int("width") ?? 0
            let h = e.int("height") ?? 0
            let detail = e.str("detail")
            main {
                let was = self.virtualDisplayState
                let wasActive = was?.active == true
                self.virtualDisplayState = state
                self.virtualDisplayIndex = disp
                self.virtualDisplayWidth = w
                self.virtualDisplayHeight = h
                self.virtualDisplayDetail = detail
                if state.active {
                    self.virtualDisplayWanted = true
                    let effectiveMode = self.activeMatchScreenMode
                    if effectiveMode.enabled,
                       let target = self.resolution(for: effectiveMode),
                       target != self.lastSentVirtualRes,
                       !(state == .on && w == target.width && h == target.height) {
                        self.scheduleMatchScreenSync()
                    }
                } else if state == .unavailable || state == .failed || (wasActive && state == .off) {
                    self.virtualDisplayWanted = false
                    self.lastSentVirtualRes = nil
                }
                _ = self.applyPortraitHostStatus()
                self.syncLinkedScreenMode()
                if state == .failed, was != .failed {
                    self.app?.show(L.t("virtual_failed", detail ?? "—"))
                }
            }
        case "gamepad":
            guard !requestedViewOnly else { return }
            let state = GamepadSupport.fromWire(e.str("state"))
            let detail = e.str("detail")
            main {
                self.gamepadDetail = detail
                self.gamepadState = state
            }
        case "rumble":
            guard !requestedViewOnly else { return }
            onRumble?(e.int("pad") ?? 0, e.int("large") ?? 0, e.int("small") ?? 0)
        default: break
        }
    }

    private func currentSettings() -> Quality {
        var q = quality
        q.maxShort = decodableMaxShort(q)
        q.rivVideoMask = q.codec == .riv ? rivMask : 0
        if background { q.fps = 2 } else if hidden { q.fps = min(q.fps, 5) }
        return q
    }

    private func decodableMaxShort(_ q: Quality) -> Int {
        var s = q.resolutionOverride.flatMap { $0 >= 0 ? $0 : nil } ?? q.maxShort
        if (q.resolutionOverride ?? -1) < 0, let d = displays.first(where: { $0.index == currentDisplay }), let viewport {
            s = viewport.limit(d.width, d.height, cap: s, auto: q.resolutionOverride == -1 || (q.maxShort > 0 && Preset.match(q) != nil))
        }
        if let (c, limit) = frameLimit, c == q.codec { s = VideoFit.stricter(s, limit) }
        return s
    }

    private func onTooLarge(_ c: Codec, _ w: Int, _ h: Int) {
        main {
            let short = min(w, h)
            let limit = short > 1440 ? 1440 : (short > 1080 ? 1080 : 720)
            self.frameLimit = (c, limit)
            Log.info("\(w)x\(h) doesn't fit the \(c.label) decoder, asking for a short side of at most \(limit)")
            self.refreshSettings()
        }
    }

    private func refreshSettings() {
        if currentSettings() != sentSettings { sendSettings() }
    }

    private func sendSettings() {
        let s = currentSettings()
        sentSettings = s
        command { Commands.settings($0, s) }
    }

    func command(_ make: @escaping (UInt32) -> JSON) {
        let h = handle
        let s = sid
        guard h != 0, s >= 0, !closed else { return }
        let cmd = make(UInt32(s))
        let r = Native.ctlCall(h, Json.string(cmd))
        if r.contains("\"err\"") { Log.warn("\(cmd.str("cmd") ?? "?") failed: \(r)") }
    }

    func input(_ events: [JSON], now: Bool = true) {
        guard !viewOnly, phase == .live else { return }
        sender.send(events, now: now)
        if events.contains(where: { $0.str("type") == "releaseAll" }) { onReleaseAll?() }
    }

    func gamepad(_ events: [JSON], now: Bool) {
        if phase == .live, !viewOnly, gamepadEnabled { sender.send(events, now: now) }
    }

    func setGamepadEnabled(_ on: Bool) {
        guard !viewOnly, on != gamepadEnabled else { return }
        if !on, phase == .live, gamepadState != nil {
            sender.send((0..<Gamepads.maxPads).map { Input.gamepadRemoved($0) }, now: true)
        }
        gamepadEnabled = on
        gamepadPref = on
        persistPrefs()
    }

    func setQuality(_ q: Quality, fromUser: Bool = true) {
        quality = q
        sendSettings()
        if fromUser { persistPrefs() }
    }

    func setViewport(size: CGSize, zoom: CGFloat) {
        guard size.width > 0, size.height > 0 else { return }
        let want = VideoFit.Viewport(size: size, zoom: zoom)
        if want == zoomWanted { return }
        zoomWanted = want
        zoomWork?.cancel()
        let w = DispatchWorkItem { [weak self] in
            self?.viewport = want
            self?.refreshSettings()
        }
        zoomWork = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4, execute: w)
    }

    @ObservationIgnored private var rivMask = VideoDecoder.rivMask
    private var failedDecoders: Set<Codec> = []

    var usableCodecs: [Codec] {
        Codec.priority.filter {
            (hello?.codecs ?? []).contains($0) && VideoDecoder.decodable.contains($0) && !failedDecoders.contains($0)
        }
    }

    static func preferredCodec(local: [Codec], host: [Codec]? = nil, preferred: Codec?) -> Codec {
        let usable = Codec.priority.filter { local.contains($0) && (host?.contains($0) ?? true) }
        if let p = preferred, usable.contains(p) { return p }
        return usable.first ?? .h264
    }

    private func pickCodec(_ host: [Codec]) -> Codec {
        let local = VideoDecoder.decodable.filter { !failedDecoders.contains($0) }
        return Self.preferredCodec(local: local, host: host, preferred: Codec.fromWire(preferredCodec))
    }

    private func onCodecFailed(_ c: Codec) {
        main {
            guard c != .h264, self.failedDecoders.insert(c).inserted else { return }
            Log.warn("\(c.label) decoder failed repeatedly before first frame, falling back")
            if let host = self.hello?.codecs {
                let next = self.pickCodec(host)
                if self.quality.codec != next {
                    var q = self.quality
                    q.codec = next
                    self.setQuality(q, fromUser: false)
                }
            }
        }
    }

    private func rivError(_ layer: Codec?) {
        main {
            guard self.quality.codec == .riv else { return }
            if let layer {
                self.rivMask &= ~layer.rivBit
                self.refreshSettings()
            } else {
                self.onCodecFailed(.riv)
            }
        }
    }

    func setCodec(_ c: Codec?) {
        if c == .riv || c == nil {
            failedDecoders.remove(.riv)
            rivMask = VideoDecoder.rivMask
            decoder.retryRiv()
            refreshSettings()
        }
        preferredCodec = c?.wire ?? ""
        if let host = hello?.codecs {
            let next = pickCodec(host)
            if quality.codec != next {
                var q = quality
                q.codec = next
                setQuality(q, fromUser: false)
            }
        }
        persistPrefs()
    }

    func selectDisplay(_ index: Int) {
        if index != virtualDisplayIndex,
           let name = displays.first(where: { $0.index == index })?.name,
           !name.isEmpty {
            preferredDisplayName = name
        }
        command { Commands.display($0, index) }
        persistPrefs()
    }

    func setAutoHostMute(_ on: Bool) {
        guard !viewOnly, hostMute != nil else { return }
        autoHostMute = on
        persistPrefs()
    }

    func setHostMute(_ on: Bool) {
        guard !viewOnly, hostMute != nil else { return }
        hostMuteWanted = on
        command { Commands.hostMute($0, on) }
    }

    func setAudio(_ on: Bool) {
        audioOn = on
        if on { startAudio() } else { stopAudio() }
        persistPrefs()
    }

    func setAvSync(_ on: Bool) {
        avSyncOn = on
        audioLock.lock()
        let playing = audio != nil
        audioLock.unlock()
        sync.setEnabled(on && playing)
        decoder.refreshTiming()
        persistPrefs()
    }

    private func startAudio(tell: Bool = true) {
        audioLock.lock()
        guard !closed, !background, audioOn else { audioLock.unlock(); return }
        if audio == nil {
            let token = sync.reset()
            do {
                let player = try AudioPlayer(sync: sync, token: token) { [weak self] player, error in
                    // 引擎启停和换设备的结果异步回到主线程，忽略重连前的旧播放器。
                    guard let self, self.audioLock.withLock({ self.audio === player }) else { return }
                    self.audioError = error
                }
                audio = player
                sync.setEnabled(avSyncOn)
                AudioIO.shared.start(player)
            } catch {
                // 初始化失败不能同步回调再取 audioLock，否则连收画面的线程也会卡住。
                sync.setEnabled(false)
                audioLock.unlock()
                decoder.refreshTiming()
                main { self.audioError = String(describing: error) }
                command { Commands.audio($0, false) }
                return
            }
        }
        audioLock.unlock()
        if tell { command { Commands.audio($0, true) } }
    }

    private func stopAudio() {
        command { Commands.audio($0, false) }
        audioLock.lock()
        let a = audio
        audio = nil
        _ = sync.reset()
        audioLock.unlock()
        a?.release()
        sync.setEnabled(false)
        decoder.refreshTiming()
        main {
            if self.audioLock.withLock({ self.audio == nil }) { self.audioError = nil }
        }
    }

    func setMic(_ on: Bool) {
        if on && viewOnly { return }
        if on == micOn && micRequest == nil { return }
        if on {
            guard micState == "ready" else {
                app?.show(L.t(micState == "busy" ? "mic_busy" : "mic_unavailable"))
                return
            }
            startMic(fromUser: true)
        } else {
            micPref = false
            persistPrefs()
            stopMic()
        }
    }

    private func startMic(fromUser: Bool) {
        guard micRequest == nil, mic == nil else { return }
        let request = UUID()
        micRequest = request
        MicCapture.requestPermission { [weak self] granted in
            guard let self, self.micRequest == request else { return }
            self.micRequest = nil
            guard !self.closed, !self.background, !self.viewOnly, self.phase == .live, self.micState == "ready" else { return }
            guard granted else {
                if fromUser {
                    self.micPref = false
                    self.app?.show(L.t("mic_denied"))
                }
                return
            }
            let h = self.handle
            let s = self.sid
            guard h != 0, s >= 0 else { return }
            self.command { Commands.mic($0, true) }
            let m = MicCapture(onFailure: { [weak self] capture in
                guard let self, self.mic === capture else { return }
                self.stopMic()
                self.app?.show(L.t("mic_unavailable"))
            }) { packet in Native.ctlMic(h, UInt32(s), packet) }
            do {
                try m.start()
                self.mic = m
                self.micOn = true
                self.micPref = true
                if fromUser { self.persistPrefs() }
                self.app?.show(L.t("mic_on_toast"))
            } catch {
                Log.warn("can't start the microphone: \(error)")
                self.command { Commands.mic($0, false) }
                if fromUser {
                    self.micPref = false
                    self.app?.show(L.t("mic_unavailable"))
                }
            }
        }
    }

    private func stopMic() {
        micRequest = nil
        let m = mic
        mic = nil
        m?.stop()
        if micOn || m != nil { command { Commands.mic($0, false) } }
        micOn = false
    }

    private func sendPrivacy(_ on: Bool) {
        guard privacyState != nil, handle != 0, sid >= 0, !closed else { return }
        command { Commands.privacy($0, on) }
        privacyDetail = nil
        privacyState = on ? .starting : .off
        watchPrivacy()
    }

    private func effectiveVirtualResolution() -> ScreenResolution {
        if let res = resolution(for: activeMatchScreenMode) {
            return res
        }
        return ScreenResolution(width: virtualWidth, height: virtualHeight)
    }

    private func applyPortraitEffect(_ effect: PortraitAutoEffect) {
        if effect.privacyOn == false { sendPrivacy(false) }
        if let vdOn = effect.virtualDisplayOn { sendVirtualDisplay(vdOn) }
        if effect.privacyOn == true { sendPrivacy(true) }
    }

    private func applyPortraitHostStatus() -> (PortraitAutoEffect, Bool) {
        let eligible = !viewOnly && !os.isPhone
        let (next, effect) = portraitAuto.onHostStatus(
            eligible: eligible,
            virtualState: virtualDisplayState,
            privacyState: privacyOverride == false ? .notAllowed : privacyState
        )
        portraitAuto = next
        syncEffectiveMatchMode()
        if effect.virtualDisplayOn == true { virtualDisplayWanted = true }
        if effect.privacyOn == true { privacyWanted = true }
        applyPortraitEffect(effect)
        return (effect, next.pendingPrivacySync)
    }

    func setPortraitMode(_ portrait: Bool) {
        guard !viewOnly else { return }
        let eligible = !os.isPhone
        let currentVdActive = virtualDisplayWanted || virtualDisplayState?.active == true
        let currentPrivActive = privacyWanted || privacyState?.active == true
        let (next, effect) = portraitAuto.onOrientationChanged(
            portrait: portrait,
            eligible: eligible,
            currentVirtualActive: currentVdActive,
            currentPrivacyActive: currentPrivActive,
            baseMatchMode: matchScreenMode,
            virtualState: virtualDisplayState,
            privacyState: privacyOverride == false ? .notAllowed : privacyState
        )
        portraitAuto = next
        syncEffectiveMatchMode()
        if portrait {
            if next.active && (next.ownsVirtualEnable || next.ownsVirtualResolution) {
                virtualDisplayWanted = true
            }
            if next.active && next.ownsPrivacyEnable {
                privacyWanted = true
            }
        } else {
            if effect.privacyOn == false { privacyWanted = false }
            if effect.virtualDisplayOn == false { virtualDisplayWanted = false }
        }
        if effect.virtualDisplayOn != nil {
            screenResWork?.cancel()
            screenResWork = nil
        }
        applyPortraitEffect(effect)
        syncLinkedScreenMode()
    }

    func setVirtualPosition(_ side: Int) {
        guard !viewOnly, (0...4).contains(side) else { return }
        virtualPosition = side
        if virtualDisplayState == .on { sendVirtualDisplay(true, force: true) }
    }

    func setVirtualScale(_ scale: Int) {
        guard !viewOnly, scale != virtualScale else { return }
        virtualScale = scale
        persistPrefs()
        if virtualDisplayState == .on { sendVirtualDisplay(true, force: true) }
    }

    func setPrivacyOnConnect(_ on: Bool) {
        guard !viewOnly else { return }
        privacyOnConnect = on
        persistPrefs()
    }

    private func sendVirtualDisplay(_ on: Bool, force: Bool = false) {
        guard virtualDisplayState != nil, handle != 0, sid >= 0, !closed else { return }
        screenResWork?.cancel()
        screenResWork = nil
        if on {
            let res = effectiveVirtualResolution()
            if !force && virtualDisplayState == .on &&
                res.width > 0 && res.height > 0 &&
                virtualDisplayWidth == res.width && virtualDisplayHeight == res.height {
                lastSentVirtualRes = res
                return
            }
            lastSentVirtualRes = res
            let scale = virtualScale, side = virtualPosition
            command { Commands.virtualDisplay($0, on: true, width: res.width, height: res.height, scale: scale, position: side) }
            virtualDisplayDetail = nil
            virtualDisplayState = .starting
        } else {
            lastSentVirtualRes = nil
            command { Commands.virtualDisplay($0, on: false, width: 0, height: 0) }
            virtualDisplayDetail = nil
            virtualDisplayState = .off
            virtualDisplayIndex = nil
            virtualDisplayWidth = 0
            virtualDisplayHeight = 0
        }
    }

    func setPrivacy(_ on: Bool) {
        guard !viewOnly else { return }
        if let s = privacyState, !s.usable { return }
        portraitAuto = portraitAuto.onManualPrivacy(on: on)
        syncEffectiveMatchMode()
        privacyOverride = on
        privacyPref = on
        privacyWanted = on
        sendPrivacy(on)
        persistPrefs()
    }

    private func requestPortraitPrivacy() {
        guard !os.isPhone else { return }
        let res = effectiveVirtualResolution()
        guard VirtualDisplayRes.needsPortraitPrivacy(width: res.width, height: res.height,
            overrideOn: privacyOverride, state: privacyState) else { return }
        privacyWanted = true
        sendPrivacy(true)
    }

    func setMatchScreenMode(_ mode: PhoneScreenMode, activate: Bool) {
        guard !viewOnly else { return }
        if mode.enabled {
            guard virtualDisplayState != .unavailable, !os.isPhone else { return }
        }
        screenResWork?.cancel()
        screenResWork = nil
        portraitAuto = portraitAuto.onManualMatchScreenMode(activate: activate)
        let changed = matchScreenMode != mode ||
            !matchScreenTouched ||
            (activate && (!virtualDisplayPref || !virtualDisplayWanted || !virtualDisplayTouched))
        matchScreenMode = mode
        matchScreenTouched = true
        syncEffectiveMatchMode()
        if activate {
            virtualDisplayPref = true
            virtualDisplayWanted = true
            virtualDisplayTouched = true
            syncLinkedScreenMode()
            sendVirtualDisplay(true)
            requestPortraitPrivacy()
        } else {
            syncLinkedScreenMode()
        }
        if changed { persistPrefs() }
    }

    func updateScreenSize(width: Int, height: Int) {
        guard !viewOnly, width > 0, height > 0 else { return }
        let canonical = VirtualDisplayRes.orient(width: width, height: height, landscape: true)
        guard screenSizePx != canonical else { return }
        screenSizePx = canonical
        scheduleMatchScreenSync()
    }

    private func scheduleMatchScreenSync() {
        screenResWork?.cancel()
        screenResWork = nil
        let effectiveMode = activeMatchScreenMode
        guard effectiveMode.enabled, virtualDisplayWanted, !os.isPhone,
              let state = virtualDisplayState, state.usable,
              let target = resolution(for: effectiveMode) else {
            return
        }
        if state == .on && virtualDisplayWidth == target.width && virtualDisplayHeight == target.height {
            lastSentVirtualRes = target
            return
        }
        guard target != lastSentVirtualRes || !state.active else { return }
        let work = DispatchWorkItem { [weak self] in
            guard let self, !self.closed else { return }
            let currentMode = self.activeMatchScreenMode
            guard currentMode.enabled, self.virtualDisplayWanted, !self.os.isPhone,
                  let st = self.virtualDisplayState, st.usable,
                  let current = self.resolution(for: currentMode), current == target,
                  current != self.lastSentVirtualRes || !st.active else {
                return
            }
            self.sendVirtualDisplay(true)
        }
        screenResWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35, execute: work)
    }

    func setVirtualDisplay(_ on: Bool, width: Int? = nil, height: Int? = nil) {
        if !on && privacyState?.active == true { return }
        guard !viewOnly else { return }
        if on && virtualDisplayState == .unavailable { return }
        screenResWork?.cancel()
        screenResWork = nil
        let hasExplicitSize = width != nil && height != nil
        portraitAuto = portraitAuto.onManualVirtualDisplay(on: on, hasExplicitSize: hasExplicitSize)
        if let width, let height {
            if matchScreenMode.enabled {
                matchScreenMode = .off
                matchScreenTouched = true
            }
            let clamped = VirtualDisplayRes.clamp(width: width, height: height)
            virtualWidth = clamped.width
            virtualHeight = clamped.height
        }
        if !on && matchScreenMode.enabled {
            matchScreenTouched = true
        }
        syncEffectiveMatchMode()
        virtualDisplayPref = on
        virtualDisplayWanted = on
        virtualDisplayTouched = true
        syncLinkedScreenMode()
        sendVirtualDisplay(on)
        if on { requestPortraitPrivacy() }
        persistPrefs()
    }

    func setVirtualResolution(width: Int, height: Int) {
        guard !viewOnly else { return }
        let wasMatching = matchScreenMode.enabled
        screenResWork?.cancel()
        screenResWork = nil
        portraitAuto = portraitAuto.onManualVirtualResolution()
        if wasMatching {
            matchScreenMode = .off
            matchScreenTouched = true
            if virtualDisplayWanted || virtualDisplayState?.active == true {
                virtualDisplayPref = true
                virtualDisplayWanted = true
            }
        }
        let clamped = VirtualDisplayRes.clamp(width: width, height: height)
        let changed = virtualWidth != clamped.width || virtualHeight != clamped.height || !virtualDisplayTouched
        virtualWidth = clamped.width
        virtualHeight = clamped.height
        virtualDisplayTouched = true
        syncEffectiveMatchMode()
        syncLinkedScreenMode()
        if virtualDisplayWanted || virtualDisplayState?.active == true {
            sendVirtualDisplay(true)
        }
        if changed || wasMatching { persistPrefs() }
    }

    func setClipboardSync(_ on: Bool) {
        guard !viewOnly, clipboardSync != on else { return }
        clipboardSync = on
        clipboardSyncPref = on
        command { Commands.clipboardSync($0, on) }
        persistPrefs()
    }

    func system(_ a: SystemAction) {
        if hello?.actions.contains(a) == true { input([Input.system(a)]) }
    }

    func sendClipboard(_ text: String) {
        guard !viewOnly, !text.isEmpty else { return }
        command { Commands.clipboard($0, text) }
    }

    func typeText(_ text: String) {
        var rest = Substring(text)
        while !rest.isEmpty {
            let chunk = rest.prefix(512)
            input([Input.text(String(chunk))])
            rest = rest.dropFirst(chunk.count)
        }
    }

    func offerFiles(_ files: ClipFiles.OfferedFiles) -> Bool {
        let h = handle
        let s = sid
        guard !viewOnly, h != 0, s >= 0, !closed else {
            files.closeAll()
            return false
        }
        let r = Native.ctlOfferFiles(h, UInt32(s), files.metaJson, files.fds)
        return !r.contains("\"err\"")
    }

    func retryNow() { signal() }

    func setHidden(_ h: Bool) {
        if hidden == h { return }
        hidden = h
        sendSettings()
    }

    func setBackground(_ bg: Bool) {
        if background == bg { return }
        background = bg
        applyBackground()
    }

    private func applyBackground() {
        sendSettings()
        if background {
            stopAudio()
            stopMic()
        } else if audioOn {
            startAudio()
        }
        if !background { decoder.restart() }
    }

    func close() {
        if closed { return }
        closed = true
        screenResWork?.cancel()
        screenResWork = nil
        zoomWork?.cancel()
        zoomWork = nil
        let c = code
        let account = app?.account
        Task { @MainActor in
            account?.flushDevicePrefs(code: c)
        }
        signal()
        handlerIds.forEach { client.removeHandler($0) }
        let h = handle
        let s = sid
        if h != 0, s >= 0 {
            DispatchQueue.global().async { _ = Native.ctlCall(h, Json.string(Commands.disconnect(UInt32(s)))) }
        }
        stopMic()
        stopAudio()
        decoder.release()
        if case .failed = phase {} else { phase = .closed }
    }

    static func decodeCursor(_ b: UnsafeRawBufferPointer, _ w: Int, _ h: Int, _ hx: Int, _ hy: Int) -> CursorState? {
        let o = Media.headerLen(b)
        guard o > 0, w > 0, h > 0, w <= 512, h <= 512,
              Int64(b.count) - Int64(o) >= Int64(w) * Int64(h) * 4,
              let base = b.baseAddress else { return nil }
        var left = w, top = h, right = -1, bottom = -1
        for i in 0..<(w * h) where b[o + i * 4 + 3] != 0 {
            left = min(left, i % w)
            top = min(top, i / w)
            right = max(right, i % w)
            bottom = i / w
        }
        guard right >= left else { return nil }
        let data = Data(bytes: base.advanced(by: o), count: w * h * 4)
        guard let provider = CGDataProvider(data: data as CFData) else { return nil }
        guard let image = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
                       space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                       provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent),
              let cropped = image.cropping(to: CGRect(x: left, y: top, width: right - left + 1, height: bottom - top + 1))
        else { return nil }
        return CursorState(image: cropped, hotX: hx - left, hotY: hy - top)
    }
}

enum VideoFit {
    struct Viewport: Equatable {
        let size: CGSize
        let zoom: CGFloat

        func limit(_ srcW: Int, _ srcH: Int, cap: Int, auto: Bool) -> Int {
            let short = min(srcW, srcH)
            guard short > 0, size.width > 0, size.height > 0 else { return cap }
            if zoom > 1 {
                let need = VideoFit.zoomMaxShort(srcW, srcH, size.width * zoom, size.height * zoom)
                return auto && cap == 0 ? need : VideoFit.looser(cap, need)
            }
            let scale = min(size.width / CGFloat(srcW), size.height / CGFloat(srcH))
            guard auto, scale < 1 else { return cap }
            return VideoFit.stricter(cap, max(360, Int(CGFloat(short) * scale + 1e-6)))
        }
    }

    static let zoomSteps = [720, 1080, 1440, 2160]

    static func zoomMaxShort(_ srcW: Int, _ srcH: Int, _ shownW: CGFloat, _ shownH: CGFloat) -> Int {
        let short = min(srcW, srcH)
        guard short > 0, shownW > 0, shownH > 0 else { return 0 }
        let need = CGFloat(short) * min(shownW / CGFloat(srcW), shownH / CGFloat(srcH)) / 1.04
        guard let step = zoomSteps.first(where: { CGFloat($0) >= need }) else { return 0 }
        return step >= short ? 0 : step
    }

    static func stricter(_ a: Int, _ b: Int) -> Int { a == 0 ? b : (b == 0 ? a : min(a, b)) }
    static func looser(_ a: Int, _ b: Int) -> Int { (a == 0 || b == 0) ? 0 : max(a, b) }
}

enum ScreenMetrics {
    private static func activeWindowScene() -> UIWindowScene? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
    }

    static func initialSizePx() -> ScreenResolution? {
        let scene = activeWindowScene()
        let screen = scene?.screen ?? UIScreen.main
        var rawW = 0
        var rawH = 0
        if UIDevice.current.userInterfaceIdiom == .phone {
            rawW = Int(screen.nativeBounds.width.rounded())
            rawH = Int(screen.nativeBounds.height.rounded())
            if rawW <= 0 || rawH <= 0 {
                rawW = Int((screen.bounds.width * screen.scale).rounded())
                rawH = Int((screen.bounds.height * screen.scale).rounded())
            }
        } else {
            let bounds = scene?.keyWindow?.bounds ?? screen.bounds
            rawW = Int((bounds.width * screen.scale).rounded())
            rawH = Int((bounds.height * screen.scale).rounded())
        }
        guard rawW > 0, rawH > 0 else { return nil }
        return VirtualDisplayRes.orient(width: rawW, height: rawH, landscape: true)
    }

    static func sessionSizePx(for view: UIView) -> ScreenResolution? {
        guard view.bounds.width > 0, view.bounds.height > 0 else { return nil }
        let screen = view.window?.screen ?? UIScreen.main
        var rawW = 0
        var rawH = 0
        if UIDevice.current.userInterfaceIdiom == .phone {
            rawW = Int(screen.nativeBounds.width.rounded())
            rawH = Int(screen.nativeBounds.height.rounded())
        }
        if rawW <= 0 || rawH <= 0 {
            rawW = Int((view.bounds.width * screen.scale).rounded())
            rawH = Int((view.bounds.height * screen.scale).rounded())
        }
        guard rawW > 0, rawH > 0 else { return nil }
        return VirtualDisplayRes.orient(width: rawW, height: rawH, landscape: true)
    }
}
