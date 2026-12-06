import Observation
import SwiftUI
import UIKit

enum KeyboardTab: Int, CaseIterable {
    case ime = 0
    case pc = 1
    case shortcuts = 2
}

enum VirtualScrollMath {
    private static let edgeThreshold: CGFloat = 0.72

    static func dragWheelDelta(
        dragDyPx: CGFloat,
        density: CGFloat = 1,
        speedPercent: Int = 100,
        acc: CGFloat
    ) -> (Int, CGFloat) {
        let clampedSpeed = CGFloat(min(max(speedPercent, 5), 400)) / 100
        let scale = (3.8 / max(density, 1)) * clampedSpeed
        let nextAcc = acc - dragDyPx * scale
        let step = Int(nextAcc)
        return (step, nextAcc - CGFloat(step))
    }

    static func edgeNormalized(offsetPx: CGFloat, maxTravelPx: CGFloat) -> CGFloat {
        guard maxTravelPx > 0 else { return 0 }
        return min(max(offsetPx / maxTravelPx, -1), 1)
    }

    static func edgeAutoScrollStep(normalized: CGFloat, speedPercent: Int = 100) -> Int {
        let absNorm = abs(normalized)
        guard absNorm >= edgeThreshold else { return 0 }
        let edgeFraction = min(max((absNorm - edgeThreshold) / (1 - edgeThreshold), 0), 1)
        let clampedSpeed = CGFloat(min(max(speedPercent, 5), 400)) / 100
        let mag = Int((edgeFraction * 90 * clampedSpeed + 24).rounded())
        return normalized < 0 ? mag : -mag
    }

    static func arrowStep(up: Bool, speedPercent: Int = 100) -> Int {
        let clampedSpeed = CGFloat(min(max(speedPercent, 25), 200)) / 100
        let mag = max(30, Int((120 * clampedSpeed).rounded()))
        return up ? mag : -mag
    }
}

@Observable
final class VirtualMouseState {
    var held: Set<String> = []
    var dragLocked = false
    @ObservationIgnored var sendButton: (String, Bool) -> Void = { _, _ in }

    func press(_ button: String) {
        if button == "left", dragLocked {
            dragLocked = false
            held.remove("left")
            sendButton("left", false)
            return
        }
        guard !held.contains(button) else { return }
        held.insert(button)
        sendButton(button, true)
    }

    func release(_ button: String) {
        guard held.remove(button) != nil else { return }
        sendButton(button, false)
    }

    func toggleDragLock() {
        let next = !dragLocked
        dragLocked = next
        if next {
            held.remove("left")
            sendButton("left", true)
        } else {
            held.remove("left")
            sendButton("left", false)
        }
    }

    func releaseAll() {
        if dragLocked {
            dragLocked = false
            held.remove("left")
            sendButton("left", false)
        }
        for button in held {
            sendButton(button, false)
        }
        held.removeAll()
    }
}

struct VirtualScrollbarView: View {
    let compact: Bool
    let onWheel: (Int) -> Void

    @State private var thumbOffset: CGFloat = 0
    @State private var lastDragY: CGFloat?
    @State private var wheelAcc: CGFloat = 0
    @State private var dragging = false

    private var totalHeight: CGFloat { compact ? 122 : 152 }
    private var buttonHeight: CGFloat { compact ? 25 : 29 }
    private var thumbHeight: CGFloat { compact ? 28 : 36 }
    private var maxTravel: CGFloat { max(0, (totalHeight - buttonHeight * 2 - thumbHeight) / 2) }

    private var edgeDir: Int {
        guard dragging else { return 0 }
        let norm = VirtualScrollMath.edgeNormalized(offsetPx: thumbOffset, maxTravelPx: maxTravel)
        if norm <= -0.72 { return -1 }
        if norm >= 0.72 { return 1 }
        return 0
    }

    var body: some View {
        VStack(spacing: 0) {
            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred(intensity: 0.6)
                onWheel(VirtualScrollMath.arrowStep(up: true))
            } label: {
                Image(systemName: "chevron.up")
                    .font(.system(size: 11, weight: .bold))
                    .foregroundStyle(.white.opacity(0.85))
                    .frame(maxWidth: .infinity)
                    .frame(height: buttonHeight)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(L.t("virtual_scroll_up"))

            ZStack {
                Capsule()
                    .fill(Color.white.opacity(0.18))
                    .frame(width: 2)
                    .padding(.vertical, 4)

                Capsule()
                    .fill(dragging ? Theme.accent : Color.white.opacity(0.72))
                    .frame(width: 14, height: thumbHeight)
                    .offset(y: thumbOffset)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { value in
                        if !dragging {
                            dragging = true
                            lastDragY = value.location.y
                            wheelAcc = 0
                            return
                        }
                        let prev = lastDragY ?? value.location.y
                        let dy = value.location.y - prev
                        lastDragY = value.location.y
                        thumbOffset = min(max(thumbOffset + dy, -maxTravel), maxTravel)
                        let (step, rem) = VirtualScrollMath.dragWheelDelta(
                            dragDyPx: dy,
                            density: 1,
                            speedPercent: 100,
                            acc: wheelAcc
                        )
                        wheelAcc = rem
                        if step != 0 { onWheel(step) }
                    }
                    .onEnded { _ in
                        dragging = false
                        lastDragY = nil
                        wheelAcc = 0
                        withAnimation(.spring(duration: 0.2)) { thumbOffset = 0 }
                    }
            )

            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred(intensity: 0.6)
                onWheel(VirtualScrollMath.arrowStep(up: false))
            } label: {
                Image(systemName: "chevron.down")
                    .font(.system(size: 11, weight: .bold))
                    .foregroundStyle(.white.opacity(0.85))
                    .frame(maxWidth: .infinity)
                    .frame(height: buttonHeight)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(L.t("virtual_scroll_down"))
        }
        .frame(width: 30, height: totalHeight)
        .background(Color(red: 0.07, green: 0.09, blue: 0.13, opacity: 0.75), in: Capsule())
        .overlay(
            Capsule().stroke(dragging ? Theme.accent.opacity(0.85) : Color.white.opacity(0.22), lineWidth: 1)
        )
        .task(id: edgeDir) {
            guard edgeDir != 0 else { return }
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(40))
                let norm = VirtualScrollMath.edgeNormalized(offsetPx: thumbOffset, maxTravelPx: maxTravel)
                let step = VirtualScrollMath.edgeAutoScrollStep(normalized: norm)
                if step != 0 { onWheel(step) }
            }
        }
        .preferredColorScheme(.dark)
    }
}

struct VirtualMouseBar: View {
    @Bindable var state: VirtualMouseState

    var body: some View {
        HStack(spacing: 0) {
            holdButton(title: L.t("mouse_btn_left"), desc: L.t("mouse_btn_left_desc"), button: "left")
            divider
            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                state.toggleDragLock()
            } label: {
                HStack(spacing: 3) {
                    Image(systemName: state.dragLocked ? "lock.fill" : "lock.open")
                        .font(.system(size: 11, weight: .semibold))
                    Text(L.t("mouse_btn_drag"))
                        .font(.system(size: 12, weight: state.dragLocked ? .bold : .medium))
                        .lineLimit(1)
                }
                .foregroundStyle(.white)
                .padding(.horizontal, 9)
                .frame(height: 30)
                .background(
                    Capsule().fill(state.dragLocked ? Theme.accent.opacity(0.85) : Color.clear)
                )
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(L.t("mouse_btn_drag_desc"))
            divider
            holdButton(title: L.t("mouse_btn_middle"), desc: L.t("mouse_btn_middle_desc"), button: "middle")
            divider
            holdButton(title: L.t("mouse_btn_right"), desc: L.t("mouse_btn_right_desc"), button: "right")
        }
        .padding(.horizontal, 4)
        .frame(height: 38)
        .background(Color(red: 0.07, green: 0.09, blue: 0.13, opacity: 0.8), in: Capsule())
        .overlay(Capsule().stroke(Color.white.opacity(0.22), lineWidth: 1))
        .onDisappear { state.releaseAll() }
        .preferredColorScheme(.dark)
    }

    private var divider: some View {
        Rectangle()
            .fill(Color.white.opacity(0.16))
            .frame(width: 1, height: 16)
    }

    private func holdButton(title: String, desc: String, button: String) -> some View {
        MouseHoldPill(
            title: title,
            desc: desc,
            onPress: { state.press(button) },
            onRelease: { state.release(button) }
        )
    }
}

private struct MouseHoldPill: View {
    let title: String
    let desc: String
    let onPress: () -> Void
    let onRelease: () -> Void
    @State private var pressing = false

    var body: some View {
        Text(title)
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(.white)
            .lineLimit(1)
            .padding(.horizontal, 10)
            .frame(height: 30)
            .background(Capsule().fill(pressing ? Color.white.opacity(0.24) : Color.clear))
            .contentShape(Capsule())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { _ in
                        if !pressing {
                            pressing = true
                            UIImpactFeedbackGenerator(style: .light).impactOccurred(intensity: 0.7)
                            onPress()
                        }
                    }
                    .onEnded { _ in
                        pressing = false
                        onRelease()
                    }
            )
            .onDisappear {
                if pressing {
                    pressing = false
                    onRelease()
                }
            }
            .accessibilityLabel(desc)
    }
}

struct RightQuickRail: View {
    let viewOnly: Bool
    let compactOnly: Bool
    let keyboardOpen: Bool
    let activeTab: Int
    let canRotate: Bool
    let onMenu: () -> Void
    let onKeyboard: () -> Void
    let onShortcuts: () -> Void
    let onSecondary: () -> Void

    @State private var swiped = false

    var body: some View {
        VStack(spacing: 2) {
            railButton(
                icon: compactOnly ? "chevron.left" : "line.3.horizontal",
                label: L.t("menu_more"),
                active: false,
                action: onMenu
            )
            if !compactOnly {
                if !viewOnly {
                    hairline
                    railButton(
                        icon: "keyboard",
                        label: L.t("menu_keyboard"),
                        active: keyboardOpen && activeTab != KeyboardTab.shortcuts.rawValue,
                        action: onKeyboard
                    )
                    hairline
                    railButton(
                        icon: "command",
                        label: L.t("menu_shortcuts"),
                        active: keyboardOpen && activeTab == KeyboardTab.shortcuts.rawValue,
                        action: onShortcuts
                    )
                }
                hairline
                railButton(
                    icon: canRotate ? "rotate.right" : "arrow.down.right.and.arrow.up.left",
                    label: L.t(canRotate ? "menu_rotate" : "menu_fit"),
                    active: false,
                    action: onSecondary
                )
            }
        }
        .frame(width: 42)
        .padding(.vertical, 4)
        .background(
            Color(red: 0.07, green: 0.09, blue: 0.13, opacity: 0.76),
            in: UnevenRoundedRectangle(
                topLeadingRadius: 18,
                bottomLeadingRadius: 18,
                bottomTrailingRadius: 0,
                topTrailingRadius: 0
            )
        )
        .overlay(
            UnevenRoundedRectangle(
                topLeadingRadius: 18,
                bottomLeadingRadius: 18,
                bottomTrailingRadius: 0,
                topTrailingRadius: 0
            )
            .stroke(Color.white.opacity(0.22), lineWidth: 1)
        )
        .simultaneousGesture(
            DragGesture(minimumDistance: 16)
                .onChanged { v in
                    if !swiped, v.translation.width < -24, abs(v.translation.width) > abs(v.translation.height) * 1.25 {
                        swiped = true
                        UIImpactFeedbackGenerator(style: .light).impactOccurred()
                        onMenu()
                    }
                }
                .onEnded { _ in swiped = false }
        )
        .preferredColorScheme(.dark)
    }

    private var hairline: some View {
        Rectangle()
            .fill(Color.white.opacity(0.14))
            .frame(width: 22, height: 1)
    }

    private func railButton(icon: String, label: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred(intensity: 0.7)
            action()
        } label: {
            Image(systemName: icon)
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 34, height: 34)
                .background(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(active ? Theme.accent.opacity(0.8) : Color.clear)
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

struct VirtualPcKeyboardView: View {
    let state: KeyboardState
    let os: OsKind

    @State private var symLayer = false

    private var shifted: Bool { state.state("ShiftLeft") != .off }
    private var metaLabel: String { os == .mac ? "⌘" : (os == .android ? "◯" : "Win") }
    private var altLabel: String { os == .mac ? "⌥" : "Alt" }

    private static let topStrip: [(String, String)] = [
        ("Esc", "Escape"), ("Tab", "Tab"), ("PrtSc", "PrintScreen"), ("Ins", "Insert"),
        ("Del", "Delete"), ("Home", "Home"), ("End", "End"), ("PgUp", "PageUp"), ("PgDn", "PageDown")
    ]
    private static let digitsNormal = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"]
    private static let digitsShifted = ["!", "@", "#", "$", "%", "^", "&", "*", "(", ")"]
    private static let symRow1: [(String, String, String)] = [
        ("`", "~", "Backquote"), ("-", "_", "Minus"), ("=", "+", "Equal"),
        ("[", "{", "BracketLeft"), ("]", "}", "BracketRight"), ("\\", "|", "Backslash"),
        (";", ":", "Semicolon"), ("'", "\"", "Quote"), (",", "<", "Comma"),
        (".", ">", "Period"), ("/", "?", "Slash")
    ]
    private static let symRow3: [(String, String)] = [
        ("F11", "F11"), ("F12", "F12"), ("Ins", "Insert"), ("Del", "Delete"),
        ("Home", "Home"), ("End", "End"), ("PgUp", "PageUp"), ("PgDn", "PageDown"),
        ("Prt", "PrintScreen"), ("↵", "Enter")
    ]

    var body: some View {
        VStack(spacing: 4) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    ForEach(Self.topStrip, id: \.1) { item in
                        miniKey(item.0) { state.press(item.1) }
                    }
                    ForEach(1...12, id: \.self) { i in
                        miniKey("F\(i)") { state.press("F\(i)") }
                    }
                }
                .padding(.horizontal, 4)
            }
            .frame(height: 28)

            GeometryReader { geo in
                let gap: CGFloat = 4
                let availW = max(200, geo.size.width - 8)
                VStack(spacing: gap) {
                    if !symLayer {
                        HStack(spacing: gap) {
                            let labels = shifted ? Self.digitsShifted : Self.digitsNormal
                            ForEach(0..<10, id: \.self) { idx in
                                let code = "Digit\((idx + 1) % 10)"
                                gridKey(labels[idx], width: keyW(availW, units: 1, cols: 11.35, count: 11, gap: gap)) {
                                    state.press(code)
                                }
                            }
                            gridKey("⌫", special: true, width: keyW(availW, units: 1.35, cols: 11.35, count: 11, gap: gap)) {
                                state.press("Backspace")
                            }
                        }
                        .frame(maxHeight: .infinity)

                        HStack(spacing: gap) {
                            ForEach(["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"], id: \.self) { ch in
                                gridKey(shifted ? ch : ch.lowercased(), width: keyW(availW, units: 1, cols: 10, count: 10, gap: gap)) {
                                    state.press("Key\(ch)")
                                }
                            }
                        }
                        .frame(maxHeight: .infinity)

                        HStack(spacing: gap) {
                            ForEach(["A", "S", "D", "F", "G", "H", "J", "K", "L"], id: \.self) { ch in
                                gridKey(shifted ? ch : ch.lowercased(), width: keyW(availW, units: 1, cols: 10.45, count: 10, gap: gap)) {
                                    state.press("Key\(ch)")
                                }
                            }
                            gridKey("↵", special: true, width: keyW(availW, units: 1.45, cols: 10.45, count: 10, gap: gap)) {
                                state.press("Enter")
                            }
                        }
                        .frame(maxHeight: .infinity)

                        HStack(spacing: gap) {
                            modKey("⇧", mod: "ShiftLeft", width: keyW(availW, units: 1.35, cols: 11.35, count: 11, gap: gap))
                            ForEach(["Z", "X", "C", "V", "B", "N", "M"], id: \.self) { ch in
                                gridKey(shifted ? ch : ch.lowercased(), width: keyW(availW, units: 1, cols: 11.35, count: 11, gap: gap)) {
                                    state.press("Key\(ch)")
                                }
                            }
                            gridKey(shifted ? "<" : ",", width: keyW(availW, units: 1, cols: 11.35, count: 11, gap: gap)) { state.press("Comma") }
                            gridKey(shifted ? ">" : ".", width: keyW(availW, units: 1, cols: 11.35, count: 11, gap: gap)) { state.press("Period") }
                            gridKey(shifted ? "?" : "/", width: keyW(availW, units: 1, cols: 11.35, count: 11, gap: gap)) { state.press("Slash") }
                        }
                        .frame(maxHeight: .infinity)
                    } else {
                        HStack(spacing: gap) {
                            ForEach(Self.symRow1, id: \.2) { item in
                                gridKey(shifted ? item.1 : item.0, width: keyW(availW, units: 1, cols: 11, count: 11, gap: gap)) {
                                    state.press(item.2)
                                }
                            }
                        }
                        .frame(maxHeight: .infinity)

                        HStack(spacing: gap) {
                            ForEach(1...10, id: \.self) { i in
                                gridKey("F\(i)", width: keyW(availW, units: 1, cols: 10, count: 10, gap: gap)) {
                                    state.press("F\(i)")
                                }
                            }
                        }
                        .frame(maxHeight: .infinity)

                        HStack(spacing: gap) {
                            ForEach(Self.symRow3, id: \.1) { item in
                                gridKey(item.0, special: item.1 == "Enter", width: keyW(availW, units: 1, cols: 10, count: 10, gap: gap)) {
                                    state.press(item.1)
                                }
                            }
                        }
                        .frame(maxHeight: .infinity)

                        HStack(spacing: gap) {
                            modKey("⇧", mod: "ShiftLeft", width: keyW(availW, units: 1.2, cols: 8.2, count: 7, gap: gap))
                            gridKey("Caps", special: true, width: keyW(availW, units: 1.1, cols: 8.2, count: 7, gap: gap)) { state.press("CapsLock") }
                            gridKey("Tab", special: true, width: keyW(availW, units: 1.1, cols: 8.2, count: 7, gap: gap)) { state.press("Tab") }
                            gridKey("Esc", special: true, width: keyW(availW, units: 1.1, cols: 8.2, count: 7, gap: gap)) { state.press("Escape") }
                            gridKey("Pause", special: true, width: keyW(availW, units: 1.1, cols: 8.2, count: 7, gap: gap)) { state.press("Pause") }
                            gridKey("Menu", special: true, width: keyW(availW, units: 1.1, cols: 8.2, count: 7, gap: gap)) { state.press("ContextMenu") }
                            gridKey("⌫", special: true, width: keyW(availW, units: 1.5, cols: 8.2, count: 7, gap: gap)) { state.press("Backspace") }
                        }
                        .frame(maxHeight: .infinity)
                    }

                    HStack(spacing: gap) {
                        modKey("Ctrl", mod: "ControlLeft", width: keyW(availW, units: 1.15, cols: 10.25, count: 9, gap: gap))
                        modKey(metaLabel, mod: "MetaLeft", width: keyW(availW, units: 1.1, cols: 10.25, count: 9, gap: gap))
                        modKey(altLabel, mod: "AltLeft", width: keyW(availW, units: 1.1, cols: 10.25, count: 9, gap: gap))
                        gridKey(L.t(symLayer ? "kb_pc_abc" : "kb_pc_sym"), special: true, width: keyW(availW, units: 1.2, cols: 10.25, count: 9, gap: gap)) {
                            symLayer.toggle()
                        }
                        gridKey(L.t("kb_pc_space"), width: keyW(availW, units: 2.3, cols: 10.25, count: 9, gap: gap)) {
                            state.press("Space")
                        }
                        gridKey("←", special: true, width: keyW(availW, units: 0.85, cols: 10.25, count: 9, gap: gap)) { state.press("ArrowLeft") }
                        gridKey("↑", special: true, width: keyW(availW, units: 0.85, cols: 10.25, count: 9, gap: gap)) { state.press("ArrowUp") }
                        gridKey("↓", special: true, width: keyW(availW, units: 0.85, cols: 10.25, count: 9, gap: gap)) { state.press("ArrowDown") }
                        gridKey("→", special: true, width: keyW(availW, units: 0.85, cols: 10.25, count: 9, gap: gap)) { state.press("ArrowRight") }
                    }
                    .frame(maxHeight: .infinity)
                }
                .padding(.horizontal, 4)
            }
        }
        .padding(.vertical, 4)
        .background(Color(red: 0.085, green: 0.10, blue: 0.14))
        .preferredColorScheme(.dark)
    }

    private func keyW(_ total: CGFloat, units: CGFloat, cols: CGFloat, count: Int, gap: CGFloat) -> CGFloat {
        let gaps = gap * CGFloat(max(0, count - 1))
        return max(18, (total - gaps) * (units / cols))
    }

    private func miniKey(_ label: String, action: @escaping () -> Void) -> some View {
        Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred(intensity: 0.6)
            action()
        } label: {
            Text(label)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.white)
                .padding(.horizontal, 9)
                .frame(height: 26)
                .background(Color.white.opacity(0.14), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func gridKey(_ label: String, special: Bool = false, width: CGFloat, action: @escaping () -> Void) -> some View {
        Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred(intensity: 0.6)
            action()
        } label: {
            Text(label)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(.white)
                .lineLimit(1)
                .minimumScaleFactor(0.7)
                .frame(width: width)
                .frame(maxHeight: .infinity)
                .background(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .fill(Color.white.opacity(special ? 0.11 : 0.18))
                )
        }
        .buttonStyle(.plain)
    }

    private func modKey(_ label: String, mod: String, width: CGFloat) -> some View {
        let st = state.state(mod)
        return Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            state.toggle(mod)
        } label: {
            Text(label)
                .font(.system(size: 13, weight: st != .off ? .bold : .medium))
                .foregroundStyle(.white)
                .lineLimit(1)
                .minimumScaleFactor(0.75)
                .frame(width: width)
                .frame(maxHeight: .infinity)
                .background(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .fill(st == .off ? Color.white.opacity(0.11) : (st == .locked ? Theme.c2 : Theme.c2.opacity(0.55)))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .stroke(st == .locked ? Color.white.opacity(0.75) : Color.clear, lineWidth: 1.5)
                )
        }
        .buttonStyle(.plain)
    }
}

struct KeyboardTabBar: View {
    let selected: Int
    let onSelect: (Int) -> Void
    let onHide: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            Rectangle().fill(Color.white.opacity(0.1)).frame(height: 1)
            HStack(spacing: 6) {
                tabButton(tab: .ime, icon: "keyboard", title: L.t("kb_tab_ime"))
                tabButton(tab: .pc, icon: "desktopcomputer", title: L.t("kb_tab_pc"))
                tabButton(tab: .shortcuts, icon: "command", title: L.t("kb_tab_shortcuts"))
                Button(action: onHide) {
                    Image(systemName: "keyboard.chevron.compact.down")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(.white)
                        .frame(width: 40, height: 36)
                }
                .accessibilityLabel(L.t("hide_keyboard"))
            }
            .padding(.horizontal, 6)
            .frame(height: 41)
            .background(Color(red: 0.08, green: 0.095, blue: 0.13))
        }
        .preferredColorScheme(.dark)
    }

    private func tabButton(tab: KeyboardTab, icon: String, title: String) -> some View {
        let active = selected == tab.rawValue
        return Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred(intensity: 0.7)
            onSelect(tab.rawValue)
        } label: {
            HStack(spacing: 5) {
                Image(systemName: icon)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(active ? Theme.accent : .white.opacity(0.7))
                Text(title)
                    .font(.system(size: 12, weight: active ? .semibold : .regular))
                    .foregroundStyle(active ? .white : .white.opacity(0.72))
                    .lineLimit(1)
                    .minimumScaleFactor(0.75)
            }
            .frame(maxWidth: .infinity)
            .frame(height: 31)
            .background(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(active ? Theme.accent.opacity(0.24) : Color.white.opacity(0.06))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .stroke(active ? Theme.accent.opacity(0.75) : Color.clear, lineWidth: 1)
            )
        }
        .buttonStyle(.plain)
    }
}

struct KeyboardInputPanel: View {
    let state: KeyboardState
    let session: RemoteSession
    let page: InputPageState
    let switchPage: (Int) -> Void
    let hide: () -> Void
    let edit: (SavedShortcut) -> Void

    var body: some View {
        VStack(spacing: 0) {
            if page.selected == KeyboardTab.pc.rawValue {
                VirtualPcKeyboardView(state: state, os: session.os)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if ShortcutProfiles.supports(session.os) {
                ShortcutPanelContent(state: state, os: session.os, edit: edit)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let actions = session.hello?.actions, !actions.isEmpty {
                ScrollView {
                    LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 8) {
                        ForEach(actions, id: \.self) { a in
                            Button {
                                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                                session.system(a)
                            } label: {
                                Text(L.t("action_\(a.rawValue)"))
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(.white)
                                    .frame(maxWidth: .infinity, minHeight: 40)
                                    .background(Color.white.opacity(0.12), in: RoundedRectangle(cornerRadius: 9))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(10)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                Text(L.t("kb_shortcuts_empty"))
                    .font(.subheadline)
                    .foregroundStyle(Theme.sub)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }

            KeyboardTabBar(selected: page.selected, onSelect: switchPage, onHide: hide)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(Theme.bg)
        .ignoresSafeArea(.container, edges: .top)
        .preferredColorScheme(.dark)
    }
}
