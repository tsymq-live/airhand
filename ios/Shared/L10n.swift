import Foundation

enum L {
    static let zh: Bool = (Locale.preferredLanguages.first ?? "en").lowercased().hasPrefix("zh")

    static func t(_ key: String) -> String {
        (zh ? zhTable[key] : enTable[key]) ?? enTable[key] ?? key
    }

    static func t(_ key: String, _ args: CVarArg...) -> String {
        String(format: t(key), arguments: args)
    }

    private final class BundleToken {}

    private static func loadTable(_ name: String) -> [String: String] {
        let bundle = Bundle(for: BundleToken.self)
        guard let url = bundle.url(forResource: name, withExtension: "json")
                ?? Bundle.main.url(forResource: name, withExtension: "json"),
              let data = try? Data(contentsOf: url),
              let dict = (try? JSONSerialization.jsonObject(with: data)) as? [String: String]
        else { return [:] }
        return dict
    }

    static let zhTable: [String: String] = loadTable("l10n-zh")
    static let enTable: [String: String] = loadTable("l10n-en")
}

enum Messages {
    static func termError(_ error: String, detail: String?) -> String {
        switch error {
        case "noUser": return L.t("terminal_error_no_user")
        case "tooMany": return L.t("terminal_error_too_many")
        case "expired": return L.t("terminal_error_expired")
        case "spawnFailed": return L.t("terminal_error_spawn_failed", detail ?? "—")
        default: return L.t("terminal_error_unavailable", detail ?? "—")
        }
    }

    static func problem(_ p: Problem) -> String {
        let d = p.detail ?? ""
        switch p.kind {
        case "serverUnreachable": return L.t("problem_server_unreachable", d)
        case "certMismatch": return L.t("problem_cert_mismatch")
        case "incompatible":
            return (p.server ?? 0) > (p.client ?? 0) ? L.t("problem_incompatible_update_app") : L.t("problem_incompatible_update_server")
        case "serverLost": return L.t("problem_server_lost", d)
        case "notConnected": return L.t("problem_not_connected")
        case "invalidCode": return L.t("problem_invalid_code")
        case "codeNotFound": return L.t("problem_code_not_found")
        case "rateLimited": return L.t("problem_rate_limited")
        case "hostBusy": return L.t("problem_host_busy")
        case "serverTimeout": return L.t("problem_server_timeout")
        case "hostOffline": return L.t("problem_host_offline")
        case "guestRelayDisabled": return L.t("problem_guest_relay_disabled")
        case "sessionLimitReached": return L.t("problem_session_limit_reached")
        case "hostKeyChanged": return L.t("problem_host_key_changed")
        case "pairingRequired": return L.t("problem_pairing_required")
        case "pairingFailed": return L.t("problem_pairing_failed")
        case "pairingUnavailable": return L.t("problem_pairing_unavailable")
        case "peerIncompatible":
            return (p.peer ?? 0) > (p.ours ?? 0) ? L.t("problem_peer_incompatible_update_app") : L.t("problem_peer_incompatible_update_peer")
        case "terminalUnavailable": return L.t("problem_terminal_unavailable")
        case "applicationUnavailable": return L.t("problem_application_unavailable")
        case "remoteControlDisabled": return L.t("problem_remote_control_disabled")
        case "doNotDisturb": return L.t("problem_do_not_disturb")
        case "hostEnded": return L.t("problem_host_ended")
        case "hostUnresponsive": return L.t("problem_host_unresponsive")
        case "kicked": return L.t("problem_kicked")
        case "codeChanged": return L.t("problem_code_changed")
        case "sessionEnded": return L.t("problem_session_ended")
        case "noSession": return L.t("problem_no_session")
        default: return L.t("problem_failed", d.isEmpty ? p.kind : d)
        }
    }

    static func notice(_ n: Notice, host: OsKind) -> String? {
        switch n.kind {
        case "noDisplays": return L.t("notice_no_displays")
        case "wayland": return L.t("notice_wayland")
        case "captureFailed": return L.t("notice_capture_failed", n.detail ?? "")
        case "audioFailed": return L.t("notice_audio_failed", n.detail ?? "")
        case "missingPermissions":
            if host == .android { return n.input ? L.t("notice_android_no_input") : nil }
            if host == .linux {
                if n.screen { return L.t("notice_wayland_waiting") }
                return n.input ? L.t("notice_wayland_input") : nil
            }
            if n.screen && n.input { return L.t("notice_mac_no_screen_input") }
            if n.input { return L.t("notice_mac_no_input") }
            if n.screen { return L.t("notice_mac_no_screen") }
            return nil
        case "awdl": return n.active ? L.t("notice_mac_awdl") : nil
        case "windowsToGo": return L.t("notice_windows_to_go")
        default: return nil
        }
    }
}
