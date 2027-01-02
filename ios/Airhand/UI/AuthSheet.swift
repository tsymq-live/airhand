import SwiftUI
import UIKit

struct AuthSheet: View {
    @Bindable var app: AppModel
    let initialMode: AppModel.AuthModalMode
    @Environment(\.dismiss) private var dismiss

    private enum FocusField: Hashable {
        case username, displayName, email, emailCode, password, confirmPassword, inviteCode
    }

    @State private var mode: AppModel.AuthModalMode
    @State private var username = ""
    @State private var displayName = ""
    @State private var email = ""
    @State private var emailCode = ""
    @State private var password = ""
    @State private var confirmPassword = ""
    @State private var inviteCode = ""
    @State private var cooldown = 0
    @State private var sendingCode = false
    @State private var codeSent = false
    @State private var challenge: LoginChallenge?
    @State private var resetDone = false
    @State private var showPwd = false
    @State private var showConfirmPwd = false
    @State private var busy = false
    @State private var error: String?
    @FocusState private var focusedField: FocusField?

    init(app: AppModel, initialMode: AppModel.AuthModalMode) {
        self.app = app
        self.initialMode = initialMode
        _mode = State(initialValue: initialMode)
    }

    private var acct: AccountManager { app.account }
    private var isSetup: Bool { acct.serverInfo?.needsSetup == true }
    private var regMode: String { AccountManager.normalizedRegistrationMode(acct.serverInfo?.registrationMode) }
    private var verifyEmailOnRegister: Bool { acct.serverInfo?.email.verifyOnRegister == true }
    private var passwordResetEnabled: Bool { acct.serverInfo?.email.passwordResetEnabled == true }
    private var portalUrl: String? {
        guard var base = acct.apiUrl ?? acct.serverInfo?.publicApiUrl else { return nil }
        while base.hasSuffix("/") { base.removeLast() }
        return "\(base)/manage"
    }
    private var langTag: String { L.zh ? "zh" : "en" }

    var body: some View {
        NavigationStack {
            ZStack(alignment: .top) {
                Theme.surface.ignoresSafeArea()
                LinearGradient(
                    colors: [Theme.accentSoft.opacity(0.55), Color.clear],
                    startPoint: .top,
                    endPoint: .bottom
                )
                .frame(height: 220)
                .ignoresSafeArea()

                ScrollView {
                    VStack(spacing: 16) {
                        header
                        if !isSetup && !acct.browserLoginPending && mode != .forgot && challenge == nil {
                            modeTabs
                        }
                        if let error {
                            errorBanner(error)
                                .transition(.opacity.combined(with: .move(edge: .top)))
                        }
                        if acct.browserLoginPending {
                            browserPendingCard
                        } else if isSetup {
                            Card(padding: 18) { setupForm }
                        } else if challenge != nil {
                            Card(padding: 18) { loginChallengeForm }
                        } else if mode == .forgot && !passwordResetEnabled {
                            forgotDisabledCard
                        } else if mode == .forgot && resetDone {
                            forgotDoneCard
                        } else if mode == .forgot {
                            Card(padding: 18) { forgotForm }
                        } else if mode == .register && regMode == "admin_only" {
                            registerDisabledCard
                        } else if mode == .register {
                            Card(padding: 18) { registerForm }
                        } else {
                            Card(padding: 18) { loginForm }
                        }
                        if !isSetup && !acct.browserLoginPending && challenge == nil {
                            footerBar
                        }
                    }
                    .padding(.horizontal, 20)
                    .padding(.top, 6)
                    .padding(.bottom, 28)
                    .frame(maxWidth: 460)
                    .frame(maxWidth: .infinity)
                    .animation(.easeInOut(duration: 0.2), value: error)
                }
                .scrollDismissesKeyboard(.interactively)
            }
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    if !isSetup && !acct.browserLoginPending && (challenge != nil || mode == .forgot) {
                        Button {
                            focusedField = nil
                            error = nil
                            password = ""
                            resetEmailState()
                            if mode == .forgot { switchMode(.login) }
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "chevron.left")
                                    .font(.footnote.weight(.semibold))
                                Text(L.t("account_back_to_login"))
                                    .font(.subheadline.weight(.medium))
                            }
                        }
                        .disabled(busy)
                    }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        if !busy { dismiss() }
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(Theme.sub)
                            .frame(width: 30, height: 30)
                            .background(Theme.cardHi, in: Circle())
                            .overlay(Circle().stroke(Theme.stroke))
                            .frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .disabled(busy)
                    .accessibilityLabel(L.t("close"))
                }
            }
        }
        .interactiveDismissDisabled(busy)
        .preferredColorScheme(.light)
        .tint(Theme.accent)
        .task {
            _ = try? await acct.refreshServerInfo()
        }
        .task(id: cooldown) {
            guard cooldown > 0 else { return }
            try? await Task.sleep(nanoseconds: 1_000_000_000)
            guard !Task.isCancelled, cooldown > 0 else { return }
            cooldown -= 1
        }
        .onChange(of: acct.signedIn) { _, signedIn in
            if signedIn { dismiss() }
        }
    }

    private var header: some View {
        VStack(spacing: 8) {
            ZStack {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .fill(Theme.card)
                    .shadow(color: .black.opacity(0.05), radius: 8, y: 2)
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .stroke(Theme.stroke)
                Image("Logo")
                    .resizable()
                    .scaledToFit()
                    .frame(width: 36, height: 36)
            }
            .frame(width: 56, height: 56)

            if isSetup {
                Text(L.t("account_setup_badge"))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(Theme.accent)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(Theme.accentSoft, in: Capsule())
            }

            Text(titleText)
                .font(.title3.weight(.semibold))
                .foregroundStyle(Theme.text)
                .multilineTextAlignment(.center)

            Text(subtitleText)
                .font(.footnote)
                .foregroundStyle(Theme.sub)
                .multilineTextAlignment(.center)
                .lineSpacing(2)
                .padding(.horizontal, 8)
        }
    }

    private var titleText: String {
        if isSetup { return L.t("account_setup_title") }
        if challenge != nil { return L.t("account_verify_login_title") }
        if mode == .forgot { return L.t("account_forgot_title") }
        return mode == .register ? L.t("account_register_title") : L.t("account_login_title")
    }

    private var subtitleText: String {
        if isSetup { return L.t("account_setup_sub") }
        if let ch = challenge {
            if ch.needsEmailBinding {
                return L.t("account_verify_login_bind_sub")
            }
            return L.t("account_verify_login_sent_sub", ch.maskedEmail)
        }
        if mode == .forgot { return L.t("account_forgot_sub") }
        return mode == .register ? L.t("account_register_sub") : L.t("account_login_sub")
    }

    private var modeTabs: some View {
        HStack(spacing: 4) {
            tabPill(L.t("account_tab_login"), active: mode == .login) { switchMode(.login) }
            tabPill(L.t("account_tab_register"), active: mode == .register) { switchMode(.register) }
        }
        .padding(4)
        .background(Theme.cardHi, in: Capsule())
        .overlay(Capsule().stroke(Theme.stroke))
        .animation(.spring(duration: 0.25), value: mode)
    }

    private func tabPill(_ label: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(label)
                .font(.subheadline.weight(active ? .semibold : .medium))
                .foregroundStyle(active ? Theme.accent : Theme.sub)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 8)
                .frame(minHeight: 44)
                .accessibilityAddTraits(active ? .isSelected : [])
                .background {
                    if active {
                        Capsule()
                            .fill(Theme.card)
                            .shadow(color: .black.opacity(0.06), radius: 3, y: 1)
                            .overlay(Capsule().stroke(Theme.stroke, lineWidth: 0.5))
                    }
                }
        }
        .buttonStyle(.plain)
    }

    private func resetEmailState() {
        emailCode = ""
        cooldown = 0
        codeSent = false
        challenge = nil
        resetDone = false
    }

    private func switchMode(_ next: AppModel.AuthModalMode) {
        focusedField = nil
        error = nil
        confirmPassword = ""
        showPwd = false
        showConfirmPwd = false
        resetEmailState()
        mode = next
    }

    private func clearErrorBinding(_ binding: Binding<String>) -> Binding<String> {
        Binding(
            get: { binding.wrappedValue },
            set: { next in
                binding.wrappedValue = next
                if error != nil { error = nil }
            }
        )
    }

    private func errorBanner(_ message: String) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.footnote)
                .padding(.top, 2)
            Text(message)
                .font(.footnote)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .foregroundStyle(Theme.bad)
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Theme.badSoft, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(Theme.bad.opacity(0.25)))
    }

    private func infoBanner(_ message: String) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "info.circle.fill")
                .font(.footnote)
                .padding(.top, 2)
            Text(message)
                .font(.footnote)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .foregroundStyle(Theme.accent)
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Theme.accentSoft, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    private var loginForm: some View {
        VStack(spacing: 12) {
            inputField(
                label: L.t("account_username_or_email"),
                placeholder: L.t("account_username_or_email"),
                icon: "person",
                text: $username,
                focus: .username,
                contentType: .username,
                submitLabel: .next,
                onSubmit: { focusedField = .password }
            )
            passwordField(
                label: L.t("account_password"),
                placeholder: L.t("account_password"),
                text: $password,
                visible: $showPwd,
                focus: .password,
                contentType: .password,
                submitLabel: .go,
                onSubmit: submitLogin
            )
            if passwordResetEnabled {
                HStack {
                    Spacer()
                    Button(L.t("account_forgot_password")) {
                        switchMode(.forgot)
                    }
                    .font(.footnote.weight(.medium))
                    .disabled(busy)
                }
            }
            Button {
                focusedField = nil
                submitLogin()
            } label: {
                HStack(spacing: 8) {
                    if busy { ProgressView().tint(.white) }
                    Text(L.t("account_sign_in"))
                }
            }
            .buttonStyle(PrimaryButtonStyle(enabled: !busy && !username.trimmingCharacters(in: .whitespaces).isEmpty && !password.isEmpty))
            .disabled(busy || username.trimmingCharacters(in: .whitespaces).isEmpty || password.isEmpty)
            .padding(.top, 2)

            HStack(spacing: 10) {
                Rectangle().fill(Theme.stroke).frame(height: 1)
                Text(L.t("account_or")).font(.caption).foregroundStyle(Theme.faint)
                Rectangle().fill(Theme.stroke).frame(height: 1)
            }
            .padding(.vertical, 2)

            oauthButtons
        }
    }

    @ViewBuilder
    private var loginChallengeForm: some View {
        if let ch = challenge {
            let needAddress = ch.needsEmailBinding
            let canSend = !busy
                && !sendingCode
                && cooldown == 0
                && (!needAddress || AccountManager.isValidEmail(email))
            let canVerify = !busy
                && !emailCode.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && (!needAddress || AccountManager.isValidEmail(email))
            VStack(spacing: 12) {
                if needAddress {
                    inputField(
                        label: L.t("account_email"),
                        placeholder: L.t("account_email_hint"),
                        icon: "envelope",
                        text: $email,
                        focus: .email,
                        contentType: .emailAddress,
                        keyboard: .emailAddress,
                        submitLabel: .next,
                        onSubmit: { focusedField = .emailCode }
                    )
                }
                emailCodeField(purpose: "login", canSend: canSend, submitLabel: .go, onSubmit: submitChallenge)
                Button {
                    focusedField = nil
                    submitChallenge()
                } label: {
                    HStack(spacing: 8) {
                        if busy { ProgressView().tint(.white) }
                        Text(L.t("account_verify_login_submit"))
                    }
                }
                .buttonStyle(PrimaryButtonStyle(enabled: canVerify))
                .disabled(!canVerify)
                .padding(.top, 2)

                Button(L.t("account_back_to_login")) {
                    focusedField = nil
                    error = nil
                    password = ""
                    resetEmailState()
                }
                .font(.footnote.weight(.medium))
                .disabled(busy)
            }
        }
    }

    private var forgotDisabledCard: some View {
        Card(padding: 18) {
            VStack(spacing: 10) {
                ZStack {
                    Circle().fill(Theme.warnSoft).frame(width: 44, height: 44)
                    Image(systemName: "info.circle").font(.title3).foregroundStyle(Theme.warn)
                }
                Text(L.t("account_forgot_disabled"))
                    .font(.footnote)
                    .foregroundStyle(Theme.sub)
                    .multilineTextAlignment(.center)
                Button(L.t("account_back_to_login")) { switchMode(.login) }
                    .buttonStyle(SecondaryButtonStyle(tint: Theme.accent))
                    .padding(.top, 4)
            }
            .frame(maxWidth: .infinity)
        }
    }

    private var forgotDoneCard: some View {
        Card(padding: 18) {
            VStack(spacing: 12) {
                ZStack {
                    Circle().fill(Theme.accentSoft).frame(width: 44, height: 44)
                    Image(systemName: "checkmark.circle.fill").font(.title3).foregroundStyle(Theme.accent)
                }
                Text(L.t("account_forgot_success"))
                    .font(.footnote)
                    .foregroundStyle(Theme.text)
                    .multilineTextAlignment(.center)
                Button(L.t("account_back_to_login")) { switchMode(.login) }
                    .buttonStyle(PrimaryButtonStyle(enabled: true))
                    .padding(.top, 2)
            }
            .frame(maxWidth: .infinity)
        }
    }

    private var forgotForm: some View {
        let canSend = !busy
            && !sendingCode
            && cooldown == 0
            && AccountManager.isValidEmail(email)
        let canSubmit = !busy
            && AccountManager.isValidEmail(email)
            && !emailCode.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !password.isEmpty
            && !confirmPassword.isEmpty
        return VStack(spacing: 11) {
            inputField(
                label: L.t("account_email"),
                placeholder: L.t("account_email_hint"),
                icon: "envelope",
                text: $email,
                focus: .email,
                contentType: .emailAddress,
                keyboard: .emailAddress,
                submitLabel: .next,
                onSubmit: { focusedField = .emailCode }
            )
            emailCodeField(
                purpose: "reset_password",
                canSend: canSend,
                submitLabel: .next,
                onSubmit: { focusedField = .password }
            )
            if codeSent {
                infoBanner(L.t("account_forgot_sent_banner"))
            }
            passwordField(
                label: L.t("account_new_password"),
                placeholder: L.t("account_password_hint"),
                text: $password,
                visible: $showPwd,
                focus: .password,
                contentType: .newPassword,
                submitLabel: .next,
                onSubmit: { focusedField = .confirmPassword }
            )
            passwordField(
                label: L.t("account_confirm_password"),
                placeholder: L.t("account_confirm_password_hint"),
                text: $confirmPassword,
                visible: $showConfirmPwd,
                focus: .confirmPassword,
                contentType: .newPassword,
                submitLabel: .go,
                onSubmit: submitForgot
            )
            Button {
                focusedField = nil
                submitForgot()
            } label: {
                HStack(spacing: 8) {
                    if busy { ProgressView().tint(.white) }
                    Text(L.t("account_forgot_submit"))
                }
            }
            .buttonStyle(PrimaryButtonStyle(enabled: canSubmit))
            .disabled(!canSubmit)
            .padding(.top, 4)
        }
    }

    private var registerForm: some View {
        let canSend = !busy
            && !sendingCode
            && cooldown == 0
            && AccountManager.isValidEmail(email)
        let canSubmit = !busy
            && !username.trimmingCharacters(in: .whitespaces).isEmpty
            && !password.isEmpty
            && !confirmPassword.isEmpty
            && (regMode != "invite" || !inviteCode.trimmingCharacters(in: .whitespaces).isEmpty)
            && (!verifyEmailOnRegister || (
                AccountManager.isValidEmail(email)
                    && !emailCode.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ))
        return VStack(spacing: 11) {
            inputField(
                label: L.t("account_username"),
                placeholder: L.t("account_username_hint"),
                icon: "person",
                text: $username,
                focus: .username,
                contentType: .username,
                submitLabel: .next,
                onSubmit: { focusedField = .displayName }
            )
            inputField(
                label: L.t("account_display_name"),
                placeholder: L.t("account_display_name_hint"),
                icon: "person.text.rectangle",
                text: $displayName,
                focus: .displayName,
                contentType: .name,
                autocap: .words,
                submitLabel: .next,
                onSubmit: { focusedField = .email }
            )
            inputField(
                label: L.t(verifyEmailOnRegister ? "account_email" : "account_email_optional"),
                placeholder: L.t("account_email_hint"),
                icon: "envelope",
                text: $email,
                focus: .email,
                contentType: .emailAddress,
                keyboard: .emailAddress,
                submitLabel: .next,
                onSubmit: { focusedField = verifyEmailOnRegister ? .emailCode : .password }
            )
            if verifyEmailOnRegister {
                emailCodeField(
                    purpose: "register",
                    canSend: canSend,
                    submitLabel: .next,
                    onSubmit: { focusedField = .password }
                )
            }
            passwordField(
                label: L.t("account_password"),
                placeholder: L.t("account_password_hint"),
                text: $password,
                visible: $showPwd,
                focus: .password,
                contentType: .newPassword,
                submitLabel: .next,
                onSubmit: { focusedField = .confirmPassword }
            )
            passwordField(
                label: L.t("account_confirm_password"),
                placeholder: L.t("account_confirm_password_hint"),
                text: $confirmPassword,
                visible: $showConfirmPwd,
                focus: .confirmPassword,
                contentType: .newPassword,
                submitLabel: regMode == "invite" ? .next : .go,
                onSubmit: {
                    if regMode == "invite" {
                        focusedField = .inviteCode
                    } else {
                        submitRegister()
                    }
                }
            )
            if regMode == "invite" {
                inputField(
                    label: L.t("account_invite_code"),
                    placeholder: L.t("account_invite_code_hint"),
                    icon: "key",
                    text: $inviteCode,
                    focus: .inviteCode,
                    contentType: nil,
                    submitLabel: .go,
                    onSubmit: submitRegister
                )
            }
            Button {
                focusedField = nil
                submitRegister()
            } label: {
                HStack(spacing: 8) {
                    if busy { ProgressView().tint(.white) }
                    Text(L.t("account_register_submit"))
                }
            }
            .buttonStyle(PrimaryButtonStyle(enabled: canSubmit))
            .disabled(!canSubmit)
            .padding(.top, 4)
        }
    }

    private var setupForm: some View {
        VStack(spacing: 11) {
            inputField(
                label: L.t("account_username"),
                placeholder: L.t("account_username_hint"),
                icon: "person",
                text: $username,
                focus: .username,
                contentType: .username,
                submitLabel: .next,
                onSubmit: { focusedField = .displayName }
            )
            inputField(
                label: L.t("account_display_name"),
                placeholder: L.t("account_display_name_hint"),
                icon: "person.text.rectangle",
                text: $displayName,
                focus: .displayName,
                contentType: .name,
                autocap: .words,
                submitLabel: .next,
                onSubmit: { focusedField = .password }
            )
            passwordField(
                label: L.t("account_password"),
                placeholder: L.t("account_password_hint"),
                text: $password,
                visible: $showPwd,
                focus: .password,
                contentType: .newPassword,
                submitLabel: .next,
                onSubmit: { focusedField = .confirmPassword }
            )
            passwordField(
                label: L.t("account_confirm_password"),
                placeholder: L.t("account_confirm_password_hint"),
                text: $confirmPassword,
                visible: $showConfirmPwd,
                focus: .confirmPassword,
                contentType: .newPassword,
                submitLabel: .go,
                onSubmit: submitSetup
            )
            let canSubmit = !busy
                && !username.trimmingCharacters(in: .whitespaces).isEmpty
                && !password.isEmpty
                && !confirmPassword.isEmpty
            Button {
                focusedField = nil
                submitSetup()
            } label: {
                HStack(spacing: 8) {
                    if busy { ProgressView().tint(.white) }
                    Text(L.t("account_setup_submit"))
                }
            }
            .buttonStyle(PrimaryButtonStyle(enabled: canSubmit))
            .disabled(!canSubmit)
            .padding(.top, 4)
        }
    }

    private var registerDisabledCard: some View {
        Card(padding: 18) {
            VStack(spacing: 10) {
                ZStack {
                    Circle().fill(Theme.warnSoft).frame(width: 44, height: 44)
                    Image(systemName: "info.circle").font(.title3).foregroundStyle(Theme.warn)
                }
                Text(L.t("account_register_disabled_title"))
                    .font(.headline.weight(.medium))
                    .foregroundStyle(Theme.text)
                    .multilineTextAlignment(.center)
                Text(L.t("account_register_disabled_desc"))
                    .font(.footnote)
                    .foregroundStyle(Theme.sub)
                    .multilineTextAlignment(.center)
                Button(L.t("account_back_to_login")) { switchMode(.login) }
                    .buttonStyle(SecondaryButtonStyle(tint: Theme.accent))
                    .padding(.top, 4)
                oauthButtons
            }
            .frame(maxWidth: .infinity)
        }
    }

    private var browserPendingCard: some View {
        Card(padding: 20) {
            VStack(spacing: 12) {
                ProgressView().controlSize(.regular)
                Text(L.t("account_browser_waiting"))
                    .font(.headline.weight(.medium))
                    .foregroundStyle(Theme.text)
                Text(L.t("account_browser_hint"))
                    .font(.footnote)
                    .foregroundStyle(Theme.sub)
                    .multilineTextAlignment(.center)
                Button(L.t("cancel")) {
                    acct.cancelBrowserLogin()
                }
                .buttonStyle(SecondaryButtonStyle())
            }
            .frame(maxWidth: .infinity)
        }
    }

    @ViewBuilder
    private var oauthButtons: some View {
        let providers: [(String, String, Bool)] = [
            ("google", "account_oauth_google", acct.serverInfo?.oauth.google == true),
            ("github", "account_oauth_github", acct.serverInfo?.oauth.github == true),
            ("wechat", "account_oauth_wechat", acct.serverInfo?.oauth.wechat == true),
        ]
        VStack(spacing: 8) {
            oauthButtonRow(title: L.t("account_sign_in_browser"), systemImage: "arrow.up.right.square") {
                startBrowserOAuth(provider: nil)
            }
            ForEach(providers.filter(\.2), id: \.0) { provider, key, _ in
                oauthButtonRow(title: L.t(key), systemImage: nil) {
                    startBrowserOAuth(provider: provider)
                }
            }
        }
    }

    private func oauthButtonRow(title: String, systemImage: String?, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if let systemImage {
                    Image(systemName: systemImage).font(.subheadline)
                }
                Text(title).font(.subheadline.weight(.medium))
            }
            .foregroundStyle(Theme.text)
            .frame(maxWidth: .infinity, minHeight: 44)
            .background(Theme.card, in: Capsule())
            .overlay(Capsule().stroke(Theme.stroke))
        }
        .buttonStyle(.plain)
        .disabled(busy)
    }

    private var footerBar: some View {
        VStack(spacing: 10) {
            if mode == .login {
                HStack(spacing: 4) {
                    Text(L.t("account_no_account")).font(.footnote).foregroundStyle(Theme.sub)
                    Button(L.t("account_switch_to_register")) { switchMode(.register) }
                        .font(.footnote.weight(.medium))
                }
            } else if mode == .forgot {
                Button(L.t("account_back_to_login")) { switchMode(.login) }
                    .font(.footnote.weight(.medium))
            } else {
                HStack(spacing: 4) {
                    Text(L.t("account_has_account")).font(.footnote).foregroundStyle(Theme.sub)
                    Button(L.t("account_switch_to_login")) { switchMode(.login) }
                        .font(.footnote.weight(.medium))
                }
            }
            if let portalUrl, let url = URL(string: portalUrl),
               let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" {
                Button {
                    UIApplication.shared.open(url)
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "arrow.up.right.square")
                            .font(.caption)
                        Text(L.t("account_open_portal"))
                            .font(.footnote.weight(.medium))
                    }
                    .foregroundStyle(Theme.accent)
                }
                .disabled(busy)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 4)
    }

    private func authFieldBox<Content: View>(icon: String, focused: Bool, @ViewBuilder content: () -> Content) -> some View {
        HStack(spacing: 10) {
            Image(systemName: icon)
                .font(.subheadline)
                .foregroundStyle(focused ? Theme.accent : Theme.faint)
                .frame(width: 18)
            content()
        }
        .padding(.horizontal, 12)
        .frame(height: 46)
        .background(focused ? Theme.card : Theme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(focused ? Theme.accent : Theme.stroke, lineWidth: focused ? 1.5 : 1)
        )
        .animation(.easeInOut(duration: 0.15), value: focused)
    }

    private func emailCodeField(
        purpose: String,
        canSend: Bool,
        submitLabel: SubmitLabel = .next,
        onSubmit: (() -> Void)? = nil
    ) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(L.t("account_email_code")).font(.caption).foregroundStyle(Theme.sub)
            HStack(spacing: 8) {
                authFieldBox(icon: "key", focused: focusedField == .emailCode) {
                    TextField(L.t("account_email_code_hint"), text: clearErrorBinding($emailCode))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .textContentType(.oneTimeCode)
                        .keyboardType(.numberPad)
                        .focused($focusedField, equals: .emailCode)
                        .submitLabel(submitLabel)
                        .onSubmit { onSubmit?() }
                        .disabled(busy)
                        .font(.subheadline)
                        .foregroundStyle(Theme.text)
                }

                Button {
                    sendCode(purpose: purpose)
                } label: {
                    Group {
                        if sendingCode {
                            ProgressView().controlSize(.small).tint(Theme.accent)
                        } else {
                            Text(
                                cooldown > 0
                                    ? L.t("account_resend_in", cooldown)
                                    : (codeSent ? L.t("account_resend_code") : L.t("account_send_code"))
                            )
                            .font(.footnote.weight(.medium))
                            .lineLimit(1)
                        }
                    }
                    .padding(.horizontal, 12)
                    .frame(minWidth: 84, minHeight: 46, maxHeight: 46)
                    .foregroundStyle(canSend ? Theme.accent : Theme.faint)
                    .background(canSend ? Theme.accentSoft : Theme.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .stroke(canSend ? Theme.accent.opacity(0.25) : Theme.stroke)
                    )
                }
                .buttonStyle(.plain)
                .disabled(!canSend)
            }
        }
    }

    private func inputField(
        label: String,
        placeholder: String,
        icon: String,
        text: Binding<String>,
        focus: FocusField,
        contentType: UITextContentType?,
        autocap: TextInputAutocapitalization = .never,
        keyboard: UIKeyboardType = .default,
        submitLabel: SubmitLabel = .next,
        onSubmit: (() -> Void)? = nil
    ) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(label).font(.caption).foregroundStyle(Theme.sub)
            authFieldBox(icon: icon, focused: focusedField == focus) {
                TextField(placeholder, text: clearErrorBinding(text))
                    .textInputAutocapitalization(autocap)
                    .autocorrectionDisabled()
                    .textContentType(contentType)
                    .keyboardType(keyboard)
                    .focused($focusedField, equals: focus)
                    .submitLabel(submitLabel)
                    .onSubmit { onSubmit?() }
                    .disabled(busy)
                    .font(.subheadline)
                    .foregroundStyle(Theme.text)
            }
        }
    }

    private func passwordField(
        label: String,
        placeholder: String,
        text: Binding<String>,
        visible: Binding<Bool>,
        focus: FocusField,
        contentType: UITextContentType?,
        submitLabel: SubmitLabel = .next,
        onSubmit: (() -> Void)? = nil
    ) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(label).font(.caption).foregroundStyle(Theme.sub)
            authFieldBox(icon: "lock", focused: focusedField == focus) {
                Group {
                    if visible.wrappedValue {
                        TextField(placeholder, text: clearErrorBinding(text))
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                    } else {
                        SecureField(placeholder, text: clearErrorBinding(text))
                    }
                }
                .textContentType(contentType)
                .focused($focusedField, equals: focus)
                .submitLabel(submitLabel)
                .onSubmit { onSubmit?() }
                .disabled(busy)
                .font(.subheadline)
                .foregroundStyle(Theme.text)

                Button {
                    visible.wrappedValue.toggle()
                } label: {
                    Image(systemName: visible.wrappedValue ? "eye.slash" : "eye")
                        .font(.subheadline)
                        .foregroundStyle(Theme.sub)
                        .frame(width: 28, height: 28)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L.t(visible.wrappedValue ? "account_hide_password" : "account_show_password"))
            }
        }
    }

    private func runBusy(onSetupCompleted: (@Sendable () async -> Void)? = nil, _ work: @escaping () async throws -> Void) {
        busy = true
        error = nil
        Task {
            do {
                try await work()
                busy = false
            } catch {
                self.error = mapError(error)
                busy = false
                if let ae = error as? AccountError, ae.code == "setup_completed" {
                    await onSetupCompleted?()
                }
            }
        }
    }

    private func validatePasswordPair() -> Bool {
        guard AccountManager.isValidPassword(password) else {
            error = L.t("account_err_password_length")
            return false
        }
        guard password == confirmPassword else {
            error = L.t("account_err_password_mismatch")
            return false
        }
        return true
    }

    private func submitLogin() {
        let u = username.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !busy, !u.isEmpty, !password.isEmpty else { return }
        runBusy {
            switch try await acct.loginPassword(username: u, password: password, lang: langTag) {
            case .challenge(let ch):
                challenge = ch
                email = ""
                emailCode = ""
                codeSent = !ch.needsEmailBinding
                cooldown = max(0, ch.cooldownSecs)
            case .signedIn:
                password = ""
                resetEmailState()
                dismiss()
            }
        }
    }

    private func sendCode(purpose: String) {
        guard !sendingCode, cooldown == 0 else { return }
        let curChallenge = challenge
        let needsAddress = purpose != "login" || (curChallenge?.needsEmailBinding == true)
        let trimmedEmail = email.trimmingCharacters(in: .whitespacesAndNewlines)
        if needsAddress && !AccountManager.isValidEmail(trimmedEmail) {
            error = L.t("account_err_invalid_email")
            return
        }
        error = nil
        sendingCode = true
        Task {
            do {
                let res = try await acct.sendEmailCode(
                    purpose: purpose,
                    email: needsAddress ? trimmedEmail : nil,
                    challengeToken: purpose == "login" ? curChallenge?.challengeToken : nil,
                    lang: langTag
                )
                codeSent = true
                cooldown = res.cooldownSecs > 0 ? res.cooldownSecs : 60
                sendingCode = false
            } catch {
                self.error = mapError(error)
                sendingCode = false
            }
        }
    }

    private func submitChallenge() {
        guard let cur = challenge, !busy else { return }
        let trimmedCode = emailCode.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCode.isEmpty else { return }
        let trimmedEmail = email.trimmingCharacters(in: .whitespacesAndNewlines)
        if cur.needsEmailBinding && !AccountManager.isValidEmail(trimmedEmail) {
            error = L.t("account_err_invalid_email")
            return
        }
        runBusy {
            try await acct.verifyLoginEmail(
                challengeToken: cur.challengeToken,
                code: trimmedCode,
                email: cur.needsEmailBinding ? trimmedEmail : nil
            )
            password = ""
            resetEmailState()
            dismiss()
        }
    }

    private func submitForgot() {
        guard !busy else { return }
        let trimmedEmail = email.trimmingCharacters(in: .whitespacesAndNewlines)
        guard AccountManager.isValidEmail(trimmedEmail) else {
            error = L.t("account_err_invalid_email")
            return
        }
        let trimmedCode = emailCode.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCode.isEmpty else {
            error = L.t("account_err_email_code_required")
            return
        }
        guard validatePasswordPair() else { return }
        runBusy {
            try await acct.confirmPasswordReset(email: trimmedEmail, code: trimmedCode, newPassword: password)
            password = ""
            confirmPassword = ""
            emailCode = ""
            resetDone = true
        }
    }

    private func submitRegister() {
        guard !busy else { return }
        let u = username.trimmingCharacters(in: .whitespacesAndNewlines)
        guard AccountManager.isValidUsername(u) else {
            error = L.t("account_err_username_rule")
            return
        }
        let trimmedEmail = email.trimmingCharacters(in: .whitespacesAndNewlines)
        if verifyEmailOnRegister {
            guard AccountManager.isValidEmail(trimmedEmail) else {
                error = L.t("account_err_email_required")
                return
            }
            guard !emailCode.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                error = L.t("account_err_email_code_required")
                return
            }
        }
        guard validatePasswordPair() else { return }
        if regMode == "invite", inviteCode.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            error = L.t("account_err_invite_required")
            return
        }
        runBusy {
            try await acct.registerPassword(
                username: u,
                password: password,
                displayName: displayName,
                inviteCode: inviteCode,
                email: trimmedEmail.isEmpty ? nil : trimmedEmail,
                emailCode: verifyEmailOnRegister ? emailCode.trimmingCharacters(in: .whitespacesAndNewlines) : nil
            )
            password = ""
            confirmPassword = ""
            resetEmailState()
            dismiss()
        }
    }

    private func submitSetup() {
        guard !busy else { return }
        let u = username.trimmingCharacters(in: .whitespacesAndNewlines)
        guard AccountManager.isValidUsername(u) else {
            error = L.t("account_err_username_rule")
            return
        }
        guard validatePasswordPair() else { return }
        runBusy(onSetupCompleted: { [acct] in _ = try? await acct.refreshServerInfo() }) {
            try await acct.completeSetup(username: u, password: password, displayName: displayName)
            password = ""
            confirmPassword = ""
            dismiss()
        }
    }

    private func startBrowserOAuth(provider: String?) {
        guard !busy else { return }
        runBusy {
            let start = try await acct.startBrowserLogin()
            let urlStr = provider.map { acct.oauthUrl($0, start: start) } ?? start.loginUrl
            if let url = URL(string: urlStr),
               let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" {
                _ = await UIApplication.shared.open(url)
            }
        }
    }

    private static let errorKeys: [String: String] = [
        "invalid_credentials": "account_err_invalid_credentials",
        "username_taken": "account_err_username_taken",
        "invalid_username": "account_err_username_rule",
        "invalid_password": "account_err_password_length",
        "invite_required": "account_err_invite_required",
        "invalid_invite_code": "account_err_invalid_invite",
        "invite_expired": "account_err_invite_expired",
        "invite_exhausted": "account_err_invite_exhausted",
        "registration_disabled": "account_err_registration_disabled",
        "account_disabled": "account_err_account_disabled",
        "rate_limited": "account_err_rate_limited",
        "setup_completed": "account_err_setup_completed",
        "email_required": "account_err_email_required",
        "invalid_email": "account_err_invalid_email",
        "email_taken": "account_err_email_taken",
        "email_code_required": "account_err_email_code_required",
        "email_code_invalid": "account_err_email_code_invalid",
        "email_code_expired": "account_err_email_code_expired",
        "email_code_too_many_attempts": "account_err_email_code_too_many",
        "email_cooldown": "account_err_email_cooldown",
        "email_send_failed": "account_err_email_send_failed",
        "smtp_not_configured": "account_err_smtp_not_configured",
        "invalid_login_challenge": "account_err_invalid_login_challenge",
        "ambiguous_email": "account_err_ambiguous_email",
        "network_error": "account_err_network",
        "tls_error": "account_err_network",
        "invalid_server": "account_err_network",
        "timeout": "account_err_network",
    ]

    private func mapError(_ err: Error) -> String {
        guard let ae = err as? AccountError else { return err.localizedDescription }
        return Self.errorKeys[ae.code].map { L.t($0) } ?? ae.message
    }
}
