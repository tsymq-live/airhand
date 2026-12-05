import SwiftUI
import UIKit

/// 设置：账号、服务器、本机、远程控制的默认值、数据、关于
struct SettingsView: View {
    @Bindable var app: AppModel
    @State private var server = ""
    @State private var fingerprint = ""
    @State private var name = ""
    @State private var confirmNewCode = false
    @State private var confirmForget = false
    @State private var confirmClear = false
    @State private var confirmSignOut = false
    @State private var confirmUnbind = false
    @State private var showLogin = false
    @State private var loginUser = ""
    @State private var loginPass = ""
    @State private var loginError: String?
    @State private var showTips = false
    @State private var hostCode = SavedHostCode.load()
    @State private var paired = PairingFile.pairedCount

    private var serverError: String? {
        let s = server.trimmingCharacters(in: .whitespaces)
        if s.isEmpty { return nil }
        guard let i = s.lastIndex(of: ":"), let port = Int(s[s.index(after: i)...]), port > 0, port < 65536, i != s.startIndex else {
            return L.t("server_address_invalid")
        }
        return nil
    }

    private var fpError: String? {
        let f = fingerprint.trimmingCharacters(in: .whitespaces)
        return f.isEmpty ? nil : (Native.checkFingerprint(f) == nil ? nil : L.t("fingerprint_invalid"))
    }

    private var dirty: Bool {
        server.trimmingCharacters(in: .whitespaces) != app.settings.server || fingerprint.trimmingCharacters(in: .whitespaces) != app.settings.fingerprint
            || name.trimmingCharacters(in: .whitespaces) != app.settings.deviceName
    }

    var body: some View {
        NavigationStack {
            Form {
                accountSection

                Section {
                    VStack(alignment: .leading, spacing: 4) {
                        TextField(L.t("server_address"), text: $server, prompt: Text("relay.example.com:4433"))
                            .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                        if let e = serverError { Text(e).font(.caption).foregroundStyle(Theme.bad) }
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        TextField(L.t("server_fingerprint"), text: $fingerprint, prompt: Text(L.t("server_fingerprint")), axis: .vertical)
                            .textInputAutocapitalization(.never).autocorrectionDisabled().font(.callout.monospaced())
                        if let e = fpError {
                            Text(e).font(.caption).foregroundStyle(Theme.bad)
                        } else if fingerprint.isEmpty {
                            Text(app.settings.trustFp.map { L.t("fingerprint_learned", String($0.prefix(12))) } ?? L.t("fingerprint_none"))
                                .font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                } header: {
                    Text(L.t("settings_server"))
                } footer: {
                    Text(L.t("fingerprint_hint"))
                }

                Section(L.t("settings_this_device")) {
                    VStack(alignment: .leading, spacing: 4) {
                        TextField(L.t("device_name"), text: $name, prompt: Text(AppModel.deviceName(AppSettings())))
                        Text(L.t("device_name_hint")).font(.caption).foregroundStyle(Theme.sub)
                    }
                    Button { confirmNewCode = true } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("share_new_code")).foregroundStyle(Theme.text)
                            Text(currentCode).font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                    Button { if paired > 0 { confirmForget = true } } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("settings_paired")).foregroundStyle(Theme.text)
                            Text(paired > 0 ? L.t("settings_paired_count", paired) : L.t("settings_paired_none"))
                                .font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                }

                if dirty {
                    Section {
                        Button(L.t("save")) { save() }
                            .disabled(serverError != nil || fpError != nil)
                            .frame(maxWidth: .infinity)
                            .font(.headline)
                    } footer: {
                        Text(L.t("server_restart_note"))
                    }
                }

                Section(L.t("settings_remote")) {
                    Picker(L.t("default_quality"), selection: $app.settings.preset) {
                        ForEach(Preset.allCases) { p in
                            Text(L.t("preset_\(p.rawValue)")).tag(p.rawValue)
                        }
                    }
                    Picker(L.t("codec"), selection: $app.settings.codec) {
                        Text(L.t("codec_auto")).tag("")
                        ForEach(VideoDecoder.decodable) { c in Text(c.label).tag(c.wire) }
                    }
                    Picker(L.t("touch_mode"), selection: $app.settings.touchMode) {
                        Text(L.t("mode_auto")).tag("auto")
                        Text(L.t("mode_trackpad")).tag("trackpad")
                        Text(L.t("mode_touch")).tag("touch")
                    }
                    Toggle(isOn: $app.settings.audio) { labeled("play_audio", "play_audio_desc") }
                    Toggle(isOn: $app.settings.avSync) { labeled("av_sync", "av_sync_desc") }
                    Toggle(isOn: $app.settings.navKeys) { labeled("nav_keys", "nav_keys_desc") }
                    Toggle(isOn: $app.settings.localCursor) { labeled("local_cursor", "local_cursor_desc") }
                    Button(L.t("show_tips")) { showTips = true }
                }

                Section {
                    Button(role: .destructive) { confirmClear = true } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("clear_devices"))
                            Text(L.t("clear_devices_desc", app.devices.list.count)).font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                    .disabled(app.devices.list.isEmpty)
                } header: {
                    Text(L.t("settings_data"))
                } footer: {
                    Text(L.t("data_note"))
                }

                Section {
                    LabeledContent(L.t("version"), value: L.t("version_value", AppModel.version, Native.protocolVersion))
                    if app.updater.enabled {
                        // 找到了新版本：打开发布页面（iOS 上只能从那里下载、重新签名后安装）；否则马上检查
                        Button {
                            if app.updater.state.release != nil { app.updater.openPage() } else { app.updater.check() }
                        } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(updateTitle).foregroundStyle(Theme.text)
                                Text(updateStatus).font(.caption).foregroundStyle(updateFailed ? Theme.bad : Theme.sub)
                            }
                        }
                        .disabled(app.updater.state == .checking)
                        Picker(L.t("update_channel"), selection: $app.settings.updateChannel) {
                            ForEach(UpdateChannel.allCases) { c in Text(L.t("update_channel_\(c.rawValue)")).tag(c.rawValue) }
                        }
                        Toggle(isOn: $app.settings.checkUpdates) { labeled("update_auto", "update_auto_desc") }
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
            .background(Theme.bg.ignoresSafeArea())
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
        .sheet(isPresented: $showLogin) { loginSheet }
    }

    @ViewBuilder
    private var accountSection: some View {
        let acct = app.account
        Section {
            if acct.serverInfo?.needsSetup == true {
                Button {
                    Task {
                        var resolved = acct.apiUrl ?? acct.serverInfo?.publicApiUrl
                        if resolved == nil {
                            resolved = await acct.resolveApiUrl()
                        }
                        if let u = resolved, let url = URL(string: u) {
                            _ = await UIApplication.shared.open(url)
                        }
                    }
                } label: {
                    Text(L.t("account_setup_needed")).font(.caption).foregroundStyle(Theme.warn)
                }
            }
            if let sess = acct.session {
                let role = L.t(sess.user.role == "admin" ? "account_role_admin" : "account_role_user")
                VStack(alignment: .leading, spacing: 2) {
                    Text(sess.user.label).font(.headline).foregroundStyle(Theme.text)
                    Text("@\(sess.user.username) · \(role)").font(.caption).foregroundStyle(Theme.sub)
                }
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
                    HStack {
                        Text(L.t("account_sync_now")).foregroundStyle(Theme.text)
                        Spacer()
                        if acct.loading { ProgressView().controlSize(.small) }
                    }
                }
                .disabled(acct.loading)
                if acct.hostBinding != nil {
                    Button { confirmUnbind = true } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("account_unbind_this")).foregroundStyle(Theme.text)
                            Text(L.t("share_bound_desc", sess.user.label)).font(.caption).foregroundStyle(Theme.sub)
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
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("account_bind_this")).foregroundStyle(Theme.c3)
                            Text(L.t("share_unbound_desc", sess.user.label)).font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                    .disabled(acct.loading)
                }
                if let webUrl = acct.apiUrl ?? acct.serverInfo?.publicApiUrl, let url = URL(string: webUrl) {
                    Button { UIApplication.shared.open(url) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L.t("account_open_dashboard")).foregroundStyle(Theme.text)
                            Text(webUrl).font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                }
                Button(L.t("account_sign_out"), role: .destructive) { confirmSignOut = true }
            } else {
                if let err = acct.error {
                    Text(err).font(.caption).foregroundStyle(Theme.bad)
                }
                Button(L.t("account_sign_in_password")) {
                    loginError = nil
                    showLogin = true
                }
                .disabled(acct.loading)
                if acct.browserLoginPending {
                    Button(role: .cancel) { acct.cancelBrowserLogin() } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 8) {
                                ProgressView().controlSize(.small)
                                Text(L.t("account_browser_waiting"))
                            }
                            Text(L.t("account_browser_hint")).font(.caption).foregroundStyle(Theme.sub)
                        }
                    }
                } else {
                    Button(L.t("account_sign_in_browser")) {
                        Task {
                            do {
                                let start = try await acct.startBrowserLogin()
                                if let url = URL(string: start.loginUrl) { _ = await UIApplication.shared.open(url) }
                            } catch {
                                app.show(error.localizedDescription)
                            }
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

    private func oauthButton(_ provider: String, label: String) -> some View {
        Button(label) {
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
        }
        .disabled(app.account.loading)
    }

    private var registrationText: String {
        switch app.account.serverInfo?.registrationMode {
        case "invite_only": return L.t("account_registration_invite")
        case "closed": return L.t("account_registration_closed")
        default: return L.t("account_registration_open")
        }
    }

    private var loginSheet: some View {
        NavigationStack {
            Form {
                Section {
                    TextField(L.t("account_username"), text: $loginUser)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    SecureField(L.t("account_password"), text: $loginPass)
                }
                if let e = loginError {
                    Section { Text(e).foregroundStyle(Theme.bad).font(.footnote) }
                }
            }
            .navigationTitle(L.t("account_sign_in_password"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L.t("cancel")) { showLogin = false }.disabled(app.account.loading)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(L.t("account_sign_in")) {
                        loginError = nil
                        Task {
                            do {
                                try await app.account.loginPassword(username: loginUser, password: loginPass)
                                loginPass = ""
                                showLogin = false
                            } catch {
                                loginError = error.localizedDescription
                            }
                        }
                    }
                    .disabled(loginUser.trimmingCharacters(in: .whitespaces).isEmpty || loginPass.isEmpty || app.account.loading)
                }
            }
        }
        .presentationDetents([.medium])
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

    private func labeled(_ t: String, _ d: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(L.t(t))
            Text(L.t(d)).font(.caption).foregroundStyle(Theme.sub)
        }
    }

    private func load() {
        server = app.settings.server
        fingerprint = app.settings.fingerprint
        name = app.settings.deviceName
        hostCode = SavedHostCode.load()
        paired = PairingFile.pairedCount
    }

    private func save() {
        var s = app.settings
        let newServer = server.trimmingCharacters(in: .whitespaces)
        let newFp = fingerprint.trimmingCharacters(in: .whitespaces)
        let serverChanged = newServer != s.server
        if serverChanged || newFp != s.fingerprint {
            // 换了服务器或者重新保存了指纹：忘掉第一次连接时记下的证书
            s.trustServer = nil
            s.trustFp = nil
        }
        s.server = newServer
        s.fingerprint = newFp
        s.deviceName = name.trimmingCharacters(in: .whitespaces)
        app.settings = s
        if serverChanged {
            app.account.onServerSwitched(newServer)
        }
        app.closeSession()
        app.closeTerminal()
        app.controller.restart()
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
    }
}
