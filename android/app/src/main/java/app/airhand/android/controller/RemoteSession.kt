package app.airhand.android.controller

import android.graphics.Bitmap
import android.graphics.Color
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import app.airhand.android.AirhandApp
import app.airhand.android.core.ClipFiles
import app.airhand.android.core.Codec
import app.airhand.android.core.DecoderStats
import app.airhand.android.core.DisplayInfo
import app.airhand.android.core.EncoderInfo
import app.airhand.android.core.GamepadSupport
import app.airhand.android.core.HostHello
import app.airhand.android.core.MicState
import app.airhand.android.core.Native
import app.airhand.android.core.Notice
import app.airhand.android.core.OsKind
import app.airhand.android.core.PhoneScreenMode
import app.airhand.android.R
import app.airhand.android.core.PortraitAutoEffect
import app.airhand.android.core.PortraitAutoState
import app.airhand.android.core.Preset
import app.airhand.android.core.PrivacyState
import app.airhand.android.core.Problem
import app.airhand.android.core.Quality
import app.airhand.android.core.ScreenMetrics
import app.airhand.android.core.ServerState
import app.airhand.android.core.Stats
import app.airhand.android.core.SystemAction
import app.airhand.android.core.VirtualDisplayConfig
import app.airhand.android.core.VirtualDisplayRes
import app.airhand.android.core.VirtualDisplayState
import app.airhand.android.core.optStringOrNull
import app.airhand.android.data.DevicePrefs
import app.airhand.android.data.ScaleMode
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import kotlin.concurrent.thread

data class CursorState(
    val visible: Boolean = true,
    val bitmap: Bitmap? = null,
    val hotX: Int = 0,
    val hotY: Int = 0,
    val inFrame: Boolean = false,
)

class RemoteSession(
    private val app: AirhandApp,
    val code: String,
    resume: String?,
    val mode: Mode,
    hostKey: String? = null,
    pairing: String? = null,
) {
    enum class Mode { CONTROL, VIEW_ONLY, TV }
    val captureShortcuts = MutableStateFlow(false)
    val viewOnly get() = mode == Mode.VIEW_ONLY

    sealed interface Phase {
        data object Connecting : Phase
        data object Live : Phase
        data class Reconnecting(val reason: Problem) : Phase
        data class WaitingHost(val reason: Problem?) : Phase
        data class Failed(val reason: Problem) : Phase
        data class Ended(val reason: Problem) : Phase
        data object Closed : Phase
    }

    private val client = app.controller
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val isTv = AirhandApp.isTv(app)

    private val _phase = MutableStateFlow<Phase>(Phase.Connecting)
    val phase: StateFlow<Phase> = _phase.asStateFlow()

    @Volatile
    private var hostKey: String? = hostKey

    private val saved = app.devices.get(code)
    private val initialPrefs: DevicePrefs? = DevicePrefs.merge(
        saved?.effectivePrefs(),
        app.account.resolveCloudPrefs(code, this.hostKey ?: saved?.hostKey),
    )
    private val initialVirtualRes = VirtualDisplayRes.sanitize(initialPrefs?.virtualWidth, initialPrefs?.virtualHeight)
    private val selection by lazy { CodecSelection(VideoDecoder.decodable) }
    val decoderFailure = MutableStateFlow<Codec?>(null)

    val hostName = MutableStateFlow(saved?.title() ?: "")
    val hostOs = MutableStateFlow(saved?.hostOs ?: "")
    val hello = MutableStateFlow<HostHello?>(null)
    val displays = MutableStateFlow<List<DisplayInfo>>(emptyList())
    val currentDisplay = MutableStateFlow(0)
    val encoder = MutableStateFlow<EncoderInfo?>(null)
    val stats = MutableStateFlow<Stats?>(null)
    val decoderStats = MutableStateFlow<DecoderStats?>(null)

    val notices = MutableStateFlow<Map<String, Notice>>(emptyMap())
    val videoSize = MutableStateFlow<Pair<Int, Int>?>(null)
    val cursor = MutableStateFlow(CursorState())
    val audioOn = MutableStateFlow(initialPrefs?.audio ?: app.settings.value.audio)
    data class HostMute(val on: Boolean, val failed: Boolean)
    val hostMute = MutableStateFlow<HostMute?>(null)
    val autoHostMute = MutableStateFlow(initialPrefs?.autoHostMute == true)
    @Volatile private var hostMuteWanted = mode == Mode.CONTROL && autoHostMute.value
    val avSyncOn = MutableStateFlow(initialPrefs?.avSync ?: app.settings.value.avSync)
    @Volatile
    private var clipboardSyncPref = initialPrefs?.clipboardSync ?: true
    val clipboardSync = MutableStateFlow(if (viewOnly) false else clipboardSyncPref)

    val mouseLock = MutableStateFlow(false)

    val swapCtrlCommand = MutableStateFlow(initialPrefs?.swapCtrlCommand ?: (saved?.swapCtrlCommand == true))

    private val _preferredCodec = MutableStateFlow<String?>(
        initialPrefs?.codec ?: app.settings.value.codec.takeIf { it.isNotBlank() },
    )
    val preferredCodec: StateFlow<String?> = _preferredCodec.asStateFlow()

    private val _preferredTouchMode = MutableStateFlow<String?>(initialPrefs?.touchMode)
    val preferredTouchMode: StateFlow<String?> = _preferredTouchMode.asStateFlow()

    private val _tvScale = MutableStateFlow(
        ScaleMode.entries.firstOrNull { it.name.equals(initialPrefs?.tvScale, ignoreCase = true) }
            ?: app.settings.value.tvScale,
    )
    val tvScale: StateFlow<ScaleMode> = _tvScale.asStateFlow()

    @Volatile
    private var preferredDisplayName: String? = initialPrefs?.displayName

    @Volatile
    private var prefsUpdatedAt: Long = initialPrefs?.updatedAt ?: 0L

    @Volatile
    private var prefsDirtyByUser = false

    val audioError = MutableStateFlow<String?>(null)

    private val _guestThrottled = MutableStateFlow(false)
    val guestThrottled: StateFlow<Boolean> = _guestThrottled.asStateFlow()

    val privacyState = MutableStateFlow<PrivacyState?>(null)

    val privacyDetail = MutableStateFlow<String?>(null)

    @Volatile
    private var privacyPref = initialPrefs?.autoPrivacy ?: initialPrefs?.privacy ?: false
    val privacyOnConnect = MutableStateFlow(privacyPref)
    val virtualPosition = MutableStateFlow(0)
    val virtualScale = MutableStateFlow(initialPrefs?.virtualScale ?: 0)

    @Volatile
    private var privacyWanted = if (mode == Mode.CONTROL) privacyPref else false

    val virtualDisplayState = MutableStateFlow<VirtualDisplayState?>(null)
    val virtualDisplayIndex = MutableStateFlow<Int?>(null)
    val virtualDisplayWidth = MutableStateFlow(0)
    val virtualDisplayHeight = MutableStateFlow(0)
    val virtualDisplayDetail = MutableStateFlow<String?>(null)
    val virtualWidth = MutableStateFlow(initialVirtualRes?.first ?: 0)
    val virtualHeight = MutableStateFlow(initialVirtualRes?.second ?: 0)

    @Volatile
    private var virtualDisplayPref = initialPrefs?.virtualDisplay ?: false

    @Volatile
    private var virtualDisplayTouched = initialPrefs?.virtualDisplay != null || initialVirtualRes != null

    @Volatile
    private var matchScreenPref: PhoneScreenMode? = initialPrefs?.virtualMatchScreen

    val matchScreenMode = MutableStateFlow(
        if (viewOnly || isTv) PhoneScreenMode.OFF
        else (matchScreenPref ?: app.settings.value.matchPhoneScreen),
    )

    val activeMatchScreenMode = MutableStateFlow(matchScreenMode.value)

    @Volatile
    private var matchScreenTouched = initialPrefs?.virtualMatchScreen != null

    val screenSizePx = MutableStateFlow(
        if (viewOnly || isTv) null
        else ScreenMetrics.displaySizePx(app)?.let { VirtualDisplayRes.orient(it.first, it.second, true) },
    )

    @Volatile
    private var lastSentVirtualRes: Pair<Int, Int>? = null
    private val screenResLock = Any()
    private var screenResJob: Job? = null
    private var portraitAuto = PortraitAutoState()
    @Volatile private var privacyOverride: Boolean? = null
    private var privacyTimeout: Job? = null
    private fun watchPrivacy() {
        privacyTimeout?.cancel()
        val expected = privacyState.value
        if (expected != PrivacyState.STARTING && !(expected == null && privacyWanted)) return
        val connection = sid
        privacyTimeout = scope.launch {
            delay(15_000)
            if (sid == connection && privacyState.value == expected && !closed) {
                privacyDetail.value = app.getString(R.string.privacy_timeout)
                privacyState.value = PrivacyState.FAILED
                privacyWanted = false
            }
        }
    }

    @Volatile
    private var virtualDisplayWanted =
        mode == Mode.CONTROL &&
            !isTv &&
            (virtualDisplayPref ||
                (initialPrefs?.virtualMatchScreen == null &&
                    app.settings.value.matchPhoneScreen.enabled &&
                    !OsKind.of(saved?.hostOs).isPhone))

    val linkedScreenMode = MutableStateFlow(
        if (mode == Mode.CONTROL && !isTv && !OsKind.of(saved?.hostOs).isPhone &&
            matchScreenMode.value.enabled && virtualDisplayWanted
        ) {
            matchScreenMode.value
        } else {
            PhoneScreenMode.OFF
        },
    )

    private fun syncEffectiveMatchModeLocked() {
        activeMatchScreenMode.value = portraitAuto.effectiveMatchMode(matchScreenMode.value)
    }

    private fun syncLinkedScreenMode() {
        val matchMode = matchScreenMode.value
        val active = mode == Mode.CONTROL && !isTv && !os.isPhone && matchMode.enabled &&
            (virtualDisplayState.value?.active ?: virtualDisplayWanted)
        linkedScreenMode.value = if (active) matchMode else PhoneScreenMode.OFF
    }

    fun phoneResolution(landscape: Boolean): Pair<Int, Int>? {
        val raw = screenSizePx.value ?: return null
        val (ow, oh) = VirtualDisplayRes.orient(raw.first, raw.second, landscape)
        return VirtualDisplayRes.fitScreen(ow, oh)
    }

    fun resolutionFor(mode: PhoneScreenMode): Pair<Int, Int>? = when (mode) {
        PhoneScreenMode.OFF -> null
        PhoneScreenMode.LANDSCAPE -> phoneResolution(true)
        PhoneScreenMode.PORTRAIT -> phoneResolution(false)
    }

    val gamepadState = MutableStateFlow<GamepadSupport?>(null)

    val gamepadDetail = MutableStateFlow<String?>(null)

    @Volatile
    private var gamepadPref = initialPrefs?.gamepad ?: true
    val gamepadEnabled = MutableStateFlow(if (viewOnly) false else gamepadPref)

    val localPads = MutableStateFlow<List<LocalPad>>(emptyList())

    @Volatile
    var onReleaseAll: (() -> Unit)? = null

    @Volatile
    var onRumble: ((pad: Int, large: Int, small: Int) -> Unit)? = null
    val quality = MutableStateFlow(initialPrefs?.quality ?: Preset.of(app.settings.value.preset).quality(Codec.H264))

    private fun exportPrefs(): DevicePrefs {
        val hasVirtual = virtualDisplayTouched || virtualDisplayPref || (virtualWidth.value > 0 && virtualHeight.value > 0)
        val vRes = if (hasVirtual) VirtualDisplayRes.sanitize(virtualWidth.value, virtualHeight.value) else null
        return DevicePrefs(
            privacy = privacyPref,
            autoHostMute = autoHostMute.value,
            autoPrivacy = privacyOnConnect.value,
            virtualScale = virtualScale.value,
            virtualDisplay = if (hasVirtual) virtualDisplayPref else null,
            virtualWidth = vRes?.first,
            virtualHeight = vRes?.second,
            virtualMatchScreen = if (matchScreenTouched && !isTv) {
                if (mode == Mode.CONTROL) matchScreenMode.value else matchScreenPref
            } else null,
            audio = audioOn.value,
            avSync = avSyncOn.value,
            clipboardSync = clipboardSyncPref,
            gamepad = gamepadPref,
            quality = quality.value,
            codec = _preferredCodec.value ?: "",
            swapCtrlCommand = swapCtrlCommand.value,
            displayName = preferredDisplayName,
            touchMode = _preferredTouchMode.value,
            tvScale = _tvScale.value.name.lowercase(),
            updatedAt = prefsUpdatedAt.takeIf { it > 0L },
        )
    }

    private fun persistPrefs(bumpTimestamp: Boolean = true) {
        if (bumpTimestamp) {
            prefsDirtyByUser = true
            prefsUpdatedAt = maxOf(System.currentTimeMillis(), prefsUpdatedAt + 1L)
        }
        val p = exportPrefs()
        val name = grantName.ifBlank { hostName.value }
        val osName = grantOs.ifBlank { hostOs.value }
        app.devices.savePrefs(code, p, hostName = name, hostOs = osName, hostKey = hostKey)
        app.account.syncDevicePrefsAsync(code, name, osName, hostKey, resume, p)
    }

    private fun refreshCloudPrefsBeforeConnect() {
        runBlocking {
            withTimeoutOrNull(800L) {
                runCatching { app.account.refreshDevices() }
            }
        }
        if (prefsDirtyByUser) return
        val latest = DevicePrefs.merge(
            saved?.effectivePrefs(),
            app.account.resolveCloudPrefs(code, this.hostKey ?: saved?.hostKey),
        ) ?: return
        val nextTs = latest.updatedAt ?: 0L
        if (nextTs <= prefsUpdatedAt) return
        prefsUpdatedAt = nextTs
        latest.autoHostMute?.let {
            autoHostMute.value = it
            hostMuteWanted = mode == Mode.CONTROL && it
        }
        latest.virtualScale?.let { virtualScale.value = it }
        (latest.autoPrivacy ?: latest.privacy)?.let {
            privacyOnConnect.value = it
            privacyPref = it
            if (mode == Mode.CONTROL && privacyOverride == null) privacyWanted = it
        }
        val latestRes = VirtualDisplayRes.sanitize(latest.virtualWidth, latest.virtualHeight)
        if (latest.virtualDisplay != null || latestRes != null) {
            virtualDisplayTouched = true
            virtualDisplayPref = latest.virtualDisplay ?: virtualDisplayPref
            virtualWidth.value = latestRes?.first ?: 0
            virtualHeight.value = latestRes?.second ?: 0
        }
        if (!isTv) {
            latest.virtualMatchScreen?.let {
                matchScreenTouched = true
                matchScreenPref = it
                if (mode == Mode.CONTROL) matchScreenMode.value = it
            }
        }
        val autoStartFromGlobalMatch =
            !matchScreenTouched &&
                app.settings.value.matchPhoneScreen.enabled &&
                mode == Mode.CONTROL && !isTv && !os.isPhone
        synchronized(screenResLock) {
            val baseVirtualWanted = if (mode == Mode.CONTROL && !isTv) virtualDisplayPref || autoStartFromGlobalMatch else false
            val basePrivacyWanted = if (mode == Mode.CONTROL) privacyOverride ?: privacyPref else false
            if (portraitAuto.active) {
                portraitAuto = portraitAuto.onCloudPrefsRefreshed(
                    baseVirtualActive = baseVirtualWanted,
                    basePrivacyActive = basePrivacyWanted,
                    baseMatchMode = matchScreenMode.value,
                )
                virtualDisplayWanted = portraitAuto.wantsVirtualOnConnect(baseVirtualWanted)
                privacyWanted = portraitAuto.wantsPrivacyOnConnect(basePrivacyWanted)
            } else {
                virtualDisplayWanted = baseVirtualWanted
                privacyWanted = basePrivacyWanted
            }
            syncEffectiveMatchModeLocked()
        }
        syncLinkedScreenMode()
        latest.audio?.let { audioOn.value = it }
        latest.avSync?.let { avSyncOn.value = it }
        latest.clipboardSync?.let {
            clipboardSyncPref = it
            if (!viewOnly) clipboardSync.value = it
        }
        latest.gamepad?.let {
            gamepadPref = it
            if (!viewOnly) gamepadEnabled.value = it
        }
        latest.swapCtrlCommand?.let { swapCtrlCommand.value = it }
        latest.codec?.let { _preferredCodec.value = it }
        latest.touchMode?.let { _preferredTouchMode.value = it }
        latest.tvScale?.let { scaleName ->
            ScaleMode.entries.firstOrNull { it.name.equals(scaleName, ignoreCase = true) }?.let {
                _tvScale.value = it
            }
        }
        latest.displayName?.let { preferredDisplayName = it }
        latest.quality?.let { q ->
            quality.value = if (q.codec in VideoDecoder.decodable) q else q.copy(codec = pickCodec(Codec.PRIORITY))
        }
    }

    fun setSwapCtrlCommand(on: Boolean) {
        if (swapCtrlCommand.value == on) return
        swapCtrlCommand.value = on
        persistPrefs()
    }

    fun setTouchMode(mode: String) {
        val norm = mode.lowercase()
        if (norm != "trackpad" && norm != "touch") return
        if (_preferredTouchMode.value == norm) return
        _preferredTouchMode.value = norm
        persistPrefs()
    }

    fun setTvScale(scale: ScaleMode) {
        if (_tvScale.value == scale) return
        _tvScale.value = scale
        persistPrefs()
    }

    private val _clipboard = MutableSharedFlow<String>(extraBufferCapacity = 4)

    val clipboardIn: SharedFlow<String> = _clipboard.asSharedFlow()

    val os: OsKind get() = hello.value?.platform?.takeIf { it != OsKind.UNKNOWN } ?: OsKind.of(hostOs.value)

    @Volatile
    private var resume: String? = resume

    @Volatile
    private var pairing: String? = pairing

    val safety = MutableStateFlow<String?>(null)

    @Volatile
    private var handle = 0L

    @Volatile
    private var sid = -1

    @Volatile
    private var closed = false

    @Volatile
    private var background = false
    private var connectedOnce = false

    private var loggedCursorState = false
    private var loggedCursorImage = false
    private val cursorSlots = HashMap<Int, CursorState>()
    private val wake = Object()
    private var woken = false

    private val sync = AvSync()
    private val decoder = VideoDecoder(
        sync,
        requestKeyframe = { command { Commands.keyframe(it) } },
        onError = ::onDecoderError,
        rejected = { selection.rejected(it) },
        rivMask = { selection.rivMask },
        onLayerError = ::onLayerError,
        onTooLarge = { c, w, h -> onTooLarge(c, w, h) },
        onStats = {
            decoderStats.value = it
            if (it?.decodeMs != null && it.codec == Codec.H264) decoderFailure.compareAndSet(Codec.H264, null)
        },
    )

    @Volatile
    private var frameLimit: Pair<Codec, Int>? = null

    @Volatile
    private var viewport: VideoFit.Viewport? = null

    private var pendingViewport: VideoFit.Viewport? = null
    private var zoomJob: Job? = null

    @Volatile
    private var sentSettings: Quality? = null

    @Volatile
    private var sentAudio = false
    @Volatile private var audio: AudioPlayer? = null
    private var audioToken = 0L

    // 快速开关或对方正在准备设备时，上一轮必须先释放 AudioRecord，新的才能开始。
    @OptIn(ExperimentalCoroutinesApi::class)
    private val micDispatcher = Dispatchers.IO.limitedParallelism(1)
    internal val mic = RemoteMic(
        allowed = {
            !closed && !background && !viewOnly && mode != Mode.TV && phase.value == Phase.Live &&
                sid >= 0 && handle != 0L && handle == client.handle()
        },
        command = { enabled -> command { Commands.mic(it, enabled) } },
        start = { capture ->
            val h = handle
            val s = sid
            scope.launch(micDispatcher) { capture.record(app, h, s) }
        },
    )

    private val sender = InputSender { events -> if (!viewOnly) command { Commands.input(it, events) } }

    fun start() {
        scope.launch {
            client.hostOnline.collect { if (it == code) signal() }
        }
        scope.launch {
            var was: ServerState? = null
            client.server.collect {
                if (it is ServerState.Connected && was !is ServerState.Connected) signal()
                was = it
            }
        }
        thread(name = "airhand-session") { run() }
    }

    private fun signal() = synchronized(wake) {
        woken = true
        wake.notifyAll()
    }

    private fun sleep(ms: Long) = synchronized(wake) {
        if (!woken && !closed) wake.wait(ms)
        woken = false
    }

    private fun run() {
        client.acquire()
        try {
            val resolvedCodec = if (initialPrefs?.quality != null && quality.value.codec in VideoDecoder.decodable) {
                quality.value.codec
            } else {
                pickCodec(Codec.PRIORITY)
            }
            if (quality.value.codec != resolvedCodec) quality.value = quality.value.copy(codec = resolvedCodec)
            var attempts = 0
            while (!closed) {
                val serverProblem = waitServer(if (connectedOnce) Long.MAX_VALUE else FIRST_SERVER_WAIT_MS)
                if (closed) break
                if (serverProblem != null) {
                    _phase.value = Phase.Failed(serverProblem)
                    break
                }
                if (!connectedOnce && app.account.state.value.signedIn) {
                    refreshCloudPrefsBeforeConnect()
                }
                val h = client.handle()
                val settings = currentSettings()
                sentSettings = settings
                val withAudio = audioOn.value && !background
                sentAudio = withAudio
                val (wantPrivacy, vd) = synchronized(screenResLock) {
                    val eligible = mode == Mode.CONTROL && !isTv && !os.isPhone
                    val wantVirtual = eligible && portraitAuto.wantsVirtualOnConnect(virtualDisplayWanted)
                    val cfg = if (wantVirtual) {
                        val res = effectiveVirtualResolution()
                        lastSentVirtualRes = res
                        VirtualDisplayConfig(on = true, width = res.first, height = res.second, scale = virtualScale.value, position = virtualPosition.value)
                    } else {
                        lastSentVirtualRes = null
                        null
                    }
                    val wantPriv = eligible && (privacyWanted || (cfg != null &&
                        VirtualDisplayRes.needsPortraitPrivacy(cfg.width, cfg.height, privacyOverride, privacyState.value)))
                    portraitAuto = portraitAuto.onConnectPrepared(sentVirtual = cfg != null, sentPrivacy = wantPriv)
                    wantPriv to cfg
                }
                val cmd = Commands.connect(code, resume, settings, hostKey, pairing, withAudio, wantPrivacy, virtualDisplay = vd, viewOnly = viewOnly)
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
                    // 重连的 Hello 早于新画面。不能因为上一条连接有过视频就重新接管系统快捷键。
                    videoSize.value = null
                    mic.stop(reset = true)
                    hostMute.value = null
                    lastSentVirtualRes = null
                    resetPrivacy()
                    resetVirtualDisplay()
                    syncLinkedScreenMode()
                    resetGamepads()
                    decoder.resetStream()
                    stats.value = null
                    stopAudio()
                    if (closed) break
                    if (!end.second) {
                        _phase.value = if (connectedOnce) Phase.Ended(end.first) else Phase.Failed(end.first)
                        break
                    }
                    _phase.value = Phase.Reconnecting(end.first)
                    sleep(RETRY_MS)
                    continue
                }
                val p = Problem.parse(r.optJSONObject("err"))
                attempts++
                when (p.kind) {
                    "hostOffline" -> {
                        _phase.value = Phase.WaitingHost(p)
                        sleep(OFFLINE_RECHECK_MS)
                    }
                    "kicked" -> {
                        val retryPlain = resume != null && !connectedOnce
                        resume = null
                        if (retryPlain) continue
                        _phase.value = if (connectedOnce) Phase.Ended(p) else Phase.Failed(p)
                        break
                    }
                    "notConnected", "serverTimeout", "serverLost" -> {
                        if (!connectedOnce && attempts >= 3) {
                            _phase.value = Phase.Failed(p)
                            break
                        }
                        if (connectedOnce) _phase.value = Phase.Reconnecting(p)
                        sleep(RETRY_MS * 2)
                    }
                    else -> {
                        _phase.value = if (connectedOnce) Phase.Ended(p) else Phase.Failed(p)
                        break
                    }
                }
            }
        } catch (e: Exception) {
            Log.e(TAG, "session thread failed", e)
            _phase.value = Phase.Failed(Problem("failed", e.toString()))
        } finally {
            mic.stop(reset = true)
            stopAudio()
            client.release()
            if (closed) _phase.value = Phase.Closed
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

    private var grantName = ""
    private var grantOs = ""

    private fun onConnected(h: Long, ok: JSONObject) {
        handle = h
        sid = ok.getInt("sid")
        cursorSlots.clear()
        loggedCursorState = false
        loggedCursorImage = false
        cursor.value = CursorState()
        hostMute.value = null
        resetPrivacy()
        if (mode == Mode.CONTROL && !isTv && !os.isPhone) watchPrivacy()
        resetVirtualDisplay()
        resetGamepads()
        resume = Resume.fromJson(ok.optJSONArray("resume")) ?: resume
        ok.optString("hostKey").takeIf { it.isNotBlank() }?.let { hostKey = it }
        _guestThrottled.value = ok.optBoolean("guestThrottled", false)
        safety.value = ok.optString("safety").takeIf { it.isNotBlank() }
        pairing = null
        grantName = ok.optString("hostName")
        grantOs = ok.optString("hostOs")
        if (grantName.isNotBlank() && saved?.alias.isNullOrBlank()) hostName.value = grantName
        hostOs.value = grantOs
        if (audioOn.value && !background) startAudio(tell = !sentAudio) else if (sentAudio) command { Commands.audio(it, false) }
        if (background) applyBackground()
        if (!viewOnly && !clipboardSync.value) command { Commands.clipboardSync(it, false) }
        Log.i(TAG, "connected to $code ($grantName, $grantOs)")
    }

    private fun onHello() {
        val p = exportPrefs().takeIf { prefsUpdatedAt > 0L }
        app.devices.connected(code, grantName, grantOs, resume ?: "", hostKey, prefs = p)
        app.account.syncSavedToCloudAsync(code, grantName, grantOs, hostKey, resume, prefs = p?.toJson())
        connectedOnce = true
        _phase.value = Phase.Live
    }

    private fun pump(h: Long, sid: Int): Pair<Problem, Boolean>? {
        val buffers = VideoBuffers()
        var spare: ByteArray? = null
        val videoBytes = IntArray(1)
        val ack: (Int, Int) -> Unit = { stream, seq -> Native.ctlAckStream(h, sid, stream, seq) }
        while (!closed) {
            if (client.handle() != h) return Problem("serverLost", "connection restarted") to true
            if (spare == null) spare = buffers.borrow()
            val b = Native.ctlPollSession(h, sid, 250, spare, videoBytes) ?: return Problem("sessionEnded") to true
            if (b.isEmpty()) continue
            val pooled = b === spare
            val size = if (pooled) videoBytes[0] else b.size
            if (!pooled && b[0] == '{'.code.toByte()) {
                val e = runCatching { JSONObject(String(b, Charsets.UTF_8)) }.getOrNull() ?: continue
                if (e.optString("type") == "closed") {
                    Native.ctlCall(h, Commands.disconnect(sid).toString())
                    return Problem.parse(e.optJSONObject("reason")) to e.optBoolean("retry", true)
                }
                handleEvent(e)
            } else if (Media.kind(b, size) == Media.VIDEO) {
                val v = Media.video(b, size) ?: run {
                    ack(Media.stream(b, size), Media.seq(b, size))
                    continue
                }
                if (v.stream != 0) {
                    ack(v.stream, v.seq)
                    continue
                }
                if (videoSize.value != v.width to v.height) videoSize.value = v.width to v.height
                if (pooled) spare = null
                decoder.submit(
                    VideoPacket(
                        header = v,
                        data = b,
                        size = size,
                        owner = if (pooled) buffers else null,
                        acknowledge = ack,
                    ),
                )
            } else {
                handlePacket(b)
            }
        }
        return null
    }

    private fun handlePacket(b: ByteArray) {
        when (Media.kind(b)) {
            Media.CURSOR -> {
                val c = Media.cursor(b)
                val s = c.shape
                val shape = when {
                    s != null -> {
                        cursorSlots.remove(c.slot)
                        decodeCursor(b, s)?.also { cursorSlots[c.slot] = it }
                    }
                    c.cached -> cursorSlots[c.slot]
                    else -> null
                }
                if (!loggedCursorState) {
                    loggedCursorState = true
                    Log.i(TAG, "remote cursor visible=${c.visible} inFrame=${c.inFrame}")
                }
                if (!loggedCursorImage && shape?.bitmap != null) {
                    loggedCursorImage = true
                    Log.i(TAG, "remote cursor image ${shape.bitmap.width}x${shape.bitmap.height} slot=${c.slot}")
                }
                // A visibility-only update keeps the previous image while the bulk lane catches up.
                val base = shape ?: if (s == null && !c.cached) cursor.value else CursorState()
                cursor.value = base.copy(visible = c.visible, inFrame = c.inFrame)
            }
            Media.AUDIO -> {
                val a = Media.audio(b)
                val o = Media.payload(b)
                audio?.submit(AudioPacket(a.start, a.captureUs, b, o, b.size - o, System.nanoTime()))
            }
        }
    }

    private fun handleEvent(e: JSONObject) {
        when (e.optString("type")) {
            "hello" -> {
                val codecs = e.optJSONArray("codecs").strings().mapNotNull { Codec.fromWire(it) }
                val h = HostHello(
                    hostname = e.optString("hostname"),
                    os = e.optString("os"),
                    version = e.optString("version"),
                    displays = DisplayInfo.parseList(e.optJSONArray("displays")),
                    current = e.optInt("current"),
                    codecs = codecs,
                    platform = OsKind.fromWire(e.optString("platform")),
                    touch = e.optBoolean("touch"),
                    actions = e.optJSONArray("actions").strings().mapNotNull { SystemAction.fromWire(it) },
                )
                hello.value = h
                onHello()
                if (h.platform.isPhone) {
                    synchronized(screenResLock) {
                        portraitAuto = portraitAuto.onIneligible()
                        virtualDisplayWanted = false
                        privacyWanted = privacyPref
                        lastSentVirtualRes = null
                        syncEffectiveMatchModeLocked()
                    }
                }
                syncLinkedScreenMode()
                displays.value = h.displays
                currentDisplay.value = h.current
                if (h.hostname.isNotBlank() && saved?.alias.isNullOrBlank()) hostName.value = h.hostname
                negotiate(codecs)
                if (!virtualDisplayWanted && virtualDisplayState.value?.active != true) {
                    preferredDisplayName?.takeIf { it.isNotBlank() }?.let { wanted ->
                        val match = h.displays.firstOrNull { it.name == wanted }
                        if (match != null && match.index != h.current) {
                            command { Commands.display(it, match.index) }
                        }
                    }
                }
            }
            "encoder" -> encoder.value = EncoderInfo(
                Codec.fromWire(e.optString("codec")) ?: Codec.H264,
                e.optString("name"),
                e.optBoolean("hardware"),
                e.optInt("width"),
                e.optInt("height"),
            )
            "displays" -> {
                displays.value = DisplayInfo.parseList(e.optJSONArray("displays"))
                currentDisplay.value = e.optInt("current")
                frameLimit = null
                refreshSettings()
            }
            "stats" -> stats.value = Stats(
                fps = e.optDouble("fps").toFloat(),
                kbps = e.optDouble("kbps").toFloat(),
                rttMs = if (e.isNull("rttMs")) null else e.optDouble("rttMs").toFloat(),
                width = e.optInt("width"),
                height = e.optInt("height"),
                direct = e.optBoolean("direct"),
                jitterMs = if (e.isNull("jitterMs")) null else e.optDouble("jitterMs").toFloat(),
                stallPct = e.optDouble("stallPct").toFloat(),
            )
            "notice" -> {
                val o = e.optJSONObject("notice") ?: return
                val n = Notice(
                    o.optString("kind"), o.optStringOrNull("detail"), o.optBoolean("screen"), o.optBoolean("input"),
                    o.optBoolean("active"),
                )
                val m = notices.value.toMutableMap()
                when (n.kind) {
                    "captureRecovered" -> m.remove("capture")
                    "audioRecovered" -> m.remove("audio")
                    "captureFailed" -> m["capture"] = n
                    "audioFailed" -> m["audio"] = n
                    "missingPermissions" -> if (!n.screen && !n.input) m.remove("permissions") else m["permissions"] = n
                    "awdl" -> if (n.active) m["awdl"] = n else m.remove("awdl")
                    else -> m[n.kind] = n
                }
                notices.value = m
            }
            "clipboard" -> {
                if (viewOnly || !clipboardSync.value) return
                val text = e.optString("text")
                if (text.isNotEmpty()) {
                    scope.launch {
                        app.clipboard.write(text)
                        _clipboard.tryEmit(text)
                    }
                }
            }
            "clipboardFiles" -> {
                if (viewOnly || !clipboardSync.value) return
                val h = handle
                val s = sid
                val items = e.optJSONArray("items") ?: return
                if (h == 0L || s < 0) return
                scope.launch(Dispatchers.IO) {
                    val cmd = JSONObject().put("cmd", "remoteFiles").put("sid", s).put("clip", e.optInt("clip"))
                    val r = runCatching { JSONObject(Native.ctlCall(h, cmd.toString())) }.getOrNull() ?: return@launch
                    if (r.has("ok")) ClipFiles.apply(app, r.getLong("ok"), items)
                }
            }
            "fileError" -> Log.w(TAG, "a clipboard file couldn't be transferred: ${e.optString("name")} (${e.optString("error")})")
            "hostMute" -> {
                if (viewOnly) return
                val state = HostMute(e.optBoolean("on"), e.optBoolean("failed"))
                val first = hostMute.value == null
                hostMute.value = state
                if (first && hostMuteWanted && !state.on) setHostMute(true) else hostMuteWanted = state.on
            }
            "mic" -> {
                if (viewOnly || mode == Mode.TV || closed) return
                mic.offer(MicState.fromWire(e.optStringOrNull("state")), e.optStringOrNull("detail"))
            }
            "privacy" -> {
                if (mode != Mode.CONTROL) return
                val s = PrivacyState.fromWire(e.optStringOrNull("state"))
                privacyDetail.value = e.optStringOrNull("detail")
                privacyState.value = s
                watchPrivacy()
                val (eff, pendingPriv) = applyPortraitHostStatus()
                if (eff.privacyOn != true && !pendingPriv) {
                    privacyWanted = s.active
                }
            }
            "virtualDisplay" -> {
                if (mode != Mode.CONTROL) return
                val wasActive = virtualDisplayState.value?.active == true
                val s = VirtualDisplayState.fromWire(e.optStringOrNull("state"))
                val w = e.optInt("width")
                val h = e.optInt("height")
                virtualDisplayIndex.value = if (e.has("display") && !e.isNull("display")) e.optInt("display") else null
                virtualDisplayWidth.value = w
                virtualDisplayHeight.value = h
                virtualDisplayDetail.value = e.optStringOrNull("detail")
                virtualDisplayState.value = s
                if (s.active) {
                    virtualDisplayWanted = true
                    val effectiveMode = activeMatchScreenMode.value
                    val target = resolutionFor(effectiveMode)
                    if (
                        effectiveMode.enabled &&
                        target != null &&
                        target != lastSentVirtualRes &&
                        !(s == VirtualDisplayState.ON && w == target.first && h == target.second)
                    ) {
                        scheduleMatchScreenSync()
                    }
                } else if (s == VirtualDisplayState.UNAVAILABLE || s == VirtualDisplayState.FAILED || (wasActive && s == VirtualDisplayState.OFF)) {
                    virtualDisplayWanted = false
                    lastSentVirtualRes = null
                }
                applyPortraitHostStatus()
                syncLinkedScreenMode()
            }
            "gamepad" -> {
                if (viewOnly) return
                gamepadDetail.value = e.optStringOrNull("detail")
                gamepadState.value = GamepadSupport.fromWire(e.optStringOrNull("state"))
            }
            "rumble" -> {
                if (viewOnly) return
                onRumble?.invoke(e.optInt("pad"), e.optInt("large"), e.optInt("small"))
            }
        }
    }

    private fun resetGamepads() {
        gamepadState.value = null
        gamepadDetail.value = null
    }

    fun gamepad(events: List<Any>, now: Boolean) {
        if (!viewOnly && _phase.value == Phase.Live && gamepadEnabled.value) sender.send(events, now)
    }

    fun setGamepadEnabled(on: Boolean) {
        if (viewOnly || gamepadEnabled.value == on) return
        if (!on && _phase.value == Phase.Live && gamepadState.value != null) {
            sender.send((0 until Gamepads.MAX_PADS).map { Input.gamepadRemoved(it) }, true)
        }
        gamepadPref = on
        gamepadEnabled.value = on
        persistPrefs()
    }

    private fun resetPrivacy() {
        privacyTimeout?.cancel()
        privacyState.value = null
        privacyDetail.value = null
    }

    private fun resetVirtualDisplay() {
        virtualDisplayState.value = null
        virtualDisplayIndex.value = null
        virtualDisplayWidth.value = 0
        virtualDisplayHeight.value = 0
        virtualDisplayDetail.value = null
    }

    fun canOfferFiles() = !viewOnly && handle != 0L && sid >= 0 && !closed && _phase.value == Phase.Live

    fun offerFiles(files: ClipFiles.OfferedFiles): Boolean {
        val h = handle
        val s = sid
        if (viewOnly || h == 0L || s < 0 || closed) {
            files.closeAll()
            return false
        }
        val r = Native.ctlOfferFiles(h, s, files.metaJson, files.fds)
        return !r.contains("\"err\"")
    }

    private fun currentSettings(): Quality {
        val base = quality.value
        val short = decodableMaxShort(base)
        var mask = if (base.codec == Codec.RIV) selection.rivMask else 0
        if (mask != 0) {
            displays.value.firstOrNull { it.index == currentDisplay.value }?.let { d ->
                val sizes = VideoFit.sizes(d.width, d.height, short)
                for (layer in Codec.VIDEO) {
                    if (mask and layer.rivBit != 0 && sizes.any { (w, h) -> !VideoDecoder.fits(layer, w, h) }) {
                        mask = mask and layer.rivBit.inv()
                    }
                }
            }
        }
        val q = base.copy(maxShort = short, rivVideoMask = mask)
        return if (background) q.copy(fps = minOf(q.fps, BACKGROUND_FPS)) else q
    }

    private fun decodableMaxShort(q: Quality): Int {
        var s = q.resolution?.takeIf { it >= 0 } ?: q.maxShort
        displays.value.firstOrNull { it.index == currentDisplay.value }?.let { d ->
            if ((q.resolution ?: -1) < 0) viewport?.let {
                val auto = q.resolution == -1 || (q.maxShort > 0 && Preset.match(q) != null)
                s = it.limit(d.width, d.height, s, auto)
            }
            val mask = selection.rivMask
            s = if (q.codec == Codec.RIV && mask != 0) {
                // Do not shrink a 4K desktop merely because one of several
                // video decoders is 1080p-only. Filter that layer instead.
                VideoFit.maxShort(d.width, d.height, s) { w, h ->
                    Codec.VIDEO.any { c -> mask and c.rivBit != 0 && VideoDecoder.fits(c, w, h) }
                }
            } else VideoDecoder.fitMaxShort(q.codec, d.width, d.height, s)
        }
        frameLimit?.let { (c, limit) -> if (c == q.codec) s = VideoFit.stricter(s, limit) }
        return s
    }

    private fun onTooLarge(c: Codec, w: Int, h: Int) {
        val limit = VideoDecoder.fitMaxShort(c, w, h, 0)
        if (limit == 0) return
        val prev = frameLimit?.takeIf { it.first == c }?.second ?: 0
        frameLimit = c to VideoFit.stricter(prev, limit)
        Log.i(TAG, "${w}x$h doesn't fit the ${c.label} decoder, asking for a short side of at most ${frameLimit?.second}")
        refreshSettings()
    }

    private fun refreshSettings() {
        if (currentSettings() != sentSettings) sendSettings()
    }

    @Synchronized
    private fun sendSettings() {
        val s = currentSettings()
        if (command { Commands.settings(it, s) }) sentSettings = s
    }

    private fun command(make: (sid: Int) -> JSONObject): Boolean {
        val h = handle
        val s = sid
        if (h == 0L || s < 0 || closed) return false
        val cmd = make(s)
        val r = Native.ctlCall(h, cmd.toString())
        if (r.contains("\"err\"")) {
            Log.w(TAG, "${cmd.optString("cmd")} failed: $r")
            return false
        }
        return true
    }

    internal val rivBufferSize get() = decoder.rivBufferSize

    fun setSurface(surface: Surface?, width: Int, height: Int) = decoder.setSurface(surface, width, height)

    internal val surfaceFrames get() = decoder.surfaceFrames

    /** 输入事件（触控、键盘）。`now=false` 的会和后面的鼠标移动合并 */
    fun input(events: List<Any>, now: Boolean = true) {
        if (mode != Mode.CONTROL || _phase.value != Phase.Live) return
        sender.send(events, now)
        if (events.any { (it as? JSONObject)?.optString("type") == "releaseAll" }) onReleaseAll?.invoke()
    }

    @Synchronized
    fun setQuality(q: Quality, fromUser: Boolean = true) {
        quality.value = q.copy(codec = quality.value.codec)
        refreshSettings()
        if (fromUser) persistPrefs()
    }

    fun setViewport(width: Int, height: Int, zoom: Float, fit: Boolean) {
        if (width <= 0 || height <= 0) return
        val next = if (fit) VideoFit.Viewport(width, height, zoom) else null
        if (next == pendingViewport) return
        pendingViewport = next
        val first = zoomJob == null
        zoomJob?.cancel()
        zoomJob = scope.launch {
            if (!first) delay(ZOOM_SETTLE_MS)
            viewport = next
            refreshSettings()
        }
    }

    fun usableCodecs(): List<Codec> = selection.available(hello.value?.codecs ?: emptyList())

    private fun pickCodec(host: List<Codec>) = selection.pick(host, Codec.fromWire(_preferredCodec.value))

    @Synchronized
    private fun negotiate(host: List<Codec>) {
        quality.value = quality.value.copy(codec = pickCodec(host))
        refreshSettings()
    }

    @Synchronized
    private fun onLayerError(codec: Codec) {
        if (closed || background || sid < 0 || quality.value.codec != Codec.RIV) return
        selection.rejectLayer(codec)
        refreshSettings()
    }

    @Synchronized
    private fun onDecoderError(codec: Codec, why: String) {
        // 旧流的回调不能覆盖刚选的格式。对方也可能自行降为 H.264。
        if (codec != quality.value.codec && codec != Codec.H264) return
        val next = selection.reject(codec, hello.value?.codecs ?: Codec.PRIORITY)
        Log.w(TAG, "${codec.label}: $why; requesting ${next.label}")
        quality.value = quality.value.copy(codec = next)
        decoderFailure.value = codec
        refreshSettings()
    }

    @Synchronized
    fun setCodec(c: Codec?) {
        _preferredCodec.value = c?.wire ?: ""
        if (c != null) selection.retry(c)
        decoderFailure.value = null
        negotiate(hello.value?.codecs ?: Codec.PRIORITY)
        command { Commands.keyframe(it) }
        persistPrefs()
    }

    fun selectDisplay(index: Int) {
        displays.value.firstOrNull { it.index == index }?.name?.takeIf { it.isNotBlank() }?.let {
            if (index != virtualDisplayIndex.value) preferredDisplayName = it
        }
        command { Commands.display(it, index) }
        persistPrefs()
    }

    fun setAudio(on: Boolean) {
        audioOn.value = on
        if (on) startAudio() else stopAudio()
        persistPrefs()
    }

    fun setAutoHostMute(on: Boolean) {
        if (mode != Mode.CONTROL || hostMute.value == null) return
        autoHostMute.value = on
        persistPrefs()
    }

    fun setHostMute(on: Boolean) {
        if (viewOnly || hostMute.value == null) return
        hostMuteWanted = on
        command { Commands.hostMute(it, on) }
    }

    private fun sendPrivacy(on: Boolean) {
        if (privacyState.value == null || handle == 0L || sid < 0 || closed) return
        if (!command { Commands.privacy(it, on) }) {
            privacyDetail.value = app.getString(R.string.privacy_timeout)
            privacyState.value = PrivacyState.FAILED
            privacyWanted = false
            return
        }
        privacyDetail.value = null
        privacyState.value = if (on) PrivacyState.STARTING else PrivacyState.OFF
        watchPrivacy()
    }

    private fun effectiveVirtualResolution(): Pair<Int, Int> {
        resolutionFor(activeMatchScreenMode.value)?.let { return it }
        return virtualWidth.value to virtualHeight.value
    }

    private fun applyPortraitEffect(effect: PortraitAutoEffect) {
        if (effect.privacyOn == false) sendPrivacy(false)
        when (effect.virtualDisplayOn) {
            true -> sendVirtualDisplay(true)
            false -> sendVirtualDisplay(false)
            null -> Unit
        }
        if (effect.privacyOn == true) sendPrivacy(true)
    }

    private fun applyPortraitHostStatus(): Pair<PortraitAutoEffect, Boolean> {
        val (effect, pendingPriv) = synchronized(screenResLock) {
            val eligible = mode == Mode.CONTROL && !isTv && !os.isPhone
            val (next, eff) = portraitAuto.onHostStatus(
                eligible = eligible,
                virtualState = virtualDisplayState.value,
                privacyState = if (privacyOverride == false) PrivacyState.NOT_ALLOWED else privacyState.value,
            )
            portraitAuto = next
            syncEffectiveMatchModeLocked()
            if (eff.virtualDisplayOn == true) virtualDisplayWanted = true
            if (eff.privacyOn == true) privacyWanted = true
            eff to next.pendingPrivacySync
        }
        applyPortraitEffect(effect)
        return effect to pendingPriv
    }

    fun setPortraitMode(portrait: Boolean) {
        if (mode != Mode.CONTROL || isTv) return
        val effect = synchronized(screenResLock) {
            val eligible = !os.isPhone
            val currentVdActive = virtualDisplayWanted || virtualDisplayState.value?.active == true
            val currentPrivActive = privacyWanted || privacyState.value?.active == true
            val (next, eff) = portraitAuto.onOrientationChanged(
                portrait = portrait,
                eligible = eligible,
                currentVirtualActive = currentVdActive,
                currentPrivacyActive = currentPrivActive,
                baseMatchMode = matchScreenMode.value,
                virtualState = virtualDisplayState.value,
                privacyState = if (privacyOverride == false) PrivacyState.NOT_ALLOWED else privacyState.value,
            )
            portraitAuto = next
            syncEffectiveMatchModeLocked()
            if (portrait) {
                if (next.active && (next.ownsVirtualEnable || next.ownsVirtualResolution)) {
                    virtualDisplayWanted = true
                }
                if (next.active && next.ownsPrivacyEnable) {
                    privacyWanted = true
                }
            } else {
                if (eff.privacyOn == false) privacyWanted = false
                if (eff.virtualDisplayOn == false) virtualDisplayWanted = false
            }
            if (eff.virtualDisplayOn != null) {
                screenResJob?.cancel()
                screenResJob = null
            }
            eff
        }
        applyPortraitEffect(effect)
        syncLinkedScreenMode()
    }

    fun setVirtualPosition(side: Int) {
        if (mode != Mode.CONTROL || side !in 0..4) return
        virtualPosition.value = side
        if (virtualDisplayState.value == VirtualDisplayState.ON) sendVirtualDisplay(true, true)
    }

    fun setVirtualScale(scale: Int) {
        if (mode != Mode.CONTROL || scale == virtualScale.value) return
        virtualScale.value = scale
        persistPrefs()
        if (virtualDisplayState.value == VirtualDisplayState.ON) sendVirtualDisplay(true, true)
    }

    fun setPrivacyOnConnect(on: Boolean) {
        if (mode != Mode.CONTROL) return
        privacyOnConnect.value = on
        persistPrefs()
    }

    private fun sendVirtualDisplay(on: Boolean, force: Boolean = false) {
        if (virtualDisplayState.value == null || handle == 0L || sid < 0 || closed) return
        synchronized(screenResLock) {
            screenResJob?.cancel()
            screenResJob = null
        }
        if (on) {
            val res = effectiveVirtualResolution()
            if (!force && virtualDisplayState.value == VirtualDisplayState.ON &&
                res.first > 0 && res.second > 0 &&
                virtualDisplayWidth.value == res.first &&
                virtualDisplayHeight.value == res.second
            ) {
                lastSentVirtualRes = res
                return
            }
            lastSentVirtualRes = res
            command { Commands.virtualDisplay(it, true, res.first, res.second, virtualScale.value, virtualPosition.value) }
            virtualDisplayDetail.value = null
            virtualDisplayState.value = VirtualDisplayState.STARTING
        } else {
            lastSentVirtualRes = null
            command { Commands.virtualDisplay(it, false, 0, 0) }
            virtualDisplayDetail.value = null
            virtualDisplayState.value = VirtualDisplayState.OFF
            virtualDisplayIndex.value = null
            virtualDisplayWidth.value = 0
            virtualDisplayHeight.value = 0
        }
    }

    fun setPrivacy(on: Boolean) {
        if (mode != Mode.CONTROL) return
        val s = privacyState.value
        if (s != null && !s.usable) return
        synchronized(screenResLock) {
            portraitAuto = portraitAuto.onManualPrivacy(on)
            syncEffectiveMatchModeLocked()
        }
        privacyOverride = on
        privacyPref = on
        privacyWanted = on
        sendPrivacy(on)
        persistPrefs()
    }

    private fun requestPortraitPrivacy() {
        if (isTv || os.isPhone) return
        val (w, h) = effectiveVirtualResolution()
        if (!VirtualDisplayRes.needsPortraitPrivacy(w, h, privacyOverride, privacyState.value)) return
        privacyWanted = true
        sendPrivacy(true)
    }

    fun setMatchScreenMode(mode: PhoneScreenMode, activate: Boolean) {
        if (this.mode != Mode.CONTROL || isTv) return
        val s = virtualDisplayState.value
        if (mode.enabled && (s == VirtualDisplayState.UNAVAILABLE || os.isPhone)) return
        val changed: Boolean
        synchronized(screenResLock) {
            screenResJob?.cancel()
            screenResJob = null
            portraitAuto = portraitAuto.onManualMatchScreenMode(activate)
            changed = matchScreenMode.value != mode ||
                !matchScreenTouched ||
                (activate && (!virtualDisplayPref || !virtualDisplayWanted || !virtualDisplayTouched))
            matchScreenMode.value = mode
            matchScreenTouched = true
            syncEffectiveMatchModeLocked()
        }
        if (activate) {
            virtualDisplayPref = true
            virtualDisplayWanted = true
            virtualDisplayTouched = true
            syncLinkedScreenMode()
            if (s != null) sendVirtualDisplay(true)
            requestPortraitPrivacy()
        } else {
            syncLinkedScreenMode()
        }
        if (changed) persistPrefs()
    }

    fun updateScreenSize(width: Int, height: Int) {
        if (mode != Mode.CONTROL || isTv || width <= 0 || height <= 0) return
        val canonical = VirtualDisplayRes.orient(width, height, landscape = true)
        if (screenSizePx.value == canonical) return
        screenSizePx.value = canonical
        scheduleMatchScreenSync()
    }

    private fun scheduleMatchScreenSync() {
        if (mode != Mode.CONTROL || isTv || closed) return
        val s = virtualDisplayState.value
        val effectiveMode = activeMatchScreenMode.value
        if (!effectiveMode.enabled || s == null || !s.active || os.isPhone) return
        val target = resolutionFor(effectiveMode) ?: return
        if (target == lastSentVirtualRes) return
        if (s == VirtualDisplayState.ON &&
            virtualDisplayWidth.value == target.first &&
            virtualDisplayHeight.value == target.second
        ) {
            return
        }
        synchronized(screenResLock) {
            screenResJob?.cancel()
            screenResJob = scope.launch {
                delay(SCREEN_RES_SETTLE_MS)
                val currentMode = activeMatchScreenMode.value
                if (closed || !currentMode.enabled) return@launch
                val state = virtualDisplayState.value ?: return@launch
                if (!state.active || os.isPhone) return@launch
                val latest = resolutionFor(currentMode) ?: return@launch
                if (latest == lastSentVirtualRes) return@launch
                if (state == VirtualDisplayState.ON &&
                    virtualDisplayWidth.value == latest.first &&
                    virtualDisplayHeight.value == latest.second
                ) {
                    return@launch
                }
                sendVirtualDisplay(true)
            }
        }
    }

    fun setVirtualDisplay(on: Boolean, width: Int? = null, height: Int? = null) {
        if (!on && privacyState.value?.active == true) return
        if (mode != Mode.CONTROL) return
        val s = virtualDisplayState.value
        if (on && s == VirtualDisplayState.UNAVAILABLE) return
        val hasExplicitSize = width != null && height != null
        synchronized(screenResLock) {
            screenResJob?.cancel()
            screenResJob = null
            portraitAuto = portraitAuto.onManualVirtualDisplay(on, hasExplicitSize = hasExplicitSize)
            if (width != null && height != null) {
                val (w, h) = VirtualDisplayRes.clamp(width, height)
                virtualWidth.value = w
                virtualHeight.value = h
                if (!isTv && matchScreenMode.value.enabled) {
                    matchScreenMode.value = PhoneScreenMode.OFF
                    matchScreenTouched = true
                }
            }
            if (!on && !isTv && matchScreenMode.value.enabled) {
                matchScreenTouched = true
            }
            syncEffectiveMatchModeLocked()
        }
        virtualDisplayPref = on
        virtualDisplayWanted = on
        virtualDisplayTouched = true
        syncLinkedScreenMode()
        sendVirtualDisplay(on)
        if (on) requestPortraitPrivacy()
        persistPrefs()
    }

    fun setVirtualResolution(width: Int, height: Int) {
        if (mode != Mode.CONTROL) return
        val (w, h) = VirtualDisplayRes.clamp(width, height)
        val wasMatching = matchScreenMode.value.enabled
        val changed = virtualWidth.value != w || virtualHeight.value != h || !virtualDisplayTouched
        synchronized(screenResLock) {
            screenResJob?.cancel()
            screenResJob = null
            portraitAuto = portraitAuto.onManualVirtualResolution()
            virtualWidth.value = w
            virtualHeight.value = h
            virtualDisplayTouched = true
            if (wasMatching) {
                matchScreenMode.value = PhoneScreenMode.OFF
                matchScreenTouched = true
                if (virtualDisplayWanted || virtualDisplayState.value?.active == true) {
                    virtualDisplayPref = true
                    virtualDisplayWanted = true
                }
            }
            syncEffectiveMatchModeLocked()
        }
        syncLinkedScreenMode()
        if (virtualDisplayWanted || virtualDisplayState.value?.active == true) {
            sendVirtualDisplay(true)
        }
        if (changed || wasMatching) persistPrefs()
    }

    fun setClipboardSync(on: Boolean) {
        if (viewOnly || clipboardSync.value == on) return
        clipboardSyncPref = on
        clipboardSync.value = on
        command { Commands.clipboardSync(it, on) }
        persistPrefs()
    }

    @Synchronized
    fun setAvSync(on: Boolean) {
        avSyncOn.value = on
        sync.setEnabled(on && audio != null)
        decoder.refreshTiming()
        persistPrefs()
    }

    @Synchronized
    private fun startAudio(tell: Boolean = true) {
        if (closed || background || !audioOn.value) return
        if (audio == null) {
            audioError.value = null
            val token = sync.reset()
            audioToken = token
            sync.setEnabled(avSyncOn.value)
            audio = AudioPlayer(sync, token) { error ->
                synchronized(this) {
                    if (audioToken == token) {
                        audioError.value = error
                        audio = null
                        audioToken = sync.reset()
                        sync.setEnabled(false)
                        decoder.refreshTiming()
                    }
                }
            }
        }
        if (tell) command { Commands.audio(it, true) }
    }

    @Synchronized
    private fun stopAudio() {
        command { Commands.audio(it, false) }
        audio?.release()
        audio = null
        audioToken = sync.reset()
        sync.setEnabled(false)
        decoder.refreshTiming()
    }

    fun system(action: SystemAction) {
        if (hello.value?.actions?.contains(action) == true) input(listOf(Input.system(action)))
    }

    fun sendClipboard(text: String) {
        if (!viewOnly && text.isNotEmpty()) command { Commands.clipboard(it, text) }
    }

    fun typeText(text: String) {
        text.chunked(512).forEach { input(listOf(Input.text(it))) }
    }

    fun retryNow() = signal()

    fun setBackground(bg: Boolean) {
        if (background == bg) return
        background = bg
        if (bg) mic.stop()
        applyBackground()
    }

    private fun applyBackground() {
        sendSettings()
        if (background) stopAudio() else if (audioOn.value) startAudio()
    }

    fun close() {
        if (closed) return
        mic.stop(reset = true)
        closed = true
        synchronized(screenResLock) {
            screenResJob?.cancel()
            screenResJob = null
        }
        app.account.flushDevicePrefsAsync(code)
        signal()
        val (h, s) = handle to sid
        sender.release()
        if (h != 0L && s >= 0) {
            thread(name = "airhand-close") {
                Native.ctlCall(h, Commands.disconnect(s).toString())
            }
        }
        stopAudio()
        decoder.release()
        scope.cancel()
        if (_phase.value !is Phase.Failed) _phase.value = Phase.Closed
    }

    companion object {
        private const val TAG = "airhand"
        private const val FIRST_SERVER_WAIT_MS = 12_000L
        private const val RETRY_MS = 800L
        private const val OFFLINE_RECHECK_MS = 60_000L
        private const val BACKGROUND_FPS = 2

        private const val ZOOM_SETTLE_MS = 400L
        private const val SCREEN_RES_SETTLE_MS = 350L
        private const val MAX_CURSOR_DIM = 512

        internal fun parseCursorPixels(b: ByteArray, w: Int, h: Int): IntArray? {
            if (w !in 1..MAX_CURSOR_DIM || h !in 1..MAX_CURSOR_DIM) return null
            var o = Media.payload(b)
            val needed = w.toLong() * h.toLong() * 4L
            if (b.size.toLong() < o.toLong() + needed) return null
            val px = IntArray(w * h)
            for (i in px.indices) {
                val r = b[o].toInt() and 0xff
                val g = b[o + 1].toInt() and 0xff
                val bl = b[o + 2].toInt() and 0xff
                val a = b[o + 3].toInt() and 0xff
                px[i] = (a shl 24) or (r shl 16) or (g shl 8) or bl
                o += 4
            }
            return px
        }

        // Measure the actual glyph once per slot, not the padded desktop cursor canvas.
        internal fun cursorBounds(px: IntArray, shape: Media.Shape): Media.Shape? {
            val w = shape.width
            val h = shape.height
            if (w !in 1..MAX_CURSOR_DIM || h !in 1..MAX_CURSOR_DIM || px.size != w * h) return null
            var left = w
            var top = h
            var right = -1
            var bottom = -1
            for (i in px.indices) {
                if (px[i] ushr 24 == 0) continue
                left = minOf(left, i % w)
                top = minOf(top, i / w)
                right = maxOf(right, i % w)
                bottom = i / w
            }
            if (right < left) return null
            return Media.Shape(right - left + 1, bottom - top + 1, shape.hotX - left, shape.hotY - top)
        }

        private fun decodeCursor(b: ByteArray, s: Media.Shape): CursorState? {
            val px = parseCursorPixels(b, s.width, s.height) ?: return null
            val crop = cursorBounds(px, s) ?: return null
            val offset = (s.hotY - crop.hotY) * s.width + (s.hotX - crop.hotX)
            val bitmap = Bitmap.createBitmap(px, offset, s.width, crop.width, crop.height, Bitmap.Config.ARGB_8888)
            return CursorState(bitmap = bitmap, hotX = crop.hotX, hotY = crop.hotY)
        }
    }
}

private fun JSONArray?.strings(): List<String> = if (this == null) emptyList() else (0 until length()).map { optString(it) }
