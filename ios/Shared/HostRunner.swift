import AudioToolbox
import CoreMedia
import ReplayKit
import UIKit
import UserNotifications
import VideoToolbox

final class HostRunner {
    var onFail: (String) -> Void = { _ in }
    private var host: Int64 = 0
    private var video: ScreenEncoder?
    private var audio: AppAudioEncoder?
    private var live = HostLive()
    private let stateQueue = DispatchQueue(label: "airhand.broadcast.state")
    private var heartbeat: DispatchSourceTimer?
    private var lastCommand: String?
    private var announced: Set<String> = []
    private var ipcToken: UUID?
    private var stopping = false

    func start() {
        Native.initialize()
        let s = AppSettings.load()
        guard !s.server.trimmingCharacters(in: .whitespaces).isEmpty else {
            fail(L.t("share_ext_no_server"))
            return
        }
        let screen = ScreenEncoder.screenPixels()
        let binding = HostBinding.load()
        var cfg: JSON = [
            "server": s.server, "fingerprint": s.fingerprint, "trusts": s.trustsJson,
            "name": deviceName(s), "os": osName, "identity": IdentityStore.load() ?? NSNull(),
            "version": (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? "0",
            "displays": [DisplayInfo(index: 0, name: UIDevice.current.model, width: screen.width, height: screen.height, primary: true).json],
            "codecs": ScreenEncoder.codecs.map(\.wire), "input": false, "touch": false, "actions": [String](), "platform": "ios",
            "pairing": PairingFile.load() ?? NSNull(),
            "authToken": binding?.deviceToken ?? NSNull(),
            "sameAccount": binding != nil,
        ]
        if let c = SavedHostCode.load() { cfg["reclaim"] = ["code": c.code, "secret": c.secret] } else { cfg["reclaim"] = NSNull() }
        do {
            host = try Native.hostStart(Json.string(cfg))
        } catch {
            fail(L.t("share_ext_failed", "\(error)"))
            return
        }
        live = HostLive(running: true, updated: Date().timeIntervalSince1970)
        live.code = SavedHostCode.load()?.code
        video = ScreenEncoder(host: host)
        audio = AppAudioEncoder(host: host)
        let h = host
        let t = Thread { [weak self] in self?.pump(h) }
        t.name = "airhand-host-events"
        t.start()
        lastCommand = (SharedStore.read(SharedStore.hostCommandFile, as: HostCommand.self))?.id
        ipcToken = IPC.observe(IPC.hostCommand) { [weak self] in self?.command() }
        let timer = DispatchSource.makeTimerSource(queue: stateQueue)
        timer.schedule(deadline: .now() + 2, repeating: 2)
        timer.setEventHandler { [weak self] in self?.publish() }
        timer.resume()
        heartbeat = timer
        publish()
    }

    var paused: Bool {
        get { video?.paused ?? false }
        set { video?.paused = newValue }
    }

    func pushVideo(_ sb: CMSampleBuffer) { video?.push(sb) }
    func pushAudio(_ sb: CMSampleBuffer) { audio?.push(sb) }
    func pushVideo(_ image: CVPixelBuffer, pts: CMTime) { video?.push(image, pts: pts, orientation: .up) }
    func pushAudio(_ pcm: [Int16], rate: Double, ptsUs: Int64) { audio?.push(pcm, rate: rate, ptsUs: ptsUs) }

    func stop() {
        guard !stopping else { return }
        stopping = true
        if let token = ipcToken {
            IPC.remove(token)
            ipcToken = nil
        }
        heartbeat?.cancel()
        heartbeat = nil
        video?.stop()
        audio?.stop()
        let h = host
        host = 0
        if h != 0 { Native.hostStop(h) }
        stateQueue.sync {
            live.running = false
            live.viewers = []
            live.updated = Date().timeIntervalSince1970
            live.save()
        }
        IPC.post(IPC.hostLive)
    }

    private func fail(_ message: String) {
        stop()
        onFail(message)
    }

    private var osName: String {
        let d = UIDevice.current
        return "\(d.userInterfaceIdiom == .pad ? "iPadOS" : "iOS") \(d.systemVersion)"
    }

    private func deviceName(_ s: AppSettings) -> String {
        let n = s.deviceName.trimmingCharacters(in: .whitespaces)
        return n.isEmpty ? UIDevice.current.name : n
    }

    private func publish() {
        stateQueue.async {
            guard self.live.running else { return }
            self.live.updated = Date().timeIntervalSince1970
            self.live.save()
            IPC.post(IPC.hostLive)
        }
    }

    private func update(_ f: @escaping (inout HostLive) -> Void) {
        stateQueue.async {
            f(&self.live)
            self.live.updated = Date().timeIntervalSince1970
            self.live.save()
            IPC.post(IPC.hostLive)
        }
    }

    private func pump(_ h: Int64) {
        while host == h {
            guard let text = Native.hostPollEvent(h, 500), let e = Json.parse(text) else { continue }
            switch e.str("type") {
            case "server":
                let st = ServerState.parse(e.obj("state"))
                update {
                    switch st {
                    case .connected: $0.server = "connected"; $0.serverProblem = nil
                    case .connecting: $0.server = "connecting"
                    case .disconnected(let p): $0.server = "disconnected"; $0.serverProblem = Messages.problem(p)
                    }
                }
            case "registered":
                if let code = e.int("code"), let secret = e.str("secret") {
                    SavedHostCode(code: code, secret: secret).save()
                    let hk = e.str("hostKey")
                    update {
                        $0.code = code
                        if let hk, !hk.isEmpty { $0.hostKey = hk }
                    }
                }
            case "deviceUnbound":
                HostBinding.clear()
                update { $0.unbound = true }
            case "pairing":
                if let st = e.obj("state") {
                    PairingFile.save(st)
                    update {
                        $0.pairingCode = st.str("code")
                        $0.pairingLocked = st.bool("locked")
                        $0.pairedCount = st.arr("paired")?.count ?? 0
                    }
                }
            case "controllers":
                let list = (e.arr("list") ?? []).compactMap { $0 as? JSON }.map {
                    HostLive.Viewer(id: $0.str("id") ?? "", key: $0.str("key") ?? "", name: $0.str("name") ?? "", ip: $0.str("ip") ?? "",
                                    safety: $0.str("safety") ?? "", justPaired: $0.bool("justPaired"), viewOnly: $0.bool("viewOnly"))
                }
                for v in list where !announced.contains(v.key) {
                    announced.insert(v.key)
                    notify(v)
                }
                update { $0.viewers = list }
            case "video":
                let on = e.bool("active")
                video?.active = on
                update { $0.watching = on }
            case "audio":
                let on = e.bool("active")
                audio?.active = on
                update { $0.audioActive = on }
            case "clipboard":
                if let text = e.str("text"), !text.isEmpty { DispatchQueue.main.async { UIPasteboard.general.string = text } }
            case "clipboardFiles":
                if let key = (e["key"] as? NSNumber)?.int64Value { Native.filesReady(key) }
            case "identity":
                if let k = e.str("key") { IdentityStore.save(k) }
            case "serverTrust":
                if let server = e.str("server"), let fp = e.str("fp") {
                    var s = AppSettings.load()
                    s.learnTrust(server: server, fp: fp)
                    s.save()
                }
            default: break
            }
        }
    }

    private func notify(_ v: HostLive.Viewer) {
        let c = UNMutableNotificationContent()
        let name = v.name.isEmpty ? L.t("unknown_device") : v.name
        c.title = v.justPaired ? L.t("share_ext_paired_title", name) : L.t("share_ext_title", name)
        c.body = L.t("share_ext_text", v.ip, v.safety)
        c.sound = .default
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "viewer-\(v.key)", content: c, trigger: nil))
    }

    private func command() {
        guard let c = SharedStore.read(SharedStore.hostCommandFile, as: HostCommand.self), c.id != lastCommand, host != 0 else { return }
        lastCommand = c.id
        switch c.op {
        case "stop":
            fail(L.t("share_stopped_by_user"))
        case "kickAll", "newCode", "newPairingCode", "forgetPaired":
            if c.op == "newCode" { announced.removeAll() }
            if let err = Native.hostCall(host, Json.string(["op": c.op])) { Log.warn("host \(c.op): \(err)") }
        case "refreshAuth":
            let b = HostBinding.load()
            let cmd: JSON = ["op": "refreshAuth", "token": b?.deviceToken ?? NSNull(), "sameAccount": b != nil]
            if let err = Native.hostCall(host, Json.string(cmd)) { Log.warn("host refreshAuth: \(err)") }
        default: break
        }
    }
}

final class ScreenEncoder {
    private let host: Int64
    private let queue = DispatchQueue(label: "airhand.broadcast.video", qos: .userInteractive)
    private let stateLock = UnfairLock()
    private var session: VTCompressionSession?
    private var rotation: VTPixelRotationSession?
    private var transfer: VTPixelTransferSession?
    private var pool: CVPixelBufferPool?
    private var poolSize: (Int, Int) = (0, 0)
    private var rotatedPool: CVPixelBufferPool?
    private var rotatedSize: (Int, Int) = (0, 0)
    private var encodeSize: (w: Int, h: Int) = (0, 0)
    private var codec: Codec = .h264
    private var riv = false
    private var exact = false
    private var coreAnnounced = false
    private var forceVideo = false
    // ReplayKit extensions have a small memory budget. Don't allocate a
    // second native-sized RGB predictor alongside the VT pools at 4K.
    private static let corePixels = 1_048_576
    private var lastPts: CMTime = .invalid
    private var fps = 30
    private var maxShort = 1080
    private var kbps = 4000
    private var forceKey = true
    private var lastFrameAt: Double = 0
    private var lastPts: CMTime = .invalid
    private var last: CVPixelBuffer?
    private var refinements = 0
    private var displaySize: (Int, Int) = (0, 0)
    private var refine: DispatchSourceTimer?
    private var lastCreateFailure: Double = 0
    private var _active = false
    private var _paused = false
    private var inFlight = false

    var active: Bool {
        get {
            stateLock.lock()
            let v = _active
            stateLock.unlock()
            return v
        }
        set {
            stateLock.lock()
            let was = _active
            _active = newValue
            stateLock.unlock()
            if newValue && !was { queue.async { self.forceKey = true } }
        }
    }

    var paused: Bool {
        get {
            stateLock.lock()
            let v = _paused
            stateLock.unlock()
            return v
        }
        set {
            stateLock.lock()
            _paused = newValue
            stateLock.unlock()
        }
    }

    static let codecs: [Codec] = {
        var c: [Codec] = [.riv, .h264]
        var list: CFArray?
        if VTCopyVideoEncoderList(nil, &list) == noErr,
           let entries = list as? [[String: Any]],
           entries.contains(where: { ($0[kVTVideoEncoderList_CodecType as String] as? NSNumber)?.uint32Value == kCMVideoCodecType_HEVC }) {
            c.append(.h265)
        }
        return c
    }()

    static func screenPixels() -> (width: Int, height: Int) {
        let b = UIScreen.main.nativeBounds
        return (Int(b.width), Int(b.height))
    }

    init(host: Int64) {
        self.host = host
        let t = DispatchSource.makeTimerSource(queue: queue)
        t.schedule(deadline: .now() + 0.1, repeating: 0.1)
        t.setEventHandler { [weak self] in self?.refineStill() }
        t.resume()
        refine = t
    }

    deinit {
        refine?.cancel()
        if let s = session { VTCompressionSessionInvalidate(s) }
        if let r = rotation { VTPixelRotationSessionInvalidate(r) }
        if let t = transfer { VTPixelTransferSessionInvalidate(t) }
    }

    func stop() {
        refine?.cancel()
        refine = nil
        stateLock.lock()
        _active = false
        inFlight = false
        stateLock.unlock()
        queue.sync {
            if let s = session { VTCompressionSessionInvalidate(s) }
            if let r = rotation { VTPixelRotationSessionInvalidate(r) }
            if let t = transfer { VTPixelTransferSessionInvalidate(t) }
            session = nil
            rotation = nil
            transfer = nil
            pool = nil
            rotatedPool = nil
            last = nil
        }
    }

    func push(_ sb: CMSampleBuffer) {
        guard let image = CMSampleBufferGetImageBuffer(sb) else { return }
        stateLock.lock()
        let ok = _active && !_paused && !inFlight
        if ok { inFlight = true }
        stateLock.unlock()
        guard ok else { return }
        let pts = CMSampleBufferGetPresentationTimeStamp(sb)
        let orientation = (CMGetAttachment(sb, key: RPVideoSampleOrientationKey as CFString, attachmentModeOut: nil) as? NSNumber)
            .flatMap { CGImagePropertyOrientation(rawValue: $0.uint32Value) } ?? .up
        queue.async {
            defer {
                self.stateLock.lock()
                self.inFlight = false
                self.stateLock.unlock()
            }
            self.frame(image, pts, orientation)
        }
    }

    func push(_ image: CVPixelBuffer, pts: CMTime, orientation: CGImagePropertyOrientation) {
        stateLock.lock()
        let ok = _active && !_paused && !inFlight
        if ok { inFlight = true }
        stateLock.unlock()
        guard ok else { return }
        queue.async {
            defer {
                self.stateLock.lock()
                self.inFlight = false
                self.stateLock.unlock()
            }
            self.frame(image, pts, orientation)
        }
    }

    private func applyTick() {
        guard let t = Native.hostTick(host), let j = Json.parse(t) else { return }
        let requested = Codec.fromWire(j.str("codec")) ?? .h264
        let hybrid = requested == .riv
        let nc = hybrid ? (Codec.fromWire(j.str("rivVideo")) ?? .riv) : requested
        let nf = max(1, j.int("fps") ?? 30)
        let nm = j.int("maxShort") ?? 1080
        let nk = max(200, j.int("kbps") ?? 4000)
        if nc != codec || hybrid != riv || nf != fps || nm != maxShort {
            riv = hybrid
            codec = Self.codecs.contains(nc) ? nc : .h264
            fps = nf
            maxShort = nm
            invalidate()
        }
        if nk != kbps {
            kbps = nk
            if let s = session { setBitrate(s) }
        }
        if j.bool("key") {
            Log.debug("keyframe requested")
            forceKey = true
        }
    }

    private func invalidate() {
        Log.debug("encoder invalidated")
        if let s = session { VTCompressionSessionInvalidate(s) }
        session = nil
        exact = false
        coreAnnounced = false
        forceVideo = false
        forceKey = true
    }

    private func frame(_ image: CVPixelBuffer, _ pts: CMTime, _ orientation: CGImagePropertyOrientation) {
        guard active, !paused else { return }
        applyTick()
        let now = CACurrentMediaTime()
        if now - lastFrameAt < 1 / Double(fps) - 0.004 { return }
        guard Native.hostWaitWindow(host, 0) else { return }
        guard let prepared = prepare(image, orientation) else { return }
        let sparse = now - lastFrameAt > 0.06
        lastFrameAt = now
        lastPts = pts.isNumeric ? pts : CMClockGetTime(CMClockGetHostTimeClock())
        last = prepared
        refinements = 0
        encode(prepared, pts: lastPts, trial: sparse && exact)
    }

    /// 画面停下来 200 ms 后把最后一帧再编几次：编码器只补残差，几帧之内文字就清楚了
    private func refineStill() {
        let elapsed = CACurrentMediaTime() - lastFrameAt
        guard active, !paused, let last, elapsed > 0.2 else { return }
        applyTick()
        guard forceKey || (refinements < (riv ? 1 : 6) && !exact) else { return }
        guard Native.hostWaitWindow(host, 0) else { return }
        refinements += 1
        // Stay on the ReplayKit timeline even when it has a different epoch
        // from the host clock. Late video callbacks predate this refinement.
        let pts = CMTimeAdd(lastPts, CMTime(seconds: elapsed, preferredTimescale: 1_000_000))
        encode(last, pts: pts, trial: riv && !forceKey)
    }


    private func prepare(_ src: CVPixelBuffer, _ o: CGImagePropertyOrientation) -> CVPixelBuffer? {
        var buf = src
        let rotate: CFString? = {
            switch o {
            case .left, .leftMirrored: return kVTRotation_CW90
            case .right, .rightMirrored: return kVTRotation_CCW90
            case .down, .downMirrored: return kVTRotation_180
            default: return nil
            }
        }()
        if let rotate {
            if rotation == nil {
                VTPixelRotationSessionCreate(nil, &rotation)
            }
            guard let rotation else { return nil }
            VTSessionSetProperty(rotation, key: kVTPixelRotationPropertyKey_Rotation, value: rotate)
            let sw = CVPixelBufferGetWidth(src), sh = CVPixelBufferGetHeight(src)
            let (rw, rh) = rotate == kVTRotation_180 ? (sw, sh) : (sh, sw)
            if rotatedPool == nil || rotatedSize != (rw, rh) {
                rotatedPool = Self.makePool(rw, rh)
                rotatedSize = (rw, rh)
            }
            var out: CVPixelBuffer?
            guard let p = rotatedPool, CVPixelBufferPoolCreatePixelBuffer(nil, p, &out) == kCVReturnSuccess, let out,
                  VTPixelRotationSessionRotateImage(rotation, src, out) == noErr else { return nil }
            buf = out
        }
        let w = CVPixelBufferGetWidth(buf), h = CVPixelBufferGetHeight(buf)
        if displaySize != (w, h) {
            displaySize = (w, h)
            Native.hostCall(host, Json.string(["op": "displays", "displays": [
                DisplayInfo(index: 0, name: UIDevice.current.model, width: w, height: h, primary: true).json,
            ]]))
            invalidate()
        }
        let short = min(w, h)
        var scale = maxShort > 0 && maxShort < short ? Double(maxShort) / Double(short) : 1
        if riv {
            scale = min(scale, 4096 / Double(w), 2304 / Double(h))
            if codec == .riv {
                scale = min(scale, sqrt(Double(Self.corePixels) / Double(w * h)))
            }
        }
        let tw = max(16, Int((Double(w) * scale / 2).rounded()) * 2), th = max(16, Int((Double(h) * scale / 2).rounded()) * 2)
        if (tw, th) != (encodeSize.w, encodeSize.h) {
            encodeSize = (tw, th)
            invalidate()
        }
        if tw == w && th == h && CVPixelBufferGetPixelFormatType(buf) == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange { return buf }
        if transfer == nil {
            VTPixelTransferSessionCreate(allocator: nil, pixelTransferSessionOut: &transfer)
            if let transfer { VTSessionSetProperty(transfer, key: kVTPixelTransferPropertyKey_ScalingMode, value: kVTScalingMode_Normal) }
        }
        if pool == nil || poolSize != (tw, th) {
            pool = Self.makePool(tw, th)
            poolSize = (tw, th)
        }
        var out: CVPixelBuffer?
        guard let transfer, let pool, CVPixelBufferPoolCreatePixelBuffer(nil, pool, &out) == kCVReturnSuccess, let out,
              VTPixelTransferSessionTransferImage(transfer, from: buf, to: out) == noErr else { return nil }
        return out
    }

    private static func makePool(_ w: Int, _ h: Int) -> CVPixelBufferPool? {
        let attrs: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
            kCVPixelBufferWidthKey: w, kCVPixelBufferHeightKey: h,
            kCVPixelBufferIOSurfacePropertiesKey: [:] as [CFString: Any],
        ]
        var p: CVPixelBufferPool?
        CVPixelBufferPoolCreate(nil, [kCVPixelBufferPoolMinimumBufferCountKey: 2] as CFDictionary, attrs as CFDictionary, &p)
        return p
    }

    private func makeSession() -> VTCompressionSession? {
        let (w, h) = encodeSize
        guard w > 0, h > 0 else { return nil }
        if CACurrentMediaTime() - lastCreateFailure < 1 { return nil }
        func create(_ codec: Codec, lowLatency: Bool) -> (VTCompressionSession?, OSStatus) {
            var spec: [CFString: Any] = [:]
            if lowLatency { spec[kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = true }
            var s: VTCompressionSession?
            let st = VTCompressionSessionCreate(allocator: nil, width: Int32(w), height: Int32(h),
                                                codecType: codec == .h265 ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264,
                                                encoderSpecification: spec as CFDictionary, imageBufferAttributes: nil,
                                                compressedDataAllocator: nil, outputCallback: nil, refcon: nil, compressionSessionOut: &s)
            return (st == noErr ? s : nil, st)
        }
        var (made, st) = create(codec, lowLatency: codec == .h264)
        if made == nil, codec == .h264 { (made, st) = create(.h264, lowLatency: false) }
        if made == nil, codec != .h264, !riv {
            Log.warn("can't create the \(codec.label) encoder (\(st)), falling back to H.264")
            codec = .h264
            (made, st) = create(.h264, lowLatency: true)
            if made == nil { (made, st) = create(.h264, lowLatency: false) }
        }
        guard let s = made else {
            Log.warn("can't create the \(codec.label) encoder: \(st)")
            if riv { codec = .riv }
            lastCreateFailure = CACurrentMediaTime()
            return nil
        }
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_ProfileLevel,
                             value: codec == .h265 ? kVTProfileLevel_HEVC_Main_AutoLevel : kVTProfileLevel_H264_High_AutoLevel)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_ColorPrimaries, value: kCVImageBufferColorPrimaries_ITU_R_709_2)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_TransferFunction, value: kCVImageBufferTransferFunction_ITU_R_709_2)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_YCbCrMatrix, value: kCVImageBufferYCbCrMatrix_ITU_R_709_2)
        let k1 = VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: NSNumber(value: 0))
        let k2 = VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, value: NSNumber(value: 0))
        if k1 != noErr || k2 != noErr { Log.debug("key frame interval: \(k1) \(k2)") }
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: NSNumber(value: fps))
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, value: kCFBooleanTrue)
        setBitrate(s)
        VTCompressionSessionPrepareToEncodeFrames(s)
        Native.hostCall(host, Json.string(["op": "encoder", "info": [
            "codec": riv ? Codec.riv.wire : codec.wire,
            "name": riv ? "RIV / VideoToolbox \(codec.short)" : "VideoToolbox", "hardware": true, "width": w, "height": h,
        ]]))
        return s
    }

    private func setBitrate(_ s: VTCompressionSession) {
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_AverageBitRate, value: NSNumber(value: kbps * 1000))
        let limits = [NSNumber(value: kbps * 1000 / 8 * 3 / 2), NSNumber(value: 1)] as CFArray
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_DataRateLimits, value: limits)
    }

    private func core(_ buf: CVPixelBuffer, _ pts: CMTime) -> Bool {
        let (w, h) = encodeSize
        guard CVPixelBufferGetWidth(buf) == w, CVPixelBufferGetHeight(buf) == h,
              CVPixelBufferGetPixelFormatType(buf) == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
              CVPixelBufferLockBaseAddress(buf, .readOnly) == kCVReturnSuccess else { return false }
        defer { CVPixelBufferUnlockBaseAddress(buf, .readOnly) }
        if codec == .riv && !coreAnnounced {
            Native.hostCall(host, Json.string(["op": "encoder", "info": [
                "codec": "riv", "name": "RIV / Lossless", "hardware": false, "width": w, "height": h,
            ]]))
            coreAnnounced = true
        }
        return ah_host_riv_screen(host,
            CVPixelBufferGetBaseAddressOfPlane(buf, 0)?.assumingMemoryBound(to: UInt8.self), Int32(CVPixelBufferGetBytesPerRowOfPlane(buf, 0)),
            CVPixelBufferGetBaseAddressOfPlane(buf, 1)?.assumingMemoryBound(to: UInt8.self), Int32(CVPixelBufferGetBytesPerRowOfPlane(buf, 1)),
            Int32(w), Int32(h), Int64(pts.seconds * 1_000_000), forceKey, codec == .riv)
    }

    private func encode(_ buf: CVPixelBuffer, pts: CMTime, trial: Bool) {
        if session == nil && codec != .riv { session = makeSession() }
        if riv && (codec == .riv || (trial && encodeSize.w * encodeSize.h <= Self.corePixels)) {
            if core(buf, pts) {
                exact = true
                forceKey = false
                forceVideo = true
                return
            }
        }
        exact = false
        guard let s = session else { return }
        var props: [CFString: Any] = [:]
        if forceKey || forceVideo {
            props[kVTEncodeFrameOptionKey_ForceKeyFrame] = true
            forceKey = false
            forceVideo = false
        }
        let codec = self.codec
        let host = self.host
        let (w, h) = encodeSize
        let validPts = pts.isValid && pts.isNumeric && pts.seconds.isFinite
        let captureUs = validPts ? Int64(pts.seconds * 1_000_000) : (Clock.nowNs / 1000)
        let encodePts = validPts ? pts : CMClockGetTime(CMClockGetHostTimeClock())
        VTCompressionSessionEncodeFrame(s, imageBuffer: buf, presentationTimeStamp: encodePts, duration: .invalid,
                                        frameProperties: props as CFDictionary, infoFlagsOut: nil) { status, _, sample in
            guard status == noErr, let sample, CMSampleBufferDataIsReady(sample) else { return }
            ScreenEncoder.deliver(sample, codec: codec, host: host, captureUs: captureUs, w: w, h: h)
        }
    }

    private static func deliver(_ sample: CMSampleBuffer, codec: Codec, host: Int64, captureUs: Int64, w: Int, h: Int) {
        guard let block = CMSampleBufferGetDataBuffer(sample) else { return }
        var total = 0
        var lenAtOffset = 0
        var ptr: UnsafeMutablePointer<CChar>?
        guard CMBlockBufferGetDataPointer(block, atOffset: 0, lengthAtOffsetOut: &lenAtOffset, totalLengthOut: &total, dataPointerOut: &ptr) == noErr,
              total > 0 else { return }
        if lenAtOffset == total, let ptr {
            ptr.withMemoryRebound(to: UInt8.self, capacity: total) { b in
                deliverBytes(UnsafeBufferPointer(start: b, count: total), sample: sample, codec: codec, host: host, captureUs: captureUs, w: w, h: h)
            }
        } else {
            var copy = [UInt8](repeating: 0, count: total)
            let st = copy.withUnsafeMutableBytes { dst in
                CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: total, destination: dst.baseAddress!)
            }
            guard st == noErr else { return }
            copy.withUnsafeBufferPointer { b in
                deliverBytes(b, sample: sample, codec: codec, host: host, captureUs: captureUs, w: w, h: h)
            }
        }
    }

    private static func deliverBytes(_ b: UnsafeBufferPointer<UInt8>, sample: CMSampleBuffer, codec: Codec, host: Int64, captureUs: Int64, w: Int, h: Int) {
        let total = b.count
        let key: Bool = {
            var i = 0
            while i <= total - 5 {
                let len = Int(UInt32(b[i]) << 24 | UInt32(b[i + 1]) << 16 | UInt32(b[i + 2]) << 8 | UInt32(b[i + 3]))
                let h = b[i + 4]
                if codec == .h265 ? (16...21).contains((h >> 1) & 0x3f) : (h & 0x1f) == 5 { return true }
                guard len > 0, len <= total - (i + 4) else { break }
                i += 4 + len
            }
            return false
        }()
        var out = Data(capacity: total + 256)
        let start: [UInt8] = [0, 0, 0, 1]
        if key, let fmt = CMSampleBufferGetFormatDescription(sample) {
            var count = 0
            if codec == .h265 {
                CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt, parameterSetIndex: 0, parameterSetPointerOut: nil, parameterSetSizeOut: nil,
                                                                   parameterSetCountOut: &count, nalUnitHeaderLengthOut: nil)
            } else {
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, parameterSetIndex: 0, parameterSetPointerOut: nil, parameterSetSizeOut: nil,
                                                                   parameterSetCountOut: &count, nalUnitHeaderLengthOut: nil)
            }
            for i in 0..<count {
                var p: UnsafePointer<UInt8>?
                var n = 0
                if codec == .h265 {
                    CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt, parameterSetIndex: i, parameterSetPointerOut: &p, parameterSetSizeOut: &n,
                                                                       parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil)
                } else {
                    CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, parameterSetIndex: i, parameterSetPointerOut: &p, parameterSetSizeOut: &n,
                                                                       parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil)
                }
                if let p, n > 0 {
                    out.append(contentsOf: start)
                    out.append(p, count: n)
                }
            }
        }
        var i = 0
        while i <= total - 4 {
            let len = Int(UInt32(b[i]) << 24 | UInt32(b[i + 1]) << 16 | UInt32(b[i + 2]) << 8 | UInt32(b[i + 3]))
            i += 4
            guard len > 0, len <= total - i else { break }
            out.append(contentsOf: start)
            out.append(b.baseAddress! + i, count: len)
            i += len
        }
        out.withUnsafeBytes { Native.hostVideo(host, $0, key: key, config: false, captureUs: captureUs, codec: Int32(codec.rawValue), width: w, height: h) }
    }
}

private final class PcmInput {
    struct Segment {
        var ptr: UnsafeRawPointer
        var bytes: UInt32
        var channels: UInt32
    }

    var segments: [Segment] = []
    var frames: UInt32 = 0
    var consumed = false
}

private let pcmInputProc: AudioConverterComplexInputDataProc = { _, ioPackets, ioData, _, user in
    let st = Unmanaged<PcmInput>.fromOpaque(user!).takeUnretainedValue()
    if st.consumed || st.segments.isEmpty {
        ioPackets.pointee = 0
        return 0x6e6f6d6f
    }
    st.consumed = true
    let abl = UnsafeMutableAudioBufferListPointer(ioData)
    let count = min(abl.count, st.segments.count)
    guard count > 0 else {
        ioPackets.pointee = 0
        return 0x6e6f6d6f
    }
    ioPackets.pointee = st.frames
    for i in 0..<count {
        let seg = st.segments[i]
        abl[i].mNumberChannels = seg.channels
        abl[i].mDataByteSize = seg.bytes
        abl[i].mData = UnsafeMutableRawPointer(mutating: seg.ptr)
    }
    return noErr
}

final class AppAudioEncoder {
    private let host: Int64
    private let queue = DispatchQueue(label: "airhand.broadcast.audio", qos: .userInitiated)
    private let stateLock = UnfairLock()
    private var converter: AudioConverterRef?
    private var sourceFormat: AudioStreamBasicDescription?
    private var encoder: OpusEncoder?
    private var pending: [Int16] = []
    private var pendingStartUs: Int64 = 0
    private var quiet = 0
    private let input = PcmInput()
    private var scratch = [Int16](repeating: 0, count: 48000)
    private var converted = 0
    private var lastLogged = 0
    private var _active = false

    var active: Bool {
        get {
            stateLock.lock()
            let v = _active
            stateLock.unlock()
            return v
        }
        set {
            stateLock.lock()
            _active = newValue
            stateLock.unlock()
            if !newValue { queue.async { self.pending.removeAll() } }
        }
    }

    init(host: Int64) {
        self.host = host
        encoder = try? OpusEncoder(channels: 2, bitrate: 96000)
    }

    deinit {
        if let c = converter { AudioConverterDispose(c) }
        converter = nil
    }

    func stop() {
        stateLock.lock()
        _active = false
        stateLock.unlock()
        queue.sync {
            if let c = converter { AudioConverterDispose(c) }
            converter = nil
            sourceFormat = nil
            pending.removeAll()
        }
    }

    func push(_ sb: CMSampleBuffer) {
        guard active, let fmt = CMSampleBufferGetFormatDescription(sb),
              let asbdPtr = CMAudioFormatDescriptionGetStreamBasicDescription(fmt) else { return }
        let asbd = asbdPtr.pointee
        guard asbd.mSampleRate > 0, asbd.mSampleRate.isFinite, asbd.mChannelsPerFrame > 0 else { return }
        let framesInt = CMSampleBufferGetNumSamples(sb)
        guard framesInt > 0 else { return }
        let frames = UInt32(framesInt)
        let pts = CMSampleBufferGetPresentationTimeStamp(sb)
        let ptsUs = (pts.isValid && pts.isNumeric && pts.seconds.isFinite) ? Int64(pts.seconds * 1_000_000) : (Clock.nowNs / 1000)
        var needed = 0
        let sizeStatus = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sb, bufferListSizeNeededOut: &needed, bufferListOut: nil, bufferListSize: 0,
            blockBufferAllocator: nil, blockBufferMemoryAllocator: nil, flags: 0, blockBufferOut: nil
        )
        guard sizeStatus == noErr, needed >= MemoryLayout<AudioBufferList>.size else { return }
        let rawAbl = UnsafeMutableRawPointer.allocate(byteCount: needed, alignment: MemoryLayout<AudioBufferList>.alignment)
        defer { rawAbl.deallocate() }
        let ablPtr = rawAbl.assumingMemoryBound(to: AudioBufferList.self)
        var block: CMBlockBuffer?
        let getStatus = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sb, bufferListSizeNeededOut: nil, bufferListOut: ablPtr, bufferListSize: needed,
            blockBufferAllocator: nil, blockBufferMemoryAllocator: nil, flags: 0, blockBufferOut: &block
        )
        guard getStatus == noErr else { return }
        let buffers = UnsafeMutableAudioBufferListPointer(ablPtr)
        var chunks: [(data: Data, channels: UInt32)] = []
        chunks.reserveCapacity(buffers.count)
        for buf in buffers {
            guard let ptr = buf.mData, buf.mDataByteSize > 0 else { return }
            chunks.append((Data(bytes: ptr, count: Int(buf.mDataByteSize)), max(1, buf.mNumberChannels)))
        }
        guard !chunks.isEmpty else { return }
        queue.async { self.convert(chunks, frames: frames, asbd: asbd, ptsUs: ptsUs) }
    }

    func push(_ pcm: [Int16], rate: Double, ptsUs: Int64) {
        guard active, rate > 0, rate.isFinite, !pcm.isEmpty else { return }
        let asbd = AudioStreamBasicDescription(mSampleRate: rate, mFormatID: kAudioFormatLinearPCM,
                                               mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
                                               mBytesPerPacket: 4, mFramesPerPacket: 1, mBytesPerFrame: 4, mChannelsPerFrame: 2,
                                               mBitsPerChannel: 16, mReserved: 0)
        let bytes = pcm.withUnsafeBytes { Data($0) }
        queue.async { self.convert([(bytes, 2)], frames: UInt32(pcm.count / 2), asbd: asbd, ptsUs: ptsUs) }
    }

    private func withPinnedChunks(
        _ chunks: ArraySlice<(data: Data, channels: UInt32)>,
        _ acc: inout [PcmInput.Segment],
        _ body: ([PcmInput.Segment]) -> Void
    ) {
        guard let first = chunks.first else {
            body(acc)
            return
        }
        first.data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            acc.append(PcmInput.Segment(ptr: base, bytes: UInt32(raw.count), channels: first.channels))
            withPinnedChunks(chunks.dropFirst(), &acc, body)
            acc.removeLast()
        }
    }

    private func convert(_ chunks: [(data: Data, channels: UInt32)], frames: UInt32, asbd: AudioStreamBasicDescription, ptsUs: Int64) {
        guard active, asbd.mSampleRate > 0, asbd.mSampleRate.isFinite, frames > 0, !chunks.isEmpty else { return }
        if sourceFormat.map({ !same($0, asbd) }) ?? true {
            if let c = converter { AudioConverterDispose(c) }
            var src = asbd
            var dst = AudioStreamBasicDescription(mSampleRate: 48000, mFormatID: kAudioFormatLinearPCM,
                                                  mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
                                                  mBytesPerPacket: 4, mFramesPerPacket: 1, mBytesPerFrame: 4, mChannelsPerFrame: 2,
                                                  mBitsPerChannel: 16, mReserved: 0)
            converter = nil
            let st = AudioConverterNew(&src, &dst, &converter)
            guard st == noErr, converter != nil else {
                sourceFormat = nil
                return
            }
            sourceFormat = asbd
        }
        guard let converter, let encoder else { return }
        let outFrames = Int(Double(frames) * 48000 / asbd.mSampleRate) + 64
        guard outFrames > 0 else { return }
        if scratch.count < outFrames * 2 { scratch = [Int16](repeating: 0, count: outFrames * 2) }
        var produced = UInt32(outFrames)
        var status: OSStatus = -1
        var acc: [PcmInput.Segment] = []
        acc.reserveCapacity(chunks.count)
        withPinnedChunks(chunks[...], &acc) { segments in
            input.segments = segments
            input.frames = frames
            input.consumed = false
            scratch.withUnsafeMutableBytes { o in
                var out = AudioBufferList(mNumberBuffers: 1, mBuffers: AudioBuffer(mNumberChannels: 2, mDataByteSize: UInt32(o.count), mData: o.baseAddress))
                status = AudioConverterFillComplexBuffer(converter, pcmInputProc, Unmanaged.passUnretained(input).toOpaque(), &produced, &out, nil)
            }
            input.segments.removeAll(keepingCapacity: true)
        }
        guard (status == noErr || status == 0x6e6f6d6f), produced > 0, Int(produced) * 2 <= scratch.count else { return }
        let bufferedUs = Int64(pending.count / 2) * 1_000_000 / 48000
        if pending.isEmpty || abs(ptsUs - (pendingStartUs + bufferedUs)) > 100_000 {
            pendingStartUs = ptsUs - bufferedUs
        }
        #if DEBUG
        converted += Int(produced)
        if converted - lastLogged > 48000 * 2 {
            lastLogged = converted
            Log.info("audio: \(converted) frames converted from \(asbd.mSampleRate) Hz")
        }
        #endif
        pending.append(contentsOf: scratch[0..<Int(produced) * 2])
        while pending.count >= 960 * 2 {
            let chunk = Array(pending[0..<1920])
            pending.removeFirst(1920)
            let startUs = pendingStartUs
            pendingStartUs += 20_000
            let loud = chunk.contains { abs(Int($0)) > 8 }
            quiet = loud ? 0 : quiet + 1
            if quiet > 10 { continue }
            guard let packet = chunk.withUnsafeBufferPointer({ encoder.encode($0) }) else {
                Log.debug("opus encoder returned no packet")
                continue
            }
            packet.withUnsafeBytes { Native.hostAudio(host, $0, captureUs: startUs) }
        }
    }

    private func same(_ a: AudioStreamBasicDescription, _ b: AudioStreamBasicDescription) -> Bool {
        a.mSampleRate == b.mSampleRate && a.mFormatFlags == b.mFormatFlags && a.mChannelsPerFrame == b.mChannelsPerFrame
            && a.mBitsPerChannel == b.mBitsPerChannel && a.mBytesPerFrame == b.mBytesPerFrame
            && a.mBytesPerPacket == b.mBytesPerPacket && a.mFramesPerPacket == b.mFramesPerPacket
    }
}
