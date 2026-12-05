import Foundation
import Observation
import UIKit

@Observable
final class TerminalSession {
    enum TermState { case opening, open, exited, failed }

    struct TermError: Equatable {
        var error: String
        var detail: String?
    }

    enum Gesture { case tap, longPress, bell }

    let code: String
    private(set) var phase: RemoteSession.Phase = .connecting
    private(set) var hostName: String
    private(set) var hostOs: String
    private(set) var platform: OsKind = .unknown
    private(set) var rttMs: Double?
    private(set) var safety: String?
    private(set) var guestThrottled = false
    private(set) var termState: TermState = .opening
    private(set) var exitCode: Int?
    private(set) var termError: TermError?
    private(set) var fontSize: Int
    private(set) var web: TerminalWebView

    @ObservationIgnored var onPhase: ((RemoteSession.Phase) -> Void)?
    @ObservationIgnored var onGesture: ((Gesture) -> Void)?

    var os: OsKind { platform != .unknown ? platform : OsKind.of(hostOs) }

    @ObservationIgnored private weak var app: AppModel?
    @ObservationIgnored private let client: ControllerClient
    @ObservationIgnored private let saved: SavedDevice?
    @ObservationIgnored private var resume: String?
    @ObservationIgnored private var hostKey: String?
    @ObservationIgnored private var pairing: String?
    @ObservationIgnored private let wake = NSCondition()
    @ObservationIgnored private var woken = false
    @ObservationIgnored private var closed = false
    @ObservationIgnored private var connectedOnce = false
    @ObservationIgnored private var handle: Int64 = 0
    @ObservationIgnored private var sid: Int64 = -1
    @ObservationIgnored private var handlerIds: [UUID] = []

    @ObservationIgnored private var termId = 0
    @ObservationIgnored private var token: String?
    @ObservationIgnored private var received: Int64 = 0
    @ObservationIgnored private var cols = 0
    @ObservationIgnored private var rows = 0
    @ObservationIgnored private var openTimeout: DispatchWorkItem?
    @ObservationIgnored private var inset = 0
    @ObservationIgnored private var redraw = false

    private static let settings = Quality(fps: 30, kbps: 4000, maxShort: 1080, adaptive: true, codec: .h264)
    static let maxPaste = 512 * 1024
    private static let inputChunk = 16 * 1024
    private static let copyLines = 2000
    static let fontRange = 8...28

    init(app: AppModel, code: String, pairing: String?, knownHostKey: String? = nil, knownResume: String? = nil) {
        self.app = app
        self.client = app.controller
        self.code = code
        self.pairing = pairing
        saved = app.devices.get(code)
        resume = knownResume ?? (saved?.resume.isEmpty == false ? saved?.resume : nil)
        hostKey = knownHostKey ?? saved?.hostKey
        hostName = saved?.title ?? Code.format(code)
        hostOs = saved?.hostOs ?? ""
        let font = min(max(app.settings.terminalFont, Self.fontRange.lowerBound), Self.fontRange.upperBound)
        fontSize = font
        web = TerminalWebView(fontSize: font)
        wire(web)
    }

    private func wire(_ w: TerminalWebView) {
        w.onMessage = { [weak self] m in self?.pageMessage(m) }
        w.onGone = { [weak self] in self?.pageGone() }
    }

    func start() {
        handlerIds.append(client.onHostOnline { [weak self] c in if c == self?.code { self?.signal() } })
        var was: ServerState?
        handlerIds.append(client.onServer { [weak self] s in
            if s.isConnected, was?.isConnected != true { self?.signal() }
            was = s
        })
        let t = Thread { [weak self] in self?.run() }
        t.name = "airhand-terminal"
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

    private func ui(_ f: @escaping () -> Void) {
        DispatchQueue.main.async { if !self.closed { f() } }
    }

    private func setPhase(_ p: RemoteSession.Phase) {
        DispatchQueue.main.async {
            guard self.phase != .closed || p == .closed else { return }
            self.phase = p
            self.onPhase?(p)
        }
    }

    private func run() {
        client.acquire()
        defer {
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
            let h = client.handle
            let cmd = Commands.connect(code: code, resume: resume, settings: Self.settings, hostKey: hostKey, pairing: pairing,
                                       audio: false, terminal: true)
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
                DispatchQueue.main.async { self.rttMs = nil }
                if closed { break }
                if !end.retry {
                    if end.problem.kind == "kicked" || end.problem.kind == "codeChanged" {
                        resume = nil
                        ui { self.token = nil }
                    }
                    setPhase(.ended(end.problem))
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
            switch client.state {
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
        resume = Resume.fromJson(ok.arr("resume")) ?? resume
        if let k = ok.str("hostKey"), !k.isEmpty { hostKey = k }
        pairing = nil
        connectedOnce = true
        let throttled = ok.bool("guestThrottled")
        let safety = ok.str("safety")
        let name = ok.str("hostName") ?? ""
        let os = ok.str("hostOs") ?? ""
        let r = resume ?? ""
        let key = hostKey
        ui {
            self.guestThrottled = throttled
            self.safety = safety?.isEmpty == false ? safety : nil
            if !name.isEmpty, self.saved?.alias.isEmpty != false { self.hostName = name }
            if !os.isEmpty { self.hostOs = os }
            self.app?.devices.connected(code: self.code, name: name, os: os, resume: r, hostKey: key)
            Task { @MainActor in
                self.app?.account.syncSavedToCloud(
                    code: self.code,
                    hostName: name,
                    hostOs: os,
                    hostKey: key,
                    resume: r.isEmpty ? nil : r,
                )
            }
            self.openTerminal()
        }
        setPhase(.live)
        Log.info("terminal session connected to \(code) (\(name), \(os))")
    }

    private func pump(_ h: Int64, _ s: UInt32) -> (problem: Problem, retry: Bool)? {
        while !closed {
            if client.handle != h { return (Problem(kind: "serverLost", detail: "connection restarted"), true) }
            switch Native.ctlPollSession(h, s, 250) {
            case .timeout: continue
            case .gone: return (Problem(kind: "sessionEnded"), true)
            case .data(let b):
                guard b.first == UInt8(ascii: "{"), let e = Json.parse(b) else { continue }
                if e.str("type") == "closed" {
                    _ = Native.ctlCall(h, Json.string(Commands.disconnect(s)))
                    return (Problem.parse(e.obj("reason")), (e["retry"] as? Bool) ?? true)
                }
                handleEvent(e)
            }
        }
        return nil
    }

    private func handleEvent(_ e: JSON) {
        switch e.str("type") {
        case "hello":
            let p = OsKind.fromWire(e.str("platform"))
            let name = e.str("hostname") ?? ""
            ui {
                self.platform = p
                self.web.call("windows", p == .windows)
                if !name.isEmpty, self.saved?.alias.isEmpty != false { self.hostName = name }
            }
        case "stats":
            let rtt = e.dbl("rttMs")
            ui { self.rttMs = rtt }
        case "terminalOpened":
            let term = e.int("term") ?? 0
            let tok = e.str("token") ?? ""
            let offset = (e["offset"] as? NSNumber)?.int64Value ?? 0
            let resumed = e.bool("resumed")
            ui { self.onOpened(term, tok, offset, resumed) }
        case "terminalOutput":
            let term = e.int("term") ?? 0
            let data = e.str("data") ?? ""
            let bytes = (e["bytes"] as? NSNumber)?.int64Value ?? 0
            ui { self.onOutput(term, data, bytes) }
        case "terminalExited":
            let term = e.int("term") ?? 0
            let code = e.int("code")
            ui { self.onExited(term, code) }
        case "terminalFailed":
            let term = e.int("term") ?? 0
            let error = e.str("error").flatMap { $0.isEmpty ? nil : $0 } ?? "unavailable"
            let err = TermError(error: error, detail: e.str("detail"))
            ui { self.onFailed(term, err) }
        default: break
        }
    }

    private func openTerminal() {
        guard sid >= 0, termState != .exited, termState != .failed else { return }
        termState = .opening
        termId += 1
        let id = termId
        let (c, r) = size()
        let back: (token: String, offset: Int64)? = token.map { (token: $0, offset: received) }
        command { Commands.terminalOpen($0, id, cols: c, rows: r, resume: back) }
        openTimeout?.cancel()
        let w = DispatchWorkItem { [weak self] in
            guard let self, self.termId == id, self.termState == .opening, self.sid >= 0 else { return }
            self.termError = TermError(error: "unavailable", detail: "no answer (the remote Airhand Plus may be too old for terminals)")
            self.termState = .failed
        }
        openTimeout = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 15, execute: w)
    }

    private func size() -> (Int, Int) {
        if cols > 0, rows > 0 { return (cols, rows) }
        let b = UIScreen.main.bounds
        let font = Double(fontSize)
        let c = Int((Double(b.width) - 8) / (font * 0.6))
        let r = Int((Double(b.height) - 190) / (font * 1.3))
        return (min(max(c, 20), 500), min(max(r, 5), 300))
    }

    private func onOpened(_ term: Int, _ tok: String, _ offset: Int64, _ resumed: Bool) {
        guard term == termId else { return }
        if resumed && offset > received {
            web.call("note", L.t("terminal_gap"))
        } else if !resumed && token != nil {
            web.call("note", L.t("terminal_new_shell"))
        }
        openTimeout?.cancel()
        token = tok
        received = offset
        web.call("begin", termId, offset)
        termState = .open
        sendResize()
    }

    private func onOutput(_ term: Int, _ data: String, _ bytes: Int64) {
        guard term == termId else { return }
        received += bytes
        web.call("write", data, received, termId)
    }

    private func onExited(_ term: Int, _ code: Int?) {
        guard term == termId else { return }
        exitCode = code
        termState = .exited
        token = nil
    }

    private func onFailed(_ term: Int, _ err: TermError) {
        guard term == termId else { return }
        openTimeout?.cancel()
        if err.error == "expired", token != nil {
            token = nil
            web.call("note", L.t("terminal_expired"))
            openTerminal()
            return
        }
        termError = err
        termState = .failed
    }

    func restart() {
        token = nil
        exitCode = nil
        termError = nil
        termState = .opening
        web.call("reset")
        openTerminal()
    }

    private func sendResize() {
        guard sid >= 0, termState == .open, cols > 0, rows > 0 else { return }
        let (id, c, r) = (termId, cols, rows)
        command { Commands.terminalResize($0, id, cols: c, rows: r) }
    }

    private func pageMessage(_ m: JSON) {
        switch m.str("t") {
        case "ready":
            if m.bool("measured") { onSize(m.int("cols") ?? 0, m.int("rows") ?? 0) }
        case "data":
            if let d = m.str("d"), !d.isEmpty { onData(d) }
        case "size":
            onSize(m.int("cols") ?? 0, m.int("rows") ?? 0)
        case "ack":
            let term = m.int("term") ?? 0
            let offset = (m["offset"] as? NSNumber)?.int64Value ?? 0
            guard term == termId, sid >= 0, termState == .open else { return }
            command { Commands.terminalAck($0, term, offset) }
        case "tap": onGesture?(.tap)
        case "longPress": onGesture?(.longPress)
        case "bell": onGesture?(.bell)
        case "font":
            if let s = m.int("size") { fontChanged(s) }
        default: break
        }
    }

    private func onData(_ d: String) {
        guard sid >= 0, termState == .open else { return }
        let id = termId
        var rest = Substring(d)
        while !rest.isEmpty {
            let part = String(rest.prefix(Self.inputChunk))
            rest = rest.dropFirst(part.count)
            command { Commands.terminalInput($0, id, part) }
        }
    }

    private func onSize(_ c: Int, _ r: Int) {
        guard c > 0, r > 0 else { return }
        cols = c
        rows = r
        if redraw, r > 1, sid >= 0, termState == .open {
            redraw = false
            let id = termId
            command { Commands.terminalResize($0, id, cols: c, rows: r - 1) }
        }
        sendResize()
    }

    private func fontChanged(_ size: Int) {
        let s = min(max(size, Self.fontRange.lowerBound), Self.fontRange.upperBound)
        fontSize = s
        if app?.settings.terminalFont != s { app?.settings.terminalFont = s }
    }

    private func pageGone() {
        guard !closed else { return }
        Log.warn("the terminal page is gone, starting a new one")
        let old = web
        let w = TerminalWebView(fontSize: fontSize)
        wire(w)
        web = w
        old.release()
        w.call("windows", platform == .windows)
        w.call("inset", inset)
        w.call("note", L.t("terminal_redrawn"))
        w.call("begin", termId, received)
        if sid >= 0, termState == .open {
            let (id, at) = (termId, received)
            command { Commands.terminalAck($0, id, at) }
            redraw = true
        }
    }

    func key(_ name: String, ctrl: Bool = false, alt: Bool = false, shift: Bool = false) {
        web.call("key", name, ["ctrl": ctrl, "alt": alt, "shift": shift])
    }

    func text(_ s: String, ctrl: Bool = false, alt: Bool = false) {
        guard !s.isEmpty else { return }
        web.call("text", s, ["ctrl": ctrl, "alt": alt, "shift": false])
    }

    func paste(_ s: String) {
        guard !s.isEmpty else { return }
        web.call("paste", String(s.prefix(Self.maxPaste)))
    }

    func setFont(_ size: Int) {
        let s = min(max(size, Self.fontRange.lowerBound), Self.fontRange.upperBound)
        web.call("font", s)
        fontChanged(s)
    }

    func setInset(_ points: Int) {
        guard points != inset else { return }
        inset = points
        web.call("inset", points)
    }

    func scrollToBottom() { web.call("bottom") }

    func copyText(_ done: @escaping (String) -> Void) { web.copyText(Self.copyLines, done) }

    private func command(_ make: (UInt32) -> JSON) {
        let h = handle
        let s = sid
        guard h != 0, s >= 0, !closed else { return }
        let cmd = make(UInt32(s))
        let r = Native.ctlCall(h, Json.string(cmd))
        if r.contains("\"err\"") { Log.warn("\(cmd.str("cmd") ?? "?") failed: \(r)") }
    }

    func retryNow() { signal() }

    func close() {
        if closed { return }
        let (h, s, id) = (handle, sid, termId)
        closed = true
        signal()
        handlerIds.forEach { client.removeHandler($0) }
        openTimeout?.cancel()
        if h != 0, s >= 0 {
            DispatchQueue.global().async {
                _ = Native.ctlCall(h, Json.string(Commands.terminalClose(UInt32(s), id)))
                _ = Native.ctlCall(h, Json.string(Commands.disconnect(UInt32(s))))
            }
        }
        web.release()
        if case .failed = phase {} else { phase = .closed }
    }
}
