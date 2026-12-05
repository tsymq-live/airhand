import CoreHaptics
import Foundation
import GameController
import Observation

struct PadState: Equatable {
    var buttons = 0
    var leftTrigger = 0
    var rightTrigger = 0
    var leftX = 0
    var leftY = 0
    var rightX = 0
    var rightY = 0

    static let stickStep = 64

    func differs(from o: PadState?) -> Bool {
        guard let o else { return true }
        if buttons != o.buttons || leftTrigger != o.leftTrigger || rightTrigger != o.rightTrigger { return true }
        return [(leftX, o.leftX), (leftY, o.leftY), (rightX, o.rightX), (rightY, o.rightY)]
            .contains { abs($0.0 - $0.1) >= Self.stickStep || ($0.0 == 0) != ($0.1 == 0) }
    }

    static func stick(_ v: Float) -> Int {
        let x = min(max(v, -1), 1)
        return Int((x < 0 ? x * 32768 : x * 32767).rounded())
    }

    static func trigger(_ v: Float) -> Int { Int((min(max(v, 0), 1) * 255).rounded()) }
}

enum XInput {
    static let dpadUp = 0x0001
    static let dpadDown = 0x0002
    static let dpadLeft = 0x0004
    static let dpadRight = 0x0008
    static let start = 0x0010
    static let back = 0x0020
    static let leftThumb = 0x0040
    static let rightThumb = 0x0080
    static let leftShoulder = 0x0100
    static let rightShoulder = 0x0200
    static let guide = 0x0400
    static let a = 0x1000
    static let b = 0x2000
    static let x = 0x4000
    static let y = 0x8000

    static let names: [String: Int] = [
        "a": a, "b": b, "x": x, "y": y, "lb": leftShoulder, "rb": rightShoulder, "back": back, "start": start,
        "guide": guide, "ls": leftThumb, "rs": rightThumb, "up": dpadUp, "down": dpadDown, "left": dpadLeft, "right": dpadRight,
    ]
}

struct LocalPad: Identifiable, Equatable {
    let pad: Int
    let name: String
    let rumble: Bool
    var id: Int { pad }
}

@Observable
final class Gamepads {
    static let maxPads = 4

    private(set) var pads: [LocalPad] = []

    @ObservationIgnored var active = false {
        willSet { if active && !newValue { settle() } }
        didSet {
            guard active != oldValue else { return }
            if active { resync() } else { stopRumble() }
        }
    }

    @ObservationIgnored var refuse = false {
        didSet { if oldValue && !refuse { resync() } }
    }

    @ObservationIgnored var onRefused: (() -> Void)?

    @ObservationIgnored var onScreenIdle: (() -> Void)?

    @ObservationIgnored private let send: ([JSON], Bool) -> Void
    @ObservationIgnored private var slots: [GCController?] = Array(repeating: nil, count: Gamepads.maxPads)
    @ObservationIgnored private var sent: [PadState?] = Array(repeating: nil, count: Gamepads.maxPads)
    @ObservationIgnored private var rumblers: [Rumbler?] = Array(repeating: nil, count: Gamepads.maxPads)
    @ObservationIgnored private var observers: [NSObjectProtocol] = []
    @ObservationIgnored private var screenSlot: Int?
    @ObservationIgnored private var screenState = PadState()
    @ObservationIgnored private var screenRumble = true
    @ObservationIgnored private var phoneRumbler: Rumbler?
    @ObservationIgnored private var phoneChecked = false
    private var phone: Rumbler? {
        if !phoneChecked {
            phoneChecked = true
            phoneRumbler = Rumbler(phone: ())
        }
        return phoneRumbler
    }

    init(send: @escaping ([JSON], Bool) -> Void) {
        self.send = send
        let nc = NotificationCenter.default
        observers.append(nc.addObserver(forName: .GCControllerDidConnect, object: nil, queue: .main) { [weak self] n in
            if let c = n.object as? GCController { self?.setup(c) }
        })
        observers.append(nc.addObserver(forName: .GCControllerDidDisconnect, object: nil, queue: .main) { [weak self] n in
            if let c = n.object as? GCController { self?.removed(c) }
        })
        GCController.controllers().forEach(setup)
    }

    func release() {
        for o in observers { NotificationCenter.default.removeObserver(o) }
        observers = []
        for c in GCController.controllers() { c.extendedGamepad?.valueChangedHandler = nil }
        stopRumble()
    }

    private func settle() {
        var events: [JSON] = []
        for pad in 0..<Self.maxPads {
            guard let s = sent[pad], s != PadState() else { continue }
            sent[pad] = PadState()
            events.append(Input.gamepad(pad, PadState()))
        }
        if !refuse && !events.isEmpty { send(events, true) }
    }

    func resync() {
        var events: [JSON] = []
        for pad in 0..<Self.maxPads {
            if pad == screenSlot {
                sent[pad] = screenState
                events.append(Input.gamepad(pad, screenState))
            } else if let c = slots[pad], let g = c.extendedGamepad {
                let s = Self.read(g)
                sent[pad] = s
                events.append(Input.gamepad(pad, s))
            } else {
                sent[pad] = nil
                events.append(Input.gamepadRemoved(pad))
            }
        }
        if active && !refuse { send(events, true) }
    }

    func screen(_ s: PadState?, rumble: Bool = true) {
        guard let s else {
            if let pad = screenSlot {
                screenSlot = nil
                phoneRumbler?.stop()
                let wasSent = sent[pad] != nil
                sent[pad] = nil
                publish()
                if active && !refuse && wasSent { send([Input.gamepadRemoved(pad)], true) }
            }
            screenState = PadState()
            return
        }
        if screenRumble != rumble {
            screenRumble = rumble
            if !rumble { phoneRumbler?.stop() }
        }
        screenState = s
        guard active else {
            if s.buttons != 0 || s.leftTrigger != 0 || s.rightTrigger != 0 { onScreenIdle?() }
            return
        }
        let pad: Int
        if let p = screenSlot {
            pad = p
        } else {
            guard s != PadState(), let free = freeSlot() else { return }
            screenSlot = free
            sent[free] = nil
            publish()
            pad = free
        }
        let prev = sent[pad]
        guard s.differs(from: prev) else { return }
        sent[pad] = s
        if refuse {
            if s.buttons != 0 && s.buttons != prev?.buttons { onRefused?() }
            return
        }
        send([Input.gamepad(pad, s)], prev == nil || prev?.buttons != s.buttons)
    }

    func rumble(_ pad: Int, large: Int, small: Int) {
        DispatchQueue.main.async { [weak self] in
            guard let self, self.active, (0..<Self.maxPads).contains(pad) else { return }
            if pad == self.screenSlot {
                if self.screenRumble { self.phone?.set(large: large, small: small) }
                return
            }
            guard let c = self.slots[pad] else { return }
            if self.rumblers[pad] == nil { self.rumblers[pad] = Rumbler(c) }
            self.rumblers[pad]?.set(large: large, small: small)
        }
    }

    private func setup(_ c: GCController) {
        guard let g = c.extendedGamepad else { return }
        for b in [g.buttonHome, g.buttonOptions, Optional(g.buttonMenu)] { b?.preferredSystemGestureState = .disabled }
        g.valueChangedHandler = { [weak self, weak c] g, _ in
            guard let self, let c else { return }
            self.changed(c, g)
        }
    }

    private func changed(_ c: GCController, _ g: GCExtendedGamepad) {
        guard active, let pad = assign(c) else { return }
        let s = Self.read(g)
        let prev = sent[pad]
        guard s.differs(from: prev) else { return }
        sent[pad] = s
        if refuse {
            if s.buttons != 0 && s.buttons != prev?.buttons { onRefused?() }
            return
        }
        send([Input.gamepad(pad, s)], prev == nil || prev?.buttons != s.buttons)
    }

    private func freeSlot() -> Int? {
        (0..<Self.maxPads).first { slots[$0] == nil && $0 != screenSlot }
    }

    private func assign(_ c: GCController) -> Int? {
        if let i = slots.firstIndex(where: { $0 === c }) { return i }
        guard let free = freeSlot() else { return nil }
        slots[free] = c
        sent[free] = nil
        publish()
        return free
    }

    private func removed(_ c: GCController) {
        guard let pad = slots.firstIndex(where: { $0 === c }) else { return }
        slots[pad] = nil
        rumblers[pad]?.stop()
        rumblers[pad] = nil
        let wasSent = sent[pad] != nil
        sent[pad] = nil
        publish()
        if active && !refuse && wasSent { send([Input.gamepadRemoved(pad)], true) }
    }

    private func publish() {
        pads = slots.enumerated().compactMap { pad, c in
            if pad == screenSlot { return LocalPad(pad: pad, name: L.t("gamepad_screen"), rumble: phone != nil) }
            guard let c else { return nil }
            return LocalPad(pad: pad, name: c.vendorName ?? c.productCategory, rumble: c.haptics != nil)
        }
    }

    private func stopRumble() {
        for r in rumblers { r?.stop() }
        rumblers = Array(repeating: nil, count: Self.maxPads)
        phoneRumbler?.stop()
    }

    static func read(_ g: GCExtendedGamepad) -> PadState {
        var b = 0
        func on(_ x: GCControllerButtonInput?, _ bit: Int) { if x?.isPressed == true { b |= bit } }
        on(g.buttonA, XInput.a)
        on(g.buttonB, XInput.b)
        on(g.buttonX, XInput.x)
        on(g.buttonY, XInput.y)
        on(g.leftShoulder, XInput.leftShoulder)
        on(g.rightShoulder, XInput.rightShoulder)
        on(g.buttonMenu, XInput.start)
        on(g.buttonOptions, XInput.back)
        on(g.buttonHome, XInput.guide)
        on(g.leftThumbstickButton, XInput.leftThumb)
        on(g.rightThumbstickButton, XInput.rightThumb)
        on(g.dpad.up, XInput.dpadUp)
        on(g.dpad.down, XInput.dpadDown)
        on(g.dpad.left, XInput.dpadLeft)
        on(g.dpad.right, XInput.dpadRight)
        return PadState(
            buttons: b,
            leftTrigger: PadState.trigger(g.leftTrigger.value),
            rightTrigger: PadState.trigger(g.rightTrigger.value),
            leftX: PadState.stick(g.leftThumbstick.xAxis.value),
            leftY: PadState.stick(g.leftThumbstick.yAxis.value),
            rightX: PadState.stick(g.rightThumbstick.xAxis.value),
            rightY: PadState.stick(g.rightThumbstick.yAxis.value)
        )
    }
}

private final class Rumbler {
    private var engines: [CHHapticEngine] = []
    private var players: [CHHapticAdvancedPatternPlayer?] = []
    private var sharpness: [Float] = []

    init?(_ c: GCController) {
        guard let h = c.haptics else { return nil }
        let both = h.supportedLocalities.contains(.leftHandle) && h.supportedLocalities.contains(.rightHandle)
        let localities: [(GCHapticsLocality, Float)] = both ? [(.leftHandle, 0.2), (.rightHandle, 0.8)] : [(.default, 0.5)]
        for (l, s) in localities {
            guard let e = h.createEngine(withLocality: l) else { continue }
            add(e, sharpness: s)
        }
        if engines.isEmpty { return nil }
    }

    init?(phone: Void) {
        guard CHHapticEngine.capabilitiesForHardware().supportsHaptics, let e = try? CHHapticEngine() else { return nil }
        add(e, sharpness: 0.4)
    }

    private func add(_ e: CHHapticEngine, sharpness s: Float) {
        let i = engines.count
        e.resetHandler = { [weak self] in DispatchQueue.main.async { self?.players[i] = nil } }
        e.stoppedHandler = { [weak self] _ in DispatchQueue.main.async { self?.players[i] = nil } }
        engines.append(e)
        players.append(nil)
        sharpness.append(s)
    }

    func set(large: Int, small: Int) {
        let levels = engines.count >= 2 ? [large, small] : [max(large, small)]
        for (i, level) in levels.enumerated() where i < engines.count { play(i, Float(level) / 255) }
    }

    func stop() {
        for i in engines.indices { play(i, 0) }
        for e in engines { e.stop() }
    }

    private func play(_ i: Int, _ intensity: Float) {
        let control = [CHHapticDynamicParameter(parameterID: .hapticIntensityControl, value: intensity, relativeTime: 0)]
        if intensity <= 0 {
            try? players[i]?.stop(atTime: CHHapticTimeImmediate)
            players[i] = nil
            return
        }
        if let p = players[i] {
            try? p.sendParameters(control, atTime: CHHapticTimeImmediate)
            return
        }
        do {
            try engines[i].start()
            let event = CHHapticEvent(
                eventType: .hapticContinuous,
                parameters: [
                    CHHapticEventParameter(parameterID: .hapticIntensity, value: 1),
                    CHHapticEventParameter(parameterID: .hapticSharpness, value: sharpness[i]),
                ],
                relativeTime: 0,
                duration: 30
            )
            let p = try engines[i].makeAdvancedPlayer(with: CHHapticPattern(events: [event], parameters: []))
            p.loopEnabled = true
            try p.start(atTime: CHHapticTimeImmediate)
            try p.sendParameters(control, atTime: CHHapticTimeImmediate)
            players[i] = p
        } catch {
            Log.warn("can't make the gamepad vibrate: \(error)")
        }
    }
}
