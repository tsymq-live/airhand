package app.airhand.android.ui.session

import android.view.KeyEvent as AndroidKeyEvent
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AspectRatio
import androidx.compose.material.icons.outlined.SportsEsports
import androidx.compose.material.icons.outlined.HighQuality
import androidx.compose.material.icons.outlined.Sync
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Monitor
import androidx.compose.material.icons.automirrored.outlined.VolumeOff
import androidx.compose.material.icons.automirrored.outlined.VolumeUp
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.nativeKeyCode
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.key.key
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.controller.Gamepads
import app.airhand.android.controller.RemoteSession
import app.airhand.android.core.Code
import app.airhand.android.core.GamepadSupport
import app.airhand.android.core.Codec
import app.airhand.android.core.OsKind
import app.airhand.android.core.Preset
import app.airhand.android.core.VirtualDisplayRes
import app.airhand.android.core.VirtualDisplayState
import app.airhand.android.data.ScaleMode
import app.airhand.android.ui.Messages
import app.airhand.android.ui.phone.presetName
import app.airhand.android.ui.theme.Brand
import app.airhand.android.ui.tv.TvQualityDialog
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlin.math.roundToInt

@Composable
fun TvSession(session: RemoteSession, view: RemoteView, pads: Gamepads?, onExit: () -> Unit) {
    val ctx = LocalContext.current
    val video by session.videoSize.collectAsState()
    val phase by session.phase.collectAsState()
    val displays by session.displays.collectAsState()
    val current by session.currentDisplay.collectAsState()
    val name by session.hostName.collectAsState()
    val notices by session.notices.collectAsState()
    val guestThrottled by session.guestThrottled.collectAsState()
    val hello by session.hello.collectAsState()
    val tvScale by session.tvScale.collectAsState()
    val os = OsKind.of(hello?.os)
    val settings by AirhandApp.instance.settings.flow.collectAsState()

    var menu by remember { mutableStateOf(false) }
    var info by remember { mutableStateOf(false) }
    var cropLocked by remember { mutableStateOf(false) }
    var hint by remember { mutableStateOf(true) }
    var confirmExit by remember { mutableStateOf(false) }
    var toast by remember { mutableStateOf<String?>(null) }
    val failedDecoder by session.decoderFailure.collectAsState()
    LaunchedEffect(failedDecoder) {
        failedDecoder?.let {
            val next = session.quality.value.codec
            toast = if (it == next) ctx.getString(R.string.decoder_failed, it.label)
            else ctx.getString(R.string.decoder_fallback, it.label, next.label)
        }
    }
    val root = remember { FocusRequester() }

    LaunchedEffect(view, video, current, phase, tvScale) {
        view.setTvScale(tvScale)
        video?.let { view.setVideoSize(it.first, it.second) }
        if (tvScale == ScaleMode.AUTO && phase == RemoteSession.Phase.Live && video != null) {
            view.videoSurface.collectLatest { source ->
                cropLocked = false
                view.setTvScale(ScaleMode.AUTO)
                if (source == null) return@collectLatest
                // 锁定时停止取样；解锁后从当前裁剪继续，不先闪回整帧。
                var crop = TvCrop.FULL
                snapshotFlow { cropLocked }.collectLatest { locked ->
                    if (!locked) watchTvCrop(source, session::surfaceFrames, crop) {
                        crop = it
                        view.setTvScale(ScaleMode.AUTO, it)
                    }
                }
            }
        }
    }
    LaunchedEffect(phase, video) {
        if (phase == RemoteSession.Phase.Live && video != null) {
            hint = true
            delay(6000)
            hint = false
        }
    }
    LaunchedEffect(toast) {
        if (toast != null) {
            delay(2500)
            toast = null
        }
    }
    LaunchedEffect(menu, confirmExit) { if (!menu && !confirmExit) runCatching { root.requestFocus() } }
    LaunchedEffect(pads, menu, confirmExit) { pads?.paused = menu || confirmExit }
    DisposableEffect(pads) {
        pads?.onMenuChord = { menu = true }
        onDispose { pads?.onMenuChord = null }
    }

    fun switchDisplay(step: Int) {
        if (displays.size < 2) return
        val i = (displays.indexOfFirst { it.index == current }.coerceAtLeast(0) + step + displays.size) % displays.size
        session.selectDisplay(displays[i].index)
        toast = ctx.getString(R.string.display_n, displays[i].index + 1)
    }

    BackHandler {
        if (menu) menu = false else confirmExit = true
    }

    Box(
        Modifier
            .fillMaxSize()
            .background(Color.Black)
            .focusRequester(root)
            .focusable()
            .onPreviewKeyEvent { e ->
                if (menu && e.key.nativeKeyCode == AndroidKeyEvent.KEYCODE_BACK) {
                    if (e.type == KeyEventType.KeyUp) menu = false
                    return@onPreviewKeyEvent true
                }
                if (menu || confirmExit || e.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                when (e.key.nativeKeyCode) {
                    AndroidKeyEvent.KEYCODE_DPAD_CENTER, AndroidKeyEvent.KEYCODE_ENTER, AndroidKeyEvent.KEYCODE_MENU,
                    AndroidKeyEvent.KEYCODE_NUMPAD_ENTER, AndroidKeyEvent.KEYCODE_DPAD_UP, AndroidKeyEvent.KEYCODE_DPAD_DOWN -> {
                        menu = true
                        true
                    }
                    AndroidKeyEvent.KEYCODE_DPAD_LEFT -> {
                        switchDisplay(-1)
                        true
                    }
                    AndroidKeyEvent.KEYCODE_DPAD_RIGHT -> {
                        switchDisplay(1)
                        true
                    }
                    else -> false
                }
            },
    ) {
        AndroidView(factory = { view }, modifier = Modifier.fillMaxSize())

        SessionStatus(session, big = true, onExit = onExit)

        Column(Modifier.align(Alignment.TopCenter).padding(top = 24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            if (guestThrottled && phase == RemoteSession.Phase.Live) {
                val seconds = noticeSeconds()
                if (seconds > 0) Text(
                    stringResource(R.string.guest_throttled_banner) + "  ·  ${seconds}s",
                    color = Color.White,
                    fontSize = 16.sp,
                    modifier = Modifier
                        .padding(4.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(Color(0xE6261E10))
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
            notices.values.mapNotNull { Messages.forViewer(it) }.forEach { n ->
                val message = Messages.notice(ctx, n, os)
                val seconds = androidx.compose.runtime.key(message) { noticeSeconds() }
                if (seconds > 0) Text(
                    "$message  ·  ${seconds}s",
                    color = Color.White,
                    fontSize = 16.sp,
                    modifier = Modifier
                        .padding(4.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(Color(0xE6261E10))
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
        }

        if (info) InfoBar(session, name, Modifier.align(Alignment.TopStart).padding(24.dp))

        AnimatedVisibility(hint && !menu, enter = fadeIn(), exit = fadeOut(), modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 40.dp)) {
            Text(
                stringResource(R.string.tv_session_hint),
                color = Color.White,
                fontSize = 18.sp,
                modifier = Modifier
                    .clip(RoundedCornerShape(24.dp))
                    .background(Color.Black.copy(alpha = 0.7f))
                    .padding(horizontal = 24.dp, vertical = 12.dp),
            )
        }
        toast?.let {
            Text(
                it,
                color = Color.White,
                fontSize = 20.sp,
                modifier = Modifier
                    .align(Alignment.Center)
                    .clip(RoundedCornerShape(16.dp))
                    .background(Color.Black.copy(alpha = 0.75f))
                    .padding(horizontal = 28.dp, vertical = 16.dp),
            )
        }

        AnimatedVisibility(
            menu,
            enter = slideInHorizontally { it } + fadeIn(),
            exit = slideOutHorizontally { it } + fadeOut(),
            modifier = Modifier.align(Alignment.CenterEnd),
        ) {
            TvMenu(
                session,
                name,
                info,
                onInfo = { info = !info },
                cropLocked = cropLocked,
                autoScale = settings.tvScale == ScaleMode.AUTO,
                onCropLock = { cropLocked = !cropLocked },
                onDisplay = { switchDisplay(1) },
                onDisconnect = {
                    menu = false
                    confirmExit = true
                },
            )
        }
    }

    if (confirmExit) {
        val focus = remember { FocusRequester() }
        AlertDialog(
            onDismissRequest = { confirmExit = false },
            title = { Text(stringResource(R.string.disconnect_title)) },
            text = { Text(stringResource(R.string.disconnect_text, name.ifBlank { Code.format(session.code) })) },
            confirmButton = {
                TextButton(onClick = {
                    confirmExit = false
                    onExit()
                }, modifier = Modifier.focusRequester(focus)) { Text(stringResource(R.string.disconnect)) }
            },
            dismissButton = { TextButton(onClick = { confirmExit = false }) { Text(stringResource(R.string.cancel)) } },
        )
        LaunchedEffect(Unit) {
            delay(100)
            runCatching { focus.requestFocus() }
        }
    }
}

@Composable
private fun InfoBar(session: RemoteSession, name: String, modifier: Modifier) {
    val stats by session.stats.collectAsState()
    val encoder by session.encoder.collectAsState()
    val safety by session.safety.collectAsState()
    val parts = listOfNotNull(
        name.ifBlank { null },
        encoder?.let { "${it.codec.label} ${it.width}×${it.height}" },
        stats?.let { "${it.fps.roundToInt()} fps" },
        stats?.rttMs?.let { stringResource(R.string.latency_ms, it.roundToInt()) },
        stats?.let { "%.1f Mbps".format(it.kbps / 1000) },
        stats?.let { stringResource(if (it.direct) R.string.path_direct else R.string.path_relayed) },
        safety?.let { stringResource(R.string.session_safety, it) },
    )
    Text(
        parts.joinToString("  ·  "),
        color = Color.White,
        fontSize = 16.sp,
        modifier = modifier
            .clip(RoundedCornerShape(12.dp))
            .background(Color.Black.copy(alpha = 0.6f))
            .padding(horizontal = 16.dp, vertical = 8.dp),
    )
}

@Composable
private fun TvMenu(
    session: RemoteSession,
    name: String,
    info: Boolean,
    onInfo: () -> Unit,
    cropLocked: Boolean,
    autoScale: Boolean,
    onCropLock: () -> Unit,
    onDisplay: () -> Unit,
    onDisconnect: () -> Unit,
) {
    val audioOn by session.audioOn.collectAsState()
    val hostMute by session.hostMute.collectAsState()
    val avSyncOn by session.avSyncOn.collectAsState()
    val displays by session.displays.collectAsState()
    val current by session.currentDisplay.collectAsState()
    val vdState by session.virtualDisplayState.collectAsState()
    val vdW by session.virtualDisplayWidth.collectAsState()
    val vdH by session.virtualDisplayHeight.collectAsState()
    val prefW by session.virtualWidth.collectAsState()
    val prefH by session.virtualHeight.collectAsState()
    val q by session.quality.collectAsState()
    val hello by session.hello.collectAsState()
    val first = remember { FocusRequester() }
    LaunchedEffect(Unit) {
        delay(50)
        runCatching { first.requestFocus() }
    }
    Column(
        Modifier
            .fillMaxHeight()
            .width(380.dp)
            .background(Color(0xF0101420))
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp, vertical = 28.dp),
    ) {
        Text(name.ifBlank { Code.format(session.code) }, color = Color.White, style = MaterialTheme.typography.headlineSmall)
        Spacer(Modifier.height(20.dp))
        TvMenuItem(
            if (audioOn) Icons.AutoMirrored.Outlined.VolumeUp else Icons.AutoMirrored.Outlined.VolumeOff,
            stringResource(R.string.tv_sound),
            stringResource(if (audioOn) R.string.on else R.string.off),
            Modifier.focusRequester(first),
        ) { session.setAudio(!audioOn) }
        hostMute?.let { mute ->
            TvMenuItem(
                Icons.AutoMirrored.Outlined.VolumeOff,
                stringResource(R.string.host_mute),
                stringResource(if (mute.failed) R.string.host_mute_failed else if (mute.on) R.string.on else R.string.off),
            ) { session.setHostMute(!mute.on) }
            val autoMute by session.autoHostMute.collectAsState()
            TvMenuItem(Icons.AutoMirrored.Outlined.VolumeOff, stringResource(R.string.auto_host_mute),
                stringResource(if (autoMute) R.string.on else R.string.off)) { session.setAutoHostMute(!autoMute) }
        }
        TvMenuItem(Icons.Outlined.Sync, stringResource(R.string.av_sync), stringResource(if (avSyncOn) R.string.on else R.string.off)) {
            session.setAvSync(!avSyncOn)
        }
        if (displays.size > 1) {
            TvMenuItem(Icons.Outlined.Monitor, stringResource(R.string.menu_displays), stringResource(R.string.display_n, current + 1)) { onDisplay() }
        }
        vdState?.takeIf { !session.viewOnly }?.let { vd ->
            val value = when {
                !vd.usable -> stringResource(R.string.virtual_unavailable_short)
                vd == VirtualDisplayState.FAILED -> stringResource(R.string.virtual_failed_short)
                vd.active && vdW > 0 && vdH > 0 -> "${vdW}×${vdH}"
                vd.active -> stringResource(R.string.on)
                else -> stringResource(R.string.off)
            }
            TvMenuItem(Icons.Outlined.Monitor, stringResource(R.string.virtual_section), value) {
                if (vd.usable) session.setVirtualDisplay(!vd.active)
            }
            if (vd.usable) {
                val resLabel = if (prefW > 0 && prefH > 0) "${prefW}×${prefH}" else stringResource(R.string.virtual_auto)
                TvMenuItem(Icons.Outlined.AspectRatio, stringResource(R.string.virtual_resolution), resLabel) {
                    val idx = VirtualDisplayRes.PRESETS.indexOfFirst { it.first == prefW && it.second == prefH }
                    val next = VirtualDisplayRes.PRESETS[(idx + 1) % VirtualDisplayRes.PRESETS.size]
                    if (vd.active) session.setVirtualDisplay(true, next.first, next.second)
                    else session.setVirtualResolution(next.first, next.second)
                }
            }
        }
        var showQuality by remember { mutableStateOf(false) }
        val prefCodec by session.preferredCodec.collectAsState()
        TvMenuItem(
            Icons.Outlined.HighQuality,
            stringResource(R.string.menu_quality),
            Preset.match(q)?.let { presetName(it) } ?: stringResource(R.string.quality_custom),
        ) { showQuality = true }
        if (showQuality) {
            TvQualityDialog(
                q = q,
                preferred = Codec.fromWire(prefCodec),
                available = if (hello != null) session.usableCodecs() else emptyList(),
                onQuality = { session.setQuality(it.copy(resolution = q.resolution)) },
                onCodec = session::setCodec,
                onDismiss = { showQuality = false },
            )
        }
        val caps = listOf(-1, 0, 540, 720, 1080, 1440, 2160)
        val cap = q.resolution ?: if (q.maxShort == 0) 0 else -1
        val capLabel = when (cap) {
            -1 -> stringResource(R.string.quality_auto)
            0 -> stringResource(R.string.quality_native)
            else -> "${cap}p"
        }
        TvMenuItem(Icons.Outlined.AspectRatio, stringResource(R.string.hud_resolution), capLabel) {
            session.setQuality(q.copy(resolution = caps[(caps.indexOf(cap) + 1) % caps.size]))
        }
        val curScale by session.tvScale.collectAsState()
        TvMenuItem(Icons.Outlined.AspectRatio, stringResource(R.string.tv_scale), scaleName(curScale)) {
            val next = ScaleMode.entries[(curScale.ordinal + 1) % ScaleMode.entries.size]
            session.setTvScale(next)
        }
        if (autoScale) {
            TvMenuItem(
                Icons.Outlined.Lock, stringResource(R.string.tv_lock_crop),
                stringResource(if (cropLocked) R.string.on else R.string.off), onClick = onCropLock,
            )
        }
        TvMenuItem(Icons.Outlined.Info, stringResource(R.string.tv_info), stringResource(if (info) R.string.on else R.string.off)) { onInfo() }
        val gamepad by session.gamepadState.collectAsState()
        val gamepadOn by session.gamepadEnabled.collectAsState()
        gamepad?.let { st ->
            TvMenuItem(
                Icons.Outlined.SportsEsports,
                stringResource(R.string.gamepads),
                when {
                    !gamepadOn -> stringResource(R.string.off)
                    st == GamepadSupport.READY -> stringResource(R.string.on)
                    else -> Messages.gamepadHint(LocalContext.current, st, session.os, session.gamepadDetail.value)
                },
            ) { session.setGamepadEnabled(!gamepadOn) }
            Text(
                stringResource(R.string.gamepad_tv_hint),
                color = Color.White.copy(alpha = 0.6f),
                fontSize = 14.sp,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
            )
        }
        TvMenuItem(Icons.Outlined.LinkOff, stringResource(R.string.disconnect), null, danger = true) { onDisconnect() }
    }
}

@Composable
fun scaleName(m: ScaleMode): String = stringResource(
    when (m) {
        ScaleMode.AUTO -> R.string.tv_scale_auto
        ScaleMode.FIT -> R.string.tv_scale_fit
        ScaleMode.FILL -> R.string.tv_scale_fill
        ScaleMode.STRETCH -> R.string.tv_scale_stretch
    },
)

@Composable
fun TvMenuItem(
    icon: ImageVector,
    title: String,
    value: String?,
    modifier: Modifier = Modifier,
    danger: Boolean = false,
    onClick: () -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    Row(
        modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(if (focused) Color.White else Color.Transparent)
            .border(if (focused) 0.dp else 1.dp, Color.White.copy(alpha = 0.08f), RoundedCornerShape(14.dp))
            .onFocusChanged { focused = it.isFocused }
            .onPreviewKeyEvent { e ->
                if (e.type == KeyEventType.KeyUp &&
                    (e.key.nativeKeyCode == AndroidKeyEvent.KEYCODE_DPAD_CENTER || e.key.nativeKeyCode == AndroidKeyEvent.KEYCODE_ENTER || e.key.nativeKeyCode == AndroidKeyEvent.KEYCODE_NUMPAD_ENTER)
                ) {
                    onClick()
                    true
                } else {
                    false
                }
            }
            .focusable()
            .padding(horizontal = 18.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val fg = when {
            focused && danger -> Brand.bad
            focused -> Color(0xFF101412)
            danger -> Brand.bad
            else -> Color.White
        }
        Icon(icon, null, tint = fg, modifier = Modifier.size(26.dp))
        Spacer(Modifier.width(16.dp))
        Text(title, color = fg, fontSize = 20.sp, modifier = Modifier.weight(1f))
        value?.let { Text(it, color = fg.copy(alpha = 0.7f), fontSize = 18.sp) }
    }
}

internal const val NOTICE_SECONDS = 8

@Composable
internal fun noticeSeconds(): Int {
    var seconds by remember { mutableStateOf(NOTICE_SECONDS) }
    LaunchedEffect(Unit) {
        repeat(NOTICE_SECONDS) {
            kotlinx.coroutines.delay(1000)
            seconds--
        }
    }
    return seconds
}
