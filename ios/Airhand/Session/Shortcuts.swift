import SwiftUI
import Observation

struct SavedShortcut: Codable, Identifiable, Equatable {
    var id: String
    var title: String?
    var codes: [String]

    static let maxKeys = 4
    private static let modifiers: Set<String> = ["ControlLeft", "ControlRight", "ShiftLeft", "ShiftRight",
                                                 "AltLeft", "AltRight", "MetaLeft", "MetaRight"]

    var isCustom: Bool { id.hasPrefix("custom:") }

    var isValid: Bool { !codes.isEmpty && codes.count <= Self.maxKeys && codes.allSatisfy(Self.isKey) }

    func label() -> String { title ?? L.t(id) }

    static func custom() -> SavedShortcut { SavedShortcut(id: "custom:\(UUID().uuidString)", title: nil, codes: []) }

    static func isKey(_ code: String) -> Bool {
        (1...32).contains(code.count) && code.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber) }
    }

    static func ordered(_ codes: [String]) -> [String] {
        codes.filter { modifiers.contains($0) } + codes.filter { !modifiers.contains($0) }
    }
}

enum ShortcutProfiles {
    static func supports(_ os: OsKind) -> Bool { os == .mac || os == .windows || os == .linux }

    static func defaults(for os: OsKind) -> [SavedShortcut] {
        let items: [(String, [String])]
        switch os {
        case .mac:
            items = [("combo_cmd_tab", ["MetaLeft", "Tab"]), ("combo_spotlight", ["MetaLeft", "Space"]),
                     ("combo_mission_control", ["ControlLeft", "ArrowUp"]), ("combo_cmd_w", ["MetaLeft", "KeyW"]),
                     ("combo_cmd_q", ["MetaLeft", "KeyQ"]), ("combo_force_quit", ["MetaLeft", "AltLeft", "Escape"]),
                     ("combo_lock_mac", ["ControlLeft", "MetaLeft", "KeyQ"]), ("combo_screenshot_mac", ["MetaLeft", "ShiftLeft", "Digit5"]),
                     ("combo_copy_mac", ["MetaLeft", "KeyC"]), ("combo_paste_mac", ["MetaLeft", "KeyV"]),
                     ("combo_undo_mac", ["MetaLeft", "KeyZ"])]
        case .windows:
            items = [("combo_ctrl_alt_del", ["ControlLeft", "AltLeft", "Delete"]), ("combo_alt_tab", ["AltLeft", "Tab"]),
                     ("combo_win", ["MetaLeft"]), ("combo_win_d", ["MetaLeft", "KeyD"]),
                     ("combo_win_e", ["MetaLeft", "KeyE"]), ("combo_win_l", ["MetaLeft", "KeyL"]),
                     ("combo_alt_f4", ["AltLeft", "F4"]), ("combo_task_manager", ["ControlLeft", "ShiftLeft", "Escape"]),
                     ("combo_copy", ["ControlLeft", "KeyC"]), ("combo_paste", ["ControlLeft", "KeyV"]),
                     ("combo_undo", ["ControlLeft", "KeyZ"]), ("combo_print_screen", ["PrintScreen"])]
        case .linux:
            items = [("combo_ctrl_alt_del", ["ControlLeft", "AltLeft", "Delete"]), ("combo_alt_tab", ["AltLeft", "Tab"]),
                     ("combo_alt_f4", ["AltLeft", "F4"]), ("combo_copy", ["ControlLeft", "KeyC"]),
                     ("combo_paste", ["ControlLeft", "KeyV"]), ("combo_undo", ["ControlLeft", "KeyZ"]),
                     ("combo_print_screen", ["PrintScreen"])]
        case .android, .ios, .unknown:
            items = []
        }
        return items.map { SavedShortcut(id: $0.0, title: nil, codes: $0.1) }
    }

    static func merge(_ saved: [SavedShortcut]?, for os: OsKind) -> [SavedShortcut] {
        let presets = defaults(for: os)
        guard let saved else { return presets }
        let ids = Set(presets.map(\.id))
        let kept = saved.filter { ($0.isCustom || ids.contains($0.id)) && $0.isValid }
        let have = Set(kept.map(\.id))
        return kept + presets.filter { !have.contains($0.id) }
    }
}

@Observable final class ShortcutStore {
    static let shared = ShortcutStore()
    private static let file = "shortcuts.json"

    private(set) var profiles: [String: [SavedShortcut]]

    init() {
        profiles = SharedStore.read(Self.file, as: [String: [SavedShortcut]].self) ?? [:]
    }

    func list(for os: OsKind) -> [SavedShortcut] { ShortcutProfiles.merge(profiles[os.rawValue], for: os) }

    func save(_ items: [SavedShortcut], for os: OsKind) {
        profiles[os.rawValue] = items
        SharedStore.write(Self.file, profiles)
    }

    func upsert(_ item: SavedShortcut, for os: OsKind) {
        var items = list(for: os)
        if let i = items.firstIndex(where: { $0.id == item.id }) { items[i] = item } else { items.append(item) }
        save(items, for: os)
    }

    func move(_ index: Int, by offset: Int, for os: OsKind) {
        var items = list(for: os)
        let to = index + offset
        guard items.indices.contains(index), items.indices.contains(to) else { return }
        items.swapAt(index, to)
        save(items, for: os)
    }

    func delete(_ item: SavedShortcut, for os: OsKind) {
        guard item.isCustom else { return }
        save(list(for: os).filter { $0.id != item.id }, for: os)
    }
}

struct ShortcutEditor: View {
    let original: SavedShortcut
    let os: OsKind
    let save: (SavedShortcut) -> Void
    let close: (() -> Void)?
    @Environment(\.dismiss) private var dismiss
    @State private var title: String
    @State private var codes: [String]
    @State private var picking = false

    init(shortcut: SavedShortcut, os: OsKind, save: @escaping (SavedShortcut) -> Void,
         close: (() -> Void)? = nil) {
        original = shortcut
        self.os = os
        self.save = save
        self.close = close
        _title = State(initialValue: shortcut.title ?? (shortcut.isCustom ? "" : L.t(shortcut.id)))
        _codes = State(initialValue: shortcut.codes)
    }

    private var name: String { title.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func keysLabel(_ codes: [String]) -> String {
        codes.map { GameItem.keyLabel($0, os: os) }.joined(separator: " + ")
    }

    var body: some View {
        NavigationStack {
            Form {
                TextField(L.t("shortcut_name"), text: $title)
                Button {
                    picking = true
                } label: {
                    HStack {
                        Text(L.t("shortcut_keys"))
                        Spacer()
                        Text(codes.isEmpty ? L.t("shortcut_pick") : keysLabel(codes))
                            .foregroundStyle(Theme.sub)
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Theme.bg)
            .navigationTitle(L.t(original.codes.isEmpty ? "shortcut_add" : "shortcut_edit"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(L.t("cancel")) { finish() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button(L.t("ok")) {
                        var item = original
                        item.title = !original.isCustom && name == L.t(original.id) ? nil : name
                        item.codes = codes
                        save(item)
                        finish()
                    }
                    .disabled(name.isEmpty || codes.isEmpty)
                }
            }
        }
        .sheet(isPresented: $picking) {
            KeyPicker(initial: codes, os: os, keyboardOnly: true, maxKeys: SavedShortcut.maxKeys) { picked in
                let ordered = SavedShortcut.ordered(picked)
                codes = ordered
                if name.isEmpty { title = keysLabel(ordered) }
            }
        }
        .preferredColorScheme(.dark)
    }

    private func finish() {
        if let close { close() } else { dismiss() }
    }
}
