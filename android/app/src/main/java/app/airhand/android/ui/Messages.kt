package app.airhand.android.ui

import android.content.Context
import android.text.format.DateUtils
import androidx.annotation.StringRes
import app.airhand.android.R
import app.airhand.android.controller.RemoteMic
import app.airhand.android.core.GamepadSupport
import app.airhand.android.core.MicState
import app.airhand.android.core.Notice
import app.airhand.android.core.OsKind
import app.airhand.android.core.Problem
import app.airhand.android.core.ServerState
import app.airhand.android.core.UpdateProblem
import app.airhand.android.core.UpdateState
import app.airhand.android.core.Updater

object Messages {
    internal fun micHint(ctx: Context, mic: RemoteMic.Status): String {
        val res = when (mic.failure) {
            RemoteMic.Failure.DENIED -> R.string.mic_denied
            RemoteMic.Failure.NO_ENCODER -> R.string.mic_no_encoder
            RemoteMic.Failure.RECORDING -> R.string.mic_record_failed
            RemoteMic.Failure.REMOTE, null -> when (mic.host) {
                MicState.READY -> when {
                    mic.failure != null -> R.string.mic_stopped
                    mic.live -> R.string.mic_live
                    mic.enabled -> R.string.mic_starting
                    else -> R.string.mic_desc
                }
                MicState.PREPARING -> R.string.mic_preparing
                MicState.BUSY -> R.string.mic_busy
                MicState.NO_DRIVER -> R.string.mic_no_driver
                MicState.FAILED, MicState.SETUP_FAILED -> if (mic.detail.isNullOrBlank()) R.string.mic_unavailable else R.string.mic_failed
                MicState.NO_DEVICE, MicState.STEAM_MISSING, MicState.UNSUPPORTED -> R.string.mic_unavailable
            }
        }
        return ctx.getString(res, mic.detail.orEmpty())
    }

    fun gamepadHint(ctx: Context, state: GamepadSupport, os: OsKind, detail: String?): String = when (state) {
        GamepadSupport.READY -> ctx.getString(R.string.gamepad_ready)
        GamepadSupport.NO_DRIVER -> ctx.getString(
            if (os == OsKind.LINUX) R.string.gamepad_no_driver_linux else R.string.gamepad_no_driver_windows,
        )
        GamepadSupport.NO_PERMISSION -> ctx.getString(R.string.gamepad_no_permission)
        GamepadSupport.FAILED -> ctx.getString(R.string.gamepad_failed, detail ?: "—")
        GamepadSupport.UNSUPPORTED -> ctx.getString(
            if (os == OsKind.MAC) R.string.gamepad_unsupported_mac else R.string.gamepad_unsupported,
        )
    }

    @StringRes
    fun problemRes(p: Problem): Int? = when (p.kind) {
        "serverUnreachable" -> R.string.problem_server_unreachable
        "certMismatch" -> R.string.problem_cert_mismatch
        "incompatible" -> if ((p.server ?: 0) > (p.client ?: 0)) R.string.problem_incompatible_update_app
        else R.string.problem_incompatible_update_server
        "serverLost" -> R.string.problem_server_lost
        "notConnected" -> R.string.problem_not_connected
        "invalidCode" -> R.string.problem_invalid_code
        "codeNotFound" -> R.string.problem_code_not_found
        "rateLimited" -> R.string.problem_rate_limited
        "hostBusy" -> R.string.problem_host_busy
        "serverTimeout" -> R.string.problem_server_timeout
        "hostOffline" -> R.string.problem_host_offline
        "guestRelayDisabled" -> R.string.problem_guest_relay_disabled
        "sessionLimitReached" -> R.string.problem_session_limit_reached
        "hostKeyChanged" -> R.string.problem_host_key_changed
        "pairingRequired" -> R.string.problem_pairing_required
        "pairingFailed" -> R.string.problem_pairing_failed
        "pairingUnavailable" -> R.string.problem_pairing_unavailable
        "peerIncompatible" -> if ((p.peer ?: 0) > (p.ours ?: 0)) R.string.problem_peer_incompatible_update_app
        else R.string.problem_peer_incompatible_update_peer
        "terminalUnavailable" -> R.string.problem_terminal_unavailable
        "applicationUnavailable" -> R.string.problem_application_unavailable
        "deviceActionUnavailable" -> R.string.device_action_unavailable
        "deviceActionFailed" -> R.string.device_action_failed
        "deviceActionUnknown" -> R.string.device_action_unknown
        "remoteControlDisabled" -> R.string.problem_remote_control_disabled
        "doNotDisturb" -> R.string.problem_do_not_disturb
        "hostEnded" -> R.string.problem_host_ended
        "hostUnresponsive" -> R.string.problem_host_unresponsive
        "kicked" -> R.string.problem_kicked
        "codeChanged" -> R.string.problem_code_changed
        "sessionEnded" -> R.string.problem_session_ended
        "noSession" -> R.string.problem_no_session
        "noClipboardText" -> R.string.problem_no_clipboard_text
        "failed" -> R.string.problem_failed
        else -> null
    }

    @StringRes
    fun termErrorRes(error: String): Int = when (error) {
        "noUser" -> R.string.terminal_error_no_user
        "tooMany" -> R.string.terminal_error_too_many
        "expired" -> R.string.terminal_error_expired
        "spawnFailed" -> R.string.terminal_error_spawn_failed
        else -> R.string.terminal_error_unavailable
    }

    fun termError(ctx: Context, error: String, detail: String?): String = ctx.getString(termErrorRes(error), detail ?: "—")

    fun problem(ctx: Context, p: Problem): String {
        val res = problemRes(p) ?: return ctx.getString(R.string.problem_failed, p.detail ?: p.kind)
        return ctx.getString(res, p.detail ?: "")
    }

    fun server(ctx: Context, s: ServerState): String = when (s) {
        ServerState.Connecting -> ctx.getString(R.string.server_connecting)
        ServerState.Connected -> ctx.getString(R.string.server_connected)
        is ServerState.Disconnected -> problem(ctx, s.reason)
    }

    @StringRes
    fun noticeRes(n: Notice, os: OsKind): Int? = when (n.kind) {
        "noDisplays" -> R.string.notice_no_displays
        "wayland" -> R.string.notice_wayland
        "captureFailed" -> R.string.notice_capture_failed
        "audioFailed" -> R.string.notice_audio_failed
        "missingPermissions" -> when {
            os == OsKind.ANDROID -> R.string.notice_android_no_input
            os == OsKind.LINUX -> if (n.screen) R.string.notice_wayland_waiting else R.string.notice_wayland_input
            n.screen && n.input -> R.string.notice_mac_no_screen_input
            n.input -> R.string.notice_mac_no_input
            else -> R.string.notice_mac_no_screen
        }
        "awdl" -> R.string.notice_mac_awdl
        "windowsToGo" -> R.string.notice_windows_to_go
        else -> null
    }

    fun forViewer(n: Notice): Notice? = when {
        n.kind == "awdl" || n.kind == "windowsToGo" -> null
        n.kind != "missingPermissions" -> n
        !n.screen -> null
        else -> n.copy(input = false)
    }

    fun notice(ctx: Context, n: Notice, os: OsKind): String {
        val res = noticeRes(n, os) ?: return n.kind
        return ctx.getString(res, n.detail ?: "")
    }

    fun updateProblem(ctx: Context, p: UpdateProblem): String = when (p) {
        is UpdateProblem.Network -> ctx.getString(R.string.update_problem_network, p.detail)
        UpdateProblem.Manifest -> ctx.getString(R.string.update_problem_manifest)
        UpdateProblem.Corrupted -> ctx.getString(R.string.update_problem_corrupted)
        UpdateProblem.Declined -> ctx.getString(R.string.update_problem_declined)
        UpdateProblem.Conflict -> ctx.getString(R.string.update_problem_conflict)
        is UpdateProblem.Install -> ctx.getString(R.string.update_problem_install, p.detail)
    }

    fun update(ctx: Context, s: UpdateState): String = when (s) {
        UpdateState.Idle -> ctx.getString(R.string.update_idle)
        UpdateState.Checking -> ctx.getString(R.string.update_checking)
        UpdateState.UpToDate -> ctx.getString(R.string.update_up_to_date, Updater.CURRENT.toString())
        is UpdateState.Available -> ctx.getString(
            if (s.release.prerelease) R.string.update_available_pre else R.string.update_available,
            s.release.version,
        )
        is UpdateState.Downloading -> ctx.getString(
            R.string.update_downloading,
            s.release.version,
            if (s.total > 0) (s.received * 100 / s.total).toInt().coerceIn(0, 100) else 0,
        )
        is UpdateState.Installing -> ctx.getString(R.string.update_installing, s.release.version)
        is UpdateState.Failed -> s.release?.let { ctx.getString(R.string.update_failed_install, it.version, updateProblem(ctx, s.problem)) }
            ?: ctx.getString(R.string.update_failed_check, updateProblem(ctx, s.problem))
    }

    fun ago(ctx: Context, t: Long): String =
        if (t <= 0) "" else DateUtils.getRelativeTimeSpanString(t, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS).toString()

    fun osLabel(ctx: Context, os: String): String = os.ifBlank { ctx.getString(R.string.unknown_device) }
}
