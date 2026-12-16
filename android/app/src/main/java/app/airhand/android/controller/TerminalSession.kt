package app.airhand.android.controller

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import android.widget.Toast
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
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import kotlin.concurrent.thread

/**
 * 一台电脑一条连接。每个 Tab 有自己的伪终端、Rust 终端屏幕、输入状态和重连位置。
 * pump 在线程里驱动原生解析器；主线程只收到处理后的字节数、响铃和应答，不搬运输出文本。
 */
class TerminalSession(
    private val app: AirhandApp,
    val code: String,
    pairing: String? = null,
    knownHostKey: String? = null,
    knownResume: String? = null,
) {
    enum class TermState { OPENING, OPEN, EXITED, FAILED }

    data class TermError(val error: String, val detail: String?)

    enum class Gesture { TAP, LONG_PRESS, BELL }

    private val client = app.controller
    private val main = Handler(Looper.getMainLooper())
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    private val _phase = MutableStateFlow<RemoteSession.Phase>(RemoteSession.Phase.Connecting)
    val phase = _phase.asStateFlow()

    private val saved = app.devices.get(code)
    val hostName = MutableStateFlow(saved?.title() ?: "")
    val hostOs = MutableStateFlow(saved?.hostOs ?: "")

    val platform = MutableStateFlow(OsKind.UNKNOWN)

    val rttMs = MutableStateFlow<Float?>(null)

    val safety = MutableStateFlow<String?>(null)
    val guestThrottled = MutableStateFlow(false)
    val fontSize = MutableStateFlow(app.settings.value.terminalFont)
    var presented = false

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

    private var nextTerm = 0
    private var nextNumber = 1
    private val _active = MutableStateFlow(Tab(nextNumber, initialSize()))
    val active = _active.asStateFlow()
    private val _tabs = MutableStateFlow(listOf(active.value))
    val tabs = _tabs.asStateFlow()

    fun select(tab: Tab) {
        if (closed || tab !in tabs.value) return
        tab.unread.value = false
        _active.value = tab
    }

    fun addTab() {
        if (closed || phase.value != RemoteSession.Phase.Live || tabs.value.size >= MAX_TABS) return
        val tab = Tab(++nextNumber, active.value.size)
        _tabs.value += tab
        select(tab)
        tab.open()
    }

    fun closeTab(tab: Tab) {
        val index = tabs.value.indexOf(tab)
        if (index < 0 || closed) return
        if (tabs.value.size == 1) return app.endTerminal(this)
        val remaining = tabs.value - tab
        if (active.value === tab) select(remaining[minOf(index, remaining.lastIndex)])
        _tabs.value = remaining
        tab.dispose()
    }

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
        } catch (e: Throwable) {
            Log.e(TAG, "terminal thread failed", e)
            if (!closed) _phase.value = RemoteSession.Phase.Failed(Problem("failed", e.message ?: "unexpected error"))
        } finally {
            client.release()
        }
    }

    private fun waitServer(limitMs: Long): Problem? {
        val start = SystemClock.elapsedRealtime()
        while (!closed) {
            when (val s = client.server.value) {
                is ServerState.Connected -> return null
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
        val connectedSid = ok.getInt("sid")
        sid = connectedSid
        resume = Resume.fromJson(ok.optJSONArray("resume")) ?: resume
        ok.optString("hostKey").takeIf { it.isNotBlank() }?.let { hostKey = it }
        val throttled = ok.optBoolean("guestThrottled", false)
        safety.value = ok.optString("safety").takeIf { it.isNotBlank() }
        pairing = null
        val name = ok.optString("hostName")
        val os = ok.optString("hostOs")
        if (name.isNotBlank() && saved?.alias.isNullOrBlank()) hostName.value = name
        if (os.isNotBlank()) hostOs.value = os
        app.devices.connected(code, name, os, resume ?: "", hostKey)
        app.account.syncSavedToCloudAsync(code, name, os, hostKey, resume)
        connectedOnce = true
        ui {
            if (handle != h || sid != connectedSid) return@ui
            guestThrottled.value = throttled
            tabs.value.forEach { it.open() }
            _phase.value = RemoteSession.Phase.Live
        }
        Log.i(TAG, "terminal session connected to $code ($name, $os)")
    }

    private fun pump(h: Long, sid: Int): Pair<Problem, Boolean>? {
        while (!closed) {
            if (client.handle() != h) return Problem("serverLost", "connection restarted") to true
            val b = Native.ctlPollSession(h, sid, 250) ?: return Problem("sessionEnded") to true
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
                    if (name.isNotBlank() && saved?.alias.isNullOrBlank()) hostName.value = name
                }
            }
            "stats" -> rttMs.value = if (e.isNull("rttMs")) null else e.optDouble("rttMs").toFloat()
            "terminalOpened", "terminalUpdate", "terminalExited", "terminalFailed" -> {
                val term = e.optInt("term")
                ui { tabs.value.firstOrNull { it.termId == term }?.event(e) }
            }
        }
    }

    private fun initialSize(): Pair<Int, Int> {
        val dm = app.resources.displayMetrics
        val w = dm.widthPixels / dm.density
        val h = dm.heightPixels / dm.density
        val font = fontSize.value.toFloat()
        return ((w - 8) / (font * 0.6f)).toInt().coerceIn(20, 500) to ((h - 220) / (font * 1.3f)).toInt().coerceIn(5, 300)
    }

    fun setFont(size: Int) {
        val s = size.coerceIn(Settings.TERMINAL_FONT_MIN, Settings.TERMINAL_FONT_MAX)
        fontSize.value = s
        if (app.settings.value.terminalFont != s) app.updateSettings { it.copy(terminalFont = s) }
    }

    /** number 是界面中稳定的编号，termId 每次打开（包括接回）都不同。 */
    inner class Tab(val number: Int, initial: Pair<Int, Int>) {
        val session get() = this@TerminalSession
        val termState = MutableStateFlow(TermState.OPENING)
        val exitCode = MutableStateFlow<Int?>(null)
        val termError = MutableStateFlow<TermError?>(null)
        val scrolledBack = MutableStateFlow(false)
        val unread = MutableStateFlow(false)
        val label = MutableStateFlow("#$number")
        val gestures = MutableSharedFlow<Gesture>(extraBufferCapacity = 8)
        internal val commands = TerminalCommands()
        var editing = false
        var size = initial
            private set
        var screen = Native.screenCreate(size.first, size.second)
            private set
        var refresh: (() -> Unit)? = null
        var termId = 0
            private set
        private var token: String? = null
        private var received = 0L
        private var acked = 0L
        private var ackPending = false
        private val timeout = Runnable {
            if (sid >= 0 && termState.value == TermState.OPENING) {
                command { Commands.terminalClose(it, termId) }
                termError.value = TermError("unavailable", "no answer (the remote Airhand may be too old for terminals)")
                termState.value = TermState.FAILED
            }
        }
        private val ack = Runnable {
            ackPending = false
            if (termState.value == TermState.OPEN && received > acked) {
                acked = received
                command { Commands.terminalAck(it, termId, received) }
            }
        }

        internal fun open() {
            if (sid < 0 || screen == 0L || termState.value in listOf(TermState.EXITED, TermState.FAILED)) return
            cancelTimers()
            termId = ++nextTerm
            termState.value = TermState.OPENING
            command { Commands.terminalOpen(it, termId, size.first, size.second, token?.let { t -> t to received }, screen) }
            main.postDelayed(timeout, OPEN_TIMEOUT_MS)
        }

        internal fun event(e: JSONObject) {
            when (e.optString("type")) {
                "terminalOpened" -> {
                    if (termState.value != TermState.OPENING) return
                    main.removeCallbacks(timeout)
                    val offset = e.optLong("offset")
                    if (e.optBoolean("resumed") && offset > received) notice(R.string.terminal_gap)
                    else if (!e.optBoolean("resumed") && token != null) notice(R.string.terminal_new_shell)
                    token = e.optString("token")
                    received = offset
                    acked = offset
                    termState.value = TermState.OPEN
                    sendResize()
                }
                "terminalUpdate" -> {
                    if (termState.value != TermState.OPEN) return
                    received += e.optLong("bytes")
                    if (received - acked >= 32 * 1024) {
                        main.removeCallbacks(ack)
                        ack.run()
                    } else if (!ackPending) {
                        ackPending = true
                        main.postDelayed(ack, 30)
                    }
                    send(e.optString("reply"))
                    if (active.value !== this) unread.value = true
                    else {
                        refresh?.invoke()
                        if (e.optBoolean("bell")) gestures.tryEmit(Gesture.BELL)
                    }
                }
                "terminalExited" -> {
                    cancelTimers()
                    token = null
                    exitCode.value = if (e.isNull("code")) null else e.optInt("code")
                    termState.value = TermState.EXITED
                }
                "terminalFailed" -> {
                    cancelTimers()
                    val error = e.optString("error").ifBlank { "unavailable" }
                    if (error == "expired" && token != null) {
                        notice(R.string.terminal_expired)
                        restart()
                    } else {
                        termError.value = TermError(error, e.optStringOrNull("detail"))
                        termState.value = TermState.FAILED
                    }
                }
            }
        }

        private fun notice(res: Int) = Toast.makeText(app, "${label.value} · ${app.getString(res)}", Toast.LENGTH_LONG).show()

        fun restart() {
            if (closed || screen == 0L) return
            Native.screenRelease(screen)
            screen = Native.screenCreate(size.first, size.second)
            token = null
            received = 0
            exitCode.value = null
            termError.value = null
            termState.value = TermState.OPENING
            refresh?.invoke()
            open()
        }

        private fun cancelTimers() {
            main.removeCallbacks(timeout)
            main.removeCallbacks(ack)
            ackPending = false
        }

        internal fun dispose() {
            cancelTimers()
            if (termId != 0) command { Commands.terminalClose(it, termId) }
            refresh = null
            Native.screenRelease(screen)
            screen = 0
            commands.clearHistory()
            commands.draft = ""
        }

        private fun action(op: String, args: JSONObject = JSONObject()): String {
            val result = Native.screenAction(screen, args.put("op", op).toString()) ?: return ""
            return JSONObject(result).optString("data")
        }

        private fun sendResize() {
            if (termState.value == TermState.OPEN) command { Commands.terminalResize(it, termId, size.first, size.second) }
        }

        fun resize(cols: Int, rows: Int) {
            if (screen == 0L || size.first == cols && size.second == rows) return
            size = cols to rows
            action("resize", JSONObject().put("cols", cols).put("rows", rows))
            sendResize()
            refresh?.invoke()
        }

        val acceptsInput: Boolean
            get() = !closed && sid >= 0 && active.value === this && phase.value == RemoteSession.Phase.Live &&
                screen != 0L && termState.value == TermState.OPEN

        private fun send(data: String) {
            if (data.isEmpty()) return
            for (part in chunks(data, INPUT_CHUNK)) command { Commands.terminalInput(it, termId, part) }
        }

        private fun input(op: String, args: JSONObject): Boolean {
            if (!acceptsInput) return false
            val data = action(op, args)
            if (data.isEmpty()) return false
            send(data)
            if (scrolledBack.value || op == "scroll") refresh?.invoke()
            return true
        }

        private fun mods(ctrl: Boolean, alt: Boolean, shift: Boolean = false) =
            (if (ctrl) 4 else 0) + (if (alt) 2 else 0) + (if (shift) 1 else 0)

        fun key(name: String, ctrl: Boolean = false, alt: Boolean = false, shift: Boolean = false) {
            input("key", JSONObject().put("name", name).put("mods", mods(ctrl, alt, shift)))
        }

        fun text(s: String, ctrl: Boolean = false, alt: Boolean = false) {
            input("text", JSONObject().put("text", s).put("mods", mods(ctrl, alt)))
        }

        fun paste(s: String, enter: Boolean = false): Boolean =
            s.isNotEmpty() && s.length <= MAX_PASTE && input("paste", JSONObject().put("text", s).put("enter", enter))

        fun scroll(lines: Int, x: Int, y: Int) {
            if (!acceptsInput) return
            send(action("scroll", JSONObject().put("lines", lines).put("x", x).put("y", y)))
            refresh?.invoke()
        }

        fun scrollToBottom() {
            action("bottom")
            refresh?.invoke()
        }

        fun copyText(done: (String) -> Unit) {
            val id = screen
            scope.launch(Dispatchers.Default) {
                val text = Native.screenAction(id, """{"op":"copy"}""")?.let { JSONObject(it).optString("data") }.orEmpty()
                ui { if (active.value === this@Tab && id == screen) done(text) }
            }
        }
    }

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
        val (h, s) = handle to sid
        tabs.value.forEach { it.dispose() }
        closed = true
        signal()
        if (h != 0L && s >= 0) {
            thread(name = "airhand-close") {
                Native.ctlCall(h, Commands.disconnect(s).toString())
            }
        }
        scope.cancel()
        _phase.value = RemoteSession.Phase.Closed
    }

    companion object {
        private const val TAG = "airhand"
        private const val FIRST_SERVER_WAIT_MS = 12_000L
        private const val RETRY_MS = 800L
        private const val OFFLINE_RECHECK_MS = 60_000L

        private const val OPEN_TIMEOUT_MS = 15_000L

        const val MAX_PASTE = 512 * 1024

        private const val INPUT_CHUNK = 64 * 1024

        const val MAX_TABS = 8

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
