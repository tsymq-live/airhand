package app.airhand.android.ui.session

import android.annotation.SuppressLint
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.Surface
import android.view.View
import android.view.WindowManager
import android.widget.Toast
import app.airhand.android.ui.AirhandActivity
import androidx.activity.compose.setContent
import androidx.annotation.RequiresApi
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CloudOff
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.lifecycleScope
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.controller.Gamepads
import app.airhand.android.controller.PadState
import app.airhand.android.controller.RemoteSession
import app.airhand.android.core.Code
import app.airhand.android.core.OsKind
import app.airhand.android.core.PhoneScreenMode
import app.airhand.android.core.ScreenMetrics
import app.airhand.android.ui.Messages
import app.airhand.android.ui.theme.AirhandTheme
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch

class SessionActivity : AirhandActivity(), RemoteView.Host {
    private val app get() = AirhandApp.instance
    private var session: RemoteSession? = null
    private lateinit var view: RemoteView
    private val keyboardOpen = mutableStateOf(false)
    private val orientation = ScreenOrientation()
    private val landscape = mutableStateOf(true)
    private var autoRotate = false
    private var lastLinkedScreenMode: PhoneScreenMode = PhoneScreenMode.OFF
    private var lastDecorSize: Pair<Int, Int>? = null
    private var decorLayoutListener: View.OnLayoutChangeListener? = null

    private var gamepads: Gamepads? = null

    private val started = MutableStateFlow(false)

    private val focused = MutableStateFlow(false)

    override val keyboard = KeyboardController(
        swapCtrlCommand = { session?.let { it.os == OsKind.MAC && it.swapCtrlCommand.value } == true },
    ) { events -> session?.input(events, true) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val s = app.session.value
        if (s == null) {
            finish()
            return
        }
        session = s
        val tv = s.mode == RemoteSession.Mode.TV || AirhandApp.isTv(this)
        volumeControlStream = AudioManager.STREAM_MUSIC
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            window.attributes.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
        WindowInsetsControllerCompat(window, window.decorView).apply {
            hide(WindowInsetsCompat.Type.systemBars())
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
        view = RemoteView(this, this).apply {
            interactive = !tv && !s.viewOnly
            if (!interactive) {
                isFocusable = false
                isFocusableInTouchMode = false
                showCursor = false
            }
        }
        if (AirhandApp.isTv(this)) {
            requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        } else {
            autoRotate = app.settings.value.autoRotate
            orientation.remoteOs(s.os)
            lastLinkedScreenMode = s.linkedScreenMode.value
            if (lastLinkedScreenMode.enabled) {
                orientation.set(if (autoRotate) lastLinkedScreenMode.landscape else currentLandscape())
            }
            applyOrientation()
            reportScreenSize()
            syncPortraitMode()
            val listener = View.OnLayoutChangeListener { _, left, top, right, bottom, _, _, _, _ ->
                val size = (right - left) to (bottom - top)
                if (size.first > 0 && size.second > 0 && size != lastDecorSize) {
                    lastDecorSize = size
                    reportScreenSize()
                }
            }
            decorLayoutListener = listener
            window.decorView.addOnLayoutChangeListener(listener)
            lifecycleScope.launch {
                app.settings.flow.collect { st ->
                    if (autoRotate != st.autoRotate) {
                        autoRotate = st.autoRotate
                        orientation.clearChoice()
                        if (s.linkedScreenMode.value.enabled) {
                            orientation.set(if (autoRotate) s.linkedScreenMode.value.landscape else currentLandscape())
                        }
                        applyOrientation()
                        reportScreenSize()
                        syncPortraitMode()
                    }
                }
            }
            lifecycleScope.launch {
                combine(s.hostOs, s.hello) { hostOs, hello ->
                    hello?.platform?.takeIf { it != OsKind.UNKNOWN } ?: OsKind.of(hostOs)
                }.distinctUntilChanged().collect { os ->
                    val prev = orientation.landscape
                    orientation.remoteOs(os)
                    if (!autoRotate && !s.linkedScreenMode.value.enabled && orientation.landscape != prev) {
                        applyOrientation()
                        reportScreenSize()
                    }
                    syncPortraitMode()
                }
            }
            lifecycleScope.launch {
                s.linkedScreenMode.collect { mode ->
                    if (mode != lastLinkedScreenMode) {
                        val lastMode = lastLinkedScreenMode
                        lastLinkedScreenMode = mode
                        if (mode.enabled) {
                            orientation.set(if (autoRotate || lastMode.enabled) mode.landscape else currentLandscape())
                        } else {
                            orientation.clearChoice()
                        }
                        applyOrientation()
                        syncPortraitMode()
                    }
                }
            }
        }
        lifecycleScope.launch {
            s.clipboardIn.collect { Toast.makeText(this@SessionActivity, R.string.clipboard_received, Toast.LENGTH_SHORT).show() }
        }
        lifecycleScope.launch { s.rivBufferSize.collect(view::setRivBufferSize) }
        val pads = startGamepads(s)
        setContent {
            AirhandTheme(dark = true) {
                if (tv) {
                    TvSession(s, view, pads, onExit = ::exit)
                } else {
                    PhoneSession(s, view, keyboard, keyboardOpen, landscape.value, onRotate = ::rotate, onExit = ::exit)
                }
            }
        }
    }

    private fun startGamepads(s: RemoteSession): Gamepads {
        val pads = Gamepads(this) { events, now -> s.gamepad(events, now) }
        gamepads = pads
        s.onRumble = pads::rumble
        s.onReleaseAll = { runOnUiThread { pads.resync() } }
        var told = false
        pads.onRefused = {
            val st = s.gamepadState.value
            if (!told && st != null) {
                told = true
                val hint = Messages.gamepadHint(this, st, s.os, s.gamepadDetail.value)
                Toast.makeText(this, getString(R.string.gamepad_refused, hint), Toast.LENGTH_LONG).show()
            }
        }
        var screenTold = false
        pads.onScreenIdle = {
            val text = when {
                s.phase.value != RemoteSession.Phase.Live -> null
                !s.gamepadEnabled.value -> R.string.gamepad_screen_off
                s.gamepadState.value == null -> R.string.gamepad_screen_unknown
                else -> null
            }
            if (!screenTold && text != null) {
                screenTold = true
                Toast.makeText(this, text, Toast.LENGTH_LONG).show()
            }
        }
        lifecycleScope.launch {
            combine(s.phase, s.gamepadState, s.gamepadEnabled, started, focused) { phase, st, on, fg, focus ->
                Triple(phase == RemoteSession.Phase.Live && st != null && on && fg && focus, st, on)
            }.collect { (active, st, _) ->
                pads.refuse = st?.usable != true
                pads.active = active
                if (st == null) told = false
                screenTold = false
            }
        }
        lifecycleScope.launch { pads.pads.collect { s.localPads.value = it } }
        return pads
    }

    private fun currentLandscape() = resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE

    private fun effectiveLandscape(configOrientation: Int = resources.configuration.orientation): Boolean =
        if (autoRotate && orientation.chosen == null) {
            configOrientation == Configuration.ORIENTATION_LANDSCAPE
        } else {
            orientation.landscape
        }

    private fun syncPortraitMode(configOrientation: Int = resources.configuration.orientation) {
        val s = session ?: return
        if (AirhandApp.isTv(this) || s.viewOnly) return
        s.setPortraitMode(!effectiveLandscape(configOrientation))
    }

    private fun applyOrientation() {
        if (autoRotate && orientation.chosen == null) {
            requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR
            landscape.value = resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE
            return
        }
        val wantLandscape = orientation.landscape
        landscape.value = wantLandscape
        requestedOrientation = if (wantLandscape) {
            ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
        } else {
            ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (!AirhandApp.isTv(this)) {
            landscape.value = newConfig.orientation == Configuration.ORIENTATION_LANDSCAPE
            reportScreenSize()
            syncPortraitMode(newConfig.orientation)
        }
    }

    private fun rotate() {
        val currentLandscape = if (autoRotate && orientation.chosen == null) {
            landscape.value
        } else {
            orientation.landscape
        }
        orientation.toggle(currentLandscape)
        applyOrientation()
        val s = session
        if (s != null) {
            syncPortraitMode()
            if (s.linkedScreenMode.value.enabled && orientation.landscape != s.linkedScreenMode.value.landscape) {
                lastLinkedScreenMode = if (orientation.landscape) PhoneScreenMode.LANDSCAPE else PhoneScreenMode.PORTRAIT
                s.setMatchScreenMode(lastLinkedScreenMode, activate = true)
            }
        }
    }

    private fun reportScreenSize() {
        val s = session ?: return
        if (AirhandApp.isTv(this) || s.viewOnly) return
        val (w, h) = ScreenMetrics.windowSizePx(this) ?: return
        s.updateScreenSize(w, h)
    }

    fun exit() {
        session?.let { app.endSession(it) }
        finish()
    }

    override fun onStart() {
        super.onStart()
        session?.setBackground(false)
        started.value = true
    }

    override fun onStop() {
        super.onStop()
        session?.setBackground(true)
        started.value = false
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        focused.value = hasFocus
    }

    override fun onDestroy() {
        val s = session
        decorLayoutListener?.let {
            window.decorView.removeOnLayoutChangeListener(it)
            decorLayoutListener = null
        }
        gamepads?.release()
        if (s != null && s.onRumble != null) {
            s.onRumble = null
            s.onReleaseAll = null
        }
        if (s != null && isFinishing && !isChangingConfigurations && app.session.value === s) {
            android.util.Log.i("airhand", "the session screen went away (task removed), disconnecting")
            app.endSession(s)
        }
        super.onDestroy()
    }

    @SuppressLint("RestrictedApi")
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (gamepads?.key(event) == true) return true
        if (::view.isInitialized && session?.phase?.value == RemoteSession.Phase.Live && view.hardwareKey(event)) return true
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean {
        if (gamepads?.motion(ev) == true) return true
        return super.dispatchGenericMotionEvent(ev)
    }

    override fun onSurface(surface: Surface?, width: Int, height: Int) {
        session?.setSurface(surface, width, height)
    }

    override fun onViewport(width: Int, height: Int, zoom: Float, fit: Boolean) {
        session?.setViewport(width, height, zoom, fit)
    }

    override fun onInput(events: List<Any>, now: Boolean) {
        session?.input(events, now)
    }

    override fun onToggleKeyboard() {
        keyboardOpen.value = !keyboardOpen.value
    }

    override fun onScreenPad(state: PadState?, rumble: Boolean) {
        gamepads?.screen(state, rumble)
    }
}

@Composable
fun SessionStatus(session: RemoteSession, big: Boolean, onExit: () -> Unit): Boolean {
    val ctx = LocalContext.current
    val phase by session.phase.collectAsState()
    val video by session.videoSize.collectAsState()
    val name by session.hostName.collectAsState()
    val who = name.ifBlank { Code.format(session.code) }
    LaunchedEffect(phase) { if (phase is RemoteSession.Phase.Closed) onExit() }

    data class St(val busy: Boolean, val title: String, val detail: String?, val icon: Boolean, val ended: Boolean, val scrim: Boolean)

    val st: St? = when (val p = phase) {
        RemoteSession.Phase.Connecting -> St(true, ctx.getString(R.string.session_connecting, who), null, false, false, true)
        RemoteSession.Phase.Live -> if (video == null) St(true, ctx.getString(R.string.session_waiting_video), null, false, false, false) else null
        is RemoteSession.Phase.Reconnecting -> St(true, ctx.getString(R.string.session_reconnecting), Messages.problem(ctx, p.reason), false, false, true)
        is RemoteSession.Phase.WaitingHost -> St(true, ctx.getString(R.string.session_waiting_host, who), ctx.getString(R.string.session_waiting_host_detail), true, false, true)
        is RemoteSession.Phase.Ended -> St(false, ctx.getString(R.string.session_ended), Messages.problem(ctx, p.reason), true, true, true)
        is RemoteSession.Phase.Failed -> St(false, ctx.getString(R.string.session_ended), Messages.problem(ctx, p.reason), true, true, true)
        RemoteSession.Phase.Closed -> null
    }
    AnimatedVisibility(st != null, enter = fadeIn(), exit = fadeOut()) {
        val s = st ?: return@AnimatedVisibility
        val focus = androidx.compose.runtime.remember { FocusRequester() }
        Box(
            Modifier
                .fillMaxSize()
                .background(if (s.scrim) Color.Black.copy(alpha = 0.72f) else Color.Transparent),
            contentAlignment = Alignment.Center,
        ) {
            Column(
                Modifier
                    .widthIn(max = if (big) 640.dp else 420.dp)
                    .padding(32.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                when {
                    s.busy && !s.icon -> CircularProgressIndicator(Modifier.size(if (big) 56.dp else 40.dp), color = Color.White)
                    s.ended -> Icon(Icons.Outlined.LinkOff, null, tint = Color.White, modifier = Modifier.size(if (big) 64.dp else 48.dp))
                    else -> Icon(Icons.Outlined.CloudOff, null, tint = Color.White, modifier = Modifier.size(if (big) 64.dp else 48.dp))
                }
                Spacer(Modifier.height(20.dp))
                Text(
                    s.title,
                    color = Color.White,
                    style = if (big) MaterialTheme.typography.headlineMedium else MaterialTheme.typography.titleMedium,
                    textAlign = TextAlign.Center,
                )
                s.detail?.let {
                    Spacer(Modifier.height(8.dp))
                    Text(
                        it,
                        color = Color.White.copy(alpha = 0.75f),
                        style = MaterialTheme.typography.bodyMedium,
                        fontSize = if (big) 18.sp else 14.sp,
                        textAlign = TextAlign.Center,
                    )
                }
                Spacer(Modifier.height(24.dp))
                if (s.ended) {
                    Button(onClick = onExit, modifier = Modifier.focusRequester(focus), shape = RoundedCornerShape(24.dp)) {
                        Text(stringResource(R.string.back))
                    }
                } else if (s.scrim) {
                    if (phase is RemoteSession.Phase.WaitingHost) {
                        OutlinedButton(onClick = { session.retryNow() }) { Text(stringResource(R.string.retry)) }
                        Spacer(Modifier.height(8.dp))
                    }
                    OutlinedButton(onClick = onExit, modifier = Modifier.focusRequester(focus)) {
                        Text(stringResource(R.string.disconnect), color = Color.White)
                    }
                }
            }
        }
        LaunchedEffect(s.ended, s.scrim) {
            if (big && s.scrim) runCatching { focus.requestFocus() }
        }
    }
    return st != null && st.scrim
}
