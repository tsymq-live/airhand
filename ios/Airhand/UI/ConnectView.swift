import SwiftUI
import UIKit

struct ConnectView: View {
    @Bindable var app: AppModel
    @State private var digits = ""
    @FocusState private var focused: Bool
    @State private var renaming: SavedDevice?
    @State private var newName = ""
    @State private var deleting: SavedDevice?
    @State private var replacing: (code: String, hostKey: String?, resume: String?)?
    @State private var closingTerminal = false
    @State private var selectedGroup: String? = nil
    @State private var newGroupSheet = false
    @State private var groupInput = ""
    @State private var renamingGroup: DeviceGroup?
    @State private var deletingGroup: DeviceGroup?
    @State private var renamingOwned: OwnedDevice?
    @State private var renamingCloudSaved: CloudSavedDevice?
    @State private var cloudNameInput = ""
    @State private var movingTarget: (isOwned: Bool, id: String)?
    @State private var unbindingOwned: OwnedDevice?
    @State private var deletingCloudSaved: CloudSavedDevice?
    @State private var showServerInfo = false

    private static let ungroupedFilter = "__ungrouped__"

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    header
                    if case .disconnected(let p) = app.controller.server {
                        serverProblemCard(Messages.problem(p))
                    }
                    if let s = app.session, s.phase == .live, !app.showingSession {
                        liveCard(s)
                    }
                    if let t = app.terminal, Self.showsCard(t.phase), !app.showingTerminal {
                        terminalCard(t)
                    }
                    codeCard
                    if app.account.signedIn {
                        cloudSection
                    }
                    devices
                }
                .padding(.horizontal, 20)
                .padding(.bottom, 32)
                .frame(maxWidth: 640)
                .frame(maxWidth: .infinity)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(background)
            .toolbar(.hidden, for: .navigationBar)
        }
        .alert(L.t("rename"), isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } })) {
            TextField(L.t("device_name_placeholder"), text: $newName)
            Button(L.t("save")) {
                if let d = renaming { app.devices.rename(d.code, to: newName) }
                renaming = nil
            }
            Button(L.t("cancel"), role: .cancel) { renaming = nil }
        }
        .alert(L.t("account_group_new"), isPresented: $newGroupSheet) {
            TextField(L.t("account_group_name"), text: $groupInput)
            Button(L.t("save")) {
                let n = groupInput.trimmingCharacters(in: .whitespacesAndNewlines)
                newGroupSheet = false
                if !n.isEmpty {
                    runAccount { try await app.account.createGroup(n) }
                }
            }
            Button(L.t("cancel"), role: .cancel) { newGroupSheet = false }
        }
        .alert(L.t("account_group_rename"), isPresented: Binding(get: { renamingGroup != nil }, set: { if !$0 { renamingGroup = nil } })) {
            TextField(L.t("account_group_name"), text: $groupInput)
            Button(L.t("save")) {
                if let g = renamingGroup {
                    let n = groupInput.trimmingCharacters(in: .whitespacesAndNewlines)
                    runAccount { try await app.account.renameGroup(g.id, name: n) }
                }
                renamingGroup = nil
            }
            Button(L.t("cancel"), role: .cancel) { renamingGroup = nil }
        }
        .alert(L.t("rename"), isPresented: Binding(get: { renamingOwned != nil || renamingCloudSaved != nil }, set: {
            if !$0 { renamingOwned = nil; renamingCloudSaved = nil }
        })) {
            TextField(L.t("device_name_placeholder"), text: $cloudNameInput)
            Button(L.t("save")) {
                let n = cloudNameInput
                if let d = renamingOwned {
                    runAccount { try await app.account.renameOwnedDevice(d.id, alias: n) }
                } else if let d = renamingCloudSaved {
                    runAccount { try await app.account.renameSavedDevice(d.id, alias: n) }
                }
                renamingOwned = nil
                renamingCloudSaved = nil
            }
            Button(L.t("cancel"), role: .cancel) {
                renamingOwned = nil
                renamingCloudSaved = nil
            }
        }
        .confirmationDialog(L.t("account_group_delete"), isPresented: Binding(get: { deletingGroup != nil }, set: { if !$0 { deletingGroup = nil } }),
                            titleVisibility: .visible, presenting: deletingGroup) { g in
            Button(L.t("delete"), role: .destructive) {
                if selectedGroup == g.id { selectedGroup = nil }
                runAccount { try await app.account.deleteGroup(g.id) }
            }
        } message: { g in
            Text(L.t("account_group_delete_text", g.name))
        }
        .confirmationDialog(L.t("account_move_group"), isPresented: Binding(get: { movingTarget != nil }, set: { if !$0 { movingTarget = nil } }),
                            titleVisibility: .visible) {
            if let t = movingTarget {
                Button(L.t("account_group_ungrouped")) { moveDevice(t, to: nil) }
                ForEach(app.account.cloud.groups) { g in
                    Button(g.name) { moveDevice(t, to: g.id) }
                }
            }
        }
        .confirmationDialog(L.t("account_unbind_device_title"), isPresented: Binding(get: { unbindingOwned != nil }, set: { if !$0 { unbindingOwned = nil } }),
                            titleVisibility: .visible, presenting: unbindingOwned) { d in
            Button(L.t("account_unbind"), role: .destructive) {
                runAccount { try await app.account.unbindOwnedDevice(d.id) }
            }
        } message: { d in
            Text(L.t("account_unbind_device_text", d.label))
        }
        .confirmationDialog(L.t("device_delete_title"), isPresented: Binding(get: { deletingCloudSaved != nil }, set: { if !$0 { deletingCloudSaved = nil } }),
                            titleVisibility: .visible, presenting: deletingCloudSaved) { d in
            Button(L.t("delete"), role: .destructive) {
                runAccount { try await app.account.deleteSavedDevice(d.id) }
            }
        } message: { d in
            Text(L.t("device_delete_text", d.label))
        }
        .confirmationDialog(L.t("device_delete_title"), isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
                            titleVisibility: .visible, presenting: deleting) { d in
            Button(L.t("delete"), role: .destructive) { delete(d) }
        } message: { d in
            Text(L.t("device_delete_text", d.title))
        }
        .confirmationDialog(L.t("terminal_replace_title"), isPresented: Binding(get: { replacing != nil }, set: { if !$0 { replacing = nil } }),
                            titleVisibility: .visible, presenting: replacing) { item in
            Button(L.t("terminal_close"), role: .destructive) {
                app.openTerminal(code: item.code, hostKey: item.hostKey, resume: item.resume)
            }
        } message: { _ in
            Text(L.t("terminal_replace_text", app.terminal?.hostName ?? ""))
        }
        .confirmationDialog(L.t("terminal_close_title"), isPresented: $closingTerminal, titleVisibility: .visible) {
            Button(L.t("terminal_close"), role: .destructive) { app.closeTerminal() }
        } message: {
            Text(L.t("terminal_close_text", app.terminal?.hostName ?? ""))
        }
        .alert(L.t("settings_server"), isPresented: $showServerInfo) {
        } message: {
            Text(serverStatusFullText)
        }
    }

    private static func showsCard(_ p: RemoteSession.Phase) -> Bool {
        switch p {
        case .live, .reconnecting: return true
        default: return false
        }
    }

    private var background: some View {
        Theme.bg.ignoresSafeArea()
    }

    private var serverStatusFullText: String {
        switch app.controller.server {
        case .connected: return L.t("server_online")
        case .connecting: return L.t("server_connecting")
        case .disconnected(let p): return Messages.problem(p)
        }
    }

    private func serverProblemCard(_ message: String) -> some View {
        HStack(spacing: 12) {
            SettingsIconBadge(systemName: "wifi.exclamationmark", tint: Theme.bad, size: 32)
            Text(message)
                .font(.footnote)
                .foregroundStyle(Theme.text)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            Button {
                app.tab = .settings
            } label: {
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Theme.bad)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(L.t("tab_settings"))
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .background(Theme.badSoft, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(Theme.bad.opacity(0.25)))
    }

    private var header: some View {
        HStack(alignment: .center, spacing: 8) {
            HStack(spacing: 9) {
                ZStack {
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(Theme.surface)
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .stroke(Theme.stroke)
                    Image("Logo").resizable().scaledToFit().frame(width: 22, height: 22)
                }
                .frame(width: 34, height: 34)
                Text("Airhand Plus")
                    .font(.system(size: 19, weight: .semibold, design: .rounded))
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                    .minimumScaleFactor(0.82)
            }
            Spacer(minLength: 6)
            Button {
                showServerInfo = true
            } label: {
                ServerPill(app: app, compact: true)
            }
            .buttonStyle(.plain)
            Button {
                if app.account.signedIn {
                    app.tab = .settings
                } else {
                    app.authModal = .login
                }
            } label: {
                HStack(spacing: 5) {
                    if let u = app.account.session?.user {
                        Text(String(u.label.prefix(1)).uppercased())
                            .font(.caption2.weight(.bold))
                            .foregroundStyle(.white)
                            .frame(width: 18, height: 18)
                            .background(Theme.accent, in: Circle())
                        Text(u.label)
                            .font(.caption.weight(.medium))
                            .lineLimit(1)
                    } else {
                        Image(systemName: "person.circle.fill")
                            .font(.caption.weight(.medium))
                        Text(L.t("account_sign_in_short"))
                            .font(.caption.weight(.medium))
                            .lineLimit(1)
                    }
                }
                .foregroundStyle(app.account.signedIn ? Theme.text : Theme.accent)
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(app.account.signedIn ? Theme.cardHi : Theme.accentSoft, in: Capsule())
                .overlay(Capsule().stroke(app.account.signedIn ? Theme.stroke : Theme.accent.opacity(0.24)))
            }
            .buttonStyle(.plain)
        }
        .padding(.top, 10)
    }

    private func liveCard(_ s: RemoteSession) -> some View {
        Button { app.showingSession = true } label: {
            HStack(spacing: 12) {
                DeviceIcon(os: s.os, size: 40, onAccent: true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(s.hostName).font(.headline.weight(.medium)).foregroundStyle(.white)
                    Text(L.t("session_live_card")).font(.caption).foregroundStyle(.white.opacity(0.85))
                }
                Spacer()
                Image(systemName: "arrow.up.left.and.arrow.down.right").foregroundStyle(.white)
            }
            .padding(14)
            .background(Theme.gradient, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func terminalCard(_ t: TerminalSession) -> some View {
        Button { app.showingTerminal = true } label: {
            HStack(spacing: 12) {
                Image(systemName: "terminal").font(.title2).foregroundStyle(.white).frame(width: 40, height: 40)
                VStack(alignment: .leading, spacing: 2) {
                    Text(t.hostName).font(.headline).foregroundStyle(.white)
                    Text(L.t("terminal_live_card")).font(.caption).foregroundStyle(.white.opacity(0.8))
                }
                Spacer()
                Button { closingTerminal = true } label: {
                    Image(systemName: "xmark.circle.fill").font(.title3).foregroundStyle(.white.opacity(0.85))
                        .frame(width: 40, height: 40).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L.t("terminal_close"))
            }
            .padding(14)
            .background(Theme.gradient, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private var connecting: Bool { app.connectingCode != nil && app.connectingCode == Code.parse(digits) }
    private var connectingTerminal: Bool { app.connectingTerminalCode != nil && app.connectingTerminalCode == Code.parse(digits) }

    private var codeCard: some View {
        Card(padding: 20) {
            VStack(alignment: .leading, spacing: 16) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .center, spacing: 8) {
                        Text(L.t("connect_title")).font(.title3.weight(.bold)).foregroundStyle(Theme.text)
                        Spacer(minLength: 6)
                        if !digits.isEmpty {
                            Button {
                                digits = ""
                            } label: {
                                Label(L.t("connect_clear"), systemImage: "xmark.circle.fill")
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(Theme.sub)
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
                                    .background(Theme.surface, in: Capsule())
                                    .overlay(Capsule().stroke(Theme.stroke))
                            }
                            .buttonStyle(.plain)
                        }
                        PasteButton(payloadType: String.self) { strings in
                            guard let code = strings.lazy.compactMap({ Code.find($0) }).first else {
                                DispatchQueue.main.async { app.show(L.t("connect_no_code_in_clipboard")) }
                                return
                            }
                            DispatchQueue.main.async { digits = code }
                        }
                        .labelStyle(.titleAndIcon)
                        .controlSize(.small)
                        .buttonBorderShape(.capsule)
                        .tint(Theme.accentSoft)
                    }
                    Text(L.t("connect_hint")).font(.subheadline).foregroundStyle(Theme.sub)
                }
                CodeBoxes(digits: digits, focused: focused, error: app.connectError != nil)
                    .contentShape(Rectangle())
                    .onTapGesture { focused = true }
                    .overlay {
                        TextField("", text: $digits)
                            .keyboardType(.numberPad)
                            .textContentType(.oneTimeCode)
                            .focused($focused)
                            .opacity(0.01)
                            .onChange(of: digits) { _, v in onDigits(v) }
                    }
                if let e = app.connectError {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.circle.fill")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(Theme.bad)
                        Text(e)
                            .font(.footnote)
                            .foregroundStyle(Theme.bad)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 9)
                    .background(Theme.badSoft, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(Theme.bad.opacity(0.25)))
                    .transition(.opacity)
                }
                HStack(spacing: 10) {
                    let ready = Code.parse(digits) != nil
                    let preferTerminal = app.settings.preferTerminal
                    Button {
                        if connectingTerminal { app.closeTerminal() } else { choose(terminal: true) }
                    } label: {
                        HStack(spacing: 8) {
                            if connectingTerminal { ProgressView().tint(preferTerminal ? .white : Theme.accent) } else { Image(systemName: "terminal") }
                            Text(L.t("terminal"))
                        }
                    }
                    .buttonStyle(ModeButtonStyle(primary: preferTerminal, enabled: ready))
                    Button {
                        if connecting { app.closeSession() } else { choose(terminal: false) }
                    } label: {
                        HStack(spacing: 8) {
                            if connecting { ProgressView().tint(preferTerminal ? Theme.accent : .white) } else { Image(systemName: "desktopcomputer") }
                            Text(connecting ? L.t("connecting") : L.t("connect"))
                        }
                    }
                    .buttonStyle(ModeButtonStyle(primary: !preferTerminal, enabled: ready))
                }
                Text(L.t("terminal_connect_hint")).font(.footnote).foregroundStyle(Theme.sub)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .animation(.easeInOut(duration: 0.2), value: app.connectError)
    }

    private func choose(terminal: Bool) {
        if app.settings.preferTerminal != terminal { app.settings.preferTerminal = terminal }
        if Code.parse(digits) != nil { submit() } else { focused = true }
    }

    private func onDigits(_ v: String) {
        let clean = String(v.filter { $0.isASCII && $0.isNumber }.prefix(6))
        if clean != v { digits = clean; return }
        if app.connectError != nil { app.connectError = nil }
        if clean.count == 6 { submit() }
    }

    private func submit() {
        guard let code = Code.parse(digits) else {
            if digits.count == 6 { app.connectError = L.t("problem_invalid_code") }
            return
        }
        focused = false
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        if app.settings.preferTerminal { openTerminal(code) } else { app.connect(code: code) }
    }

    private func openTerminal(_ code: String, hostKey: String? = nil, resume: String? = nil) {
        if let t = app.terminal, t.code != code, Self.showsCard(t.phase) {
            replacing = (code, hostKey, resume)
            return
        }
        app.openTerminal(code: code, hostKey: hostKey, resume: resume)
    }

    private func matchesGroup(_ groupId: String?) -> Bool {
        switch selectedGroup {
        case nil: return true
        case Self.ungroupedFilter: return groupId == nil || groupId?.isEmpty == true
        case let target: return groupId == target
        }
    }

    private var localIdentity: LocalDeviceIdentity {
        let acct = app.account
        let codeInt = app.hostLive?.code ?? SavedHostCode.load()?.code
        let codeStr = codeInt.flatMap { $0 > 0 ? String(format: "%06d", $0) : nil }
        return LocalDeviceIdentity(
            deviceId: acct.hostBinding?.deviceId,
            code: codeStr,
            hostKey: acct.hostKey ?? acct.hostBinding?.hostKey ?? app.hostLive?.hostKey
        )
    }

    @ViewBuilder
    private var cloudSection: some View {
        let acct = app.account
        let local = localIdentity
        let owned = acct.cloud.ownedDevices.filter { !local.matches(deviceId: $0.id, code: $0.code, hostKey: $0.hostKey) && matchesGroup($0.groupId) }
        let saved = acct.cloud.savedDevices.filter { !local.matches(code: $0.code, hostKey: $0.hostKey) && matchesGroup($0.groupId) }

        VStack(alignment: .leading, spacing: 12) {
            HStack {
                if let u = acct.session?.user {
                    Text(L.t("account_badge", u.label)).font(.caption.weight(.medium)).foregroundStyle(Theme.accent)
                }
                Spacer()
                Button {
                    runAccount { _ = try await acct.refreshDevices() }
                } label: {
                    if acct.loading {
                        ProgressView().controlSize(.small)
                    } else {
                        Label(L.t("account_refresh"), systemImage: "arrow.clockwise").font(.caption.weight(.medium))
                    }
                }
                .disabled(acct.loading)
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    groupChip(title: L.t("account_group_all"), selected: selectedGroup == nil) { selectedGroup = nil }
                    ForEach(acct.cloud.groups) { g in
                        groupChip(title: g.name, selected: selectedGroup == g.id) { selectedGroup = g.id }
                            .contextMenu {
                                Button { groupInput = g.name; renamingGroup = g } label: { Label(L.t("account_group_rename"), systemImage: "pencil") }
                                Button(role: .destructive) { deletingGroup = g } label: { Label(L.t("account_group_delete"), systemImage: "trash") }
                            }
                    }
                    groupChip(title: L.t("account_group_ungrouped"), selected: selectedGroup == Self.ungroupedFilter) {
                        selectedGroup = Self.ungroupedFilter
                    }
                    groupChip(title: L.t("account_group_new"), systemImage: "plus", selected: false) {
                        groupInput = ""
                        newGroupSheet = true
                    }
                }
            }

            if !owned.isEmpty {
                SectionTitle(text: L.t("account_bound_hosts"))
                ForEach(owned) { d in
                    cloudRow(
                        title: d.label,
                        code: d.code,
                        os: d.os,
                        subtitle: [Code.format(d.code), L.t(d.online ? "account_online" : "account_offline"), d.displayOs]
                            .filter { !$0.isEmpty }.joined(separator: " · "),
                        online: d.online,
                        onConnect: { app.connect(code: d.code, hostKey: d.hostKey) },
                        onTerminal: { openTerminal(d.code, hostKey: d.hostKey) },
                    ) {
                        ownedMenu(d)
                    }
                    .contextMenu { ownedMenu(d) }
                }
            }

            if !saved.isEmpty {
                SectionTitle(text: L.t("account_cloud_saved"))
                ForEach(saved) { d in
                    cloudRow(
                        title: d.label,
                        code: d.code,
                        os: d.os,
                        subtitle: [Code.format(d.code), d.hostOs].filter { !$0.isEmpty }.joined(separator: " · "),
                        online: nil,
                        onConnect: { app.connect(code: d.code, hostKey: d.hostKey, resume: d.resume) },
                        onTerminal: { openTerminal(d.code, hostKey: d.hostKey, resume: d.resume) },
                    ) {
                        savedMenu(d)
                    }
                    .contextMenu { savedMenu(d) }
                }
            }

            if owned.isEmpty && saved.isEmpty {
                Card {
                    HStack(spacing: 12) {
                        SettingsIconBadge(systemName: "folder", tint: Theme.sub, size: 32)
                        Text(L.t("account_group_empty"))
                            .font(.subheadline)
                            .foregroundStyle(Theme.sub)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func ownedMenu(_ d: OwnedDevice) -> some View {
        Button { openTerminal(d.code, hostKey: d.hostKey) } label: { Label(L.t("terminal_open"), systemImage: "terminal") }
        Button { cloudNameInput = d.alias ?? ""; renamingOwned = d } label: { Label(L.t("rename"), systemImage: "pencil") }
        Button { movingTarget = (true, d.id) } label: { Label(L.t("account_move_group"), systemImage: "folder") }
        Button {
            UIPasteboard.general.string = Code.format(d.code)
            app.show(L.t("copied"))
        } label: { Label(L.t("copy_code"), systemImage: "doc.on.doc") }
        Button(role: .destructive) { unbindingOwned = d } label: { Label(L.t("account_unbind"), systemImage: "link.badge.minus") }
    }

    @ViewBuilder
    private func savedMenu(_ d: CloudSavedDevice) -> some View {
        Button { openTerminal(d.code, hostKey: d.hostKey, resume: d.resume) } label: { Label(L.t("terminal_open"), systemImage: "terminal") }
        Button { cloudNameInput = d.alias; renamingCloudSaved = d } label: { Label(L.t("rename"), systemImage: "pencil") }
        Button { movingTarget = (false, d.id) } label: { Label(L.t("account_move_group"), systemImage: "folder") }
        Button {
            UIPasteboard.general.string = Code.format(d.code)
            app.show(L.t("copied"))
        } label: { Label(L.t("copy_code"), systemImage: "doc.on.doc") }
        Button(role: .destructive) { deletingCloudSaved = d } label: { Label(L.t("delete"), systemImage: "trash") }
    }

    private func groupChip(title: String, systemImage: String? = nil, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 4) {
                if let systemImage { Image(systemName: systemImage).font(.caption) }
                Text(title).font(.caption.weight(.medium))
            }
            .padding(.horizontal, 12).padding(.vertical, 7)
            .foregroundStyle(selected ? Theme.accent : Theme.text)
            .background(selected ? Theme.accentSoft : Theme.card, in: Capsule())
            .overlay(Capsule().stroke(selected ? Theme.accent.opacity(0.35) : Theme.stroke))
        }
        .buttonStyle(.plain)
    }

    private func cloudRow<MenuContent: View>(
        title: String,
        code: String,
        os: OsKind,
        subtitle: String,
        online: Bool?,
        onConnect: @escaping () -> Void,
        onTerminal: @escaping () -> Void,
        @ViewBuilder menu: () -> MenuContent,
    ) -> some View {
        let busy = app.connectingCode == code || app.connectingTerminalCode == code
        return HStack(spacing: 10) {
            Button {
                if !busy { onConnect() }
            } label: {
                HStack(spacing: 12) {
                    DeviceIcon(os: os)
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 6) {
                            if let online {
                                Circle().fill(online ? Theme.good : Theme.faint).frame(width: 8, height: 8)
                            }
                            Text(title).font(.headline.weight(.medium)).foregroundStyle(Theme.text).lineLimit(1)
                        }
                        Text(subtitle).font(.caption).foregroundStyle(Theme.sub).lineLimit(1)
                    }
                    Spacer(minLength: 4)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if busy {
                ProgressView().tint(Theme.accent).frame(width: 34, height: 34)
            } else {
                Button { onTerminal() } label: {
                    Image(systemName: "terminal")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(Theme.accent)
                        .frame(width: 34, height: 34)
                        .background(Theme.accentSoft, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L.t("terminal_open"))
                Menu {
                    menu()
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(Theme.sub)
                        .frame(width: 32, height: 34)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel(L.t("more"))
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .background(Theme.card, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(Theme.stroke))
    }

    private var devices: some View {
        let cloudCodes: Set<String> = app.account.signedIn
            ? Set(app.account.cloud.ownedDevices.map(\.code) + app.account.cloud.savedDevices.map(\.code))
            : []
        let local = localIdentity
        let localOnly = app.devices.list.filter {
            !local.matches(code: $0.code, hostKey: $0.hostKey) && (!app.account.signedIn || !cloudCodes.contains($0.code))
        }
        return Group {
            if !app.account.signedIn || !localOnly.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    SectionTitle(text: L.t(app.account.signedIn ? "account_local_devices" : "my_devices"))
                    if localOnly.isEmpty {
                        Card(padding: 18) {
                            VStack(alignment: .leading, spacing: 14) {
                                HStack(spacing: 12) {
                                    Image(systemName: "sparkles.tv").font(.title2).foregroundStyle(Theme.accent)
                                    Text(L.t("my_devices_empty")).font(.subheadline).foregroundStyle(Theme.sub)
                                }
                                Button {
                                    app.authModal = .login
                                } label: {
                                    Label(L.t("account_sign_in_or_register"), systemImage: "person")
                                }
                                .buttonStyle(PrimaryButtonStyle())
                            }
                        }
                    } else {
                        ForEach(localOnly) { d in
                            DeviceRow(
                                app: app,
                                device: d,
                                openTerminal: { openTerminal($0) },
                                onRename: { newName = d.title; renaming = d },
                                onCopyCode: {
                                    UIPasteboard.general.string = Code.format(d.code)
                                    app.show(L.t("copied"))
                                },
                                onDelete: { deleting = d },
                            )
                            .contextMenu {
                                Button { openTerminal(d.code) } label: { Label(L.t("terminal_open"), systemImage: "terminal") }
                                Button { newName = d.title; renaming = d } label: { Label(L.t("rename"), systemImage: "pencil") }
                                Button {
                                    UIPasteboard.general.string = Code.format(d.code)
                                    app.show(L.t("copied"))
                                } label: { Label(L.t("copy_code"), systemImage: "doc.on.doc") }
                                Button(role: .destructive) { deleting = d } label: { Label(L.t("delete"), systemImage: "trash") }
                            }
                        }
                    }
                }
            }
        }
    }

    private func delete(_ d: SavedDevice) {
        if app.session?.code == d.code { app.closeSession() }
        if app.terminal?.code == d.code { app.closeTerminal() }
        app.devices.remove(d.code)
        app.show(L.t("device_deleted", d.title), action: L.t("undo")) { app.devices.restore(d) }
    }

    private func runAccount(_ op: @escaping () async throws -> Void) {
        Task {
            do { try await op() } catch { app.show(error.localizedDescription) }
        }
    }

    private func moveDevice(_ target: (isOwned: Bool, id: String), to groupId: String?) {
        movingTarget = nil
        runAccount {
            if target.isOwned {
                try await app.account.moveOwnedDevice(target.id, groupId: groupId)
            } else {
                try await app.account.moveSavedDevice(target.id, groupId: groupId)
            }
        }
    }
}

struct CodeBoxes: View {
    let digits: String
    let focused: Bool
    let error: Bool

    var body: some View {
        HStack(spacing: 8) {
            ForEach(0..<6, id: \.self) { i in
                let ch = i < digits.count ? String(digits[digits.index(digits.startIndex, offsetBy: i)]) : ""
                let filled = !ch.isEmpty
                let active = focused && i == min(digits.count, 5)
                ZStack {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(filled ? Theme.accentSoft.opacity(0.55) : Theme.surface)
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .stroke(
                            error ? Theme.bad.opacity(0.85) : (active ? Theme.accent : (filled ? Theme.accent.opacity(0.35) : Theme.stroke)),
                            lineWidth: active || error ? 1.75 : 1,
                        )
                    Text(ch).font(.system(size: 26, weight: .medium, design: .rounded)).monospacedDigit().foregroundStyle(Theme.text)
                    if active && ch.isEmpty {
                        RoundedRectangle(cornerRadius: 1).fill(Theme.accent).frame(width: 2, height: 24)
                            .modifier(Blink())
                    }
                }
                .frame(height: 58)
                if i == 2 { Spacer().frame(width: 6) }
            }
        }
    }
}

private struct Blink: ViewModifier {
    @State private var on = true
    func body(content: Content) -> some View {
        content.opacity(on ? 1 : 0).onAppear {
            withAnimation(.easeInOut(duration: 0.55).repeatForever()) { on = false }
        }
    }
}

struct ServerPill: View {
    let app: AppModel
    var compact = false

    var body: some View {
        switch app.controller.server {
        case .connected:
            StatusPill(color: Theme.good, text: L.t(compact ? "server_short_online" : "server_online"))
        case .connecting:
            StatusPill(color: Theme.warn, text: L.t(compact ? "server_short_connecting" : "server_connecting"), spinning: true)
        case .disconnected:
            StatusPill(color: Theme.bad, text: L.t(compact ? "server_short_offline" : "server_offline"))
        }
    }
}

private struct ModeButtonStyle: ButtonStyle {
    var primary: Bool
    var enabled: Bool

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        return configuration.label
            .font(.headline.weight(.medium))
            .foregroundStyle(primary ? Color.white : Theme.text)
            .frame(maxWidth: .infinity, minHeight: 50)
            .background(Theme.gradient.opacity(primary ? (enabled ? 1 : 0.38) : 0), in: shape)
            .background(Theme.cardHi, in: shape)
            .overlay(shape.stroke(primary ? .clear : Theme.accent.opacity(0.45)))
            .opacity(!primary && !enabled ? 0.6 : 1)
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
            .animation(.spring(duration: 0.2), value: configuration.isPressed)
    }
}

struct DeviceRow: View {
    let app: AppModel
    let device: SavedDevice
    var openTerminal: (String) -> Void = { _ in }
    var onRename: (() -> Void)? = nil
    var onCopyCode: (() -> Void)? = nil
    var onDelete: (() -> Void)? = nil

    private var session: RemoteSession? { app.session?.code == device.code ? app.session : nil }
    private var terminal: TerminalSession? { app.terminal?.code == device.code ? app.terminal : nil }

    private var terminalWaiting: Bool {
        if case .waitingHost = terminal?.phase { return true }
        return false
    }

    private var waiting: Bool {
        if case .waitingHost = session?.phase { return true }
        return terminalWaiting
    }

    private var connecting: Bool { app.connectingCode == device.code || app.connectingTerminalCode == device.code }

    var body: some View {
        HStack(spacing: 10) {
            Button {
                if waiting { return }
                app.connect(code: device.code)
            } label: {
                HStack(spacing: 12) {
                    DeviceIcon(os: device.os)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(device.title).font(.headline.weight(.medium)).foregroundStyle(Theme.text).lineLimit(1)
                        if waiting {
                            Text(L.t("device_waiting")).font(.caption).foregroundStyle(Theme.warn)
                        } else {
                            Text([Code.format(device.code), device.hostOs, relativeTime(device.lastConnected)]
                                .filter { !$0.isEmpty }.joined(separator: " · "))
                                .font(.caption).foregroundStyle(Theme.sub).lineLimit(1)
                        }
                    }
                    Spacer(minLength: 4)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if connecting {
                ProgressView().tint(Theme.accent).frame(width: 34, height: 34)
            } else if waiting {
                Button(L.t("cancel")) {
                    if terminalWaiting { app.closeTerminal() } else { app.closeSession() }
                }
                .buttonStyle(SecondaryButtonStyle(tint: Theme.sub))
            } else {
                Button { openTerminal(device.code) } label: {
                    Image(systemName: "terminal")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(Theme.accent)
                        .frame(width: 34, height: 34)
                        .background(Theme.accentSoft, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L.t("terminal_open"))
                if onRename != nil || onCopyCode != nil || onDelete != nil {
                    Menu {
                        Button { openTerminal(device.code) } label: { Label(L.t("terminal_open"), systemImage: "terminal") }
                        if let onRename {
                            Button { onRename() } label: { Label(L.t("rename"), systemImage: "pencil") }
                        }
                        if let onCopyCode {
                            Button { onCopyCode() } label: { Label(L.t("copy_code"), systemImage: "doc.on.doc") }
                        }
                        if let onDelete {
                            Button(role: .destructive) { onDelete() } label: { Label(L.t("delete"), systemImage: "trash") }
                        }
                    } label: {
                        Image(systemName: "ellipsis")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(Theme.sub)
                            .frame(width: 32, height: 34)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel(L.t("more"))
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .background(Theme.card, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(waiting ? Theme.warn.opacity(0.4) : Theme.stroke))
    }
}

struct PairingSheet: View {
    let app: AppModel
    let request: AppModel.PairingRequest
    @State private var code = ""
    @FocusState private var focused: Bool
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack {
                Text(L.t("pairing_title")).font(.title2.weight(.bold)).foregroundStyle(Theme.text)
                Spacer()
                Button { dismiss() } label: { Image(systemName: "xmark.circle.fill").font(.title2).foregroundStyle(Theme.faint) }
            }
            Label(Messages.problem(request.problem), systemImage: request.problem.kind == "hostKeyChanged" ? "exclamationmark.shield.fill" : "lock.shield.fill")
                .font(.subheadline)
                .foregroundStyle(request.problem.kind == "pairingRequired" ? Theme.sub : Theme.warn)
                .fixedSize(horizontal: false, vertical: true)
            CodeBoxes(digits: code, focused: focused, error: false)
                .contentShape(Rectangle())
                .onTapGesture { focused = true }
                .overlay {
                    TextField("", text: $code).keyboardType(.numberPad).textContentType(.oneTimeCode).focused($focused).opacity(0.01)
                        .onChange(of: code) { _, v in
                            let c = String(v.filter { $0.isASCII && $0.isNumber }.prefix(6))
                            if c != v { code = c } else if c.count == 6 { submit() }
                        }
                }
            Text(L.t("pairing_hint")).font(.footnote).foregroundStyle(Theme.sub)
            Button(L.t("connect")) { submit() }
                .buttonStyle(PrimaryButtonStyle(enabled: code.count == 6))
                .disabled(code.count != 6)
            Spacer()
        }
        .padding(24)
        .background(Theme.bg.ignoresSafeArea())
        .onAppear { focused = true }
    }

    private func submit() {
        guard code.count == 6 else { return }
        dismiss()
        if request.terminal {
            app.openTerminal(code: request.code, pairing: code)
        } else {
            app.connect(code: request.code, pairing: code)
        }
    }
}
