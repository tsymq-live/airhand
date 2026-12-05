package app.airhand.android.controller

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.core.Codec
import app.airhand.android.core.Native
import app.airhand.android.core.OsKind
import app.airhand.android.core.Problem
import app.airhand.android.core.Quality
import app.airhand.android.core.ServerState
import app.airhand.android.core.optStringOrNull
import app.airhand.android.data.Settings
import app.airhand.android.ui.terminal.TerminalWebView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import kotlin.concurrent.thread

class TerminalSession(
    private val app: AirhandApp,
    val code: String,
    pairing: String? = null,
    knownHostKey: String? = null,
    knownResume: String? = null,
) : TerminalWebView.Listener {
    enum class TermState { OPENING, OPEN, EXITED, FAILED }

    data class TermError(val error: String, val detail: String?)

    enum class Gesture { TAP, LONG_PRESS, BELL }

    private val client = app.controller
    private val main = Handler(Looper.getMainLooper())
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    private val _phase = MutableStateFlow<RemoteSession.Phase>(RemoteSession.Phase.Connecting)
    val phase: StateFlow<RemoteSession.Phase> = _phase.asStateFlow()

    private val saved = app.devices.get(code)
    val hostName = MutableStateFlow(saved?.title() ?: "")
    val hostOs = MutableStateFlow(saved?.hostOs ?: "")

    val platform = MutableStateFlow(OsKind.UNKNOWN)

    val rttMs = MutableStateFlow<Float?>(null)

    val safety = MutableStateFlow<String?>(null)
    val guestThrottled = MutableStateFlow(false)
    val termState = MutableStateFlow(TermState.OPENING)

    val exitCode = MutableStateFlow<Int?>(null)
    val termError = MutableStateFlow<TermError?>(null)
    val fontSize = MutableStateFlow(app.settings.value.terminalFont)

    private val _gestures = MutableSharedFlow<Gesture>(extraBufferCapacity = 8)
    val gestures: SharedFlow<Gesture> = _gestures.asSharedFlow()

    private val _web = MutableStateFlow(TerminalWebView(app, fontSize.value, this))

    val webView: StateFlow<TerminalWebView> = _web.asStateFlow()
    private val web: TerminalWebView get() = _web.value

    @Volatile
    private var resume: String? = knownResume ?: saved?.resume

    @Volatile
    private var hostKey: String? = knownHostKey ?: saved?.hostKey

    @Volatile
    private var pairing: String? = pairing

    @Volatile
    private var handle = 0L

    @Volatile
    private var sid = -1

    @Volatile
    private var closed = false
    private var connectedOnce = false
    private val wake = Object()
    private var woken = false

    private var termId = 0

    private var token: String? = null

    private var received = 0L

    private var cols = 0
    private var rows = 0
    private var openTimeout: Runnable? = null

    fun start() {
        scope.launch { client.hostOnline.collect { if (it == code) signal() } }
        scope.launch {
            var was: ServerState? = null
            client.server.collect {
                if (it is ServerState.Connected && was !is ServerState.Connected) signal()
                was = it
            }
        }
        thread(name = "airhand-terminal") { run() }
    }

    private fun signal() = synchronized(wake) {
        woken = true
        wake.notifyAll()
    }

    private fun sleep(ms: Long) = synchronized(wake) {
        if (!woken && !closed) wake.wait(ms)
        woken = false
    }

    private fun ui(f: () -> Unit) {
        main.post { if (!closed) f() }
    }

    private fun run() {
        client.acquire()
        try {
            var attempts = 0
            while (!closed) {
                val serverProblem = waitServer(if (connectedOnce) Long.MAX_VALUE else FIRST_SERVER_WAIT_MS)
                if (closed) break
                if (serverProblem != null) {
                    _phase.value = RemoteSession.Phase.Failed(serverProblem)
                    break
                }
                val h = client.handle()
                val cmd = Commands.connect(code, resume, SETTINGS, hostKey, pairing, terminal = true)
                val r = runCatching { JSONObject(Native.ctlCall(h, cmd.toString())) }
                    .getOrElse { JSONObject().put("err", JSONObject().put("kind", "failed").put("detail", it.toString())) }
                if (closed) {
                    r.optJSONObject("ok")?.let { Native.ctlCall(h, Commands.disconnect(it.getInt("sid")).toString()) }
                    break
                }
                val ok = r.optJSONObject("ok")
                if (ok != null) {
                    attempts = 0
                    onConnected(h, ok)
                    val end = pump(h, ok.getInt("sid")) ?: break
                    sid = -1
                    rttMs.value = null
                    if (closed) break
                    if (!end.second) {
                        if (end.first.kind == "kicked" || end.first.kind == "codeChanged") {
                            resume = null
                            ui { token = null }
                        }
                        _phase.value = RemoteSession.Phase.Ended(end.first)
                        break
                    }
                    _phase.value = RemoteSession.Phase.Reconnecting(end.first)
                    sleep(RETRY_MS)
                    continue
                }
                val p = Problem.parse(r.optJSONObject("err"))
                attempts++
                when (p.kind) {
                    "hostOffline" -> {
                        _phase.value = RemoteSession.Phase.WaitingHost(p)
                        sleep(OFFLINE_RECHECK_MS)
                    }
                    "kicked" -> {
                        val retryPlain = resume != null && !connectedOnce
                        resume = null
                        if (retryPlain) continue
                        _phase.value = if (connectedOnce) RemoteSession.Phase.Ended(p) else RemoteSession.Phase.Failed(p)
                        break
                    }
                    "notConnected", "serverTimeout", "serverLost" -> {
                        if (!connectedOnce && attempts >= 3) {
                            _phase.value = RemoteSession.Phase.Failed(p)
                            break
                        }
                        if (connectedOnce) _phase.value = RemoteSession.Phase.Reconnecting(p)
                        sleep(RETRY_MS * 2)
                    }
                    else -> {
                        _phase.value = if (connectedOnce) RemoteSession.Phase.Ended(p) else RemoteSession.Phase.Failed(p)
                        break
                    }
                }
            }
        } catch (e: Exception) {
            Log.e(TAG, "terminal thread failed", e)
            _phase.value = RemoteSession.Phase.Failed(Problem("failed", e.toString()))
        } finally {
            client.release()
            if (closed) _phase.value = RemoteSession.Phase.Closed
        }
    }

    private fun waitServer(limitMs: Long): Problem? {
        val start = SystemClock.elapsedRealtime()
        while (!closed) {
            when (val s = client.server.value) {
                is ServerState.Connected -> if (client.handle() != 0L) return null
                is ServerState.Disconnected -> {
                    if (!connectedOnce && s.reason.kind in listOf("incompatible", "certMismatch", "failed")) return s.reason
                    if (SystemClock.elapsedRealtime() - start > limitMs) return s.reason
                }
                else -> if (SystemClock.elapsedRealtime() - start > limitMs) return Problem("serverTimeout")
            }
            Thread.sleep(100)
        }
        return null
    }

    private fun onConnected(h: Long, ok: JSONObject) {
        handle = h
        sid = ok.getInt("sid")
        resume = Resume.fromJson(ok.optJSONArray("resume")) ?: resume
        ok.optString("hostKey").takeIf { it.isNotBlank() }?.let { hostKey = it }
        guestThrottled.value = ok.optBoolean("guestThrottled", false)
        safety.value = ok.optString("safety").takeIf { it.isNotBlank() }
        pairing = null
        val name = ok.optString("hostName")
        val os = ok.optString("hostOs")
        if (name.isNotBlank() && saved?.alias.isNullOrBlank()) hostName.value = name
        if (os.isNotBlank()) hostOs.value = os
        app.devices.connected(code, name, os, resume ?: "", hostKey)
        app.account.syncSavedToCloudAsync(code, name, os, hostKey, resume)
        connectedOnce = true
        _phase.value = RemoteSession.Phase.Live
        ui { openTerminal() }
        Log.i(TAG, "terminal session connected to $code ($name, $os)")
    }

    private fun pump(h: Long, sid: Int): Pair<Problem, Boolean>? {
        var quickNulls = 0
        while (!closed) {
            if (client.handle() != h) return Problem("serverLost", "connection restarted") to true
            val t0 = SystemClock.elapsedRealtime()
            val b = Native.ctlPollSession(h, sid, 250)
            if (b == null) {
                if (SystemClock.elapsedRealtime() - t0 < 50 && ++quickNulls > 20) return Problem("sessionEnded") to true
                continue
            }
            quickNulls = 0
            if (b.isEmpty() || b[0] != '{'.code.toByte()) continue
            val e = runCatching { JSONObject(String(b, Charsets.UTF_8)) }.getOrNull() ?: continue
            if (e.optString("type") == "closed") {
                Native.ctlCall(h, Commands.disconnect(sid).toString())
                return Problem.parse(e.optJSONObject("reason")) to e.optBoolean("retry", true)
            }
            handleEvent(e)
        }
        return null
    }

    private fun handleEvent(e: JSONObject) {
        when (e.optString("type")) {
            "hello" -> {
                val p = OsKind.fromWire(e.optString("platform"))
                val name = e.optString("hostname")
                ui {
                    platform.value = p
                    web.call("windows", p == OsKind.WINDOWS)
                    if (name.isNotBlank() && saved?.alias.isNullOrBlank()) hostName.value = name
                }
            }
            "stats" -> rttMs.value = if (e.isNull("rttMs")) null else e.optDouble("rttMs").toFloat()
            "terminalOpened" -> {
                val term = e.optInt("term")
                val tok = e.optString("token")
                val offset = e.optLong("offset")
                val resumed = e.optBoolean("resumed")
                ui { onOpened(term, tok, offset, resumed) }
            }
            "terminalOutput" -> {
                val term = e.optInt("term")
                val data = e.optString("data")
                val bytes = e.optLong("bytes")
                ui { onOutput(term, data, bytes) }
            }
            "terminalExited" -> {
                val term = e.optInt("term")
                val c = if (e.isNull("code")) null else e.optInt("code")
                ui { onExited(term, c) }
            }
            "terminalFailed" -> {
                val term = e.optInt("term")
                val err = TermError(e.optString("error").ifBlank { "unavailable" }, e.optStringOrNull("detail"))
                ui { onFailed(term, err) }
            }
        }
    }

    private fun openTerminal() {
        if (sid < 0) return
        if (termState.value == TermState.EXITED || termState.value == TermState.FAILED) return
        termState.value = TermState.OPENING
        termId++
        val id = termId
        val (c, r) = size()
        val t = token
        Log.d(TAG, "terminal $id: opening ${c}x$r${if (t != null) " (resuming from $received)" else ""}")
        command { Commands.terminalOpen(it, id, c, r, t?.let { tok -> tok to received }) }
        openTimeout?.let(main::removeCallbacks)
        val timeout = Runnable {
            if (termId != id || termState.value != TermState.OPENING || sid < 0) return@Runnable
            termError.value = TermError("unavailable", "no answer (the remote Airhand may be too old for terminals)")
            termState.value = TermState.FAILED
        }
        openTimeout = timeout
        main.postDelayed(timeout, OPEN_TIMEOUT_MS)
    }

    private fun size(): Pair<Int, Int> {
        if (cols > 0 && rows > 0) return cols to rows
        val dm = app.resources.displayMetrics
        val w = dm.widthPixels / dm.density
        val h = dm.heightPixels / dm.density
        val font = fontSize.value.toFloat()
        return ((w - 8) / (font * 0.6f)).toInt().coerceIn(20, 500) to ((h - 170) / (font * 1.3f)).toInt().coerceIn(5, 300)
    }

    private fun onOpened(term: Int, tok: String, offset: Long, resumed: Boolean) {
        if (term != termId) return
        if (resumed && offset > received) {
            web.call("note", app.getString(R.string.terminal_gap))
        } else if (!resumed && token != null) {
            web.call("note", app.getString(R.string.terminal_new_shell))
        }
        openTimeout?.let(main::removeCallbacks)
        token = tok
        received = offset
        web.call("begin", termId, offset)
        termState.value = TermState.OPEN
        sendResize()
    }

    private fun onOutput(term: Int, data: String, bytes: Long) {
        if (term != termId) return
        received += bytes
        web.call("write", data, received, termId)
    }

    private fun onExited(term: Int, c: Int?) {
        if (term != termId) return
        exitCode.value = c
        termState.value = TermState.EXITED
        token = null
    }

    private fun onFailed(term: Int, err: TermError) {
        if (term != termId) return
        openTimeout?.let(main::removeCallbacks)
        if (err.error == "expired" && token != null) {
            token = null
            web.call("note", app.getString(R.string.terminal_expired))
            openTerminal()
            return
        }
        termError.value = err
        termState.value = TermState.FAILED
    }

    fun restart() {
        token = null
        exitCode.value = null
        termError.value = null
        termState.value = TermState.OPENING
        web.call("reset")
        openTerminal()
    }

    private fun sendResize() {
        if (sid < 0 || termState.value != TermState.OPEN || cols <= 0 || rows <= 0) return
        val id = termId
        val (c, r) = cols to rows
        Log.d(TAG, "terminal $id: ${c}x$r")
        command { Commands.terminalResize(it, id, c, r) }
    }

    override fun onReady(cols: Int, rows: Int, measured: Boolean) {
        if (measured) onSize(cols, rows)
    }

    override fun onData(data: String) {
        if (sid < 0 || termState.value != TermState.OPEN) return
        val id = termId
        for (part in chunks(data, INPUT_CHUNK)) command { Commands.terminalInput(it, id, part) }
    }

    override fun onSize(cols: Int, rows: Int) {
        if (cols <= 0 || rows <= 0) return
        this.cols = cols
        this.rows = rows
        if (redraw && rows > 1 && sid >= 0 && termState.value == TermState.OPEN) {
            redraw = false
            val id = termId
            command { Commands.terminalResize(it, id, cols, rows - 1) }
        }
        sendResize()
    }

    override fun onAck(term: Int, offset: Long) {
        if (term != termId || sid < 0 || termState.value != TermState.OPEN) return
        command { Commands.terminalAck(it, term, offset) }
    }

    override fun onTap() {
        _gestures.tryEmit(Gesture.TAP)
    }

    override fun onLongPress() {
        _gestures.tryEmit(Gesture.LONG_PRESS)
    }

    override fun onFont(size: Int) {
        val s = size.coerceIn(Settings.TERMINAL_FONT_MIN, Settings.TERMINAL_FONT_MAX)
        fontSize.value = s
        if (app.settings.value.terminalFont != s) app.updateSettings { it.copy(terminalFont = s) }
    }

    override fun onBell() {
        _gestures.tryEmit(Gesture.BELL)
    }

    override fun onGone() {
        if (closed) return
        Log.w(TAG, "the terminal page is gone, starting a new one")
        val old = web
        _web.value = TerminalWebView(app, fontSize.value, this)
        old.release()
        web.call("windows", platform.value == OsKind.WINDOWS)
        web.call("inset", inset)
        web.call("note", app.getString(R.string.terminal_redrawn))
        web.call("begin", termId, received)
        if (sid >= 0 && termState.value == TermState.OPEN) {
            val (id, at) = termId to received
            command { Commands.terminalAck(it, id, at) }
            redraw = true
        }
    }

    private var redraw = false

    fun key(name: String, ctrl: Boolean = false, alt: Boolean = false, shift: Boolean = false) =
        web.call("key", name, mods(ctrl, alt, shift))

    fun text(s: String, ctrl: Boolean = false, alt: Boolean = false) {
        if (s.isNotEmpty()) web.call("text", s, mods(ctrl, alt, false))
    }

    fun paste(s: String) {
        if (s.isEmpty()) return
        web.call("paste", if (s.length <= MAX_PASTE) s else s.substring(0, cut(s, MAX_PASTE)))
    }

    fun setFont(size: Int) {
        val s = size.coerceIn(Settings.TERMINAL_FONT_MIN, Settings.TERMINAL_FONT_MAX)
        web.call("font", s)
        onFont(s)
    }

    fun setInset(dp: Int) {
        if (dp == inset) return
        inset = dp
        web.call("inset", dp)
    }

    private var inset = 0

    fun scrollToBottom() = web.call("bottom")

    fun copyText(done: (String) -> Unit) = web.copyText(COPY_LINES, done)

    private fun mods(ctrl: Boolean, alt: Boolean, shift: Boolean): JSONObject =
        JSONObject().put("ctrl", ctrl).put("alt", alt).put("shift", shift)

    private fun command(make: (sid: Int) -> JSONObject) {
        val h = handle
        val s = sid
        if (h == 0L || s < 0 || closed) return
        val cmd = make(s)
        val r = Native.ctlCall(h, cmd.toString())
        if (r.contains("\"err\"")) Log.w(TAG, "${cmd.optString("cmd")} failed: $r")
    }

    fun retryNow() = signal()

    fun close() {
        if (closed) return
        val (h, s, id) = Triple(handle, sid, termId)
        closed = true
        signal()
        openTimeout?.let(main::removeCallbacks)
        if (h != 0L && s >= 0) {
            thread(name = "airhand-close") {
                Native.ctlCall(h, Commands.terminalClose(s, id).toString())
                Native.ctlCall(h, Commands.disconnect(s).toString())
            }
        }
        scope.cancel()
        web.release()
        if (_phase.value !is RemoteSession.Phase.Failed) _phase.value = RemoteSession.Phase.Closed
    }

    companion object {
        private const val TAG = "airhand"
        private const val FIRST_SERVER_WAIT_MS = 12_000L
        private const val RETRY_MS = 800L
        private const val OFFLINE_RECHECK_MS = 60_000L

        private const val OPEN_TIMEOUT_MS = 15_000L

        const val MAX_PASTE = 512 * 1024

        private const val INPUT_CHUNK = 64 * 1024

        private const val COPY_LINES = 2000

        private val SETTINGS = Quality(30, 4000, 1080, true, Codec.H264)

        fun cut(s: String, max: Int): Int {
            if (max >= s.length) return s.length
            if (max <= 0) return 0
            return if (Character.isHighSurrogate(s[max - 1]) && Character.isLowSurrogate(s[max])) max - 1 else max
        }

        fun chunks(s: String, max: Int): List<String> {
            val out = ArrayList<String>()
            var i = 0
            while (i < s.length) {
                var n = cut(s.substring(i), max)
                if (n == 0) n = minOf(2, s.length - i)
                out += s.substring(i, i + n)
                i += n
            }
            return out
        }
    }
}
