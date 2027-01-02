import SwiftUI
import UIKit
import Observation

struct SessionOverlay: View {
    let session: RemoteSession
    let ui: SessionUIState
    let close: () -> Void

    var body: some View {
        ZStack {
            Color.black.opacity(session.phase == .live ? 0.35 : 0.8).ignoresSafeArea()
            VStack(spacing: 18) {
                switch session.phase {
                case .connecting:
                    spinner(L.t("session_connecting", session.hostName))
                    button(L.t("cancel"), close)
                case .live:
                    spinner(L.t("session_waiting_video"))
                case .reconnecting:
                    spinner(L.t("session_reconnecting"))
                    button(L.t("disconnect"), close)
                case .waitingHost:
                    DeviceIcon(osString: session.hostOs, hostname: session.hostName, fallbackPlatform: session.os, size: 64, badgeRing: Color(hex: 0x101412)).opacity(0.85)
                    Text(L.t("session_waiting_host", session.hostName)).font(.title3.weight(.semibold)).foregroundStyle(.white)
                    Text(L.t("session_waiting_host_detail")).font(.subheadline).foregroundStyle(Theme.sub)
                    HStack(spacing: 12) {
                        button(L.t("retry")) { session.retryNow() }
                        button(L.t("disconnect"), close)
                    }
                case .ended(let p), .failed(let p):
                    Image(systemName: "bolt.horizontal.circle").font(.system(size: 48)).foregroundStyle(Theme.sub)
                    Text(L.t("session_ended")).font(.title3.weight(.semibold)).foregroundStyle(.white)
                    Text(Messages.problem(p)).font(.subheadline).foregroundStyle(Theme.sub).multilineTextAlignment(.center)
                    button(L.t("close"), close)
                case .closed:
                    EmptyView()
                }
            }
            .padding(32)
            .frame(maxWidth: 460)
        }
        .preferredColorScheme(.dark)
    }

    private func spinner(_ text: String) -> some View {
        VStack(spacing: 14) {
            ProgressView().controlSize(.large).tint(.white)
            Text(text).font(.headline).foregroundStyle(.white).multilineTextAlignment(.center)
        }
    }

    private func button(_ t: String, _ f: @escaping () -> Void) -> some View {
        Button(t, action: f).buttonStyle(SecondaryButtonStyle())
    }
}

struct SessionBanner: View {
    let session: RemoteSession
    let app: AppModel
    @State private var hidden: [String: String] = [:]

    private var lines: [(String, String, Color)] {
        var out: [(String, String, Color)] = []
        if session.viewOnly, session.phase == .live {
            out.append(("viewOnly", L.t(session.requestedViewOnly ? "view_only" : "view_only_host"), Theme.sub))
        }
        if session.guestThrottled, session.phase == .live { out.append(("guestThrottled", L.t("guest_throttled_banner"), Theme.warn)) }
        for (k, n) in session.notices.sorted(by: { $0.key < $1.key }) {
            if session.viewOnly && n.kind == "missingPermissions" && !n.screen { continue }
            if let text = Messages.notice(n, host: session.os) { out.append((k, text, Theme.warn)) }
        }
        if let e = session.audioError { out.append(("audio", L.t("audio_playback_failed", e), Theme.warn)) }
        return out
    }

    var body: some View {
        let notices = lines
        VStack(spacing: 8) {
            if let t = app.toast {
                ToastView(toast: t) {
                    app.toastAction?()
                    if app.toast?.id == t.id { app.toast = nil }
                } dismiss: {
                    if app.toast?.id == t.id { withAnimation { app.toast = nil } }
                }
                .transition(.move(edge: .top).combined(with: .opacity))
            }
            if let (key, text, color) = notices.first(where: { hidden[$0.0] != $0.1 }) {
                SessionNotice(text: text, warning: color == Theme.warn) {
                    withAnimation { hidden[key] = text }
                }
                .id([key, text])
                .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .onChange(of: notices.map { $0.0 }) { _, keys in
            hidden = hidden.filter { keys.contains($0.key) }
        }
        .frame(maxWidth: 480)
        .animation(.spring(duration: 0.3), value: app.toast)
        .preferredColorScheme(.dark)
    }
}

private struct SessionNotice: View {
    let text: String
    let warning: Bool
    let dismiss: () -> Void
    private static let duration = 8
    @State private var remaining = Self.duration

    var body: some View {
        let accent = Color(hex: warning ? 0xFFC267 : 0x78E5B1)
        HStack(spacing: 8) {
            Image(systemName: warning ? "exclamationmark.triangle" : "eye")
                .font(.subheadline.weight(.medium)).foregroundStyle(accent)
                .frame(width: 30, height: 30).background(accent.opacity(0.14), in: Circle())
            Text(text).font(.subheadline).foregroundStyle(.white)
                .fixedSize(horizontal: false, vertical: true).padding(.vertical, 12)
            Text("\(remaining)s").font(.caption.monospacedDigit().weight(.semibold))
                .foregroundStyle(accent).fixedSize().accessibilityHidden(true)
            Button(action: dismiss) {
                Image(systemName: "xmark").font(.footnote.weight(.medium))
                    .foregroundStyle(.white.opacity(0.8)).frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityLabel(L.t("close"))
        }
        .padding(.leading, 12)
        .modifier(TimedCard(accent: accent, duration: Double(Self.duration)))
        .task {
            for second in (1...Self.duration).reversed() {
                remaining = second
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
            }
            dismiss()
        }
    }
}

struct NavKeysBar: View {
    let action: (SystemAction) -> Void

    var body: some View {
        HStack {
            Spacer()
            key("arrowtriangle.backward.fill", .back)
            Spacer()
            key("circle", .home)
            Spacer()
            key("square", .recents)
            Spacer()
        }
        .frame(height: 52)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(Color.black)
    }

    private func key(_ icon: String, _ a: SystemAction) -> some View {
        Button { action(a) } label: {
            Image(systemName: icon).font(.system(size: 18, weight: .semibold)).foregroundStyle(.white.opacity(0.85))
                .frame(width: 64, height: 44).contentShape(Rectangle())
        }
        .accessibilityLabel(L.t("action_\(a.rawValue)"))
    }
}

@Observable final class InputPageState { var selected = 0 }

struct KeyBar: View {
    let state: KeyboardState
    let os: OsKind
    let page: InputPageState
    let switchPage: (Int) -> Void
    let hide: () -> Void

    private let keys: [String] = ["Escape", "Tab", "MOD:ControlLeft", "MOD:AltLeft", "MOD:ShiftLeft", "MOD:MetaLeft",
                                  "ArrowLeft", "ArrowUp", "ArrowDown", "ArrowRight", "Home", "End", "PageUp", "PageDown", "Delete"]
        + (1...12).map { "F\($0)" }

    var body: some View {
        VStack(spacing: 0) {
            if !state.composing.isEmpty {
                Text(state.composing).font(.callout).foregroundStyle(.white)
                    .padding(.horizontal, 12).padding(.vertical, 4)
                    .background(Theme.c2.opacity(0.5), in: Capsule())
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 8).padding(.bottom, 4)
            }
            HStack(spacing: 0) {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(keys, id: \.self) { k in
                            if k.hasPrefix("MOD:") {
                                let m = String(k.dropFirst(4))
                                let st = state.state(m)
                                keyButton(KeyMap.label(m, os: os), highlight: st) {
                                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                                    state.toggle(m)
                                }
                            } else {
                                keyButton(KeyMap.label(k, os: os), highlight: .off) {
                                    UIImpactFeedbackGenerator(style: .light).impactOccurred(intensity: 0.6)
                                    state.press(k)
                                }
                            }
                        }
                    }
                    .padding(.horizontal, 8)
                }
            }
            .frame(height: 44)
            .background(.ultraThinMaterial)

            KeyboardTabBar(selected: page.selected, onSelect: switchPage, onHide: hide)
        }
        .preferredColorScheme(.dark)
    }

    private func keyButton(_ label: String, highlight: KeyboardState.Sticky, _ f: @escaping () -> Void) -> some View {
        Button(action: f) {
            KeyboardKeyFace(label: label, active: highlight != .off)
                .font(.system(size: 15, weight: .semibold)).foregroundStyle(.white)
                .frame(minWidth: 42, minHeight: 34).padding(.horizontal, 6)
                .background(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(highlight == .off ? Color.white.opacity(0.12) : (highlight == .locked ? Theme.c2 : Theme.c2.opacity(0.55)))
                )
                .overlay(alignment: .bottom) {
                    if highlight == .locked { Capsule().fill(.white).frame(width: 14, height: 2).padding(.bottom, 3) }
                }
        }
        .buttonStyle(.plain)
    }
}

struct ShortcutPanelContent: View {
    let state: KeyboardState
    let os: OsKind
    let edit: (SavedShortcut) -> Void
    @State private var editing = false
    @State private var flashedShortcut: String?
    @State private var flashGeneration = 0

    var body: some View {
        let store = ShortcutStore.shared
        let items = store.list(for: os)
        VStack(spacing: 0) {
            HStack {
                Button { edit(SavedShortcut.custom()) } label: {
                    Label(L.t("shortcut_add"), systemImage: "plus")
                }
                Spacer()
                Button(editing ? L.t("done") : L.t("shortcut_manage")) {
                    editing.toggle()
                }
            }
            .font(.subheadline.weight(.medium))
            .foregroundStyle(.white)
            .padding(.horizontal, 14)
            .frame(height: 38)

            ScrollView {
                Group {
                    if editing {
                        LazyVStack(spacing: 6) {
                            ForEach(Array(items.indices), id: \.self) { index in
                                let item = items[index]
                                HStack(spacing: 4) {
                                    Text(item.label()).font(.subheadline).lineLimit(1)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                    action("pencil", L.t("shortcut_edit")) { edit(item) }
                                    action("arrow.up", L.t("shortcut_move_up"), disabled: index == 0) {
                                        store.move(index, by: -1, for: os)
                                    }
                                    action("arrow.down", L.t("shortcut_move_down"), disabled: index == items.count - 1) {
                                        store.move(index, by: 1, for: os)
                                    }
                                    if item.isCustom {
                                        action("trash", L.t("delete")) { store.delete(item, for: os) }
                                    } else {
                                        Color.clear.frame(width: 36, height: 40)
                                    }
                                }
                                .foregroundStyle(.white)
                                .padding(.leading, 12)
                                .padding(.trailing, 4)
                                .frame(height: 42)
                                .background(Color.white.opacity(0.12), in: RoundedRectangle(cornerRadius: 9))
                            }
                        }
                    } else {
                        LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 8) {
                            ForEach(items) { item in
                                Button {
                                    UIImpactFeedbackGenerator(style: .medium).impactOccurred()
                                    state.chord(item.codes)
                                    flashGeneration += 1
                                    let generation = flashGeneration
                                    flashedShortcut = item.id
                                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.22) {
                                        if flashGeneration == generation { flashedShortcut = nil }
                                    }
                                } label: {
                                    Text(item.label())
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(.white)
                                        .frame(maxWidth: .infinity, minHeight: 40)
                                }
                                .buttonStyle(ShortcutTileStyle(highlighted: flashedShortcut == item.id))
                            }
                        }
                    }
                }
                .padding(.horizontal, 10)
                .padding(.bottom, 10)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(Theme.bg)
        .preferredColorScheme(.dark)
    }

    private func action(_ icon: String, _ label: String, disabled: Bool = false,
                        _ perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            Image(systemName: icon).font(.system(size: 15, weight: .medium))
                .frame(width: 36, height: 40).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .disabled(disabled)
    }
}

private struct ShortcutTileStyle: ButtonStyle {
    let highlighted: Bool

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                Color.white.opacity(configuration.isPressed ? 0.29 : (highlighted ? 0.23 : 0.12)),
                in: RoundedRectangle(cornerRadius: 9)
            )
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

struct GestureTips: View {
    let mode: Gestures.Mode
    let os: OsKind
    @Environment(\.dismiss) private var dismiss

    private var rows: [(String, String, String)] {
        switch mode {
        case .trackpad:
            return [("hand.point.up.left", "g_slide", "g_move_pointer"), ("hand.tap", "g_tap", "g_left_click"),
                    ("hand.point.up.braille", "g_hold_release", "g_right_click"), ("hand.draw", "g_hold_slide", "g_drag"),
                    ("hand.tap.fill", "g_two_tap", "g_right_click"), ("arrow.up.and.down", "g_two_slide", "g_scroll"),
                    ("arrow.up.left.and.arrow.down.right", "g_pinch", "g_zoom"), ("keyboard", "g_three_tap", "g_keyboard"),
                    ("computermouse", "g_mouse", "g_mouse_desc")]
        case .touch:
            return [("hand.tap", "g_tap", "g_click_there"), ("hand.point.up.braille", "g_long_press", "g_right_click_there"),
                    ("hand.draw", "g_slide", "g_drag"), ("hand.tap.fill", "g_two_tap", "g_right_click"),
                    ("arrow.up.and.down", "g_two_slide", "g_scroll"), ("arrow.up.left.and.arrow.down.right", "g_pinch", "g_zoom_pan"),
                    ("keyboard", "g_three_tap", "g_keyboard"), ("computermouse", "g_mouse", "g_mouse_desc")]
        default:
            return [("hand.tap", "g_tap", "g_same_as_phone"), ("hand.draw", "g_slide", "g_same_as_phone"),
                    ("arrow.up.left.and.arrow.down.right", "g_pinch", "g_same_as_phone"), ("keyboard", "g_three_tap", "g_keyboard")]
        }
    }

    private var title: String {
        switch mode {
        case .trackpad: return L.t("tips_trackpad")
        case .touch: return L.t("tips_touch")
        default: return L.t("tips_phone")
        }
    }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    ForEach(rows, id: \.1) { icon, g, what in
                        HStack(spacing: 14) {
                            Image(systemName: icon).font(.title3).foregroundStyle(Theme.c3).frame(width: 34)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(L.t(g)).font(.headline)
                                Text(L.t(what)).font(.subheadline).foregroundStyle(Theme.sub)
                            }
                        }
                        .padding(.vertical, 4)
                    }
                } footer: {
                    Text(L.t("tips_menu"))
                }
            }
            .scrollContentBackground(.hidden)
            .background(Theme.bg)
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L.t("done")) { dismiss() } } }
        }
        .preferredColorScheme(.dark)
    }
}
