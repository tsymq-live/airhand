import SwiftUI
import UIKit

struct ConnectView: View {
    @Bindable var app: AppModel
    @State private var renaming: SavedDevice?
    @State private var newName = ""
    @State private var deleting: SavedDevice?
    @State private var closingTerminal: TerminalSession?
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

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 6) {
                    header
                    if case .disconnected(let p) = app.controller.server {
                        ServerProblemCard(message: Messages.problem(p)) {
                            app.tab = .settings
                        }
                    }
                    if let e = app.connectError {
                        ConnectErrorBanner(message: e) {
                            app.connectError = nil
                        }
                    }
                    if let s = app.session, s.phase == .live, !app.showingSession {
                        LiveSessionCard(app: app, session: s)
                    }
                    ForEach(app.terminals, id: \.code) { t in
                        if Self.showsCard(t), !app.showingTerminal {
                            ActiveTerminalCard(app: app, terminal: t) {
                                closingTerminal = t
                            }
                        }
                    }
                    devices
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 32)
                .frame(maxWidth: 720)
                .frame(maxWidth: .infinity)
            }
            .background(background)
            .toolbar(.hidden, for: .navigationBar)
        }
        .animation(.easeInOut(duration: 0.2), value: app.connectError)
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
        .confirmationDialog(L.t(closingTerminal?.tabs.count == 1 ? "terminal_close_title" : "terminal_close_all"),
                            isPresented: Binding(get: { closingTerminal != nil }, set: { if !$0 { closingTerminal = nil } }),
                            titleVisibility: .visible, presenting: closingTerminal) { t in
            Button(L.t(t.tabs.count == 1 ? "terminal_close" : "terminal_close_all"), role: .destructive) { app.closeTerminal(t) }
        } message: { t in
            Text(t.tabs.count == 1 ? L.t("terminal_close_text", t.hostName) : L.t("terminal_close_all_text", t.hostName, t.tabs.count))
        }
        .alert(L.t("settings_server"), isPresented: $showServerInfo) {
        } message: {
            Text(serverStatusFullText)
        }
    }

    static func showsCard(_ t: TerminalSession) -> Bool {
        switch t.phase {
        case .live, .reconnecting, .ended: return true
        case .waitingHost: return t.presented
        default: return false
        }
    }

    private var background: some View {
        Theme.surface.ignoresSafeArea()
    }

    private var serverStatusFullText: String {
        switch app.controller.server {
        case .connected: return L.t("server_online")
        case .connecting: return L.t("server_connecting")
        case .disconnected(let p): return Messages.problem(p)
        }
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
            .layoutPriority(1)
            Spacer(minLength: 6)
            Button {
                showServerInfo = true
            } label: {
                ServerPill(app: app, compact: true)
                    .frame(minHeight: 44).contentShape(Rectangle())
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
                        Text(u.label).font(.caption.weight(.medium)).lineLimit(1)
                            .frame(maxWidth: 84, alignment: .leading)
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
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(app.account.session?.user.label ?? L.t("account_sign_in_short"))
        }
        .padding(.top, 4)
    }

    private func openTerminal(_ code: String, hostKey: String? = nil, resume: String? = nil) {
        app.openTerminal(code: code, hostKey: hostKey, resume: resume)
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
    private func ownedMenu(_ d: OwnedDevice) -> some View {
        Button { app.connect(code: d.code, hostKey: d.hostKey, viewOnly: true) } label: { Label(L.t("view_only"), systemImage: "eye") }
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
        Button { app.connect(code: d.code, hostKey: d.hostKey, resume: d.resume, viewOnly: true) } label: { Label(L.t("view_only"), systemImage: "eye") }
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
            .frame(minHeight: 44).contentShape(Rectangle())
            .accessibilityAddTraits(selected ? .isSelected : [])
        }
        .buttonStyle(.plain)
    }

    private func cloudRow<MenuContent: View>(
        title: String,
        code: String,
        osString: String,
        hostname: String? = nil,
        alias: String? = nil,
        subtitle: String,
        online: Bool?,
        onConnect: @escaping () -> Void,
        onTerminal: @escaping () -> Void,
        @ViewBuilder menu: () -> MenuContent
    ) -> some View {
        let busy = app.connectingCode == code || app.connectingTerminalCode == code
        return HStack(spacing: 4) {
            Button {
                if !busy { onConnect() }
            } label: {
                HStack(spacing: 12) {
                    DeviceIcon(osString: osString, hostname: hostname, name: alias)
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
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L.t("terminal_open"))
                Menu {
                    menu()
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(Theme.sub)
                        .frame(width: 44, height: 44)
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
        let acct = app.account
        let validGroups = Set(acct.cloud.groups.map(\.id))
        let effectiveGroup: String? = acct.signedIn
            ? selectedGroup.flatMap { validGroups.contains($0) ? $0 : nil }
            : nil
        let allDevices = UnifiedDevice.merge(
            signedIn: acct.signedIn,
            cloud: acct.cloud,
            localDevices: app.devices.list,
            localIdentity: localIdentity
        )
        let visibleDevices = allDevices.filter { $0.matchesGroupFilter(effectiveGroup) }
        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                SectionTitle(text: L.t("my_devices"))
                Spacer()
                if acct.signedIn {
                    Button {
                        runAccount { _ = try await app.account.refreshDevices() }
                    } label: {
                        Group {
                            if acct.loading {
                                ProgressView().controlSize(.small)
                            } else {
                                Label(L.t("account_refresh"), systemImage: "arrow.clockwise")
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(Theme.accent)
                            }
                        }
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                        .accessibilityLabel(L.t("account_refresh"))
                    }
                    .buttonStyle(.plain)
                    .disabled(acct.loading)
                }
            }

            if acct.signedIn {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        groupChip(title: L.t("account_group_all"), selected: effectiveGroup == nil) {
                            selectedGroup = nil
                        }
                        ForEach(acct.cloud.groups) { g in
                            groupChip(title: g.name, selected: effectiveGroup == g.id) {
                                selectedGroup = g.id
                            }
                            .contextMenu {
                                Button { groupInput = g.name; renamingGroup = g } label: {
                                    Label(L.t("account_group_rename"), systemImage: "pencil")
                                }
                                Button(role: .destructive) { deletingGroup = g } label: {
                                    Label(L.t("account_group_delete"), systemImage: "trash")
                                }
                            }
                        }
                        groupChip(title: L.t("account_group_new"), systemImage: "plus", selected: false) {
                            groupInput = ""
                            newGroupSheet = true
                        }
                    }
                    .padding(.vertical, 2)
                }
            }

            if visibleDevices.isEmpty {
                if !acct.signedIn {
                    Card(padding: 18) {
                        VStack(alignment: .leading, spacing: 14) {
                            HStack(spacing: 12) {
                                Image(systemName: "sparkles.tv").font(.title2).foregroundStyle(Theme.accent)
                                Text(L.t("my_devices_empty")).font(.subheadline).foregroundStyle(Theme.sub)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            VStack(spacing: 8) {
                                Button {
                                    app.authModal = .login
                                } label: {
                                    Label(L.t("account_sign_in_or_register"), systemImage: "person")
                                }
                                .buttonStyle(PrimaryButtonStyle())
                                Button {
                                    app.tab = .share
                                } label: {
                                    Label(L.t("go_remote_assist"), systemImage: "lifepreserver")
                                        .frame(maxWidth: .infinity)
                                }
                                .buttonStyle(SecondaryButtonStyle(tint: Theme.text))
                            }
                        }
                    }
                } else {
                    Card(padding: 18) {
                        VStack(alignment: .leading, spacing: 14) {
                            HStack(spacing: 12) {
                                SettingsIconBadge(systemName: "folder", tint: Theme.sub, size: 32)
                                Text(L.t(effectiveGroup == nil ? "my_devices_empty" : "account_group_empty"))
                                    .font(.subheadline).foregroundStyle(Theme.sub)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            if effectiveGroup == nil {
                                Button {
                                    app.tab = .share
                                } label: {
                                    Label(L.t("go_remote_assist"), systemImage: "lifepreserver")
                                        .frame(maxWidth: .infinity)
                                }
                                .buttonStyle(SecondaryButtonStyle(tint: Theme.text))
                            }
                        }
                    }
                }
            } else {
                ForEach(visibleDevices) { item in
                    unifiedDeviceRow(item)
                }
            }
        }
    }

    @ViewBuilder
    private func unifiedDeviceRow(_ item: UnifiedDevice) -> some View {
        switch item {
        case .owned(let d):
            cloudRow(
                title: d.label,
                code: d.code,
                osString: d.displayOs,
                hostname: d.liveName ?? d.hostName,
                alias: d.alias,
                subtitle: [Code.format(d.code), L.t(d.online ? "account_online" : "account_offline"), d.displayOs]
                    .filter { !$0.isEmpty }.joined(separator: " · "),
                online: d.online,
                onConnect: { app.connect(code: d.code, hostKey: d.hostKey, viewOnly: d.os == .ios) },
                onTerminal: { openTerminal(d.code, hostKey: d.hostKey) },
                menu: { ownedMenu(d) }
            )
            .contextMenu { ownedMenu(d) }
        case .cloudSaved(let d):
            cloudRow(
                title: d.label,
                code: d.code,
                osString: d.hostOs,
                hostname: d.hostName.isEmpty ? nil : d.hostName,
                alias: d.alias.isEmpty ? nil : d.alias,
                subtitle: [Code.format(d.code), d.hostOs]
                    .filter { !$0.isEmpty }.joined(separator: " · "),
                online: nil,
                onConnect: { app.connect(code: d.code, hostKey: d.hostKey, resume: d.resume, viewOnly: OsKind.of(d.hostOs) == .ios) },
                onTerminal: { openTerminal(d.code, hostKey: d.hostKey, resume: d.resume) },
                menu: { savedMenu(d) }
            )
            .contextMenu { savedMenu(d) }
        case .local(let d):
            DeviceRow(
                app: app,
                device: d,
                openTerminal: { openTerminal($0) },
                onRename: { newName = d.title; renaming = d },
                onCopyCode: {
                    UIPasteboard.general.string = Code.format(d.code)
                    app.show(L.t("copied"))
                },
                onDelete: { deleting = d }
            )
            .contextMenu {
                Button { app.connect(code: d.code, viewOnly: true) } label: { Label(L.t("view_only"), systemImage: "eye") }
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

    private func delete(_ d: SavedDevice) {
        if app.session?.code == d.code { app.closeSession() }
        if let t = app.terminals.first(where: { $0.code == d.code }) { app.closeTerminal(t) }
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
        HStack(spacing: 6) {
            ForEach(0..<6, id: \.self) { i in
                if i == 3 {
                    RoundedRectangle(cornerRadius: 1)
                        .fill(Theme.faint.opacity(0.45))
                        .frame(width: 8, height: 2)
                }
                let ch = i < digits.count ? String(digits[digits.index(digits.startIndex, offsetBy: i)]) : ""
                let filled = !ch.isEmpty
                let active = focused && i == min(digits.count, 5)
                let bg: Color = error ? Theme.badSoft.opacity(0.6) : (active ? Theme.card : (filled ? Theme.accentSoft.opacity(0.65) : Theme.surface))
                let border: Color = error ? Theme.bad.opacity(0.85) : (active ? Theme.accent : (filled ? Theme.accent.opacity(0.4) : Theme.stroke))
                let borderWidth: CGFloat = active ? 2 : (error ? 1.5 : (filled ? 1.25 : 1))
                ZStack {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(bg)
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .stroke(border, lineWidth: borderWidth)
                    Text(ch)
                        .font(.system(size: 23, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                        .foregroundStyle(error ? Theme.bad : Theme.text)
                    if active && ch.isEmpty {
                        RoundedRectangle(cornerRadius: 1).fill(Theme.accent).frame(width: 2, height: 20)
                            .modifier(Blink())
                    }
                }
                .frame(height: 50)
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

struct ServerProblemCard: View {
    let message: String
    let onOpenSettings: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            SettingsIconBadge(systemName: "wifi.exclamationmark", tint: Theme.bad, size: 32)
            Text(message)
                .font(.footnote)
                .foregroundStyle(Theme.text)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            Button(action: onOpenSettings) {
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
}

struct ConnectErrorBanner: View {
    let message: String
    var onDismiss: (() -> Void)? = nil

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle.fill")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(Theme.bad)
            Text(message)
                .font(.footnote)
                .foregroundStyle(Theme.bad)
                .fixedSize(horizontal: false, vertical: true)
            if let onDismiss {
                Spacer(minLength: 4)
                Button(action: onDismiss) {
                    Image(systemName: "xmark.circle.fill")
                        .font(.footnote)
                        .foregroundStyle(Theme.bad.opacity(0.75))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L.t("close"))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(Theme.badSoft, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(Theme.bad.opacity(0.25)))
    }
}

struct LiveSessionCard: View {
    let app: AppModel
    let session: RemoteSession

    var body: some View {
        Button { app.showingSession = true } label: {
            HStack(spacing: 12) {
                DeviceIcon(osString: session.hostOs, hostname: session.hostName, fallbackPlatform: session.os, size: 40, onAccent: true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(session.hostName).font(.headline.weight(.medium)).foregroundStyle(.white)
                    Text(session.viewOnly ? "\(L.t("view_only")) · \(L.t("session_live_card"))" : L.t("session_live_card"))
                        .font(.caption).foregroundStyle(.white.opacity(0.85))
                }
                Spacer()
                Image(systemName: "arrow.up.left.and.arrow.down.right").foregroundStyle(.white)
            }
            .padding(14)
            .background(Theme.gradient, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
        .buttonStyle(.plain)
    }
}

struct ActiveTerminalCard: View {
    let app: AppModel
    let terminal: TerminalSession
    let onClose: () -> Void

    private var status: String {
        switch terminal.phase {
        case .ended: return L.t("session_ended")
        case .waitingHost, .reconnecting: return L.t("session_reconnecting")
        default: return L.t("terminal_live_card", terminal.tabs.count)
        }
    }

    var body: some View {
        Button { app.showTerminal(terminal) } label: {
            HStack(spacing: 12) {
                Image(systemName: "terminal").font(.title2).foregroundStyle(.white).frame(width: 40, height: 40)
                VStack(alignment: .leading, spacing: 2) {
                    Text(terminal.hostName).font(.headline).foregroundStyle(.white)
                    Text(status).font(.caption).foregroundStyle(.white.opacity(0.8))
                }
                Spacer()
                Button(action: onClose) {
                    Image(systemName: "xmark.circle.fill").font(.title3).foregroundStyle(.white.opacity(0.85))
                        .frame(width: 40, height: 40).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L.t(terminal.tabs.count == 1 ? "terminal_close" : "terminal_close_all"))
            }
            .padding(14)
            .background(Theme.gradient, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
        .buttonStyle(.plain)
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
    private var terminal: TerminalSession? { app.terminals.first(where: { $0.code == device.code }) }

    private var terminalWaiting: Bool {
        if let terminal, !terminal.presented, case .waitingHost = terminal.phase { return true }
        return false
    }

    private var waiting: Bool {
        if case .waitingHost = session?.phase { return true }
        return terminalWaiting
    }

    private var connecting: Bool { app.connectingCode == device.code || app.connectingTerminalCode == device.code }

    var body: some View {
        HStack(spacing: 4) {
            Button {
                if waiting { return }
                app.connect(code: device.code, viewOnly: OsKind.of(device.hostOs) == .ios)
            } label: {
                HStack(spacing: 12) {
                    DeviceIcon(osString: device.hostOs, hostname: device.name, name: device.alias)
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
                    if terminalWaiting, let terminal { app.closeTerminal(terminal) } else { app.closeSession() }
                }
                .buttonStyle(SecondaryButtonStyle(tint: Theme.sub))
            } else {
                Button { openTerminal(device.code) } label: {
                    Image(systemName: "terminal")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(Theme.accent)
                        .frame(width: 34, height: 34)
                        .background(Theme.accentSoft, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L.t("terminal_open"))
                if onRename != nil || onCopyCode != nil || onDelete != nil {
                    Menu {
                        Button { app.connect(code: device.code, viewOnly: true) } label: { Label(L.t("view_only"), systemImage: "eye") }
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
                            .frame(width: 44, height: 44)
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
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                HStack {
                    Text(L.t("pairing_title")).font(.title2.weight(.bold)).foregroundStyle(Theme.text)
                    Spacer()
                    Button { dismiss() } label: { Image(systemName: "xmark.circle.fill").font(.title2).foregroundStyle(Theme.faint).frame(width: 44, height: 44) }
                        .accessibilityLabel(L.t("close"))
                }
                Label(Messages.problem(request.problem), systemImage: request.problem.kind == "hostKeyChanged" ? "exclamationmark.shield.fill" : "lock.shield.fill")
                    .font(.subheadline)
                    .foregroundStyle(request.problem.kind == "pairingRequired" ? Theme.sub : Theme.warn)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(request.problem.kind == "pairingRequired" ? Theme.card : Theme.warnSoft,
                                in: RoundedRectangle(cornerRadius: 16, style: .continuous))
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
            }
            .padding(20)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Theme.surface.ignoresSafeArea())
        .onAppear { focused = true }
    }

    private func submit() {
        guard code.count == 6 else { return }
        dismiss()
        if request.terminal {
            app.openTerminal(code: request.code, pairing: code)
        } else {
            app.connect(code: request.code, pairing: code, viewOnly: request.viewOnly)
        }
    }
}
