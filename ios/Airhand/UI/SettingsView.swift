import SwiftUI
import UIKit

struct SettingsView: View {
    @Bindable var app: AppModel
    @State private var name = ""
    @State private var confirmNewCode = false
    @State private var confirmForget = false
    @State private var confirmClear = false
    @State private var confirmSignOut = false
    @State private var confirmUnbind = false
    @State private var showTips = false
    @State private var hostCode = SavedHostCode.load()
    @State private var paired = PairingFile.pairedCount

    private var dirty: Bool {
        name.trimmingCharacters(in: .whitespaces) != app.settings.deviceName
    }

    var body: some View {
        NavigationStack {
            Form {
                accountSection

                Section(L.t("settings_server")) {
                    HStack(spacing: 12) {
                        SettingsIconBadge(systemName: "network", tint: serverTint, size: 28)
                        Text(L.t("settings_server"))
                            .foregroundStyle(Theme.text)
                        Spacer()
                        ServerPill(app: app)
                    }
                }

                Section(L.t("settings_this_device")) {
                    HStack(spacing: 12) {
                        SettingsIconBadge(systemName: "iphone", tint: Theme.accent, size: 28)
                        VStack(alignment: .leading, spacing: 4) {
                            TextField(L.t("device_name"), text: $name, prompt: Text(AppModel.deviceName(AppSettings())))
                            Text(L.t("device_name_hint")).font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                    Button { confirmNewCode = true } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "arrow.triangle.2.circlepath", tint: Theme.accent, size: 28)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(L.t("share_new_code")).foregroundStyle(Theme.text)
                                Text(currentCode).font(.caption).foregroundStyle(Theme.sub)
                            }
                        }
                    }
                    Button { if paired > 0 { confirmForget = true } } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "checkmark.shield", tint: paired > 0 ? Theme.good : Theme.sub, size: 28)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(L.t("settings_paired")).foregroundStyle(Theme.text)
                                Text(paired > 0 ? L.t("settings_paired_count", paired) : L.t("settings_paired_none"))
                                    .font(.caption).foregroundStyle(Theme.sub)
                            }
                        }
                    }
                    .disabled(paired == 0)
                    .opacity(paired == 0 ? 0.55 : 1)
                }

                if dirty {
                    Section {
                        Button(L.t("save")) { save() }
                            .frame(maxWidth: .infinity)
                            .font(.headline)
                    }
                }

                Section(L.t("settings_remote")) {
                    Picker(selection: $app.settings.preset) {
                        ForEach(Preset.allCases) { p in
                            Text(L.t("preset_\(p.rawValue)")).tag(p.rawValue)
                        }
                    } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "sparkles.tv", tint: Theme.accent, size: 28)
                            Text(L.t("default_quality"))
                        }
                    }
                    Picker(selection: $app.settings.codec) {
                        Text(L.t("codec_auto")).tag("")
                        ForEach(VideoDecoder.decodable) { c in Text(c.label).tag(c.wire) }
                    } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "film", tint: Theme.accent, size: 28)
                            Text(L.t("codec"))
                        }
                    }
                    Picker(selection: $app.settings.touchMode) {
                        Text(L.t("mode_auto")).tag("auto")
                        Text(L.t("mode_trackpad")).tag("trackpad")
                        Text(L.t("mode_touch")).tag("touch")
                    } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "hand.tap", tint: Theme.accent, size: 28)
                            Text(L.t("touch_mode"))
                        }
                    }
                    Toggle(isOn: $app.settings.audio) { labeled("play_audio", "play_audio_desc", icon: "speaker.wave.2") }
                    Toggle(isOn: $app.settings.avSync) { labeled("av_sync", "av_sync_desc", icon: "waveform") }
                    Toggle(isOn: $app.settings.localCursor) { labeled("local_cursor", "local_cursor_desc", icon: "cursorarrow") }
                    if UIDevice.current.userInterfaceIdiom == .phone {
                        Toggle(isOn: $app.settings.autoRotate) { labeled("auto_rotate", "auto_rotate_desc", icon: "rotate.right") }
                    }
                    Button { showTips = true } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "hand.draw", tint: Theme.accent, size: 28)
                            Text(L.t("show_tips"))
                        }
                    }
                }

                Section(L.t("cat_on_screen_keys")) {
                    Picker(selection: $app.settings.floatingBall) {
                        Text(L.t("control_entry_virtual_keys")).tag(false)
                        Text(L.t("control_entry_floating_ball")).tag(true)
                    } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "slider.horizontal.3", tint: Theme.accent, size: 28)
                            Text(L.t("control_entry"))
                        }
                    }
                    Toggle(isOn: $app.settings.virtualScrollbar) {
                        labeled("virtual_scrollbar", "virtual_scrollbar_desc", icon: "arrow.up.and.down.circle")
                    }
                    Toggle(isOn: $app.settings.virtualMouseButtons) {
                        labeled("virtual_mouse_buttons", "virtual_mouse_buttons_desc", icon: "computermouse")
                    }
                    Toggle(isOn: $app.settings.navKeys) { labeled("nav_keys", "nav_keys_desc", icon: "menubar.rectangle") }
                }

                Section {
                    Button(role: .destructive) { confirmClear = true } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "trash", tint: Theme.bad, size: 28)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(L.t("clear_devices"))
                                Text(L.t("clear_devices_desc", app.devices.list.count)).font(.caption).foregroundStyle(Theme.sub)
                            }
                        }
                    }
                    .disabled(app.devices.list.isEmpty)
                } header: {
                    Text(L.t("settings_data"))
                } footer: {
                    Text(L.t("data_note"))
                }

                Section {
                    LabeledContent {
                        Text(L.t("version_value", AppModel.version, Native.protocolVersion))
                    } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "info.circle", tint: Theme.accent, size: 28)
                            Text(L.t("version"))
                        }
                    }
                    if app.updater.enabled {
                        Button {
                            if app.updater.state.release != nil { app.updater.openPage() } else { app.updater.check() }
                        } label: {
                            HStack(spacing: 12) {
                                SettingsIconBadge(systemName: "arrow.down.circle", tint: updateFailed ? Theme.bad : Theme.accent, size: 28)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(updateTitle).foregroundStyle(Theme.text)
                                    Text(updateStatus).font(.caption).foregroundStyle(updateFailed ? Theme.bad : Theme.sub)
                                }
                            }
                        }
                        .disabled(app.updater.state == .checking)
                        Picker(selection: $app.settings.updateChannel) {
                            ForEach(UpdateChannel.allCases) { c in Text(L.t("update_channel_\(c.rawValue)")).tag(c.rawValue) }
                        } label: {
                            HStack(spacing: 12) {
                                SettingsIconBadge(systemName: "sparkles", tint: Theme.accent, size: 28)
                                Text(L.t("update_channel"))
                            }
                        }
                        Toggle(isOn: $app.settings.checkUpdates) { labeled("update_auto", "update_auto_desc", icon: "clock.arrow.circlepath") }
                    }
                } header: {
                    Text(L.t("settings_about"))
                } footer: {
                    if app.updater.enabled {
                        Text(L.t("update_channel_\(app.settings.updateChannel)_desc") + " " + L.t("update_ios_note"))
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Theme.surface.ignoresSafeArea())
            .navigationTitle(L.t("tab_settings"))
        }
        .onAppear(perform: load)
        .onChange(of: app.settings.updateChannel) { _, _ in app.updater.channelChanged() }
        .onChange(of: app.settings.checkUpdates) { _, on in if on { app.updater.autoCheck() } }
        .confirmationDialog(L.t("share_new_code_title"), isPresented: $confirmNewCode, titleVisibility: .visible) {
            Button(L.t("share_new_code"), role: .destructive) {
                app.newHostCode()
                hostCode = SavedHostCode.load()
                paired = PairingFile.pairedCount
            }
        } message: { Text(L.t("share_new_code_text")) }
        .confirmationDialog(L.t("share_forget_paired_title"), isPresented: $confirmForget, titleVisibility: .visible) {
            Button(L.t("forget"), role: .destructive) {
                app.forgetPaired()
                paired = 0
            }
        } message: { Text(L.t("share_forget_paired_text")) }
        .confirmationDialog(L.t("account_sign_out_title"), isPresented: $confirmSignOut, titleVisibility: .visible) {
            Button(L.t("account_sign_out"), role: .destructive) {
                Task { await app.account.logout() }
            }
        } message: { Text(L.t("account_sign_out_text")) }
        .confirmationDialog(L.t("account_unbind_confirm_title"), isPresented: $confirmUnbind, titleVisibility: .visible) {
            Button(L.t("account_unbind_this"), role: .destructive) {
                if let id = app.account.hostBinding?.deviceId {
                    Task {
                        do {
                            try await app.account.unbindOwnedDevice(id)
                            app.show(L.t("account_unbind_done"))
                        } catch {
                            app.show(error.localizedDescription)
                        }
                    }
                }
            }
        } message: { Text(L.t("account_unbind_confirm_text")) }
        .confirmationDialog(L.t("clear_devices"), isPresented: $confirmClear, titleVisibility: .visible) {
            Button(L.t("delete"), role: .destructive) {
                app.closeSession()
                app.closeTerminal()
                app.devices.clear()
            }
        } message: { Text(L.t("clear_devices_confirm")) }
        .sheet(isPresented: $showTips) { GestureTips(mode: .trackpad, os: .windows).presentationDetents([.large]) }
    }

    @ViewBuilder
    private var accountSection: some View {
        let acct = app.account
        Section {
            if acct.serverInfo?.needsSetup == true {
                Button {
                    app.authModal = .login
                } label: {
                    HStack(spacing: 12) {
                        SettingsIconBadge(systemName: "exclamationmark.shield", tint: Theme.warn, size: 28)
                        Text(L.t("account_setup_needed")).font(.caption.weight(.medium)).foregroundStyle(Theme.warn)
                    }
                }
            }
            if let sess = acct.session {
                let role = L.t(sess.user.role == "admin" ? "account_role_admin" : "account_role_user")
                HStack(spacing: 12) {
                    ZStack {
                        Circle().fill(Theme.accentSoft)
                        Circle().stroke(Theme.accent.opacity(0.25))
                        Text(String(sess.user.label.prefix(1)).uppercased())
                            .font(.headline.weight(.bold))
                            .foregroundStyle(Theme.accent)
                    }
                    .frame(width: 42, height: 42)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(sess.user.label).font(.headline.weight(.semibold)).foregroundStyle(Theme.text).lineLimit(1)
                        HStack(spacing: 6) {
                            Text("@\(sess.user.username)")
                                .font(.caption)
                                .foregroundStyle(Theme.sub)
                                .lineLimit(1)
                            Text(role)
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(Theme.accent)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(Theme.accentSoft, in: Capsule())
                        }
                    }
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 2)
                Button {
                    Task {
                        do {
                            _ = try await acct.refreshDevices()
                            app.show(L.t("account_synced"))
                        } catch {
                            app.show(error.localizedDescription)
                        }
                    }
                } label: {
                    HStack(spacing: 12) {
                        SettingsIconBadge(systemName: "arrow.clockwise", tint: Theme.accent, size: 28)
                        Text(L.t("account_sync_now")).foregroundStyle(Theme.text)
                        Spacer()
                        if acct.loading { ProgressView().controlSize(.small) }
                    }
                }
                .disabled(acct.loading)
                if acct.hostBinding != nil {
                    Button { confirmUnbind = true } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "link.badge.minus", tint: Theme.good, size: 28)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(L.t("account_unbind_this")).foregroundStyle(Theme.text)
                                Text(L.t("share_bound_desc", sess.user.label)).font(.caption).foregroundStyle(Theme.sub)
                            }
                        }
                    }
                    .disabled(acct.loading)
                } else {
                    Button {
                        Task {
                            do {
                                let code = app.hostLive?.code ?? hostCode?.code
                                _ = try await acct.bindThisDevice(currentCode: code)
                                app.show(L.t("account_bind_done"))
                            } catch {
                                app.show(error.localizedDescription)
                            }
                        }
                    } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "link.badge.plus", tint: Theme.accent, size: 28)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(L.t("account_bind_this")).foregroundStyle(Theme.accent)
                                Text(L.t("share_unbound_desc", sess.user.label)).font(.caption).foregroundStyle(Theme.sub)
                            }
                        }
                    }
                    .disabled(acct.loading)
                }
                if let webUrl = acct.apiUrl ?? acct.serverInfo?.publicApiUrl, let url = URL(string: webUrl) {
                    Button { UIApplication.shared.open(url) } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "safari", tint: Theme.accent, size: 28)
                            Text(L.t("account_open_dashboard")).foregroundStyle(Theme.text)
                        }
                    }
                }
                Button(role: .destructive) { confirmSignOut = true } label: {
                    HStack(spacing: 12) {
                        SettingsIconBadge(systemName: "rectangle.portrait.and.arrow.right", tint: Theme.bad, size: 28)
                        Text(L.t("account_sign_out"))
                    }
                }
            } else {
                let needsSetup = acct.serverInfo?.needsSetup == true
                HStack(spacing: 12) {
                    ZStack {
                        Circle().fill(Theme.accentSoft)
                        Image(systemName: "person.fill")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(Theme.accent)
                    }
                    .frame(width: 40, height: 40)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(L.t("account_login_title")).font(.subheadline.weight(.semibold)).foregroundStyle(Theme.text)
                        Text(L.t("account_login_sub")).font(.caption).foregroundStyle(Theme.sub)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.vertical, 2)
                if let err = acct.error {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.circle.fill").font(.caption).foregroundStyle(Theme.bad)
                        Text(err).font(.caption).foregroundStyle(Theme.bad)
                    }
                }
                Button {
                    app.authModal = .login
                } label: {
                    HStack(spacing: 12) {
                        SettingsIconBadge(systemName: "person.crop.circle.badge.checkmark", tint: Theme.accent, size: 28)
                        Text(L.t(needsSetup ? "account_setup_submit" : "account_sign_in_now"))
                            .fontWeight(.medium)
                            .foregroundStyle(Theme.accent)
                        Spacer()
                        Image(systemName: "chevron.right").font(.caption).foregroundStyle(Theme.faint)
                    }
                }
                .disabled(acct.loading)
                if !needsSetup {
                    Button {
                        app.authModal = .register
                    } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "person.badge.plus", tint: Theme.accent, size: 28)
                            Text(L.t("account_register_now")).foregroundStyle(Theme.text)
                            Spacer()
                            Image(systemName: "chevron.right").font(.caption).foregroundStyle(Theme.faint)
                        }
                    }
                    .disabled(acct.loading)
                }
                if acct.browserLoginPending {
                    Button(role: .cancel) { acct.cancelBrowserLogin() } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "safari", tint: Theme.sub, size: 28)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 8) {
                                    ProgressView().controlSize(.small)
                                    Text(L.t("account_browser_waiting"))
                                }
                                Text(L.t("account_browser_hint")).font(.caption).foregroundStyle(Theme.sub)
                            }
                        }
                    }
                } else {
                    Button {
                        Task {
                            do {
                                let start = try await acct.startBrowserLogin()
                                if let url = URL(string: start.loginUrl) { _ = await UIApplication.shared.open(url) }
                            } catch {
                                app.show(error.localizedDescription)
                            }
                        }
                    } label: {
                        HStack(spacing: 12) {
                            SettingsIconBadge(systemName: "safari", tint: Theme.accent, size: 28)
                            Text(L.t("account_sign_in_browser")).foregroundStyle(Theme.text)
                        }
                    }
                    .disabled(acct.loading)
                }
                if acct.serverInfo?.oauth.google == true {
                    oauthButton("google", label: L.t("account_oauth_google"))
                }
                if acct.serverInfo?.oauth.github == true {
                    oauthButton("github", label: L.t("account_oauth_github"))
                }
                if acct.serverInfo?.oauth.wechat == true {
                    oauthButton("wechat", label: L.t("account_oauth_wechat"))
                }
            }
        } header: {
            Text(L.t("settings_account"))
        } footer: {
            if !acct.signedIn {
                Text(registrationText)
            }
        }
    }

    private func oauthIcon(_ provider: String) -> String {
        switch provider {
        case "github": return "chevron.left.forwardslash.chevron.right"
        case "wechat": return "message.fill"
        default: return "globe"
        }
    }

    private func oauthButton(_ provider: String, label: String) -> some View {
        Button {
            Task {
                do {
                    let start = try await app.account.startBrowserLogin()
                    if let url = URL(string: app.account.oauthUrl(provider, start: start)) {
                        _ = await UIApplication.shared.open(url)
                    }
                } catch {
                    app.show(error.localizedDescription)
                }
            }
        } label: {
            HStack(spacing: 12) {
                SettingsIconBadge(systemName: oauthIcon(provider), tint: Theme.accent, size: 28)
                Text(label).foregroundStyle(Theme.text)
            }
        }
        .disabled(app.account.loading)
    }

    private var serverTint: Color {
        switch app.controller.server {
        case .connected: return Theme.good
        case .connecting: return Theme.warn
        case .disconnected: return Theme.bad
        }
    }

    private var registrationText: String {
        switch AccountManager.normalizedRegistrationMode(app.account.serverInfo?.registrationMode) {
        case "invite": return L.t("account_registration_invite")
        case "admin_only": return L.t("account_registration_closed")
        default: return L.t("account_registration_open")
        }
    }

    private var currentCode: String {
        if let c = app.hostLive?.code, app.sharing { return L.t("settings_current_code", Code.format(String(c))) }
        if let c = hostCode { return L.t("settings_current_code", Code.format(String(c.code))) }
        return L.t("settings_no_code")
    }

    private var updateTitle: String {
        if let r = app.updater.state.release { return L.t("update_download", r.version) }
        return L.t("update_check")
    }

    private var updateStatus: String {
        switch app.updater.state {
        case .idle: return L.t("update_idle")
        case .checking: return L.t("update_checking")
        case .upToDate: return L.t("update_up_to_date", AppModel.version)
        case .available(let r): return L.t(r.prerelease ? "update_available_pre" : "update_available", r.version)
        case .failed(let detail): return L.t("update_failed", detail)
        }
    }

    private var updateFailed: Bool {
        if case .failed = app.updater.state { return true }
        return false
    }

    private func labeled(_ t: String, _ d: String, icon: String) -> some View {
        HStack(spacing: 12) {
            SettingsIconBadge(systemName: icon, tint: Theme.accent, size: 28)
            VStack(alignment: .leading, spacing: 2) {
                Text(L.t(t))
                Text(L.t(d)).font(.caption).foregroundStyle(Theme.sub)
            }
        }
    }

    private func load() {
        name = app.settings.deviceName
        hostCode = SavedHostCode.load()
        paired = PairingFile.pairedCount
    }

    private func save() {
        var s = app.settings
        s.deviceName = name.trimmingCharacters(in: .whitespaces)
        app.settings = s
        app.closeSession()
        app.closeTerminal()
        app.controller.restart()
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
    }
}
