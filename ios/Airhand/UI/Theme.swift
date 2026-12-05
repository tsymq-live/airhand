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
    static let warn = dynamic(light: 0xD97706, dark: 0xF5B84A)
    static let warnSoft = dynamic(light: 0xFEF3E2, dark: 0x3A2A0E)
    static let bad = dynamic(light: 0xD93025, dark: 0xF27474)
    static let badSoft = dynamic(light: 0xFCE8E6, dark: 0x4A1A1E)

    static let bg = dynamic(light: 0xFFFFFF, dark: 0x101412)
    static let surface = dynamic(light: 0xF7FAF8, dark: 0x141916)
    static let card = dynamic(light: 0xFFFFFF, dark: 0x181E1B)
    static let cardHi = dynamic(light: 0xF4F7F5, dark: 0x202824)
    static let stroke = dynamic(light: 0xE4EAE6, dark: 0xFFFFFF, lightAlpha: 1, darkAlpha: 0.08)
    static let text = dynamic(light: 0x1F2328, dark: 0xE8EFEA)
    static let sub = dynamic(light: 0x5F6368, dark: 0xA3B0A8)
    static let faint = dynamic(light: 0x8C939A, dark: 0x6F7E75)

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
            .shadow(color: .black.opacity(0.04), radius: 10, y: 2)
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
            .frame(minHeight: 40)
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
    let os: OsKind
    var size: CGFloat = 44
    var onAccent = false

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: size * 0.3, style: .continuous)
                .fill(onAccent ? Color.white.opacity(0.2) : Theme.accentSoft)
            RoundedRectangle(cornerRadius: size * 0.3, style: .continuous)
                .stroke(onAccent ? Color.white.opacity(0.24) : Theme.stroke)
            Image(systemName: os.symbol)
                .font(.system(size: size * 0.42, weight: .medium))
                .foregroundStyle(onAccent ? .white : Theme.accent)
        }
        .frame(width: size, height: size)
    }
}

struct ToastView: View {
    let toast: AppModel.Toast
    let action: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Text(toast.text).font(.subheadline).foregroundStyle(.white).lineLimit(3)
            if let a = toast.action {
                Spacer(minLength: 4)
                Button(a, action: action).font(.subheadline.weight(.medium)).foregroundStyle(Color(hex: 0x6DE0A4))
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 12)
        .background(Color(hex: 0x202124), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .shadow(color: .black.opacity(0.22), radius: 14, y: 6)
        .padding(.horizontal, 16)
    }
}

struct ToastHost: ViewModifier {
    @Bindable var app: AppModel

    func body(content: Content) -> some View {
        content.overlay(alignment: .bottom) {
            if let t = app.toast {
                ToastView(toast: t) {
                    app.toastAction?()
                    app.toast = nil
                }
                .padding(.bottom, 24)
                .transition(.move(edge: .bottom).combined(with: .opacity))
                .task(id: t.id) {
                    try? await Task.sleep(for: .seconds(t.action == nil ? 2.6 : 6))
                    if app.toast?.id == t.id { withAnimation { app.toast = nil } }
                }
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
