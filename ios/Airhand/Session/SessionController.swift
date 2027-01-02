import AVFoundation
import GameController
import Observation
import SwiftUI
import UIKit

final class VideoView: UIView {
    override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }
    var displayLayer: AVSampleBufferDisplayLayer { layer as! AVSampleBufferDisplayLayer }

    override init(frame: CGRect) {
        super.init(frame: frame)
        displayLayer.videoGravity = .resize
        isUserInteractionEnabled = false
        backgroundColor = .black
    }

    required init?(coder: NSCoder) { fatalError() }
}

final class SessionCanvas: UIView {
    weak var controller: SessionController?

    override init(frame: CGRect) {
        super.init(frame: frame)
        isMultipleTouchEnabled = true
        backgroundColor = .black
    }

    required init?(coder: NSCoder) { fatalError() }

    override func touchesBegan(_ t: Set<UITouch>, with e: UIEvent?) { controller?.touches(t, e, .began) }
    override func touchesMoved(_ t: Set<UITouch>, with e: UIEvent?) { controller?.touches(t, e, .moved) }
    override func touchesEnded(_ t: Set<UITouch>, with e: UIEvent?) { controller?.touches(t, e, .ended) }
    override func touchesCancelled(_ t: Set<UITouch>, with e: UIEvent?) { controller?.touches(t, e, .cancelled) }
}

final class KeyField: UITextField, UITextFieldDelegate {
    var onText: (String) -> Void = { _ in }
    var onBackspace: () -> Void = {}
    var onEnter: () -> Void = {}
    var onComposing: (String) -> Void = { _ in }
    var onPresses: (Set<UIPress>, Bool) -> Bool = { _, _ in false }

    override init(frame: CGRect) {
        super.init(frame: frame)
        autocorrectionType = .no
        autocapitalizationType = .none
        spellCheckingType = .no
        smartQuotesType = .no
        smartDashesType = .no
        smartInsertDeleteType = .no
        keyboardType = .default
        returnKeyType = .default
        keyboardAppearance = .dark
        textColor = .clear
        tintColor = .clear
        delegate = self
        addTarget(self, action: #selector(changed), for: .editingChanged)
    }

    required init?(coder: NSCoder) { fatalError() }

    @objc private func changed() {
        if markedTextRange != nil {
            onComposing(text ?? "")
            return
        }
        onComposing("")
        if let t = text, !t.isEmpty {
            onText(t)
            text = ""
        }
    }

    override func deleteBackward() {
        if (text ?? "").isEmpty { onBackspace() } else { super.deleteBackward() }
    }

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        if markedTextRange == nil { onEnter() }
        return false
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !onPresses(presses, true) { super.pressesBegan(presses, with: event) }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !onPresses(presses, false) { super.pressesEnded(presses, with: event) }
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !onPresses(presses, false) { super.pressesCancelled(presses, with: event) }
    }
}

@Observable
final class KeyboardState {
    enum Sticky { case off, once, locked }
    static let mods = ["ControlLeft", "AltLeft", "ShiftLeft", "MetaLeft"]
    var mods: [String: Sticky] = [:]
    var composing = ""
    @ObservationIgnored var send: ([JSON]) -> Void = { _ in }

    func state(_ m: String) -> Sticky { mods[m] ?? .off }

    func toggle(_ m: String) {
        switch state(m) {
        case .off: mods[m] = .once
        case .once: mods[m] = .locked
        case .locked: mods[m] = .off
        }
    }

    private var active: [String] { Self.mods.filter { state($0) != .off } }

    private func consumeOnce() {
        for m in Self.mods where state(m) == .once { mods[m] = .off }
    }

    func press(_ code: String, shift: Bool = false) {
        var chord = active
        if shift && !chord.contains("ShiftLeft") { chord.append("ShiftLeft") }
        send(Input.chord(chord + [code]))
        consumeOnce()
    }

    func chord(_ codes: [String]) { send(Input.chord(codes)) }

    func text(_ s: String) {
        let mods = active
        if mods.isEmpty || mods == ["ShiftLeft"] && s.count > 1 {
            send([Input.text(s)])
            consumeOnce()
            return
        }
        for ch in s {
            if let (code, shift) = KeyMap.forChar(ch) { press(code, shift: shift) } else { send([Input.text(String(ch))]) }
        }
    }
}

struct ScreenOrientation {
    private var defaultLandscape: Bool
    private(set) var chosen: Bool?

    init(initialOs: OsKind = .unknown) {
        self.defaultLandscape = Self.defaultLandscape(for: initialOs)
    }

    var landscape: Bool { chosen ?? defaultLandscape }

    mutating func remoteOs(_ os: OsKind) {
        guard os != .unknown else { return }
        defaultLandscape = Self.defaultLandscape(for: os)
    }

    mutating func toggle(currentLandscape: Bool? = nil) {
        chosen = !(currentLandscape ?? landscape)
    }

    mutating func set(landscape: Bool) {
        chosen = landscape
    }

    mutating func clearChoice() {
        chosen = nil
    }

    static func defaultLandscape(for os: OsKind) -> Bool {
        !os.isPhone
    }
}

final class SessionController: UIViewController, Gestures.Out, UIPointerInteractionDelegate, UIGestureRecognizerDelegate,
    UIAdaptivePresentationControllerDelegate {
    let app: AppModel
    let session: RemoteSession
    private let canvas = SessionCanvas()
    private let video = VideoView()
    private let cursorLayer = CALayer()
    private let gestures = Gestures(slop: 8)
    private let keyField = KeyField()
    private let keyboard = KeyboardState()
    private let inputPage = InputPageState()
    private let game = GameLayerView()
    private let menuButton = FloatingMenuButton()
    private let edgeGrabber = UIView()
    private let edgeGrabberPill = UIView()
    private var overlayHost: UIHostingController<SessionOverlay>!
    private var bannerHost: UIHostingController<SessionBanner>!
    private var navHost: UIHostingController<NavKeysBar>?
    private var accessory: UIHostingController<KeyBar>!
    private var customInput: UIHostingController<KeyboardInputPanel>!
    private var customInputView: UIInputView!
    private var edgeRailHost: UIHostingController<RightQuickRail>!
    private var scrollbarTouchStart = CGPoint.zero
    private var scrollbarPosition = CGPoint(x: 1, y: 1)
    private var scrollbarDragStart = CGPoint.zero
    private var scrollbarTravel = CGSize.zero
    private var scrollbarHost: UIHostingController<VirtualScrollbarView>!
    private var mouseKeys: [UIButton] = []
    private var mousePositions = [MouseKeyPosition(normalized: CGPoint(x: 0, y: 1)),
                                  MouseKeyPosition(normalized: CGPoint(x: 1, y: 1))]
    private var mouseTravel = CGRect.zero
    private var mouseGrab = [CGPoint.zero, CGPoint.zero]
    private var lastScrollCompact: Bool?
    private var edgePan: UIScreenEdgePanGestureRecognizer!
    private var scrollGesture: UIPanGestureRecognizer!
    private var drawerBackdrop: UIControl?
    private var drawerContainer: UIView?
    private var drawerHost: UIHostingController<SessionMenu>?
    private var drawerDragOriginX: CGFloat = 0
    private var drawerSwiping = false

    private var zoom: CGFloat = 1
    private var offset: CGPoint = .zero
    private var keyboardHeight: CGFloat = 0
    private var systemKeyboardHeight: CGFloat = 0
    private var touchIds: [ObjectIdentifier: Int] = [:]
    private var nextTouchId = 0
    private var activeTouches: [ObjectIdentifier: UITouch] = [:]
    private var deltaRemainder = CGPoint.zero
    private var pressed: Set<String> = []
    private var escDownAt: Double?
    private var hoverPoint: CGPoint?
    private var lockSuspended = false
    private var mice: [GCMouse] = []
    private var menuMouseButtons: Set<String> = []
    private var mouseButtonDown: String?
    private var orientation: ScreenOrientation
    private var autoRotate: Bool
    private var appliedOrientationMask: UIInterfaceOrientationMask?
    private var lastReportedBoundsSize: CGSize = .zero
    private var pendingTransitionSize: CGSize?
    private var lastLinkedScreenMode: PhoneScreenMode = .off
    private var layerGeneration = 0
    private var gamepads: Gamepads!
    private var onScreen = false
    private var gamepadTold = false
    private var screenPadTold = false
    let ui = SessionUIState()

    init(app: AppModel, session: RemoteSession) {
        self.app = app
        self.session = session
        self.orientation = ScreenOrientation(initialOs: session.os)
        let initialLinked = session.linkedScreenMode
        self.lastLinkedScreenMode = initialLinked
        if initialLinked.enabled {
            self.orientation.set(landscape: initialLinked.landscape)
        }
        self.autoRotate = app.settings.autoRotate
        ui.mode = session.preferredTouchMode
        super.init(nibName: nil, bundle: nil)
        modalPresentationStyle = .fullScreen
        syncPortraitMode()
    }

    required init?(coder: NSCoder) { fatalError() }

    deinit {
        gamepads?.release()
    }

    override var prefersStatusBarHidden: Bool { true }
    override var prefersHomeIndicatorAutoHidden: Bool { true }
    override var preferredScreenEdgesDeferringSystemGestures: UIRectEdge { .all }
    override var canBecomeFirstResponder: Bool { true }

    private var desiredOrientationMask: UIInterfaceOrientationMask {
        guard UIDevice.current.userInterfaceIdiom == .phone else { return .all }
        if autoRotate && orientation.chosen == nil {
            return .allButUpsideDown
        }
        return orientation.landscape ? .landscapeRight : .portrait
    }

    override var supportedInterfaceOrientations: UIInterfaceOrientationMask {
        desiredOrientationMask
    }

    private var relative: Bool {
        guard !session.viewOnly, !session.os.isPhone else { return false }
        if session.mouseLock { return true }
        return !session.cursor.visible && !session.cursor.inFrame && !lockSuspended
    }

    override var prefersPointerLocked: Bool { relative && !mice.isEmpty }

    override func loadView() {
        canvas.controller = self
        view = canvas
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        overrideUserInterfaceStyle = .dark
        view.addSubview(video)
        cursorLayer.zPosition = 10
        cursorLayer.isHidden = true
        cursorLayer.magnificationFilter = .nearest
        view.layer.addSublayer(cursorLayer)

        game.os = session.os
        game.output.send = { [weak self] e in self?.session.input(e) }
        game.output.look = { [weak self] dx, dy in self?.look(dx, dy) }
        game.output.pad = { [weak self] s in self?.gamepads?.screen(s, rumble: self?.game.layout?.haptics ?? true) }
        view.addSubview(game)

        keyField.frame = CGRect(x: -100, y: -100, width: 10, height: 10)
        keyboard.send = { [weak self] e in self?.session.input(e) }
        keyField.onText = { [weak self] t in self?.keyboard.text(t) }
        keyField.onBackspace = { [weak self] in self?.keyboard.press("Backspace") }
        keyField.onEnter = { [weak self] in self?.keyboard.press("Enter") }
        keyField.onComposing = { [weak self] s in self?.keyboard.composing = s }
        keyField.onPresses = { [weak self] p, down in self?.hardwareKeys(p, down) ?? false }
        customInput = UIHostingController(rootView: KeyboardInputPanel(
            state: keyboard,
            session: session,
            page: inputPage,
            switchPage: { [weak self] page in self?.setInputPage(page) },
            hide: { [weak self] in self?.setKeyboard(false) },
            edit: { [weak self] item in self?.editShortcut(item) }
        ))
        customInputView = UIInputView(frame: CGRect(x: 0, y: 0, width: view.bounds.width, height: 300),
                                      inputViewStyle: .keyboard)
        customInputView.backgroundColor = UIColor(Theme.bg)
        customInput.view.backgroundColor = UIColor(Theme.bg)
        customInput.view.translatesAutoresizingMaskIntoConstraints = false
        customInputView.addSubview(customInput.view)
        NSLayoutConstraint.activate([
            customInput.view.topAnchor.constraint(equalTo: customInputView.topAnchor),
            customInput.view.leadingAnchor.constraint(equalTo: customInputView.leadingAnchor),
            customInput.view.trailingAnchor.constraint(equalTo: customInputView.trailingAnchor),
            customInput.view.bottomAnchor.constraint(equalTo: customInputView.bottomAnchor)
        ])
        accessory = UIHostingController(rootView: KeyBar(
            state: keyboard,
            os: session.os,
            page: inputPage,
            switchPage: { [weak self] page in self?.setInputPage(page) },
            hide: { [weak self] in self?.setKeyboard(false) }
        ))
        accessory.view.backgroundColor = .clear
        accessory.sizingOptions = [.intrinsicContentSize]
        accessory.view.frame = CGRect(x: 0, y: 0, width: view.bounds.width, height: 86)
        accessory.view.autoresizingMask = [.flexibleWidth]
        keyField.inputAccessoryView = accessory.view
        view.addSubview(keyField)

        edgeRailHost = UIHostingController(rootView: makeEdgeRail())
        edgeRailHost.view.backgroundColor = .clear
        addChild(edgeRailHost)
        view.addSubview(edgeRailHost.view)
        edgeRailHost.didMove(toParent: self)

        scrollbarHost = UIHostingController(rootView: makeScrollbar(compact: false))
        scrollbarHost.view.backgroundColor = .clear
        addChild(scrollbarHost)
        view.addSubview(scrollbarHost.view)
        scrollbarHost.didMove(toParent: self)
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(moveScrollbar(_:)))
        hold.minimumPressDuration = 0.5
        hold.allowableMovement = 8
        scrollbarHost.view.addGestureRecognizer(hold)

        addMouseKey(left: true)
        addMouseKey(left: false)

        edgeGrabber.backgroundColor = .clear
        edgeGrabberPill.backgroundColor = UIColor.white.withAlphaComponent(0.35)
        edgeGrabberPill.layer.cornerRadius = 2
        edgeGrabber.addSubview(edgeGrabberPill)
        edgeGrabber.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(edgeTapMenu)))
        view.addSubview(edgeGrabber)

        menuButton.onTap = { [weak self] in self?.openMenu() }
        view.addSubview(menuButton)

        bannerHost = UIHostingController(rootView: SessionBanner(session: session, app: app))
        bannerHost.view.backgroundColor = .clear
        bannerHost.sizingOptions = [.intrinsicContentSize]
        addChild(bannerHost)
        view.addSubview(bannerHost.view)
        bannerHost.didMove(toParent: self)

        overlayHost = UIHostingController(rootView: SessionOverlay(session: session, ui: ui, close: { [weak self] in self?.disconnect(confirm: false) }))
        overlayHost.view.backgroundColor = .clear
        addChild(overlayHost)
        view.addSubview(overlayHost.view)
        overlayHost.didMove(toParent: self)

        gestures.out = self
        session.onCursor = { [weak self] c in self?.cursorChanged(c) }

        let hover = UIHoverGestureRecognizer(target: self, action: #selector(hover(_:)))
        view.addGestureRecognizer(hover)
        scrollGesture = UIPanGestureRecognizer(target: self, action: #selector(scroll(_:)))
        scrollGesture.allowedScrollTypesMask = .all
        scrollGesture.allowedTouchTypes = []
        scrollGesture.cancelsTouchesInView = false
        scrollGesture.delegate = self
        view.addGestureRecognizer(scrollGesture)
        edgePan = UIScreenEdgePanGestureRecognizer(target: self, action: #selector(edgeSwipeMenu(_:)))
        edgePan.edges = .right
        edgePan.delegate = self
        view.addGestureRecognizer(edgePan)
        view.addInteraction(UIPointerInteraction(delegate: self))

        NotificationCenter.default.addObserver(self, selector: #selector(keyboardFrame(_:)), name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(keyboardFrame(_:)), name: UIResponder.keyboardWillHideNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(mouseConnected(_:)), name: .GCMouseDidConnect, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(mouseDisconnected(_:)), name: .GCMouseDidDisconnect, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(resignActive), name: UIApplication.willResignActiveNotification, object: nil)
        GCMouse.mice().forEach(setupMouse)

        gamepads = Gamepads { [weak self] events, now in self?.session.gamepad(events, now: now) }
        session.gamepads = gamepads
        session.onRumble = { [weak self] pad, large, small in self?.gamepads.rumble(pad, large: large, small: small) }
        session.onReleaseAll = { [weak self] in DispatchQueue.main.async { self?.gamepads.resync() } }
        gamepads.onRefused = { [weak self] in self?.gamepadRefused() }
        gamepads.onScreenIdle = { [weak self] in self?.screenPadIdle() }

        observe { [weak self] in self?.sessionChanged() }
        observe { [weak self] in self?.gameChanged() }
        observe { [weak self] in self?.gamepadsChanged() }
        cursorChanged(session.cursor)
    }

    private func gamepadsChanged() {
        let state = session.gamepadState
        if state == nil { gamepadTold = false }
        screenPadTold = false
        gamepads.refuse = state?.usable != true
        gamepads.active = !session.viewOnly && onScreen && session.phase == .live && state != nil && session.gamepadEnabled
    }

    private func gamepadRefused() {
        guard !gamepadTold, let s = session.gamepadState else { return }
        gamepadTold = true
        app.show(L.t("gamepad_refused", GamepadPage.hint(s, os: session.os, detail: session.gamepadDetail)))
    }

    private func screenPadIdle() {
        guard !screenPadTold, onScreen, session.phase == .live else { return }
        let text: String
        if !session.gamepadEnabled {
            text = L.t("gamepad_screen_off")
        } else if session.gamepadState == nil {
            text = L.t("gamepad_screen_unknown")
        } else {
            return
        }
        screenPadTold = true
        app.show(text)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        applyOrientation()
        layerGeneration += 1
        let generation = layerGeneration
        ui.hasVideo = false
        updateOverlay()
        session.decoder.setLayer(video.displayLayer) { [weak self] in
            guard let self, self.layerGeneration == generation else { return }
            self.ui.hasVideo = true
            self.updateOverlay()
        }
        becomeFirstResponder()
        onScreen = true
        gamepadsChanged()
        #if DEBUG
        if UserDefaults.standard.bool(forKey: "AirhandNoTips") { app.settings.tipsShown = true }
        if UserDefaults.standard.bool(forKey: "AirhandSelfTest") { DispatchQueue.main.asyncAfter(deadline: .now() + 3) { self.selfTest() } }
        if UserDefaults.standard.bool(forKey: "AirhandOpenMenu") { DispatchQueue.main.asyncAfter(deadline: .now() + 3) { self.openMenu() } }
        if UserDefaults.standard.bool(forKey: "AirhandGame") { app.games.setEnabled(session.code, true) }
        if UserDefaults.standard.bool(forKey: "AirhandKeyboard") { DispatchQueue.main.asyncAfter(deadline: .now() + 3) { self.setKeyboard(true) } }
        if UserDefaults.standard.bool(forKey: "AirhandEditGame") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 3) { if let l = self.app.games.active(self.session.code) { self.editGame(l) } }
        }
        #endif
        if !session.viewOnly && !app.settings.tipsShown {
            app.settings.tipsShown = true
            showTips()
        }
    }

    #if DEBUG
    private func selfTest() {
        let c = CGPoint(x: view.bounds.midX, y: view.bounds.midY)
        var t = CACurrentMediaTime() * 1000
        func p(_ id: Int, _ x: CGFloat, _ y: CGFloat) -> Gestures.P { Gestures.P(id: id, x: x, y: y) }
        Log.info("selftest: slide")
        gestures.down(p(1, c.x, c.y), t)
        for i in 1...10 { t += 16; gestures.move([p(1, c.x + CGFloat(i) * 12, c.y + CGFloat(i) * 4)], t) }
        t += 16; gestures.up(p(1, c.x + 120, c.y + 40), t)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) {
            Log.info("selftest: tap")
            var t = CACurrentMediaTime() * 1000
            self.gestures.down(p(2, c.x, c.y), t)
            t += 80; self.gestures.up(p(2, c.x, c.y), t)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.4) {
            Log.info("selftest: two-finger scroll")
            var t = CACurrentMediaTime() * 1000
            self.gestures.down(p(3, c.x - 40, c.y), t)
            t += 10; self.gestures.pointerDown(p(4, c.x + 40, c.y), [p(3, c.x - 40, c.y), p(4, c.x + 40, c.y)], t)
            for i in 1...8 { t += 16; self.gestures.move([p(3, c.x - 40, c.y + CGFloat(i) * 10), p(4, c.x + 40, c.y + CGFloat(i) * 10)], t) }
            t += 16; self.gestures.pointerUp(p(4, c.x + 40, c.y + 80), remaining: 1, t)
            t += 16; self.gestures.up(p(3, c.x - 40, c.y + 80), t)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.2) {
            Log.info("selftest: keyboard")
            self.keyboard.text("hello 你好")
            self.keyboard.toggle("ControlLeft")
            self.keyboard.text("c")
            self.keyboard.press("Enter")
        }
    }
    #endif

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        game.releaseAll()
        releaseKeys()
        onScreen = false
        gamepadsChanged()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        layerGeneration += 1
        session.decoder.setLayer(nil)
    }

    private func observe(_ apply: @escaping () -> Void) {
        withObservationTracking(apply) { [weak self] in
            DispatchQueue.main.async { if self != nil { self?.observe(apply) } }
        }
    }

    private func sessionChanged() {
        _ = session.phase
        _ = session.videoSize
        _ = session.mouseLock
        _ = session.hostOs
        _ = session.hello
        _ = session.linkedScreenMode
        _ = app.settings.autoRotate
        _ = app.settings.navKeys
        _ = app.settings.floatingBall
        _ = app.settings.virtualScrollbar
        _ = app.settings.virtualMouseButtons
        updateMode()
        updateOrientation()
        updateNavBar()
        updateOverlay()
        view.setNeedsLayout()
        if session.phase != .live {
            game.releaseAll()
            releaseKeys()
        }
    }

    private func gameChanged() {
        let l = (session.viewOnly || session.os.isPhone) ? nil : app.games.active(session.code)
        game.apply(l)
        gestures.lookGain = l.map { CGFloat($0.lookSpeed) }
        if l?.usesPad != true { gamepads?.screen(nil) }
        updateFloatingControls()
    }

    private func makeEdgeRail() -> RightQuickRail {
        let supportsDesktopShortcuts = ![OsKind.android, .ios, .unknown].contains(session.os)
        return RightQuickRail(
            viewOnly: session.viewOnly,
            compactOnly: keyboardHeight > 0,
            keyboardOpen: keyField.isFirstResponder || keyboardHeight > 0,
            activeTab: inputPage.selected,
            supportsDesktopShortcuts: supportsDesktopShortcuts,
            onMenu: { [weak self] in self?.openMenu() },
            onKeyboard: { [weak self] in self?.toggleKeyboardTab(KeyboardTab.ime.rawValue) },
            onShowDesktop: { [weak self] in
                guard let self else { return }
                self.keyboard.chord(self.session.os == .mac ? ["F11"] : ["MetaLeft", "KeyD"])
            },
            onShowWindows: { [weak self] in
                guard let self else { return }
                self.keyboard.chord(self.session.os == .mac ? ["ControlLeft", "ArrowUp"] : ["MetaLeft", "Tab"])
            }
        )
    }

    private func makeScrollbar(compact: Bool) -> VirtualScrollbarView {
        VirtualScrollbarView(compact: compact) { [weak self] dy in
            self?.wheel(0, dy)
        }
    }

    private func updateFloatingControls() {
        let live = session.phase == .live
        let kbOpen = keyboardHeight > 0
        let gameActive = game.layout != nil && !session.os.isPhone && !kbOpen
        let showBall = live && app.settings.floatingBall
        let showRail = live && !app.settings.floatingBall
        let showScroll = live && !session.viewOnly && app.settings.virtualScrollbar && !kbOpen && !gameActive
        let showMouse = live && !session.viewOnly && !session.os.isPhone && app.settings.virtualMouseButtons && !kbOpen && !gameActive

        menuButton.isHidden = !showBall
        edgeGrabber.isHidden = !showBall
        edgeRailHost.view.isHidden = !showRail
        scrollbarHost.view.isHidden = !showScroll
        for key in mouseKeys { key.isHidden = !showMouse }

        edgeRailHost.rootView = makeEdgeRail()
        let compact = view.bounds.width > view.bounds.height
        if lastScrollCompact != compact {
            lastScrollCompact = compact
            scrollbarHost.rootView = makeScrollbar(compact: compact)
        }
        view.setNeedsLayout()
    }

    private func updateOverlay() {
        let live = session.phase == .live
        let hide = live && ui.hasVideo
        overlayHost.view.isHidden = hide
        updateFloatingControls()
    }

    private func layoutFloatingControls() {
        let b = view.bounds
        let safe = view.safeAreaInsets
        let area = b.inset(by: safe)
        let compact = b.width > b.height
        if lastScrollCompact != compact {
            lastScrollCompact = compact
            scrollbarHost.rootView = makeScrollbar(compact: compact)
        }

        let navShowing = navHost?.view.isHidden == false
        let bottomObstruction = max(keyboardHeight, navShowing ? 52 + safe.bottom : safe.bottom)
        let usableBottom = b.height - bottomObstruction - 8

        var menuArea = area
        menuArea.size.height = max(0, min(area.maxY, usableBottom) - area.minY)
        menuButton.layoutIn(menuArea)

        let grabH: CGFloat = 144
        let grabW: CGFloat = 22
        edgeGrabber.frame = CGRect(x: b.width - safe.right - grabW, y: max(area.minY + 4, area.midY - grabH / 2), width: grabW, height: grabH)
        edgeGrabberPill.frame = CGRect(x: grabW - 7, y: (grabH - 44) / 2, width: 4, height: 44)

        let railW: CGFloat = 62
        let desktopShortcuts = ![OsKind.android, .ios, .unknown].contains(session.os)
        let railItems: CGFloat = keyboardHeight > 0 || session.viewOnly ? 1 : (desktopShortcuts ? 4 : 2)
        let railH = railItems * 54 + (railItems - 1) * 2 + 16
        let scrollW: CGFloat = 42
        let scrollH: CGFloat = compact ? 138 : 166
        let railY = max(area.minY + 4, area.minY + (usableBottom - area.minY - railH) / 2)
        edgeRailHost.view.frame = CGRect(x: area.maxX - railW, y: railY, width: railW, height: railH)

        let minX = area.minX + 8
        let minY = area.minY + 8
        scrollbarTravel = CGSize(width: max(0, area.maxX - railW - scrollW - 10 - minX),
                                  height: max(0, usableBottom - scrollH - minY - (mouseKeys.first?.isHidden == false ? 66 : 0)))
        let x = minX + scrollbarPosition.x * scrollbarTravel.width
        let y = minY + scrollbarPosition.y * scrollbarTravel.height
        scrollbarHost.view.frame = CGRect(x: x, y: y, width: scrollW, height: scrollH)

        mouseTravel = CGRect(x: minX, y: minY, width: max(0, area.maxX - railW - 52 - minX),
                             height: max(0, usableBottom - 58 - minY))
        for (index, key) in mouseKeys.enumerated() {
            var frame = CGRect(origin: mousePositions[index].origin(in: mouseTravel), size: CGSize(width: 52, height: 52))
            let other = index == 0 ? mousePositions[1].origin(in: mouseTravel) : mouseKeys[0].frame.origin
            let otherFrame = CGRect(origin: other, size: frame.size)
            if frame.intersects(otherFrame) || (!scrollbarHost.view.isHidden && frame.intersects(scrollbarHost.view.frame)) {
                frame.origin = CGPoint(x: index == 0 ? mouseTravel.minX : mouseTravel.maxX, y: mouseTravel.maxY)
                if frame.intersects(otherFrame) {
                    frame.origin.x = index == 0 ? mouseTravel.maxX : mouseTravel.minX
                }
            }
            key.frame = frame
        }
    }

    private func addMouseKey(left: Bool) {
        let key = UIButton(type: .custom)
        let name = left ? "left" : "right"
        key.accessibilityLabel = L.t(left ? "mouse_btn_left_desc" : "mouse_btn_right_desc")
        let renderer = ImageRenderer(content: MouseKeyIcon(left: left))
        renderer.scale = traitCollection.displayScale
        key.setImage(renderer.uiImage?.withRenderingMode(.alwaysOriginal), for: .normal)
        key.backgroundColor = UIColor(red: 0.09, green: 0.125, blue: 0.18, alpha: 0.92)
        key.layer.cornerRadius = 26
        key.layer.borderWidth = 1
        key.layer.borderColor = UIColor.white.withAlphaComponent(0.24).cgColor
        key.addAction(UIAction { [weak self] _ in
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            self?.session.input([Input.button(name, true), Input.button(name, false)])
        }, for: .touchUpInside)
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(moveMouseKey(_:)))
        hold.minimumPressDuration = 0.5
        hold.allowableMovement = 8
        hold.cancelsTouchesInView = true
        key.addGestureRecognizer(hold)
        view.addSubview(key)
        mouseKeys.append(key)
    }

    @objc private func moveMouseKey(_ gesture: UILongPressGestureRecognizer) {
        guard let key = gesture.view as? UIButton, let index = mouseKeys.firstIndex(of: key) else { return }
        let point = gesture.location(in: view)
        switch gesture.state {
        case .began:
            key.cancelTracking(with: nil)
            mouseGrab[index] = CGPoint(x: point.x - key.frame.minX, y: point.y - key.frame.minY)
            key.layer.borderColor = UIColor.systemMint.cgColor
            key.layer.borderWidth = 2
            UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        case .changed:
            var next = mousePositions[index]
            next.move(to: CGPoint(x: point.x - mouseGrab[index].x, y: point.y - mouseGrab[index].y), in: mouseTravel)
            let frame = CGRect(origin: next.origin(in: mouseTravel), size: key.bounds.size)
            guard !frame.intersects(mouseKeys[1 - index].frame),
                  scrollbarHost.view.isHidden || !frame.intersects(scrollbarHost.view.frame) else { return }
            mousePositions[index] = next
            key.frame = frame
        default:
            key.layer.borderColor = UIColor.white.withAlphaComponent(0.24).cgColor
            key.layer.borderWidth = 1
        }
    }

    @objc private func moveScrollbar(_ gesture: UILongPressGestureRecognizer) {
        let touch = gesture.location(in: view)
        switch gesture.state {
        case .began:
            scrollbarDragStart = scrollbarPosition
            scrollbarTouchStart = touch
            UIImpactFeedbackGenerator(style: .medium).impactOccurred()
            return
        case .cancelled:
            scrollbarPosition = scrollbarDragStart
            layoutFloatingControls()
            return
        case .changed, .ended:
            break
        default:
            return
        }
        let delta = CGPoint(x: touch.x - scrollbarTouchStart.x, y: touch.y - scrollbarTouchStart.y)
        if scrollbarTravel.width > 0 {
            scrollbarPosition.x = min(1, max(0, scrollbarDragStart.x + delta.x / scrollbarTravel.width))
        }
        if scrollbarTravel.height > 0 {
            scrollbarPosition.y = min(1, max(0, scrollbarDragStart.y + delta.y / scrollbarTravel.height))
        }
        layoutFloatingControls()
    }

    private func bringChromeToFront() {
        if let nav = navHost { view.bringSubviewToFront(nav.view) }
        view.bringSubviewToFront(edgeRailHost.view)
        view.bringSubviewToFront(scrollbarHost.view)
        for key in mouseKeys { view.bringSubviewToFront(key) }
        view.bringSubviewToFront(edgeGrabber)
        view.bringSubviewToFront(menuButton)
        view.bringSubviewToFront(bannerHost.view)
        view.bringSubviewToFront(overlayHost.view)
        if let backdrop = drawerBackdrop { view.bringSubviewToFront(backdrop) }
        if let container = drawerContainer { view.bringSubviewToFront(container) }
    }

    private func drawerWidth(for bounds: CGRect) -> CGFloat {
        // Size the content for three tiles and keep a tappable strip outside.
        let preferred = UIFontMetrics.default.scaledValue(for: 288, compatibleWith: traitCollection)
        let content = min(331, max(288, preferred))
        return min(max(0, bounds.width - 48), content + view.safeAreaInsets.right)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let b = view.bounds
        overlayHost.view.frame = b
        game.frame = availableRect()
        game.setNeedsLayout()
        layoutFloatingControls()
        let w = min(480, max(1, b.width - 32))
        let bannerSize = bannerHost.sizeThatFits(in: CGSize(width: w, height: b.height))
        bannerHost.view.frame = CGRect(x: (b.width - w) / 2, y: view.safeAreaInsets.top + 8, width: w, height: max(bannerSize.height, 0))
        if let nav = navHost {
            let h: CGFloat = 52 + view.safeAreaInsets.bottom
            nav.view.frame = CGRect(x: 0, y: b.height - h - keyboardHeight, width: b.width, height: h)
        }
        if let backdrop = drawerBackdrop, let container = drawerContainer, !drawerSwiping {
            backdrop.frame = b
            let dw = drawerWidth(for: b)
            container.frame = CGRect(x: b.width - dw, y: 0, width: dw, height: b.height)
        }
        layoutVideo()
        if b.width > 0 && b.height > 0 {
            if b.size != lastReportedBoundsSize {
                lastReportedBoundsSize = b.size
                if let sz = ScreenMetrics.sessionSizePx(for: view) {
                    session.updateScreenSize(width: sz.width, height: sz.height)
                }
            }
            if !isBeingDismissed {
                if let target = pendingTransitionSize {
                    if b.size == target {
                        pendingTransitionSize = nil
                        syncPortraitMode(for: b.size)
                    }
                } else {
                    syncPortraitMode(for: b.size)
                }
            }
        }
    }

    override func viewWillTransition(to size: CGSize, with coordinator: UIViewControllerTransitionCoordinator) {
        super.viewWillTransition(to: size, with: coordinator)
        if !isBeingDismissed && size.width > 0 && size.height > 0 {
            systemKeyboardHeight = 0
            pendingTransitionSize = size
            syncPortraitMode(for: size)
            coordinator.animate(alongsideTransition: nil) { [weak self] _ in
                guard let self else { return }
                self.pendingTransitionSize = nil
                if !self.isBeingDismissed, let b = self.viewIfLoaded?.bounds.size, b.width > 0, b.height > 0 {
                    self.syncPortraitMode(for: b)
                    if self.keyField.inputView === self.customInputView, self.customInputView != nil {
                        self.resizeKeyboard(for: b)
                        if self.keyField.isFirstResponder { self.keyField.reloadInputViews() }
                    }
                }
            }
        }
    }

    private func availableRect() -> CGRect {
        var r = view.bounds
        r.size.height -= keyboardHeight
        if let nav = navHost, !nav.view.isHidden { r.size.height -= 52 + (keyboardHeight > 0 ? 0 : view.safeAreaInsets.bottom) }
        return r
    }

    private func fittedRect() -> CGRect {
        let avail = availableRect()
        guard let vs = session.videoSize, vs.width > 0, vs.height > 0 else { return avail }
        let s = min(avail.width / vs.width, avail.height / vs.height)
        let size = CGSize(width: vs.width * s, height: vs.height * s)
        return CGRect(x: avail.midX - size.width / 2, y: avail.midY - size.height / 2, width: size.width, height: size.height)
    }

    private var contentRect: CGRect {
        let fit = fittedRect()
        let size = CGSize(width: fit.width * zoom, height: fit.height * zoom)
        return CGRect(x: fit.midX - size.width / 2 + offset.x, y: fit.midY - size.height / 2 + offset.y, width: size.width, height: size.height)
    }

    private func clampOffset() {
        let avail = availableRect()
        let fit = fittedRect()
        let size = CGSize(width: fit.width * zoom, height: fit.height * zoom)
        func clamp(_ o: CGFloat, _ content: CGFloat, _ space: CGFloat, _ fitMid: CGFloat, _ availMin: CGFloat) -> CGFloat {
            if content <= space { return (availMin + space / 2) - fitMid }
            let minO = availMin + space - (fitMid + content / 2)
            let maxO = availMin - (fitMid - content / 2)
            return min(max(o, minO), maxO)
        }
        offset.x = clamp(offset.x, size.width, avail.width, fit.midX, avail.minX)
        offset.y = clamp(offset.y, size.height, avail.height, fit.midY, avail.minY)
    }

    private func layoutVideo() {
        updateStreamViewport()
        clampOffset()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        video.frame = contentRect.integral
        CATransaction.commit()
        updateCursorLayer()
    }

    private func effectiveLandscape(for size: CGSize? = nil) -> Bool {
        if UIDevice.current.userInterfaceIdiom == .phone && !(autoRotate && orientation.chosen == nil) {
            return orientation.landscape
        }
        if let size, size.width > 0, size.height > 0 {
            return size.width >= size.height
        }
        if let b = viewIfLoaded?.bounds.size, b.width > 0, b.height > 0 {
            return b.width >= b.height
        }
        if let scene = viewIfLoaded?.window?.windowScene
            ?? UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first(where: { $0.activationState == .foregroundActive })
            ?? UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first {
            return scene.effectiveGeometry.interfaceOrientation.isLandscape
        }
        let mainBounds = UIScreen.main.bounds.size
        return mainBounds.width >= mainBounds.height
    }

    private func syncPortraitMode(for size: CGSize? = nil) {
        session.setPortraitMode(!effectiveLandscape(for: size))
    }

    private func updateOrientation() {
        if UIDevice.current.userInterfaceIdiom == .phone {
            let autoRotateChanged = autoRotate != app.settings.autoRotate
            if autoRotateChanged {
                autoRotate = app.settings.autoRotate
                orientation.clearChoice()
            }
            orientation.remoteOs(session.os)
            let linked = session.linkedScreenMode
            if linked != lastLinkedScreenMode {
                lastLinkedScreenMode = linked
                if linked.enabled {
                    orientation.set(landscape: linked.landscape)
                } else {
                    orientation.clearChoice()
                }
            } else if autoRotateChanged && linked.enabled {
                orientation.set(landscape: linked.landscape)
            }
            applyOrientation()
        }
        if pendingTransitionSize == nil {
            syncPortraitMode()
        }
    }

    private func applyOrientation() {
        guard UIDevice.current.userInterfaceIdiom == .phone else { return }
        let mask = desiredOrientationMask
        guard !isBeingDismissed, app.session === session else { return }
        if let scene = view.window?.windowScene, appliedOrientationMask != mask {
            appliedOrientationMask = mask
            setNeedsUpdateOfSupportedInterfaceOrientations()
            scene.requestGeometryUpdate(.iOS(interfaceOrientations: mask)) { _ in }
        }
    }

    func rotate() {
        guard UIDevice.current.userInterfaceIdiom == .phone else { return }
        let currentLandscape: Bool
        if autoRotate && orientation.chosen == nil {
            currentLandscape = view.bounds.width > view.bounds.height
        } else {
            currentLandscape = orientation.landscape
        }
        orientation.toggle(currentLandscape: currentLandscape)
        applyOrientation()
        pendingTransitionSize = nil
        syncPortraitMode()
        if orientation.landscape && session.linkedScreenMode == .portrait {
            lastLinkedScreenMode = .landscape
            session.setMatchScreenMode(.landscape, activate: true)
        }
    }

    private func updateMode() {
        let os = session.os
        if os.isPhone {
            gestures.mode = (session.hello?.touch ?? false) ? .multitouch : .passthrough
        } else {
            let m = ui.mode ?? (app.settings.touchMode == "touch" ? "touch" : "trackpad")
            gestures.mode = m == "touch" ? .touch : .trackpad
        }
        gestures.relative = relative
        ui.effectiveMode = gestures.mode == .touch ? "touch" : (gestures.mode == .trackpad ? "trackpad" : "phone")
        setNeedsUpdateOfPrefersPointerLocked()
        updateCursorLayer()
    }

    func setMode(_ m: String) {
        ui.mode = m
        session.setTouchMode(m)
        updateMode()
    }

    private func updateNavBar() {
        let show = !session.viewOnly && session.os.isPhone && session.os != .ios && app.settings.navKeys
            && (session.hello?.actions.contains(.back) ?? false)
        if show, navHost == nil {
            let h = UIHostingController(rootView: NavKeysBar(action: { [weak self] a in
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                self?.session.system(a)
            }))
            h.view.backgroundColor = .clear
            addChild(h)
            view.addSubview(h.view)
            h.didMove(toParent: self)
            navHost = h
            bringChromeToFront()
        } else if !show, let h = navHost {
            h.willMove(toParent: nil)
            h.view.removeFromSuperview()
            h.removeFromParent()
            navHost = nil
        }
    }

    private static let defaultCursor: CGImage = {
        let r = UIGraphicsImageRenderer(size: CGSize(width: 18, height: 26))
        let img = r.image { ctx in
            let p = UIBezierPath()
            p.move(to: CGPoint(x: 1, y: 1))
            p.addLine(to: CGPoint(x: 1, y: 21))
            p.addLine(to: CGPoint(x: 6, y: 16.5))
            p.addLine(to: CGPoint(x: 9.5, y: 24.5))
            p.addLine(to: CGPoint(x: 12.5, y: 23))
            p.addLine(to: CGPoint(x: 9, y: 15))
            p.addLine(to: CGPoint(x: 15.5, y: 15))
            p.close()
            UIColor.black.setFill()
            p.fill()
            UIColor.white.setStroke()
            p.lineWidth = 1.4
            p.stroke()
        }
        return img.cgImage!
    }()

    private func cursorChanged(_ c: CursorState) {
        let was = gestures.relative
        gestures.relative = relative
        if was != gestures.relative {
            if gestures.relative { menuButton.hover(at: nil) } else { lockSuspended = false }
            setNeedsUpdateOfPrefersPointerLocked()
        }
        updateCursorLayer()
    }

    private func updateCursorLayer() {
        let c = session.cursor
        let mouse = hoverPoint != nil
        let show = session.phase == .live && !session.viewOnly && !session.os.isPhone && !relative && c.visible
            && (gestures.mode == .trackpad || gestures.mode == .touch || mouse) && (!c.inFrame || app.settings.localCursor)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        guard show else {
            cursorLayer.isHidden = true
            return
        }
        let rect = contentRect
        let img: CGImage
        let size: CGSize
        let hot: CGPoint
        if let custom = c.image {
            let d = session.displays.first { $0.index == session.currentDisplay }
            let srcW = CGFloat(d?.width ?? Int(session.videoSize?.width ?? CGFloat(custom.width)))
            let span = CGFloat(max(custom.width, custom.height))
            let scale = max(22 / span, min(rect.width / max(srcW, 1), 44 / span))
            img = custom
            size = CGSize(width: CGFloat(custom.width) * scale, height: CGFloat(custom.height) * scale)
            hot = CGPoint(x: CGFloat(c.hotX) * scale, y: CGFloat(c.hotY) * scale)
        } else {
            img = Self.defaultCursor
            size = CGSize(width: 18, height: 26)
            hot = CGPoint(x: 1, y: 1)
        }
        let p = mouse ? hoverPoint! : CGPoint(x: rect.minX + rect.width * gestures.cursorX, y: rect.minY + rect.height * gestures.cursorY)
        cursorLayer.contents = img
        cursorLayer.frame = CGRect(x: p.x - hot.x, y: p.y - hot.y, width: size.width, height: size.height)
        cursorLayer.isHidden = false
    }

    func touches(_ set: Set<UITouch>, _ event: UIEvent?, _ phase: UITouch.Phase) {
        guard session.phase == .live else { return }
        var fingers: [UITouch] = []
        for t in set {
            if t.type == .indirectPointer {
                mouseTouch(t, event, phase)
            } else {
                fingers.append(t)
            }
        }
        guard !fingers.isEmpty else { return }
        let ms = (fingers.first?.timestamp ?? 0) * 1000
        func p(_ t: UITouch) -> Gestures.P {
            let id = touchIds[ObjectIdentifier(t)] ?? 0
            let l = t.location(in: view)
            return Gestures.P(id: id, x: l.x, y: l.y)
        }
        switch phase {
        case .began:
            for t in fingers {
                touchIds[ObjectIdentifier(t)] = nextTouchId
                nextTouchId += 1
                let first = activeTouches.isEmpty
                activeTouches[ObjectIdentifier(t)] = t
                if first {
                    gestures.down(p(t), ms)
                } else {
                    gestures.pointerDown(p(t), activeTouches.values.map(p), ms)
                }
            }
        case .moved:
            gestures.move(activeTouches.values.map(p), ms)
        case .ended:
            for t in fingers {
                activeTouches[ObjectIdentifier(t)] = nil
                let remaining = activeTouches.count
                if remaining == 0 { gestures.up(p(t), ms) } else { gestures.pointerUp(p(t), remaining: remaining, ms) }
                touchIds[ObjectIdentifier(t)] = nil
            }
        default:
            for t in fingers {
                activeTouches[ObjectIdentifier(t)] = nil
                touchIds[ObjectIdentifier(t)] = nil
            }
            if activeTouches.isEmpty { gestures.cancel() }
        }
        if activeTouches.isEmpty { touchIds.removeAll() }
    }

    func toRemote(_ p: CGPoint) -> CGPoint? {
        guard session.videoSize != nil else { return nil }
        let r = contentRect
        guard r.width > 0, r.height > 0 else { return nil }
        return CGPoint(x: min(max((p.x - r.minX) / r.width, 0), 1), y: min(max((p.y - r.minY) / r.height, 0), 1))
    }

    func contentSize() -> CGSize { contentRect.size }

    func move(_ nx: CGFloat, _ ny: CGFloat) {
        session.input([Input.move(Double(nx), Double(ny))], now: false)
        if hoverPoint == nil { updateCursorLayer() }
    }

    func delta(_ nx: CGFloat, _ ny: CGFloat) {
        let d = session.displays.first { $0.index == session.currentDisplay }
        let w = CGFloat(d?.width ?? Int(session.videoSize?.width ?? 1920))
        let h = CGFloat(d?.height ?? Int(session.videoSize?.height ?? 1080))
        sendDelta(nx * w, ny * h)
    }

    private func sendDelta(_ dx: CGFloat, _ dy: CGFloat) {
        deltaRemainder.x += dx
        deltaRemainder.y += dy
        let ix = Int(deltaRemainder.x.rounded(.towardZero)), iy = Int(deltaRemainder.y.rounded(.towardZero))
        guard ix != 0 || iy != 0 else { return }
        deltaRemainder.x -= CGFloat(ix)
        deltaRemainder.y -= CGFloat(iy)
        session.input([Input.delta(ix, iy)], now: false)
    }

    private func look(_ dx: CGFloat, _ dy: CGFloat) {
        guard relative else { return }
        let size = contentRect.size
        guard size.width > 0, size.height > 0 else { return }
        let g = gestures.lookGain ?? 1
        delta(dx / size.width * g, dy / size.height * g)
    }

    func button(_ b: String, _ down: Bool) { session.input([Input.button(b, down)]) }
    func wheel(_ dx: Int, _ dy: Int) { session.input([Input.wheel(dx, dy)]) }

    func zoom(_ factor: CGFloat, _ focus: CGPoint) {
        let old = zoom
        zoom = min(max(zoom * factor, 1), 6)
        let f = zoom / old
        let r = contentRect
        let cx = r.midX, cy = r.midY
        offset.x += (focus.x - cx) * (1 - f)
        offset.y += (focus.y - cy) * (1 - f)
        layoutVideo()
    }

    func pan(_ dx: CGFloat, _ dy: CGFloat) {
        guard zoom > 1 else { return }
        offset.x += dx
        offset.y += dy
        layoutVideo()
    }

    func follow() {
        guard zoom > 1 else { updateCursorLayer(); return }
        let r = contentRect
        let avail = availableRect().insetBy(dx: 40, dy: 40)
        let p = CGPoint(x: r.minX + r.width * gestures.cursorX, y: r.minY + r.height * gestures.cursorY)
        if p.x < avail.minX { offset.x += avail.minX - p.x }
        if p.x > avail.maxX { offset.x -= p.x - avail.maxX }
        if p.y < avail.minY { offset.y += avail.minY - p.y }
        if p.y > avail.maxY { offset.y -= p.y - avail.maxY }
        layoutVideo()
    }

    private func updateStreamViewport() {
        guard let scale = view.window?.screen.scale else { return }
        // Keyboard appearance should pan the picture without resizing the stream.
        var size = view.bounds.size
        if let nav = navHost, !nav.view.isHidden {
            size.height -= 52 + view.safeAreaInsets.bottom
        }
        session.setViewport(size: CGSize(width: size.width * scale, height: size.height * scale),
                            zoom: zoom > 1.05 ? zoom : 1)
    }

    func fitScreen() {
        zoom = 1
        offset = .zero
        layoutVideo()
    }

    func haptic() { UIImpactFeedbackGenerator(style: .medium).impactOccurred() }

    func ripple(_ p: CGPoint) {
        let l = CAShapeLayer()
        l.path = UIBezierPath(ovalIn: CGRect(x: -22, y: -22, width: 44, height: 44)).cgPath
        l.position = p
        l.fillColor = UIColor(white: 1, alpha: 0.28).cgColor
        l.strokeColor = UIColor(white: 1, alpha: 0.6).cgColor
        l.lineWidth = 1.5
        l.zPosition = 20
        view.layer.addSublayer(l)
        let scale = CABasicAnimation(keyPath: "transform.scale")
        scale.fromValue = 0.5
        scale.toValue = 1.3
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 1
        fade.toValue = 0
        let g = CAAnimationGroup()
        g.animations = [scale, fade]
        g.duration = 0.35
        g.isRemovedOnCompletion = false
        g.fillMode = .forwards
        CATransaction.begin()
        CATransaction.setCompletionBlock { l.removeFromSuperlayer() }
        l.add(g, forKey: nil)
        CATransaction.commit()
    }

    func toggleKeyboard() { setKeyboard(!keyField.isFirstResponder) }

    func touch(_ id: Int, _ phase: String, _ nx: CGFloat, _ ny: CGFloat) {
        session.input([Input.touch(id, phase, Double(nx), Double(ny))], now: phase != "move")
    }

    func setKeyboard(_ on: Bool) {
        if on {
            guard !session.viewOnly else { return }
            game.releaseAll()
            keyField.becomeFirstResponder()
            updateFloatingControls()
        } else {
            keyboard.mods.removeAll()
            keyField.resignFirstResponder()
            setInputPage(0)
            becomeFirstResponder()
            updateFloatingControls()
        }
    }

    private func toggleKeyboardTab(_ tab: Int) {
        guard !session.viewOnly else { return }
        let active = keyField.isFirstResponder || keyboardHeight > 0
        if active, (tab == KeyboardTab.ime.rawValue ? inputPage.selected != KeyboardTab.shortcuts.rawValue : inputPage.selected == tab) {
            setKeyboard(false)
            return
        }
        setInputPage(tab)
        if !keyField.isFirstResponder {
            setKeyboard(true)
        }
    }

    private func resizeKeyboard(for size: CGSize) {
        let minH: CGFloat = size.width > size.height ? 236 : 300
        let baseH = systemKeyboardHeight > 0 ? systemKeyboardHeight - view.safeAreaInsets.bottom : minH
        customInputView.frame.size.height = min(max(baseH, minH), size.height * 0.68)
    }

    private func setInputPage(_ page: Int) {
        guard inputPage.selected != page else { return }
        inputPage.selected = page
        let custom = page != KeyboardTab.ime.rawValue
        if custom { resizeKeyboard(for: view.bounds.size) }
        accessory.view.frame.size.height = 86
        accessory.view.invalidateIntrinsicContentSize()
        keyField.inputAccessoryView = custom ? nil : accessory.view
        keyField.inputView = custom ? customInputView : nil
        if keyField.isFirstResponder { keyField.reloadInputViews() }
        updateFloatingControls()
    }

    private func editShortcut(_ item: SavedShortcut) {
        let os = session.os
        setKeyboard(false)
        let host = UIHostingController(rootView: ShortcutEditor(
            shortcut: item, os: os,
            save: { changed in ShortcutStore.shared.upsert(changed, for: os) },
            close: { [weak self] in
                self?.dismiss(animated: true) { [weak self] in
                    self?.setInputPage(KeyboardTab.shortcuts.rawValue)
                    self?.setKeyboard(true)
                }
            }
        ))
        host.overrideUserInterfaceStyle = .dark
        host.isModalInPresentation = true
        present(host, animated: true)
    }

    @objc private func keyboardFrame(_ n: Notification) {
        var h: CGFloat = 0
        if n.name != UIResponder.keyboardWillHideNotification, let f = n.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect {
            let local = view.convert(f, from: nil)
            h = max(0, view.bounds.maxY - local.minY)
        }
        if inputPage.selected == 0, h > 0 { systemKeyboardHeight = h }
        if h == keyboardHeight { return }
        keyboardHeight = h
        game.isHidden = h > 0
        updateFloatingControls()
        UIView.animate(withDuration: 0.25) {
            self.view.setNeedsLayout()
            self.view.layoutIfNeeded()
        }
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !hardwareKeys(presses, true) { super.pressesBegan(presses, with: event) }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !hardwareKeys(presses, false) { super.pressesEnded(presses, with: event) }
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if !hardwareKeys(presses, false) { super.pressesCancelled(presses, with: event) }
    }

    private func hardwareKeys(_ presses: Set<UIPress>, _ down: Bool) -> Bool {
        guard session.phase == .live, !session.viewOnly else { return false }
        var handled = false
        for p in presses {
            guard let key = p.key, let code = KeyMap.code(hid: key.keyCode.rawValue) else { continue }
            handled = true
            if down {
                if pressed.contains(code) { continue }
                pressed.insert(code)
            } else {
                guard pressed.remove(code) != nil else { continue }
            }
            session.input([Input.key(code, down)])
            if code == "Escape" {
                if down {
                    escDownAt = CACurrentMediaTime()
                } else if let t = escDownAt, CACurrentMediaTime() - t > 0.6, relative {
                    releasePointer()
                }
            }
        }
        return handled
    }

    private func releaseKeys() {
        if !pressed.isEmpty {
            session.input(pressed.map { Input.key($0, false) })
            pressed.removeAll()
        }
    }

    private func releasePointer() {
        session.mouseLock = false
        lockSuspended = true
        gestures.relative = relative
        setNeedsUpdateOfPrefersPointerLocked()
        updateCursorLayer()
    }

    @objc private func resignActive() {
        game.releaseAll()
        releaseKeys()
        session.input([Input.releaseAll()])
    }

    @objc private func mouseConnected(_ n: Notification) {
        if let m = n.object as? GCMouse { setupMouse(m) }
    }

    @objc private func mouseDisconnected(_ n: Notification) {
        mice.removeAll { $0 === n.object as? GCMouse }
        setNeedsUpdateOfPrefersPointerLocked()
    }

    private func setupMouse(_ m: GCMouse) {
        guard !mice.contains(where: { $0 === m }), let input = m.mouseInput else { return }
        mice.append(m)
        input.mouseMovedHandler = { [weak self] _, dx, dy in
            guard let self, self.session.phase == .live, self.relative else { return }
            self.sendDelta(CGFloat(dx), CGFloat(-dy))
        }
        let buttons: [(GCControllerButtonInput?, String)] = [
            (input.leftButton, "left"), (input.rightButton, "right"), (input.middleButton, "middle"),
            (input.auxiliaryButtons?.first, "back"), (input.auxiliaryButtons?.dropFirst().first, "forward"),
        ]
        for (b, name) in buttons {
            b?.pressedChangedHandler = { [weak self] _, _, down in
                guard let self, self.session.phase == .live, !self.session.viewOnly else { return }
                // GCMouse 也会上报点在本机菜单上的按键。按下时决定归属，拖出热区松开也不发给对方。
                if down {
                    if self.menuButton.capturesMouse {
                        self.menuMouseButtons.insert(name)
                        return
                    }
                    self.menuMouseButtons.remove(name)
                    self.lockSuspended = false
                    self.setNeedsUpdateOfPrefersPointerLocked()
                } else if self.menuMouseButtons.remove(name) != nil { return }
                if !self.relative, let p = self.hoverPoint, let r = self.toRemote(p) { self.session.input([Input.move(r.x, r.y)]) }
                self.session.input([Input.button(name, down)])
            }
        }
        setNeedsUpdateOfPrefersPointerLocked()
    }

    private func mouseTouch(_ t: UITouch, _ e: UIEvent?, _ phase: UITouch.Phase) {
        let p = t.location(in: view)
        hoverPoint = p
        if !relative, let r = toRemote(p) { session.input([Input.move(r.x, r.y)], now: phase != .moved) }
        updateCursorLayer()
        guard mice.isEmpty, !session.viewOnly else { return }
        switch phase {
        case .began:
            let b = (e?.buttonMask.contains(.secondary) ?? false) ? "right" : "left"
            mouseButtonDown = b
            session.input([Input.button(b, true)])
        case .ended, .cancelled:
            if let b = mouseButtonDown { session.input([Input.button(b, false)]) }
            mouseButtonDown = nil
        default: break
        }
    }

    @objc private func hover(_ g: UIHoverGestureRecognizer) {
        hoverPoint = g.state == .began || g.state == .changed ? g.location(in: view) : nil
        menuButton.hover(at: relative ? nil : hoverPoint)
        if let p = hoverPoint, session.phase == .live, !relative, !session.viewOnly,
           !menuButton.capturesMouse, let r = toRemote(p) {
            session.input([Input.move(r.x, r.y)], now: false)
        }
        updateCursorLayer()
    }

    @objc private func scroll(_ g: UIPanGestureRecognizer) {
        guard session.phase == .live, !session.viewOnly, !menuButton.capturesMouse else { return }
        let t = g.translation(in: view)
        g.setTranslation(.zero, in: view)
        let dx = Int(-t.x * Gestures.wheelPerPx), dy = Int(t.y * Gestures.wheelPerPx)
        if dx != 0 || dy != 0 { session.input([Input.wheel(dx, dy)], now: false) }
    }

    func gestureRecognizer(_ g: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
        g === scrollGesture || other === scrollGesture
    }

    func pointerInteraction(_ interaction: UIPointerInteraction, styleFor region: UIPointerRegion) -> UIPointerStyle? {
        session.phase == .live && !session.viewOnly && !session.os.isPhone ? .hidden() : nil
    }

    @objc private func edgeTapMenu() {
        openMenu()
    }

    @objc private func edgeSwipeMenu(_ g: UIScreenEdgePanGestureRecognizer) {
        guard session.phase == .live, drawerContainer == nil, presentedViewController == nil else { return }
        switch g.state {
        case .began:
            gestures.cancel()
        case .changed, .ended:
            if g.translation(in: view).x < -28 || g.velocity(in: view).x < -280 {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                openMenu()
                g.isEnabled = false
                g.isEnabled = true
            }
        default:
            break
        }
    }

    private func openMenu() {
        guard drawerContainer == nil else { return }
        game.releaseAll()
        releaseKeys()
        if keyField.isFirstResponder { setKeyboard(false) }
        menuButton.menuOpen = true

        let menu = SessionMenu(app: app, session: session, ui: ui, actions: SessionMenuActions(
            keyboard: { [weak self] in self?.dismissThen { self?.setKeyboard(true) } },
            fit: { [weak self] in self?.dismissThen { self?.fitScreen() } },
            rotate: UIDevice.current.userInterfaceIdiom == .phone ? { [weak self] in self?.dismissThen { self?.rotate() } } : nil,
            files: { [weak self] in self?.dismissThen { self?.pickFiles() } },
            mode: { [weak self] m in self?.setMode(m) },
            editGame: { [weak self] l in self?.dismissThen { self?.editGame(l) } },
            tips: { [weak self] in self?.dismissThen { self?.showTips() } },
            disconnect: { [weak self] in self?.dismissThen { self?.disconnect(confirm: true) } },
            minimize: { [weak self] in self?.dismissThen { self?.app.showingSession = false } },
            close: { [weak self] in self?.closeMenu() }
        ))

        let b = view.bounds
        let dw = drawerWidth(for: b)
        let backdrop = UIControl(frame: b)
        backdrop.backgroundColor = UIColor.black.withAlphaComponent(0.45)
        backdrop.alpha = 0
        backdrop.addTarget(self, action: #selector(backdropTapped), for: .touchUpInside)

        let container = UIView(frame: CGRect(x: b.width, y: 0, width: dw, height: b.height))
        container.backgroundColor = UIColor(Theme.bg)
        container.layer.cornerRadius = 24
        container.layer.maskedCorners = [.layerMinXMinYCorner, .layerMinXMaxYCorner]
        container.clipsToBounds = true
        let pan = UIPanGestureRecognizer(target: self, action: #selector(drawerPan(_:)))
        container.addGestureRecognizer(pan)

        let host = UIHostingController(rootView: menu)
        host.view.backgroundColor = UIColor(Theme.bg)
        host.overrideUserInterfaceStyle = .dark
        host.view.translatesAutoresizingMaskIntoConstraints = false
        addChild(host)
        container.addSubview(host.view)
        NSLayoutConstraint.activate([
            host.view.topAnchor.constraint(equalTo: container.topAnchor),
            host.view.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            host.view.bottomAnchor.constraint(equalTo: container.bottomAnchor)
        ])
        host.didMove(toParent: self)

        view.addSubview(backdrop)
        view.addSubview(container)
        drawerBackdrop = backdrop
        drawerContainer = container
        drawerHost = host
        bringChromeToFront()

        UIView.animate(withDuration: 0.28, delay: 0, usingSpringWithDamping: 0.92, initialSpringVelocity: 0.4) {
            backdrop.alpha = 1
            container.frame.origin.x = b.width - dw
        }
    }

    @objc private func backdropTapped() {
        closeMenu()
    }

    @objc private func drawerPan(_ g: UIPanGestureRecognizer) {
        guard let container = drawerContainer, let backdrop = drawerBackdrop else { return }
        let b = view.bounds
        let dw = container.frame.width
        let restX = b.width - dw
        switch g.state {
        case .began:
            drawerSwiping = true
            drawerDragOriginX = container.frame.origin.x
        case .changed:
            let tx = max(0, g.translation(in: view).x)
            container.frame.origin.x = restX + tx
            backdrop.alpha = max(0, 1 - tx / max(dw, 1))
        case .ended, .cancelled:
            drawerSwiping = false
            let tx = container.frame.origin.x - restX
            let vx = g.velocity(in: view).x
            if g.state == .ended, (tx > dw * 0.25 || vx > 320) {
                closeMenu()
            } else {
                UIView.animate(withDuration: 0.22, delay: 0, usingSpringWithDamping: 0.9, initialSpringVelocity: 0.3) {
                    container.frame.origin.x = restX
                    backdrop.alpha = 1
                }
            }
        default:
            drawerSwiping = false
        }
    }

    private func closeMenu(animated: Bool = true, completion: (() -> Void)? = nil) {
        guard let container = drawerContainer, let backdrop = drawerBackdrop, let host = drawerHost else {
            completion?()
            return
        }
        drawerBackdrop = nil
        drawerContainer = nil
        drawerHost = nil
        drawerSwiping = false
        menuButton.menuOpen = false
        view.endEditing(true)

        let cleanup = { [weak self] in
            host.willMove(toParent: nil)
            host.view.removeFromSuperview()
            host.removeFromParent()
            container.removeFromSuperview()
            backdrop.removeFromSuperview()
            if self?.keyField.isFirstResponder == false { self?.becomeFirstResponder() }
            completion?()
        }
        if animated {
            let offX = view.bounds.width
            UIView.animate(withDuration: 0.22, animations: {
                backdrop.alpha = 0
                container.frame.origin.x = offX
            }, completion: { _ in
                cleanup()
            })
        } else {
            cleanup()
        }
    }

    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        menuButton.menuOpen = false
        if !keyField.isFirstResponder { becomeFirstResponder() }
    }

    private func dismissThen(_ f: @escaping () -> Void) {
        if drawerContainer != nil {
            closeMenu(animated: true, completion: f)
        } else if let p = presentedViewController {
            p.dismiss(animated: true) { [weak self] in
                self?.menuButton.menuOpen = false
                if self?.keyField.isFirstResponder == false { self?.becomeFirstResponder() }
                f()
            }
        } else {
            f()
        }
    }

    private func pickFiles() {
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.item], asCopy: true)
        picker.allowsMultipleSelection = true
        picker.delegate = filePickerDelegate
        present(picker, animated: true)
    }

    private lazy var filePickerDelegate = FilePickerDelegate { [weak self] urls in
        guard let self else { return }
        ClipFiles.offer(urls, to: self.session)
    }

    private func editGame(_ layout: GameLayout) {
        game.isHidden = true
        let editor = GameEditor(app: app, original: layout, os: session.os, done: { [weak self] in
            guard let self else { return }
            self.dismiss(animated: true)
            self.game.isHidden = self.keyboardHeight > 0
        })
        let host = UIHostingController(rootView: editor)
        host.modalPresentationStyle = .overFullScreen
        host.view.backgroundColor = .clear
        host.overrideUserInterfaceStyle = .dark
        present(host, animated: true)
    }

    private func showTips() {
        let mode: Gestures.Mode = gestures.mode
        let host = UIHostingController(rootView: GestureTips(mode: mode, os: session.os))
        host.overrideUserInterfaceStyle = .dark
        if let sheet = host.sheetPresentationController {
            sheet.detents = [.large()]
            sheet.prefersGrabberVisible = true
        }
        present(host, animated: true)
    }

    func disconnect(confirm: Bool) {
        guard confirm, session.phase == .live else {
            close()
            return
        }
        let a = UIAlertController(title: L.t("disconnect_title"), message: L.t("disconnect_text", session.hostName), preferredStyle: .alert)
        a.addAction(UIAlertAction(title: L.t("cancel"), style: .cancel))
        a.addAction(UIAlertAction(title: L.t("disconnect"), style: .destructive) { [weak self] _ in self?.close() })
        present(a, animated: true)
    }

    private func close() {
        closeMenu(animated: false)
        game.releaseAll()
        releaseKeys()
        app.closeSession()
    }
}

@Observable
final class SessionUIState {
    var hasVideo = false
    var mode: String?
    var effectiveMode = "trackpad"
}

final class FilePickerDelegate: NSObject, UIDocumentPickerDelegate {
    let picked: ([URL]) -> Void
    init(_ f: @escaping ([URL]) -> Void) { picked = f }
    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) { picked(urls) }
}

/// 松手后贴到左 / 右边，闲置后收成一条线。细线也可以直接点按、拖动。
final class FloatingMenuButton: UIView {
    var onTap: () -> Void = {}
    var menuOpen = false { didSet { resetIdleTimer() } }
    var capturesMouse: Bool { hovered || grab != nil || menuOpen }
    private let icon = UIImageView(image: UIImage(systemName: "circle.grid.2x2.fill"))
    private let gradient = CAGradientLayer()
    private var right = UserDefaults.standard.object(forKey: "menu.right") as? Bool ?? true
    private var yFraction = UserDefaults.standard.object(forKey: "menu.y") as? CGFloat ?? 0.42
    private var area: CGRect = .zero
    private var dragging = false
    private var grab: CGPoint?
    private var hovered = false
    private var collapsed = false
    private var idleTask: Task<Void, Never>?
    static let size: CGFloat = 46
    private static let gap: CGFloat = 6

    init() {
        super.init(frame: CGRect(x: 0, y: 0, width: Self.size, height: Self.size))
        gradient.colors = [UIColor(Theme.c1).cgColor, UIColor(Theme.c2).cgColor, UIColor(Theme.c3).cgColor]
        gradient.startPoint = CGPoint(x: 0, y: 0)
        gradient.endPoint = CGPoint(x: 1, y: 1)
        gradient.opacity = 0.92
        layer.addSublayer(gradient)
        layer.shadowColor = UIColor.black.cgColor
        layer.shadowOpacity = 0.4
        layer.shadowRadius = 8
        layer.shadowOffset = CGSize(width: 0, height: 3)
        icon.tintColor = .white
        icon.contentMode = .scaleAspectFit
        addSubview(icon)
        alpha = 0.85
        accessibilityLabel = L.t("menu_more")
        isAccessibilityElement = true
        accessibilityTraits = .button
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHidden: Bool {
        didSet {
            guard oldValue != isHidden else { return }
            hovered = false
            resetIdleTimer()
        }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        resetIdleTimer()
    }

    func hover(at point: CGPoint?) {
        let inside = !isHidden && point.map { frame.contains($0) } == true
        guard inside != hovered else { return }
        hovered = inside
        resetIdleTimer()
    }

    private func resetIdleTimer() {
        idleTask?.cancel()
        guard window != nil, !isHidden else { return }
        setCollapsed(false)
        guard !capturesMouse else { return }
        idleTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(1800))
            guard !Task.isCancelled else { return }
            self?.setCollapsed(true)
        }
    }

    private func setCollapsed(_ value: Bool) {
        guard collapsed != value else { return }
        collapsed = value
        UIView.animate(withDuration: UIAccessibility.isReduceMotionEnabled ? 0 : 0.16,
                       delay: 0, options: [.allowUserInteraction, .beginFromCurrentState]) {
            self.layoutIn(self.area)
            self.layoutIfNeeded()
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let width: CGFloat = collapsed ? 4 : Self.size
        let gap = collapsed ? 0 : Self.gap
        let x = right ? bounds.width - gap - width : gap
        gradient.frame = CGRect(x: x, y: 0, width: width, height: Self.size)
        gradient.cornerRadius = width / 2
        icon.frame = CGRect(x: gradient.frame.midX - 10, y: bounds.midY - 10, width: 20, height: 20)
        icon.alpha = collapsed ? 0 : 1
    }

    func layoutIn(_ a: CGRect) {
        area = a
        guard !dragging else { return }
        // 展开时热区仍覆盖原来的细线，指针停在屏幕边缘不会反复开合。
        let width = collapsed ? 24 : Self.size + Self.gap
        let x = right ? a.maxX - width : a.minX
        let y = a.minY + max(a.height - Self.size, 0) * min(max(yFraction, 0), 1)
        frame = CGRect(x: x, y: y, width: width, height: Self.size)
    }

    override func accessibilityActivate() -> Bool {
        onTap()
        return true
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        idleTask?.cancel()
        setCollapsed(false)
        grab = touches.first?.location(in: self)
        dragging = false
        alpha = 1
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let t = touches.first, let sv = superview, let grab else { return }
        let local = t.location(in: self)
        if !dragging, hypot(local.x - grab.x, local.y - grab.y) < 10 { return }
        let p = t.location(in: sv)
        dragging = true
        frame.origin = CGPoint(x: p.x - grab.x, y: p.y - grab.y)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        grab = nil
        alpha = 0.85
        if dragging {
            right = center.x > area.midX
            yFraction = (frame.minY - area.minY) / max(area.height - Self.size, 1)
            UserDefaults.standard.set(right, forKey: "menu.right")
            UserDefaults.standard.set(yFraction, forKey: "menu.y")
            dragging = false
            setNeedsLayout()
            UIView.animate(withDuration: 0.3, delay: 0, usingSpringWithDamping: 0.75, initialSpringVelocity: 0.5) { self.layoutIn(self.area) }
        } else {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            onTap()
        }
        resetIdleTimer()
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        dragging = false
        grab = nil
        alpha = 0.85
        layoutIn(area)
        resetIdleTimer()
    }
}

enum SessionPresenter {
    static func sync(_ app: AppModel) {
        guard let root = UIApplication.shared.connectedScenes.compactMap({ ($0 as? UIWindowScene)?.keyWindow }).first?.rootViewController else { return }
        var top = root
        while let p = top.presentedViewController { top = p }
        let current = findSession(root)
        if app.showingSession, let s = app.session {
            if current?.session === s { return }
            if let current { current.dismiss(animated: false) }
            let vc = SessionController(app: app, session: s)
            var host = root
            while let p = host.presentedViewController, !(p is SessionController) { host = p }
            host.present(vc, animated: true)
        } else if let current, !current.isBeingDismissed {
            current.presentingViewController?.dismiss(animated: true)
        }
    }

    private static func findSession(_ root: UIViewController) -> SessionController? {
        var v: UIViewController? = root
        while let c = v {
            if let s = c as? SessionController { return s }
            v = c.presentedViewController
        }
        return nil
    }
}
