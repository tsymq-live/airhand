import SwiftUI
import UIKit
import UserNotifications

@main
struct AirhandApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) var delegate
    @Environment(\.scenePhase) private var phase
    @State private var app = AppModel.shared

    var body: some Scene {
        WindowGroup {
            RootView(app: app)
                .preferredColorScheme(.light)
                .tint(Theme.accent)
                .task { await app.account.restore() }
        }
        .onChange(of: phase) { _, p in
            app.controller.setForeground(p == .active)
            app.session?.setBackground(p == .background)
            if p == .active {
                app.hostLive = HostLive.load()
                app.updater.autoCheck()
                Task { @MainActor in
                    if app.account.signedIn {
                        _ = try? await app.account.refreshDevices()
                    }
                }
            }
            if p == .background, app.session != nil || !app.terminals.isEmpty {
                BackgroundTask.begin()
            } else if p == .active {
                BackgroundTask.end()
            }
        }
    }
}

enum BackgroundTask {
    private static var id: UIBackgroundTaskIdentifier = .invalid

    static func begin() {
        guard id == .invalid else { return }
        id = UIApplication.shared.beginBackgroundTask(withName: "airhand-session") { end() }
    }

    static func end() {
        guard id != .invalid else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }
}

final class AppDelegate: NSObject, UIApplicationDelegate {

    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        Native.initialize()
        return true
    }

    func application(_ application: UIApplication, supportedInterfaceOrientationsFor window: UIWindow?) -> UIInterfaceOrientationMask {
        .all
    }
}

struct RootView: View {
    @Bindable var app: AppModel

    var body: some View {
        TabView(selection: $app.tab) {
            ConnectView(app: app)
                .tabItem { Label(L.t("tab_connect"), systemImage: "display") }
                .tag(AppModel.Tab.connect)
            ShareView(app: app)
                .tabItem { Label(L.t("tab_share"), systemImage: "lifepreserver") }
                .tag(AppModel.Tab.share)
            SettingsView(app: app)
                .tabItem { Label(L.t("tab_settings"), systemImage: "gearshape") }
                .tag(AppModel.Tab.settings)
        }
        .onChange(of: app.tab) { _, _ in app.connectError = nil }
        .toasts(app)
        .onOpenURL { url in app.open(url) }
        #if DEBUG
        .task {
            switch UserDefaults.standard.string(forKey: "AirhandTab") {
            case "share": app.tab = .share
            case "settings": app.tab = .settings
            default: break
            }
            if UserDefaults.standard.bool(forKey: "AirhandHostSelfTest") { DebugHost.start() }
            if let code = UserDefaults.standard.string(forKey: "AirhandConnect") {
                try? await Task.sleep(for: .seconds(1.5))
                app.connect(code: code, pairing: UserDefaults.standard.string(forKey: "AirhandPairing"))
            }
        }
        #endif
        .sheet(item: $app.pairingFor) { req in
            PairingSheet(app: app, request: req)
                .presentationDetents([.medium, .large])
                .presentationCornerRadius(28).presentationDragIndicator(.visible)
        }
        .sheet(item: $app.authModal) { mode in
            AuthSheet(app: app, initialMode: mode)
                .presentationDetents([.large])
                .presentationCornerRadius(28).presentationDragIndicator(.visible)
        }
        .alert(
            L.t("connect_title"),
            isPresented: Binding(
                get: { app.pendingDeepLink != nil },
                set: { if !$0 { app.pendingDeepLink = nil } }
            ),
            presenting: app.pendingDeepLink
        ) { req in
            Button(L.t("connect")) {
                app.pendingDeepLink = nil
                app.connect(code: req.code, pairing: req.pairing)
            }
            Button(L.t("cancel"), role: .cancel) { app.pendingDeepLink = nil }
        } message: { req in
            Text(L.t("deeplink_confirm_text", Code.format(req.code)))
        }
    }
}
