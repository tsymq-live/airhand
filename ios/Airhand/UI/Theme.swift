import SwiftUI
import UIKit

enum Theme {
    private static func dynamic(light: UInt32, dark: UInt32, lightAlpha: Double = 1, darkAlpha: Double = 1) -> Color {
        Color(uiColor: UIColor { traits in
            let darkMode = traits.userInterfaceStyle == .dark
            let hex = darkMode ? dark : light
            let alpha = darkMode ? darkAlpha : lightAlpha
            return UIColor(
                red: CGFloat((hex >> 16) & 0xFF) / 255,
                green: CGFloat((hex >> 8) & 0xFF) / 255,
                blue: CGFloat(hex & 0xFF) / 255,
                alpha: alpha,
            )
        })
    }

    static let c1 = Color(hex: 0x18A654)
    static let c2 = dynamic(light: 0x16B364, dark: 0x22B565)
    static let c3 = dynamic(light: 0x18A654, dark: 0x4AD182)
    static let accent = dynamic(light: 0x18A654, dark: 0x3AD07E)
    static let accentSoft = dynamic(light: 0xE8F8EE, dark: 0x143D26)
    static let good = dynamic(light: 0x18A654, dark: 0x3AD07E)
    static let warn = dynamic(light: 0x925100, dark: 0xF5B84A)
    static let warnSoft = dynamic(light: 0xFEF3E2, dark: 0x3A2A0E)
    static let bad = dynamic(light: 0xD93025, dark: 0xF27474)
    static let badSoft = dynamic(light: 0xFCE8E6, dark: 0x4A1A1E)

    static let bg = dynamic(light: 0xFFFFFF, dark: 0x101412)
    static let surface = dynamic(light: 0xF5F8F7, dark: 0x0B0E0C)
    static let card = dynamic(light: 0xFFFFFF, dark: 0x181E1B)
    static let cardHi = dynamic(light: 0xF4F7F5, dark: 0x202824)
    static let stroke = dynamic(light: 0xE4EAE6, dark: 0xFFFFFF, lightAlpha: 1, darkAlpha: 0.08)
    static let text = dynamic(light: 0x1F2328, dark: 0xE8EFEA)
    static let sub = dynamic(light: 0x5F6368, dark: 0xA3B0A8)
    static let faint = dynamic(light: 0x68746D, dark: 0x99A69F)

    static let gradient = LinearGradient(colors: [c1, c2], startPoint: .topLeading, endPoint: .bottomTrailing)
    static let softGradient = LinearGradient(colors: [accentSoft, accentSoft], startPoint: .topLeading, endPoint: .bottomTrailing)
}

extension Color {
    init(hex: UInt32, alpha: Double = 1) {
        self.init(.sRGB, red: Double((hex >> 16) & 0xff) / 255, green: Double((hex >> 8) & 0xff) / 255,
                  blue: Double(hex & 0xff) / 255, opacity: alpha)
    }
}

struct Card<Content: View>: View {
    var padding: CGFloat = 16
    @ViewBuilder var content: Content

    var body: some View {
        content
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Theme.card, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).stroke(Theme.stroke))
            .shadow(color: .black.opacity(0.025), radius: 6, y: 2)
    }
}

struct SectionTitle: View {
    let text: String
    var body: some View {
        Text(text).font(.footnote.weight(.medium)).foregroundStyle(Theme.sub).textCase(nil)
            .padding(.horizontal, 4)
    }
}

struct PrimaryButtonStyle: ButtonStyle {
    var enabled = true
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.medium))
            .foregroundStyle(.white)
            .frame(maxWidth: .infinity, minHeight: 48)
            .background(Theme.gradient.opacity(enabled ? 1 : 0.38), in: Capsule())
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
            .opacity(configuration.isPressed ? 0.92 : 1)
            .animation(.spring(duration: 0.2), value: configuration.isPressed)
    }
}

struct SecondaryButtonStyle: ButtonStyle {
    var tint: Color = Theme.text
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.medium))
            .foregroundStyle(tint)
            .padding(.horizontal, 14)
            .frame(minHeight: 44)
            .background(Theme.cardHi, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(Theme.stroke))
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(.spring(duration: 0.2), value: configuration.isPressed)
    }
}

struct StatusPill: View {
    let color: Color
    let text: String
    var spinning = false

    var body: some View {
        HStack(spacing: 5) {
            if spinning {
                ProgressView().controlSize(.mini).tint(color)
            } else {
                Circle().fill(color).frame(width: 6.5, height: 6.5)
            }
            Text(text)
                .font(.caption.weight(.semibold))
                .foregroundStyle(color == Theme.good ? Theme.text : color)
                .lineLimit(1)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .background(color.opacity(0.11), in: Capsule())
        .overlay(Capsule().stroke(color.opacity(0.24), lineWidth: 1))
    }
}

struct SettingsIconBadge: View {
    let systemName: String
    var tint: Color = Theme.accent
    var size: CGFloat = 30

    var body: some View {
        Image(systemName: systemName)
            .font(.system(size: size * 0.45, weight: .semibold))
            .foregroundStyle(tint)
            .frame(width: size, height: size)
            .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: max(8, size * 0.3), style: .continuous))
    }
}

struct DeviceIcon: View {
    let spec: DeviceIconSpec
    var size: CGFloat = 44
    var onAccent = false
    var badgeRing: Color? = nil

    init(spec: DeviceIconSpec, size: CGFloat = 44, onAccent: Bool = false, badgeRing: Color? = nil) {
        self.spec = spec
        self.size = size
        self.onAccent = onAccent
        self.badgeRing = badgeRing
    }

    init(
        osString: String?,
        hostname: String? = nil,
        name: String? = nil,
        fallbackPlatform: OsKind = .unknown,
        size: CGFloat = 44,
        onAccent: Bool = false,
        badgeRing: Color? = nil
    ) {
        self.spec = DeviceIconSpec.resolve(os: osString, hostname: hostname, name: name, fallbackPlatform: fallbackPlatform)
        self.size = size
        self.onAccent = onAccent
        self.badgeRing = badgeRing
    }

    init(os: OsKind, size: CGFloat = 44, onAccent: Bool = false, badgeRing: Color? = nil) {
        self.spec = DeviceIconSpec.resolve(os: nil, fallbackPlatform: os)
        self.size = size
        self.onAccent = onAccent
        self.badgeRing = badgeRing
    }

    var body: some View {
        ZStack(alignment: .bottomTrailing) {
            ZStack {
                RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
                    .fill(onAccent ? Color.white.opacity(0.2) : Theme.cardHi)
                RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
                    .stroke(onAccent ? Color.white.opacity(0.24) : Theme.stroke)
                Image(systemName: spec.form.symbol)
                    .font(.system(size: size * 0.44, weight: .medium))
                    .foregroundStyle(onAccent ? .white : Theme.text)
            }
            .frame(width: size, height: size)

            if spec.brand != .none {
                OsBrandBadge(
                    brand: spec.brand,
                    size: size * 0.44,
                    ringColor: badgeRing ?? (onAccent ? Theme.c2 : Theme.card)
                )
                .offset(x: size * 0.06, y: size * 0.06)
            }
        }
        .frame(width: size, height: size)
    }
}

private struct OsBrandBadge: View {
    let brand: OsBrand
    let size: CGFloat
    let ringColor: Color

    private var bgColor: Color {
        switch brand {
        case .windows: return Color(hex: 0x0078D4)
        case .apple: return Color(hex: 0x1F2937)
        case .android: return Color(hex: 0x29B45F)
        case .ubuntu: return Color(hex: 0xE95420)
        case .linux: return Color(hex: 0xFCD34D)
        case .harmony: return Color(hex: 0x0A59F7)
        case .none: return .clear
        }
    }

    var body: some View {
        ZStack {
            Circle().fill(ringColor)
            Circle().fill(bgColor).padding(1.5)
            badgeGlyph.frame(width: max(4, size - 3), height: max(4, size - 3))
        }
        .frame(width: size, height: size)
    }

    @ViewBuilder
    private var badgeGlyph: some View {
        switch brand {
        case .windows:
            Canvas { ctx, sz in
                let s = sz.width
                let pad = s * 0.24
                let gap = s * 0.065
                let cell = (s - pad * 2 - gap) / 2
                let r = max(0.5, cell * 0.12)
                for row in 0..<2 {
                    for col in 0..<2 {
                        let rect = CGRect(
                            x: pad + CGFloat(col) * (cell + gap),
                            y: pad + CGFloat(row) * (cell + gap),
                            width: cell,
                            height: cell
                        )
                        ctx.fill(Path(roundedRect: rect, cornerRadius: r), with: .color(.white))
                    }
                }
            }
        case .apple:
            Image(systemName: "apple.logo")
                .font(.system(size: size * 0.44, weight: .medium))
                .foregroundStyle(.white)
        case .android:
            Canvas { ctx, sz in
                let w = sz.width, h = sz.height
                let cx = w * 0.5
                let domeTop = h * 0.36
                let domeBottom = h * 0.69
                let radiusX = w * 0.31
                let radiusY = domeBottom - domeTop
                var ant = Path()
                ant.move(to: CGPoint(x: cx - w * 0.16, y: domeTop + h * 0.04))
                ant.addLine(to: CGPoint(x: cx - w * 0.24, y: h * 0.21))
                ant.move(to: CGPoint(x: cx + w * 0.16, y: domeTop + h * 0.04))
                ant.addLine(to: CGPoint(x: cx + w * 0.24, y: h * 0.21))
                ctx.stroke(ant, with: .color(.white), style: StrokeStyle(lineWidth: max(1.1, w * 0.075), lineCap: .round))
                var dome = Path()
                dome.move(to: CGPoint(x: cx - radiusX, y: domeBottom))
                dome.addCurve(
                    to: CGPoint(x: cx + radiusX, y: domeBottom),
                    control1: CGPoint(x: cx - radiusX, y: domeBottom - radiusY * 1.33),
                    control2: CGPoint(x: cx + radiusX, y: domeBottom - radiusY * 1.33)
                )
                dome.closeSubpath()
                ctx.fill(dome, with: .color(.white))
                let er = max(0.8, w * 0.05)
                let ey = domeBottom - radiusY * 0.38
                let ex = w * 0.125
                ctx.fill(Path(ellipseIn: CGRect(x: cx - ex - er, y: ey - er, width: er * 2, height: er * 2)), with: .color(Color(hex: 0x29B45F)))
                ctx.fill(Path(ellipseIn: CGRect(x: cx + ex - er, y: ey - er, width: er * 2, height: er * 2)), with: .color(Color(hex: 0x29B45F)))
            }
        case .ubuntu:
            Canvas { ctx, sz in
                let cx = sz.width * 0.5, cy = sz.height * 0.5
                let ringR = sz.width * 0.23
                let ringRect = CGRect(x: cx - ringR, y: cy - ringR, width: ringR * 2, height: ringR * 2)
                ctx.stroke(Path(ellipseIn: ringRect), with: .color(.white), lineWidth: max(1.3, sz.width * 0.105))
                let orbitR = sz.width * 0.255
                let dotR = sz.width * 0.095
                let angles: [Double] = [.pi, -.pi / 3, .pi / 3]
                for a in angles {
                    let dx = cx + CGFloat(cos(a)) * orbitR
                    let dy = cy + CGFloat(sin(a)) * orbitR
                    let dotRect = CGRect(x: dx - dotR, y: dy - dotR, width: dotR * 2, height: dotR * 2)
                    let dotPath = Path(ellipseIn: dotRect)
                    ctx.stroke(dotPath, with: .color(Color(hex: 0xE95420)), lineWidth: max(1.0, sz.width * 0.09))
                    ctx.fill(dotPath, with: .color(.white))
                }
            }
        case .linux:
            Canvas { ctx, sz in
                let w = sz.width, h = sz.height
                let cx = w * 0.5
                let black = Color(hex: 0x18181B)
                let orange = Color(hex: 0xEA580C)
                ctx.fill(Path(ellipseIn: CGRect(x: cx - w * 0.24, y: h * 0.34, width: w * 0.48, height: h * 0.52)), with: .color(black))
                ctx.fill(Path(ellipseIn: CGRect(x: cx - w * 0.15, y: h * 0.44, width: w * 0.30, height: h * 0.36)), with: .color(.white))
                ctx.fill(Path(ellipseIn: CGRect(x: cx - w * 0.165, y: h * 0.16, width: w * 0.33, height: h * 0.33)), with: .color(black))
                let er = w * 0.045
                let pr = w * 0.022
                let ey = h * 0.30
                let ex = w * 0.065
                for sign: CGFloat in [-1, 1] {
                    ctx.fill(Path(ellipseIn: CGRect(x: cx + sign * ex - er, y: ey - er, width: er * 2, height: er * 2)), with: .color(.white))
                    ctx.fill(Path(ellipseIn: CGRect(x: cx + sign * ex - pr, y: ey - pr, width: pr * 2, height: pr * 2)), with: .color(black))
                }
                var beak = Path()
                beak.move(to: CGPoint(x: cx - w * 0.075, y: h * 0.38))
                beak.addQuadCurve(to: CGPoint(x: cx + w * 0.075, y: h * 0.38), control: CGPoint(x: cx, y: h * 0.34))
                beak.addLine(to: CGPoint(x: cx, y: h * 0.46))
                beak.closeSubpath()
                ctx.fill(beak, with: .color(orange))
                let fw = w * 0.18, fh = h * 0.09
                ctx.fill(Path(ellipseIn: CGRect(x: cx - w * 0.12 - fw * 0.5, y: h * 0.78, width: fw, height: fh)), with: .color(orange))
                ctx.fill(Path(ellipseIn: CGRect(x: cx + w * 0.12 - fw * 0.5, y: h * 0.78, width: fw, height: fh)), with: .color(orange))
            }
        case .harmony:
            Canvas { ctx, sz in
                let w = sz.width, h = sz.height
                let cx = w * 0.5, r = w * 0.22
                ctx.stroke(Path(ellipseIn: CGRect(x: cx - r, y: h * 0.44 - r, width: r * 2, height: r * 2)), with: .color(.white), lineWidth: max(1.3, w * 0.11))
                var line = Path()
                line.move(to: CGPoint(x: cx - w * 0.18, y: h * 0.78))
                line.addLine(to: CGPoint(x: cx + w * 0.18, y: h * 0.78))
                ctx.stroke(line, with: .color(.white), style: StrokeStyle(lineWidth: max(1.2, w * 0.10), lineCap: .round))
            }
        case .none:
            EmptyView()
        }
    }
}

// The countdown is an overlay so its width never expands a short message.
struct TimedCard: ViewModifier {
    let accent: Color
    let duration: Double
    @State private var elapsed = false

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        content
            .padding(.bottom, 10)
            .background(Color(hex: 0x1B2227, alpha: 0.96), in: shape)
            .overlay(shape.strokeBorder(.white.opacity(0.13), lineWidth: 1))
            .overlay(alignment: .bottom) {
                Capsule().fill(.white.opacity(0.14))
                    .overlay {
                        Capsule().fill(accent)
                            .scaleEffect(x: elapsed ? 0 : 1, y: 1, anchor: .leading)
                            .animation(.linear(duration: duration), value: elapsed)
                    }
                    .frame(height: 3)
                    .padding(.horizontal, 14).padding(.bottom, 9)
                    .allowsHitTesting(false)
            }
            .shadow(color: .black.opacity(0.18), radius: 12, y: 5)
            .onAppear { elapsed = true }
    }
}

struct ToastView: View {
    let toast: AppModel.Toast
    let action: () -> Void
    let dismiss: () -> Void

    var body: some View {
        let mint = Color(hex: 0x78E5B1)
        let duration = toast.action == nil ? 2.6 : 6.0
        HStack(spacing: 10) {
            Image(systemName: "info.circle").foregroundStyle(mint)
                .frame(width: 30, height: 30).background(mint.opacity(0.14), in: Circle())
            Text(toast.text).font(.subheadline).foregroundStyle(.white).fixedSize(horizontal: false, vertical: true)
            if let a = toast.action {
                Button(a, action: action).font(.subheadline.weight(.semibold)).foregroundStyle(mint)
                    .frame(minHeight: 44).layoutPriority(1)
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 10)
        .modifier(TimedCard(accent: mint, duration: duration))
        .frame(maxWidth: 480)
        .id(toast.id)
        .task(id: toast.id) {
            do { try await Task.sleep(for: .seconds(duration)) } catch { return }
            dismiss()
        }
    }
}

struct ToastHost: ViewModifier {
    @Bindable var app: AppModel

    func body(content: Content) -> some View {
        content.overlay(alignment: .bottom) {
            if let t = app.toast {
                ToastView(toast: t) {
                    app.toastAction?()
                    if app.toast?.id == t.id { app.toast = nil }
                } dismiss: {
                    if app.toast?.id == t.id { withAnimation { app.toast = nil } }
                }
                .padding(.horizontal, 16).padding(.bottom, 24)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.spring(duration: 0.35), value: app.toast)
    }
}

extension View {
    func toasts(_ app: AppModel) -> some View { modifier(ToastHost(app: app)) }
}

func relativeTime(_ t: Double) -> String {
    guard t > 0 else { return "" }
    let f = RelativeDateTimeFormatter()
    f.unitsStyle = .short
    return f.localizedString(for: Date(timeIntervalSince1970: t), relativeTo: Date())
}
