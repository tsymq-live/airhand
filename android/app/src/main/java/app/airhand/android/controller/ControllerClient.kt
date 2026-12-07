package app.airhand.android.controller

import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import app.airhand.android.AirhandApp
import app.airhand.android.core.Native
import app.airhand.android.core.Problem
import app.airhand.android.core.ServerState
import app.airhand.android.data.SettingsStore
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import kotlin.concurrent.thread

class ControllerClient(private val settings: SettingsStore) {
    private val lock = Any()

    @Volatile
    private var handle = 0L
    private var foreground = false
    private var users = 0
    private val main = Handler(Looper.getMainLooper())
    private val stopLater = Runnable {
        synchronized(lock) {
            if (!foreground && users == 0) stopLocked()
        }
    }

    private val _server = MutableStateFlow<ServerState>(ServerState.Connecting)
    val server: StateFlow<ServerState> = _server.asStateFlow()

    private val _hostOnline = MutableSharedFlow<String>(extraBufferCapacity = 16)

    val hostOnline: SharedFlow<String> = _hostOnline.asSharedFlow()

    @Volatile var authTokenProvider: (() -> String?)? = null
    @Volatile var onServerMeta: ((apiUrl: String?, userId: String?, username: String?) -> Unit)? = null
    @Volatile var onDeviceStatus: ((deviceId: String, code: String, online: Boolean, name: String, os: String) -> Unit)? = null

    fun setForeground(fg: Boolean) = synchronized(lock) {
        foreground = fg
        if (fg) {
            main.removeCallbacks(stopLater)
            startLocked()
        } else if (users == 0) {
            main.removeCallbacks(stopLater)
            main.postDelayed(stopLater, IDLE_STOP_MS)
        }
    }

    fun acquire() = synchronized(lock) {
        users++
        main.removeCallbacks(stopLater)
        startLocked()
    }

    fun release() = synchronized(lock) {
        users = (users - 1).coerceAtLeast(0)
        if (users == 0 && !foreground) {
            main.removeCallbacks(stopLater)
            main.postDelayed(stopLater, IDLE_STOP_MS)
        }
    }

    fun restart() = synchronized(lock) {
        stopLocked()
        if (foreground || users > 0) startLocked()
    }

    private fun startLocked() {
        if (handle != 0L) return
        val s = settings.value
        val cfg = JSONObject()
            .put("server", s.server)
            .put("fingerprint", s.fingerprint)
            .put("trust", s.trustJson())
            .put("trusts", s.trustsJson())
            .put("name", settings.deviceName())
            .put("os", osName())
            .put("identity", settings.identity())
            .put("authToken", authTokenProvider?.invoke()?.takeIf { it.isNotBlank() } ?: JSONObject.NULL)
        val h = try {
            Native.ctlStart(cfg.toString())
        } catch (e: IllegalArgumentException) {
            Log.w(TAG, "can't start the controller: ${e.message}")
            _server.value = ServerState.Disconnected(Problem("failed", e.message))
            return
        }
        handle = h
        _server.value = ServerState.Connecting
        thread(name = "airhand-ctl-events", isDaemon = true) { pump(h) }
    }

    fun setAuthToken(token: String?) {
        val h = synchronized(lock) { handle }
        if (h != 0L) {
            Native.ctlCall(
                h,
                JSONObject()
                    .put("cmd", "setAuthToken")
                    .put("token", token?.takeIf { it.isNotBlank() } ?: JSONObject.NULL)
                    .toString(),
            )
        }
    }

    private fun stopLocked() {
        val h = handle
        if (h == 0L) return
        handle = 0L
        Native.ctlStop(h)
        _server.value = ServerState.Connecting
    }

    private fun pump(h: Long) {
        while (handle == h) {
            val text = Native.ctlPollEvent(h, 500) ?: continue
            val e = runCatching { JSONObject(text) }.getOrNull() ?: continue
            when (e.optString("type")) {
                "server" -> if (handle == h) _server.value = ServerState.parse(e.getJSONObject("state"))
                "hostOnline" -> _hostOnline.tryEmit(e.optInt("code").toString())
                "serverMeta" -> if (handle == h) {
                    val apiUrl = if (e.isNull("apiUrl")) null else e.optString("apiUrl").takeIf { it.isNotEmpty() }
                    val acc = e.optJSONObject("account")
                    val userId = acc?.takeIf { !it.isNull("userId") }?.optString("userId")?.takeIf { it.isNotEmpty() }
                    val username = acc?.takeIf { !it.isNull("username") }?.optString("username")?.takeIf { it.isNotEmpty() }
                    onServerMeta?.invoke(apiUrl, userId, username)
                }
                "deviceStatus" -> if (handle == h) {
                    val deviceId = if (e.isNull("deviceId")) "" else e.optString("deviceId", "")
                    val c = e.optInt("code", 0)
                    val code = if (c > 0) "%06d".format(c) else ""
                    val online = e.optBoolean("online", false)
                    val name = if (e.isNull("name")) "" else e.optString("name", "")
                    val os = if (e.isNull("os")) "" else e.optString("os", "")
                    onDeviceStatus?.invoke(deviceId, code, online, name, os)
                }
                "serverTrust" -> settings.learnTrust(e.optString("server"), e.optString("fp"))
                "identity" -> settings.learnIdentity(e.optString("key"))
            }
        }
    }

    fun handle(): Long = handle

    companion object {
        private const val TAG = "airhand"
        private const val IDLE_STOP_MS = 60_000L

        fun formatOsName(release: String, isTv: Boolean, isTablet: Boolean): String {
            val prefix = when {
                isTv -> "Android TV"
                isTablet -> "Android Tablet"
                else -> "Android"
            }
            val ver = release.trim()
            return if (ver.isEmpty()) prefix else "$prefix $ver"
        }

        fun osName(context: Context? = runCatching { AirhandApp.instance }.getOrNull()): String = formatOsName(
            release = Build.VERSION.RELEASE ?: "",
            isTv = context != null && AirhandApp.isTv(context),
            isTablet = context != null && AirhandApp.isTablet(context),
        )
    }
}
