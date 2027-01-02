import SwiftUI
import UIKit

struct SessionMenuActions {
    var keyboard: () -> Void
    var fit: () -> Void
    var rotate: (() -> Void)?
    var files: () -> Void
    var mode: (String) -> Void
    var editGame: (GameLayout) -> Void
    var tips: () -> Void
    var disconnect: () -> Void
    var minimize: () -> Void
    var close: () -> Void
}

struct SessionMenu: View {
    @Bindable var app: AppModel
    @Bindable var session: RemoteSession
    let ui: SessionUIState
    let actions: SessionMenuActions

    @State private var settingsTab = false
    private var computer: Bool { !session.os.isPhone }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    header
                    Picker(L.t("session_settings"), selection: $settingsTab) {
                        Text(L.t("session_actions")).tag(false)
                        Text(L.t("session_settings")).tag(true)
                    }
                    .pickerStyle(.segmented)
                    if settingsTab { pages } else { tiles }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.vertical, 12)
            }
            .background(Theme.bg.ignoresSafeArea())
            .overlay(alignment: .leading) { Capsule().fill(Theme.stroke).frame(width: 4, height: 44).padding(.leading, 4).allowsHitTesting(false) }
            .toolbar(.hidden, for: .navigationBar)
        }
        .preferredColorScheme(.dark)
    }

    private var header: some View {
        HStack(spacing: 8) {
            DeviceIcon(osString: session.hostOs, hostname: session.hostName, fallbackPlatform: session.os, size: 40, badgeRing: Theme.bg)
            VStack(alignment: .leading, spacing: 4) {
                Text(session.hostName).font(.headline.weight(.semibold)).foregroundStyle(Theme.text).lineLimit(1)
                Text(statsLine).font(.caption).foregroundStyle(Theme.sub).lineLimit(2)
                if let s = session.safety {
                    Label(L.t("session_safety", s), systemImage: "checkmark.shield").font(.caption2).foregroundStyle(Theme.faint)
                }
            }
            Spacer(minLength: 0)
            Button(action: actions.close) {
                Image(systemName: "xmark")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(Theme.sub)
                    .frame(width: 32, height: 32)
                    .background(Theme.card, in: Circle())
                    .overlay(Circle().stroke(Theme.stroke))
                    .frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(L.t("close"))
        }
        .padding(.top, 8)
    }

    private var statsLine: String {
        var parts: [String] = []
        if session.viewOnly { parts.append(L.t("view_only")) }
        if let e = session.encoder { parts.append(e.codec.short) }
        if let s = session.stats {
            parts.append("\(Int(s.fps.rounded())) fps")
            if let r = s.rttMs { parts.append(L.t("latency_ms", Int(r.rounded()))) }
            parts.append(s.kbps >= 1000 ? String(format: "%.1f Mbps", s.kbps / 1000) : "\(Int(s.kbps)) kbps")
            if s.width > 0 { parts.append("\(s.width)×\(s.height)") }
            parts.append(s.direct ? L.t("path_direct") : L.t("path_relayed"))
        }
        return parts.isEmpty ? (session.hostOs.isEmpty ? Code.format(session.code) : session.hostOs) : parts.joined(separator: " · ")
    }

    private var tiles: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 76), spacing: 8)], spacing: 8) {
            if !session.viewOnly {
                tile("keyboard", L.t("menu_keyboard")) { actions.keyboard() }
            }
            tile(session.audioOn ? "speaker.wave.2.fill" : "speaker.slash", L.t("menu_sound"), on: session.audioOn) {
                session.setAudio(!session.audioOn)
            }
            if let st = session.micState, !session.viewOnly {
                tile(session.micOn ? "mic.fill" : "mic.slash", L.t("menu_mic"), on: session.micOn, dim: st != "ready" && !session.micOn) {
                    session.setMic(!session.micOn)
                }
            }
            if computer && !session.viewOnly {
                tile(ui.effectiveMode == "touch" ? "hand.point.up.left" : "rectangle.and.hand.point.up.left",
                     ui.effectiveMode == "touch" ? L.t("mode_touch") : L.t("mode_trackpad")) {
                    actions.mode(ui.effectiveMode == "touch" ? "trackpad" : "touch")
                }
                tile(session.mouseLock ? "lock.fill" : "lock.open", L.t("menu_mouse_lock"), on: session.mouseLock) {
                    session.mouseLock.toggle()
                }
            }
            tile("arrow.down.right.and.arrow.up.left", L.t("menu_fit")) { actions.fit() }
            if let r = actions.rotate { tile("rotate.right", L.t("menu_rotate"), action: r) }
            if !session.viewOnly {
                tile("doc.badge.arrow.up", L.t("menu_files")) { actions.files() }
                tile("hand.raised", L.t("menu_help")) { actions.tips() }
            }
            tile("rectangle.portrait.and.arrow.forward", L.t("menu_minimize")) { actions.minimize() }
            tile("xmark.circle.fill", L.t("disconnect"), tint: Theme.bad) { actions.disconnect() }
        }
    }

    private func tile(_ icon: String, _ title: String, on: Bool = false, dim: Bool = false, tint: Color = Theme.text,
                      action: @escaping () -> Void) -> some View {
        Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            action()
        } label: {
            VStack(spacing: 8) {
                Image(systemName: icon).font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(on ? .white : tint)
                Text(title).font(.caption.weight(.medium)).foregroundStyle(on ? .white : Theme.sub).multilineTextAlignment(.center).lineLimit(2).minimumScaleFactor(0.85)
            }
            .frame(maxWidth: .infinity, minHeight: 74)
            .background {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .fill(on ? AnyShapeStyle(Theme.gradient) : AnyShapeStyle(Theme.card))
            }
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(Theme.stroke))
            .opacity(dim ? 0.5 : 1)
        }
        .buttonStyle(.plain)
    }

    private var pages: some View {
        VStack(spacing: 0) {
            if !session.viewOnly {
                NavigationLink { ShortcutsPage(session: session) } label: { row("command", L.t("menu_shortcuts")) }
                Divider().overlay(Theme.stroke).padding(.leading, 50)
            }
            NavigationLink { QualityPage(app: app, session: session) } label: {
                row("sparkles.tv", L.t("menu_quality"), value: Preset.match(session.quality).map { L.t("preset_\($0.rawValue)") })
            }
            Divider().overlay(Theme.stroke).padding(.leading, 50)
            NavigationLink { OnScreenControlsPage(app: app, session: session) } label: {
                row(
                    "slider.horizontal.3",
                    L.t("cat_on_screen_keys"),
                    value: L.t(app.settings.floatingBall ? "control_entry_floating_ball" : "control_entry_virtual_keys")
                )
            }
            if !session.viewOnly {
                Divider().overlay(Theme.stroke).padding(.leading, 50)
                NavigationLink { ClipboardPage(app: app, session: session) } label: { row("doc.on.clipboard", L.t("menu_clipboard")) }
            }
            if session.displays.count > 1 {
                Divider().overlay(Theme.stroke).padding(.leading, 50)
                NavigationLink { DisplaysPage(session: session) } label: { row("display.2", L.t("menu_displays")) }
            }
            if session.hostMute != nil, !session.viewOnly {
                Divider().overlay(Theme.stroke).padding(.leading, 50)
                Toggle(isOn: Binding(get: { session.hostMute == true }, set: { session.setHostMute($0) })) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(L.t("host_mute")).foregroundStyle(Theme.text)
                        Text(L.t(session.hostMuteFailed ? "host_mute_failed" : "host_mute_desc"))
                            .font(.footnote).foregroundStyle(Theme.sub)
                    }
                }
                .padding(.horizontal, 16).padding(.vertical, 12)
                Toggle(L.t("auto_host_mute"), isOn: Binding(get: { session.autoHostMute }, set: { session.setAutoHostMute($0) }))
                    .padding(.horizontal, 16).padding(.vertical, 12)
            }
            if let vd = session.virtualDisplayState, !session.viewOnly {
                Divider().overlay(Theme.stroke).padding(.leading, 50)
                NavigationLink { VirtualDisplayPage(session: session) } label: {
                    let value: String = vd.active && session.virtualDisplayWidth > 0 && session.virtualDisplayHeight > 0
                        ? "\(session.virtualDisplayWidth)×\(session.virtualDisplayHeight)"
                        : L.t(vd.active ? "on" : "off")
                    row(vd.active ? "rectangle.on.rectangle.fill" : "rectangle.on.rectangle", L.t("virtual_section"), value: value)
                }
            }
            if let p = session.privacyState, !session.viewOnly {
                Divider().overlay(Theme.stroke).padding(.leading, 50)
                NavigationLink { PrivacyPage(session: session) } label: {
                    let status = p == .starting ? "privacy_pending" : p == .screenOnly ? "privacy_partial" :
                        p == .failed ? "privacy_error" : p == .on ? "on" : "off"
                    row(p.protected ? "lock.shield.fill" : "lock.shield", L.t("privacy_toggle"), value: L.t(status))
                }
            }
            if let g = session.gamepadState, !session.viewOnly {
                Divider().overlay(Theme.stroke).padding(.leading, 50)
                NavigationLink { GamepadPage(session: session) } label: {
                    row("gamecontroller.fill", L.t("gamepads"), value: L.t(session.gamepadEnabled && g == .ready ? "on" : "off"))
                }
            }
            if computer && !session.viewOnly {
                Divider().overlay(Theme.stroke).padding(.leading, 50)
                NavigationLink { GamePage(app: app, session: session, edit: actions.editGame) } label: {
                    row("gamecontroller", L.t("menu_game"), value: app.games.pref(session.code).enabled ? L.t("on") : L.t("off"))
                }
            }
        }
        .background(Theme.card, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(Theme.stroke))
    }

    private func row(_ icon: String, _ title: String, value: String? = nil) -> some View {
        HStack(spacing: 14) {
            Image(systemName: icon).font(.system(size: 17, weight: .semibold)).foregroundStyle(Theme.c3).frame(width: 24)
            Text(title).foregroundStyle(Theme.text)
            Spacer()
            if let value { Text(value).foregroundStyle(Theme.sub).font(.subheadline) }
            Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Theme.faint)
        }
        .padding(.horizontal, 16)
        .frame(minHeight: 52)
        .contentShape(Rectangle())
    }
}

struct ShortcutsPage: View {
    let session: RemoteSession
    @Environment(\.dismiss) private var dismiss
    @State private var editor: SavedShortcut?

    var body: some View {
        let os = session.os
        let store = ShortcutStore.shared
        let shortcuts = store.list(for: os)
        let editable = ShortcutProfiles.supports(os)
        List {
            if let actions = session.hello?.actions, !actions.isEmpty {
                Section {
                    ForEach(actions, id: \.self) { a in
                        Button(L.t("action_\(a.rawValue)")) {
                            session.system(a)
                            dismiss()
                        }
                    }
                }
            }
            if editable {
                Section {
                    ForEach(shortcuts) { item in
                        HStack {
                            Button(item.label()) {
                                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                                session.input(Input.chord(item.codes))
                            }
                            Spacer()
                            Button { editor = item } label: { Image(systemName: "pencil") }
                                .buttonStyle(.borderless)
                                .accessibilityLabel(L.t("shortcut_edit"))
                        }
                        .deleteDisabled(!item.isCustom)
                    }
                    .onMove { source, destination in
                        var items = shortcuts
                        items.move(fromOffsets: source, toOffset: destination)
                        store.save(items, for: os)
                    }
                    .onDelete { offsets in
                        var items = shortcuts
                        items.remove(atOffsets: IndexSet(offsets.filter { shortcuts[$0].isCustom }))
                        store.save(items, for: os)
                    }
                }
            }
        }
        .sessionSubpage("menu_shortcuts")
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if editable {
                    EditButton()
                    Button { editor = SavedShortcut.custom() } label: {
                        Image(systemName: "plus")
                    }
                    .accessibilityLabel(L.t("shortcut_add"))
                }
            }
        }
        .sheet(item: $editor) { item in
            ShortcutEditor(shortcut: item, os: os) { changed in store.upsert(changed, for: os) }
        }
    }
}

struct QualityPage: View {
    let app: AppModel
    let session: RemoteSession

    var body: some View {
        List {
            Section {
                ForEach(Preset.allCases) { p in
                    Button {
                        var q = p.quality(session.quality.codec)
                        q.resolutionOverride = session.quality.resolutionOverride
                        session.setQuality(q)
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(L.t("preset_\(p.rawValue)")).foregroundStyle(Theme.text)
                                Text(L.t("preset_\(p.rawValue)_desc")).font(.caption).foregroundStyle(Theme.sub)
                            }
                            Spacer()
                            if Preset.match(session.quality) == p { Image(systemName: "checkmark").foregroundStyle(Theme.c3) }
                        }
                    }
                }
            }
            Picker(L.zh ? "分辨率" : "Resolution", selection: Binding<Int>(
                get: { session.quality.resolutionOverride ?? (session.quality.maxShort == 0 ? 0 : -1) },
                set: { value in
                    var q = session.quality
                    q.resolutionOverride = value
                    session.setQuality(q)
                })) {
                Text(L.zh ? "自动" : "Auto").tag(-1)
                Text(L.zh ? "原始" : "Native").tag(0)
                ForEach([540, 720, 1080, 1440, 2160], id: \.self) { n in Text("\(n)p").tag(n) }
            }
            Section(L.t("codec")) {
                let usable = session.usableCodecs
                let prefCodec = session.preferredCodec ?? ""
                let auto = prefCodec.isEmpty || !usable.contains(where: { $0.wire == prefCodec })
                Button {
                    session.setCodec(nil)
                } label: {
                    HStack {
                        Text(L.t("codec_auto_value", usable.first?.short ?? "H.264")).foregroundStyle(Theme.text)
                        Spacer()
                        if auto { Image(systemName: "checkmark").foregroundStyle(Theme.c3) }
                    }
                }
                ForEach(usable) { c in
                    Button {
                        session.setCodec(c)
                    } label: {
                        HStack {
                            Text(c.label).foregroundStyle(Theme.text)
                            Spacer()
                            if !auto && session.quality.codec == c { Image(systemName: "checkmark").foregroundStyle(Theme.c3) }
                        }
                    }
                }
                if let e = session.encoder {
                    Text(L.t("encoder_info", e.codec.label, e.width, e.height, e.name, e.hardware ? L.t("hardware") : L.t("software")))
                        .font(.caption).foregroundStyle(Theme.sub)
                }
            }
            Section {
                Toggle(isOn: Binding(get: { session.avSyncOn }, set: { session.setAvSync($0) })) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(L.t("av_sync"))
                        Text(L.t("av_sync_desc")).font(.caption).foregroundStyle(Theme.sub)
                    }
                }
            }
        }
        .sessionSubpage("menu_quality")
    }
}

struct ClipboardPage: View {
    let app: AppModel
    let session: RemoteSession
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        List {
            Section {
                Toggle(isOn: Binding(get: { session.clipboardSync }, set: { session.setClipboardSync($0) })) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(L.t("clipboard_sync"))
                        Text(L.t("clipboard_sync_desc")).font(.caption).foregroundStyle(Theme.sub)
                    }
                }
            }
            Section {
                Button { send(type: false) } label: { item("doc.on.clipboard", "clipboard_send", "clipboard_send_desc") }
                Button { send(type: true) } label: { item("keyboard.badge.ellipsis", "clipboard_type", "clipboard_type_desc") }
            }
        }
        .sessionSubpage("menu_clipboard")
    }

    private func item(_ icon: String, _ t: String, _ d: String) -> some View {
        HStack(spacing: 14) {
            Image(systemName: icon).foregroundStyle(Theme.c3).frame(width: 26)
            VStack(alignment: .leading, spacing: 2) {
                Text(L.t(t)).foregroundStyle(Theme.text)
                Text(L.t(d)).font(.caption).foregroundStyle(Theme.sub)
            }
        }
    }

    private func send(type: Bool) {
        guard let text = UIPasteboard.general.string, !text.isEmpty else {
            app.show(L.t("clipboard_empty"))
            return
        }
        if type {
            session.typeText(text)
        } else {
            session.sendClipboard(text)
            app.show(L.t("clipboard_sent"))
        }
        dismiss()
    }
}

struct DisplaysPage: View {
    let session: RemoteSession

    var body: some View {
        List {
            ForEach(session.displays) { d in
                Button { session.selectDisplay(d.index) } label: {
                    HStack {
                        Image(systemName: "display").foregroundStyle(Theme.c3)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(d.name.isEmpty ? L.t("display_n", d.index + 1) : d.name).foregroundStyle(Theme.text)
                            let tags: [String] = [
                                d.primary ? L.t("display_primary") : nil,
                                d.index == session.virtualDisplayIndex ? L.t("virtual_tag") : nil
                            ].compactMap { $0 }
                            Text("\(d.width)×\(d.height)\(tags.isEmpty ? "" : " · " + tags.joined(separator: " · "))")
                                .font(.caption).foregroundStyle(Theme.sub)
                        }
                        Spacer()
                        if d.index == session.currentDisplay { Image(systemName: "checkmark").foregroundStyle(Theme.c3) }
                    }
                }
            }
        }
        .sessionSubpage("menu_displays")
    }
}

struct VirtualDisplayPage: View {
    let session: RemoteSession
    @State private var wInput = ""
    @State private var hInput = ""

    var body: some View {
        List {
            if let s = session.virtualDisplayState {
                Section {
                    Toggle(isOn: Binding(get: { s.active }, set: { session.setVirtualDisplay($0) })) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("virtual_toggle"))
                            Text(hint(s)).font(.caption).foregroundStyle(s == .failed ? Theme.bad : Theme.sub)
                        }
                    }
                    .disabled(!s.usable || (s.active && session.privacyState?.active == true))
                    if s.active && session.privacyState?.active == true {
                        Text(L.t("privacy_required")).font(.caption).foregroundStyle(Theme.sub)
                    }
                }
                if s.usable {
                    Picker(L.t("virtual_position"), selection: Binding(get: { session.virtualPosition }, set: { session.setVirtualPosition($0) })) {
                        Text(L.t("virtual_auto")).tag(0)
                        Text("←").tag(1)
                        Text("→").tag(2)
                        Text("↑").tag(3)
                        Text("↓").tag(4)
                    }
                    if session.os == .windows {
                        Picker(L.t("virtual_scale"), selection: Binding(get: { session.virtualScale }, set: { session.setVirtualScale($0) })) {
                            ForEach([0, 100, 125, 150, 175, 200], id: \.self) { value in
                                Text(value == 0 ? L.t("virtual_auto") : "\(value)%").tag(value)
                            }
                        }
                        .disabled(s == .starting)
                    }
                    Section {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 102), spacing: 8)], spacing: 8) {
                            if let auto = VirtualDisplayRes.presets.first {
                                presetButton(
                                    width: auto.width,
                                    height: auto.height,
                                    label: L.t("virtual_auto"),
                                    selected: !session.activeMatchScreenMode.enabled && session.virtualWidth == auto.width && session.virtualHeight == auto.height,
                                    active: s.active
                                )
                            }
                            phonePresetButton(.landscape, active: s.active)
                            phonePresetButton(.portrait, active: s.active)
                            ForEach(Array(VirtualDisplayRes.presets.dropFirst().enumerated()), id: \.offset) { _, p in
                                presetButton(
                                    width: p.width,
                                    height: p.height,
                                    label: "\(p.width)×\(p.height)",
                                    selected: !session.activeMatchScreenMode.enabled && session.virtualWidth == p.width && session.virtualHeight == p.height,
                                    active: s.active
                                )
                            }
                        }
                        .padding(.vertical, 4)

                        HStack(spacing: 8) {
                            TextField(L.t("virtual_width"), text: $wInput)
                                .keyboardType(.numberPad)
                                .textFieldStyle(.roundedBorder)
                            Text("×").foregroundStyle(Theme.sub)
                            TextField(L.t("virtual_height"), text: $hInput)
                                .keyboardType(.numberPad)
                                .textFieldStyle(.roundedBorder)
                            Button(L.t("virtual_apply")) {
                                applyCustom()
                            }
                            .buttonStyle(.borderedProminent)
                        }
                    } header: {
                        Text(L.t("virtual_resolution"))
                    } footer: {
                        Text(L.t("virtual_res_hint"))
                    }
                }
            } else {
                Text(L.t("session_reconnecting")).foregroundStyle(Theme.sub)
            }
        }
        .sessionSubpage("virtual_section")
        .onAppear {
            syncInputs()
        }
        .onChange(of: session.virtualWidth) { _, _ in
            syncInputs()
        }
        .onChange(of: session.virtualHeight) { _, _ in
            syncInputs()
        }
        .onChange(of: session.activeMatchScreenMode) { _, _ in
            syncInputs()
        }
    }

    private func presetButton(width: Int, height: Int, label: String, selected: Bool, active: Bool) -> some View {
        Button {
            wInput = width > 0 ? String(width) : ""
            hInput = height > 0 ? String(height) : ""
            if active {
                session.setVirtualDisplay(true, width: width, height: height)
            } else {
                session.setVirtualResolution(width: width, height: height)
            }
        } label: {
            Text(label)
                .font(.caption.weight(.medium))
                .foregroundStyle(selected ? .white : Theme.text)
                .frame(maxWidth: .infinity, minHeight: 38)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(selected ? AnyShapeStyle(Theme.gradient) : AnyShapeStyle(Theme.bg))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(selected ? Theme.c3 : Theme.stroke)
                )
        }
        .buttonStyle(.borderless)
    }

    private func phonePresetButton(_ mode: PhoneScreenMode, active: Bool) -> some View {
        let selected = session.activeMatchScreenMode == mode
        let res = session.resolution(for: mode)
        let title = L.t(mode == .landscape ? "virtual_phone_landscape" : "virtual_phone_portrait")
        return Button {
            wInput = ""
            hInput = ""
            session.setMatchScreenMode(mode, activate: active)
        } label: {
            VStack(spacing: 1) {
                Text(title)
                    .font(.caption.weight(.medium))
                    .lineLimit(1)
                    .minimumScaleFactor(0.75)
                if let res {
                    Text("\(res.width)×\(res.height)")
                        .font(.system(size: 10))
                        .foregroundStyle(selected ? .white.opacity(0.85) : Theme.sub)
                        .lineLimit(1)
                }
            }
            .foregroundStyle(selected ? .white : Theme.text)
            .frame(maxWidth: .infinity, minHeight: 38)
            .background(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(selected ? AnyShapeStyle(Theme.gradient) : AnyShapeStyle(Theme.bg))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .stroke(selected ? Theme.c3 : Theme.stroke)
            )
        }
        .buttonStyle(.borderless)
    }

    private func syncInputs() {
        if session.activeMatchScreenMode.enabled {
            wInput = ""
            hInput = ""
        } else {
            wInput = session.virtualWidth > 0 ? String(session.virtualWidth) : ""
            hInput = session.virtualHeight > 0 ? String(session.virtualHeight) : ""
        }
    }

    private func applyCustom() {
        if let w = Int(wInput), let h = Int(hInput), w > 0, h > 0 {
            session.setVirtualDisplay(true, width: w, height: h)
        } else {
            session.setVirtualDisplay(true, width: 0, height: 0)
        }
    }

    private func hint(_ s: VirtualDisplayState) -> String {
        switch s {
        case .unavailable: return L.t("virtual_unavailable")
        case .starting: return L.t("virtual_starting")
        case .on:
            if session.virtualDisplayWidth > 0 && session.virtualDisplayHeight > 0 {
                return L.t("virtual_on", session.virtualDisplayWidth, session.virtualDisplayHeight)
            }
            return L.t("virtual_on_auto")
        case .failed: return L.t("virtual_failed", session.virtualDisplayDetail ?? "—")
        case .off: return L.t("virtual_off")
        }
    }
}

struct PrivacyPage: View {
    let session: RemoteSession

    var body: some View {
        List {
            if let s = session.privacyState {
                let usable = s.usable
                Section {
                    Toggle(isOn: Binding(get: { session.privacyState?.protected ?? false }, set: { session.setPrivacy($0) })) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("privacy_toggle"))
                            Text(hint(s)).font(.caption).foregroundStyle(s == .failed ? Theme.bad : Theme.sub)
                        }
                    }
                    .disabled(!usable || s == .starting)
                    Toggle(L.t("auto_privacy"), isOn: Binding(get: { session.privacyOnConnect }, set: { session.setPrivacyOnConnect($0) }))
                        .disabled(!usable && !session.privacyOnConnect)
                } footer: {
                    if usable { Text(L.t("privacy_note")) }
                }
            } else {
                Text(L.t("session_reconnecting")).foregroundStyle(Theme.sub)
            }
        }
        .sessionSubpage("privacy_toggle")
    }

    private func hint(_ s: PrivacyState) -> String {
        let mac = session.os == .mac
        switch s {
        case .unavailable: return L.t(mac ? "privacy_unavailable_mac" : "privacy_unavailable")
        case .notAllowed: return L.t("privacy_not_allowed")
        case .starting: return L.t(mac ? "privacy_starting_mac" : "privacy_starting")
        case .on: return L.t("privacy_on")
        case .screenOnly: return L.t("privacy_screen_only")
        case .failed: return L.t("privacy_failed", session.privacyDetail ?? "—")
        case .off: return L.t(mac ? "privacy_off_mac" : "privacy_off")
        }
    }
}

struct GamepadPage: View {
    let session: RemoteSession

    var body: some View {
        List {
            if let s = session.gamepadState {
                Section {
                    Toggle(isOn: Binding(get: { session.gamepadEnabled }, set: { session.setGamepadEnabled($0) })) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("gamepad_toggle"))
                            Text(Self.hint(s, os: session.os, detail: session.gamepadDetail))
                                .font(.caption).foregroundStyle(s == .ready ? Theme.sub : Theme.bad)
                        }
                    }
                }
                Section(L.t("gamepads")) {
                    let pads = session.gamepads?.pads ?? []
                    if pads.isEmpty {
                        Text(L.t("gamepad_none")).foregroundStyle(Theme.sub)
                    }
                    ForEach(pads) { p in
                        HStack {
                            Text("\(p.pad + 1). \(p.name)")
                            Spacer()
                            if !p.rumble { Text(L.t("gamepad_no_rumble")).font(.caption).foregroundStyle(Theme.sub) }
                        }
                    }
                }
            } else {
                Text(L.t("session_reconnecting")).foregroundStyle(Theme.sub)
            }
        }
        .sessionSubpage("gamepads")
    }

    static func hint(_ s: GamepadSupport, os: OsKind, detail: String?) -> String {
        switch s {
        case .ready: return L.t("gamepad_ready")
        case .noDriver: return L.t(os == .linux ? "gamepad_no_driver_linux" : "gamepad_no_driver_windows")
        case .noPermission: return L.t("gamepad_no_permission")
        case .failed: return L.t("gamepad_failed", detail ?? "—")
        case .unsupported: return L.t(os == .mac ? "gamepad_unsupported_mac" : "gamepad_unsupported")
        }
    }
}

struct GamePage: View {
    let app: AppModel
    let session: RemoteSession
    let edit: (GameLayout) -> Void
    @State private var newSheet = false
    @State private var renaming: GameLayout?
    @State private var name = ""
    @State private var deleting: GameLayout?

    private var store: GameStore { app.games }

    var body: some View {
        List {
            Section {
                Toggle(isOn: Binding(get: { store.pref(session.code).enabled }, set: { store.setEnabled(session.code, $0) })) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(L.t("game_show"))
                        Text(L.t("game_show_desc")).font(.caption).foregroundStyle(Theme.sub)
                    }
                }
            } footer: {
                Text(L.t("game_tip"))
            }
            Section(L.t("game_layouts")) {
                if store.layouts.isEmpty {
                    Text(L.t("game_no_layouts")).foregroundStyle(Theme.sub)
                }
                ForEach(store.layouts) { l in
                    let selected = (store.active(session.code)?.id ?? store.pref(session.code).layout) == l.id
                    Button { store.select(session.code, l.id) } label: {
                        HStack {
                            Image(systemName: selected ? "largecircle.fill.circle" : "circle").foregroundStyle(selected ? Theme.c3 : Theme.faint)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(l.name).foregroundStyle(Theme.text)
                                Text("\(l.items.count)").font(.caption).foregroundStyle(Theme.sub)
                            }
                            Spacer()
                            Menu {
                                Button { edit(l) } label: { Label(L.t("game_edit"), systemImage: "slider.horizontal.3") }
                                Button { name = l.name; renaming = l } label: { Label(L.t("rename"), systemImage: "pencil") }
                                Button { _ = store.duplicate(l) } label: { Label(L.t("game_duplicate"), systemImage: "plus.square.on.square") }
                                Button(role: .destructive) { deleting = l } label: { Label(L.t("delete"), systemImage: "trash") }
                            } label: {
                                Image(systemName: "ellipsis.circle").font(.title3).foregroundStyle(Theme.sub).frame(width: 40, height: 36)
                            }
                        }
                    }
                }
                Button { newSheet = true } label: { Label(L.t("game_new"), systemImage: "plus") }
            }
            if let active = store.active(session.code) {
                Section {
                    Button { edit(active) } label: { Label(L.t("game_edit"), systemImage: "slider.horizontal.3") }
                }
            }
        }
        .sessionSubpage("menu_game")
        .confirmationDialog(L.t("game_new_title"), isPresented: $newSheet, titleVisibility: .visible) {
            Button(L.t("game_tpl_shooter")) { create(GameTemplates.shooter()) }
            Button(L.t("game_tpl_skills")) { create(GameTemplates.skills()) }
            Button(L.t("game_tpl_arrows")) { create(GameTemplates.arrows()) }
            Button(L.t("game_tpl_gamepad")) { create(GameTemplates.gamepad()) }
            Button(L.t("game_tpl_blank")) { create(GameTemplates.blank()) }
        }
        .alert(L.t("rename"), isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } })) {
            TextField(L.t("game_layout_name"), text: $name)
            Button(L.t("save")) {
                if var l = renaming, !name.trimmingCharacters(in: .whitespaces).isEmpty {
                    l.name = name.trimmingCharacters(in: .whitespaces)
                    store.update(l)
                }
                renaming = nil
            }
            Button(L.t("cancel"), role: .cancel) { renaming = nil }
        }
        .confirmationDialog(deleting.map { L.t("game_delete_title", $0.name) } ?? "", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
                            titleVisibility: .visible) {
            Button(L.t("delete"), role: .destructive) {
                if let d = deleting { store.delete(d.id) }
                deleting = nil
            }
        }
    }

    private func create(_ l: GameLayout) {
        let added = store.add(l)
        store.select(session.code, added.id)
        if !store.pref(session.code).enabled { store.setEnabled(session.code, true) }
        if l.items.isEmpty { edit(added) }
    }
}

private extension View {
    func sessionSubpage(_ titleKey: String) -> some View {
        scrollContentBackground(.hidden)
            .background(Theme.bg)
            .navigationTitle(L.t(titleKey))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar(.visible, for: .navigationBar)
    }
}

struct OnScreenControlsPage: View {
    @Bindable var app: AppModel
    let session: RemoteSession

    var body: some View {
        List {
            Section {
                Picker(selection: $app.settings.floatingBall) {
                    Text(L.t("control_entry_virtual_keys")).tag(false)
                    Text(L.t("control_entry_floating_ball")).tag(true)
                } label: {
                    Text(L.t("control_entry"))
                }
            } footer: {
                Text(L.t(app.settings.floatingBall ? "control_entry_floating_ball_desc" : "control_entry_virtual_keys_desc"))
            }

            Section {
                Toggle(isOn: $app.settings.virtualScrollbar) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(L.t("virtual_scrollbar"))
                        Text(L.t("virtual_scrollbar_desc")).font(.caption).foregroundStyle(Theme.sub)
                    }
                }
                if !session.os.isPhone {
                    Toggle(isOn: $app.settings.virtualMouseButtons) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("virtual_mouse_buttons"))
                            Text(L.t("virtual_mouse_buttons_desc")).font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                }
                if session.os.isPhone && session.os != .ios {
                    Toggle(isOn: $app.settings.navKeys) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("nav_keys"))
                            Text(L.t("nav_keys_desc")).font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                }
            }
            if UIDevice.current.userInterfaceIdiom == .phone {
                Section {
                    Toggle(isOn: $app.settings.autoRotate) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("auto_rotate"))
                            Text(L.t("auto_rotate_desc")).font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                }
            }
        }
        .sessionSubpage("cat_on_screen_keys")
    }
}
