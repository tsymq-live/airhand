package app.airhand.android.ui.session

import android.Manifest
import android.content.pm.PackageManager
import android.view.HapticFeedbackConstants
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.ExpandLess
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.outlined.HighQuality
import androidx.compose.material.icons.outlined.Keyboard
import androidx.compose.material.icons.outlined.KeyboardCommandKey
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material.icons.outlined.Mouse
import androidx.compose.material.icons.outlined.SportsEsports
import androidx.compose.material.icons.outlined.StayCurrentLandscape
import androidx.compose.material.icons.outlined.StayCurrentPortrait
import androidx.compose.material.icons.outlined.TouchApp
import androidx.compose.material.icons.automirrored.outlined.VolumeOff
import androidx.compose.material.icons.automirrored.outlined.VolumeUp
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.lerp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.controller.Input
import app.airhand.android.controller.RemoteSession
import app.airhand.android.controller.VideoDecoder
import app.airhand.android.core.Code
import app.airhand.android.core.Codec
import app.airhand.android.core.GamepadSupport
import app.airhand.android.core.MicState
import app.airhand.android.core.OsKind
import app.airhand.android.core.PhoneScreenMode
import app.airhand.android.core.Preset
import app.airhand.android.core.PrivacyState
import app.airhand.android.core.SystemAction
import app.airhand.android.core.VirtualDisplayRes
import app.airhand.android.core.VirtualDisplayState
import app.airhand.android.data.Settings
import app.airhand.android.data.SavedShortcut
import app.airhand.android.data.ShortcutDefaults
import app.airhand.android.data.TouchMode
import app.airhand.android.data.WheelMode
import app.airhand.android.ui.ConfirmDialog
import app.airhand.android.ui.Messages
import app.airhand.android.ui.OsAvatar
import app.airhand.android.ui.phone.presetDesc
import app.airhand.android.ui.phone.presetName
import app.airhand.android.ui.phone.wheelModeDesc
import app.airhand.android.ui.phone.wheelModeName
import app.airhand.android.ui.snapPercent
import app.airhand.android.ui.theme.Brand
import kotlinx.coroutines.delay
import java.util.Locale
import kotlin.math.roundToInt

internal enum class UiMode { TRACKPAD, TOUCH }

private fun gestureMode(m: UiMode, os: OsKind, touch: Boolean) = when {
    m == UiMode.TRACKPAD -> Gestures.Mode.TRACKPAD
    touch -> Gestures.Mode.MULTITOUCH
    os == OsKind.ANDROID || os == OsKind.IOS -> Gestures.Mode.PASSTHROUGH
    else -> Gestures.Mode.TOUCH
}

private fun initialMode(setting: TouchMode, os: OsKind) = when (setting) {
    TouchMode.TRACKPAD -> UiMode.TRACKPAD
    TouchMode.TOUCH -> UiMode.TOUCH
    TouchMode.AUTO -> if (os == OsKind.ANDROID || os == OsKind.IOS) UiMode.TOUCH else UiMode.TRACKPAD
}

internal enum class Page { MAIN, VIDEO, AUDIO, MOUSE_TOUCH, KEYBOARD, ON_SCREEN_KEYS, HELP }

@OptIn(ExperimentalLayoutApi::class, ExperimentalMaterial3Api::class)
@Composable
fun PhoneSession(
    session: RemoteSession,
    view: RemoteView,
    kb: KeyboardController,
    keyboardOpen: MutableState<Boolean>,
    landscape: Boolean,
    onRotate: () -> Unit,
    onExit: () -> Unit,
) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val settings by app.settings.flow.collectAsState()
    val video by session.videoSize.collectAsState()
    val cursor by session.cursor.collectAsState()
    val hello by session.hello.collectAsState()
    val hostOs by session.hostOs.collectAsState()
    val name by session.hostName.collectAsState()
    val notices by session.notices.collectAsState()
    val guestThrottled by session.guestThrottled.collectAsState()
    val audioError by session.audioError.collectAsState()
    val mic by session.mic.status.collectAsState()
    val failedDecoder by session.decoderFailure.collectAsState()
    val quality by session.quality.collectAsState()
    val privacy by session.privacyState.collectAsState()
    val privacyDetail by session.privacyDetail.collectAsState()
    val virtualDisplay by session.virtualDisplayState.collectAsState()
    val virtualDisplayDetail by session.virtualDisplayDetail.collectAsState()
    val phase by session.phase.collectAsState()
    val preferredTouchMode by session.preferredTouchMode.collectAsState()
    val os = hello?.platform?.takeIf { it != OsKind.UNKNOWN } ?: OsKind.of(hostOs)
    val touch = hello?.touch == true
    val actions = if (session.viewOnly) emptyList() else hello?.actions ?: emptyList()

    var mode by remember(session.code, os, preferredTouchMode) {
        mutableStateOf(
            when (preferredTouchMode) {
                "touch" -> UiMode.TOUCH
                "trackpad" -> UiMode.TRACKPAD
                else -> initialMode(settings.touchMode, os)
            },
        )
    }
    var menu by remember { mutableStateOf(false) }
    var keyboardTab by remember { mutableStateOf(KeyboardTab.IME) }
    LaunchedEffect(keyboardOpen.value) {
        if (!keyboardOpen.value) {
            keyboardTab = KeyboardTab.IME
            kb.mods.clear()
        }
    }
    var leftX by rememberSaveable { mutableFloatStateOf(0f) }
    var leftY by rememberSaveable { mutableFloatStateOf(1f) }
    var rightX by rememberSaveable { mutableFloatStateOf(1f) }
    var rightY by rememberSaveable { mutableFloatStateOf(1f) }
    var wheelX by rememberSaveable { mutableFloatStateOf(1f) }
    var wheelY by rememberSaveable { mutableFloatStateOf(1f) }
    fun changeMode(next: UiMode) {
        mode = next
        session.setTouchMode(if (next == UiMode.TOUCH) "touch" else "trackpad")
    }
    var page by remember { mutableStateOf(Page.MAIN) }
    var confirmExit by remember { mutableStateOf(false) }
    var dismissed by remember { mutableStateOf(setOf<String>()) }
    LaunchedEffect(privacy, privacyDetail) { dismissed = dismissed - PRIVACY_NOTICE }
    LaunchedEffect(virtualDisplay) { if (virtualDisplay != VirtualDisplayState.FAILED) dismissed = dismissed - VIRTUAL_NOTICE }
    val gm = gestureMode(mode, os, touch)
    val tipKey = gm.name.lowercase()
    val showTips = !session.viewOnly && phase == RemoteSession.Phase.Live && video != null && tipKey !in settings.tipsSeen

    val games by app.games.flow.collectAsState()
    val gameLayout = games.layoutFor(session.code)
    val gameOn = !session.viewOnly && os != OsKind.ANDROID && os != OsKind.IOS && games.isOn(session.code) && gameLayout != null
    var editor by remember { mutableStateOf<LayoutEditor?>(null) }
    LaunchedEffect(editor) { view.editor = editor }
    DisposableEffect(Unit) { onDispose { view.editor = null } }

    val displays by session.displays.collectAsState()
    val currentDisplay by session.currentDisplay.collectAsState()
    val mouseLock by session.mouseLock.collectAsState()
    LaunchedEffect(video) { video?.let { view.setVideoSize(it.first, it.second) } }
    LaunchedEffect(cursor) { view.setCursor(cursor) }
    LaunchedEffect(mouseLock) { view.mouseLock = mouseLock }
    LaunchedEffect(settings.localCursor) { view.localCursor = settings.localCursor }
    LaunchedEffect(settings.reverseWheel, settings.wheelSpeed, settings.wheelMode, settings.smoothWheel) {
        view.setWheel(settings.reverseWheel, settings.wheelSpeed, settings.wheelMode, settings.smoothWheel)
    }
    LaunchedEffect(settings.touchScrollSpeed, settings.touchScrollFling) {
        view.setTouchScroll(settings.touchScrollSpeed, settings.touchScrollFling)
    }
    LaunchedEffect(displays, currentDisplay) {
        displays.firstOrNull { it.index == currentDisplay }?.let { view.setRemoteSize(it.width, it.height) }
    }
    LaunchedEffect(gm) {
        view.gestures.cancel()
        view.gestures.mode = gm
        view.showCursor = !session.viewOnly && (gm == Gestures.Mode.TRACKPAD || gm == Gestures.Mode.TOUCH)
    }

    val imeVisible = WindowInsets.isImeVisible
    var imeWasVisible by remember { mutableStateOf(false) }
    val customPanel = keyboardOpen.value && keyboardTab != KeyboardTab.IME
    LaunchedEffect(keyboardOpen.value, customPanel) {
        if (keyboardOpen.value && !customPanel) view.showKeyboard() else view.hideKeyboard()
    }
    LaunchedEffect(imeVisible) {
        if (imeWasVisible && !imeVisible && !customPanel) keyboardOpen.value = false
        imeWasVisible = imeVisible
    }
    val inputBar = !session.viewOnly && keyboardOpen.value

    BackHandler(enabled = !menu && editor == null) { confirmExit = true }
    BackHandler(enabled = inputBar && !imeVisible && !menu && editor == null) { keyboardOpen.value = false }
    BackHandler(enabled = menu) {
        if (page != Page.MAIN) page = Page.MAIN else menu = false
    }

    val imeBottom = WindowInsets.ime.asPaddingValues().calculateBottomPadding()
    val navBottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    val tabRow = if (landscape) 36.dp else 42.dp
    val keyRow = if (landscape) 34.dp else 42.dp
    var imeHeight by remember(landscape) { mutableStateOf(0.dp) }
    LaunchedEffect(imeBottom) { if (imeVisible && imeBottom > imeHeight) imeHeight = imeBottom }
    val pcPanelHeight = if (landscape) 208.dp else 264.dp
    val shortcutsPanelHeight = if (imeHeight >= 140.dp) imeHeight else if (landscape) 184.dp else 260.dp
    val keysBar = when {
        !inputBar -> 0.dp
        keyboardTab == KeyboardTab.PC -> pcPanelHeight + tabRow + navBottom
        keyboardTab == KeyboardTab.SHORTCUTS -> shortcutsPanelHeight + tabRow + navBottom
        else -> keyRow + tabRow
    }
    val barBottom = if (customPanel) 0.dp else maxOf(navBottom, imeBottom)
    val navActions = listOf(SystemAction.BACK, SystemAction.HOME, SystemAction.RECENTS).filter { it in actions }
    val navBar = if (navActions.isNotEmpty() && settings.navKeys && !inputBar) 48.dp else 0.dp
    val density = LocalDensity.current
    val imeInsetPx = if (inputBar) with(density) { (barBottom + keysBar).toPx() } else 0f
    LaunchedEffect(imeInsetPx, landscape) { view.setKeyboardInset(imeInsetPx) }

    fun openDrawer() {
        view.gestures.cancel()
        keyboardOpen.value = false
        page = Page.MAIN
        menu = true
    }

    Box(Modifier.fillMaxSize().background(Color.Black)) {
        AndroidView(
            factory = { view },
            modifier = Modifier
                .fillMaxSize()
                .padding(bottom = navBar),
        )

        val covered = SessionStatus(session, big = false, onExit = onExit)

        val live = phase == RemoteSession.Phase.Live && video != null
        val showGame = gameOn && live && !covered && !inputBar && editor == null
        val showGameTips = showGame && GAME_TIPS !in settings.tipsSeen
        LaunchedEffect(showGame, gameLayout) { view.setGame(if (showGame) gameLayout else null) }
        val padLayout = gameOn && gameLayout?.usesPad == true
        LaunchedEffect(padLayout) { if (!padLayout) view.screenPadGone() }

        val messages = notices.entries.filter { it.key !in dismissed }.mapNotNull {
            val n = if (session.viewOnly) Messages.forViewer(it.value) ?: return@mapNotNull null else it.value
            it.key to Messages.notice(ctx, n, os)
        } +
            listOfNotNull(
                if (session.viewOnly && live) "viewOnly" to stringResource(R.string.view_only) else null,
                audioError?.let { "localAudio" to ctx.getString(R.string.audio_playback_failed, it) },
                mic.failure?.let { "localMic" to Messages.micHint(ctx, mic) },
                failedDecoder?.let {
                    "decoder:${it.wire}" to if (it == quality.codec) ctx.getString(R.string.decoder_failed, it.label)
                    else ctx.getString(R.string.decoder_fallback, it.label, quality.codec.label)
                },
                when {
                    privacy == PrivacyState.SCREEN_ONLY -> PRIVACY_NOTICE to ctx.getString(R.string.privacy_screen_only)
                    privacy == PrivacyState.FAILED -> PRIVACY_NOTICE to ctx.getString(R.string.privacy_failed, privacyDetail ?: "—")
                    // 只有自动开启或重连时尝试过才带原因，单纯没装驱动不打扰。
                    privacy == PrivacyState.UNAVAILABLE && privacyDetail != null ->
                        PRIVACY_NOTICE to ctx.getString(if (os == OsKind.MAC) R.string.privacy_unavailable_mac else R.string.privacy_unavailable)
                    else -> null
                },
                (VIRTUAL_NOTICE to ctx.getString(R.string.virtual_failed, virtualDisplayDetail ?: "—")).takeIf { virtualDisplay == VirtualDisplayState.FAILED },
            ).filter { it.first !in dismissed }
        if (editor == null) {
            Column(
                Modifier
                    .align(Alignment.TopCenter)
                    .windowInsetsPadding(WindowInsets.safeDrawing)
                    .padding(top = 6.dp, start = 12.dp, end = 12.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (settings.showStats && !covered && !(inputBar && landscape)) StatsHud(session)
                messages.forEach { (key, text) ->
                    Box(Modifier.padding(horizontal = 44.dp)) {
                        androidx.compose.runtime.key(key, text) {
                            val seconds = noticeSeconds()
                            if (seconds > 0) NoticePill("$text  ·  ${seconds}s") { dismissed = dismissed + key }
                        }
                    }
                }
            }
        }

        if (imeVisible && keyboardTab == KeyboardTab.IME && kb.composing.isNotEmpty()) {
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = Color.Black.copy(alpha = 0.8f),
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = imeBottom + keysBar + 8.dp),
            ) {
                Text(kb.composing, color = Color.White, modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp), fontSize = 18.sp)
            }
        }

        if (inputBar) {
            KeysBar(
                kb = kb,
                os = os,
                compact = landscape,
                tab = keyboardTab,
                actions = actions,
                onTab = { next ->
                    if (next == keyboardTab && next == KeyboardTab.IME) view.showKeyboard()
                    keyboardTab = next
                },
                onSystemAction = { session.system(it) },
                onHide = { keyboardOpen.value = false },
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = barBottom)
                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
                    .height(keysBar),
            )
        } else if (navBar > 0.dp) {
            AndroidNavBar(
                navActions,
                { session.system(it) },
                Modifier
                    .align(Alignment.BottomCenter)
                    .height(navBar),
            )
        }

        val mouseBar = settings.virtualMouseButtons && !session.viewOnly && os != OsKind.ANDROID &&
            os != OsKind.IOS && !showGame && !inputBar
        val showMouse = mouseBar && live && !menu && !covered && editor == null
        if (!covered && editor == null) {
            if (showMouse) {
                val mouseArea = Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)
                    .padding(start = 8.dp, end = 62.dp, top = 8.dp, bottom = navBar + 12.dp)
                FloatingMouseKeys(
                    Offset(leftX, leftY), Offset(rightX, rightY),
                    onMove = { left, pos ->
                        if (left) { leftX = pos.x; leftY = pos.y }
                        else { rightX = pos.x; rightY = pos.y }
                    },
                    onTap = { left ->
                        val button = if (left) Input.LEFT else Input.RIGHT
                        session.input(listOf(Input.button(button, true), Input.button(button, false)), true)
                    },
                    modifier = mouseArea,
                    wheel = if (settings.virtualScrollbar) Offset(wheelX, wheelY) else null,
                    compact = landscape,
                )
            }

            if (settings.floatingBall) {
                MenuHandle(
                    bottomInset = barBottom + keysBar + navBar,
                    keepOpen = menu || showTips || showGameTips,
                    doubleTapKeyboard = !session.viewOnly && settings.doubleTapKeyboard,
                    onClick = ::openDrawer,
                    onDoubleTap = {
                        keyboardTab = KeyboardTab.IME
                        keyboardOpen.value = !keyboardOpen.value
                    },
                )
                RightEdgeSwipeZone(
                    onOpenMenu = ::openDrawer,
                    modifier = Modifier
                        .align(Alignment.CenterEnd)
                        .windowInsetsPadding(WindowInsets.safeDrawing),
                )
            } else {
                Column(
                    Modifier
                        .align(Alignment.CenterEnd)
                        .windowInsetsPadding(WindowInsets.safeDrawing.union(WindowInsets(bottom = barBottom + keysBar + navBar))),
                    horizontalAlignment = Alignment.End,
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    RightQuickRail(
                        viewOnly = session.viewOnly,
                        compactOnly = inputBar,
                        keyboardOpen = keyboardOpen.value,
                        activeTab = keyboardTab,
                        supportsDesktopShortcuts = os !in setOf(OsKind.ANDROID, OsKind.IOS, OsKind.UNKNOWN),
                        onMenu = ::openDrawer,
                        onKeyboard = {
                            if (keyboardOpen.value && keyboardTab != KeyboardTab.SHORTCUTS) {
                                keyboardOpen.value = false
                            } else {
                                keyboardTab = KeyboardTab.IME
                                keyboardOpen.value = true
                            }
                        },
                        onShowDesktop = { kb.chord(if (os == OsKind.MAC) listOf("F11") else listOf("MetaLeft", "KeyD")) },
                        onShowWindows = {
                            kb.chord(if (os == OsKind.MAC) listOf("ControlLeft", "ArrowUp") else listOf("MetaLeft", "Tab"))
                        },
                    )
                }
            }
        }

        if (live && !covered && !menu && editor == null && settings.virtualScrollbar &&
            !session.viewOnly && !showGame && !inputBar
        ) {
            FloatingWheel(landscape, if (mouseBar) 68.dp + navBar else navBar, settings.touchScrollSpeed,
                wheelX, wheelY, { x, y -> wheelX = x; wheelY = y }) { dy ->
                session.input(listOf(Input.wheel(0, dy)), false)
            }
        }

        if (guestThrottled && phase == RemoteSession.Phase.Live && "guestThrottled" !in dismissed) {
            val seconds = noticeSeconds()
            if (seconds > 0) Surface(
                shape = RoundedCornerShape(12.dp),
                color = Color(0xE6261E10),
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .padding(top = 12.dp, start = 16.dp, end = 16.dp),
            ) {
                Row(
                    Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(Icons.Outlined.WarningAmber, null, tint = Brand.warn, modifier = Modifier.size(18.dp))
                    Text(
                        stringResource(R.string.guest_throttled_banner) + "  ·  ${seconds}s",
                        color = Color.White,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    IconButton(onClick = { dismissed = dismissed + "guestThrottled" }, modifier = Modifier.size(24.dp)) {
                        Icon(Icons.Outlined.Close, stringResource(R.string.close), tint = Color.White.copy(alpha = 0.7f), modifier = Modifier.size(16.dp))
                    }
                }
            }
        }

        if (showTips && !covered) {
            GestureTips(gm, onDone = {
                app.updateSettings { it.copy(tipsSeen = it.tipsSeen + tipKey) }
            })
        } else if (showGameTips) {
            GameTips(onDone = {
                app.updateSettings { it.copy(tipsSeen = it.tipsSeen + GAME_TIPS) }
            })
        }

        editor?.let { ed ->
            GameEditOverlay(
                ed,
                onCancel = { editor = null },
                onDone = {
                    app.games.save(ed.layout)
                    editor = null
                },
            )
        }
    }

    RightSideDrawer(visible = menu, onDismiss = { menu = false }) {
        val mainScroll = rememberScrollState()
        val menuScroll = if (page == Page.MAIN) mainScroll else rememberScrollState()
        Column(
            Modifier
                .fillMaxSize()
                .verticalScroll(menuScroll)
                .padding(top = 8.dp, bottom = 16.dp),
        ) {
            when (page) {
                Page.MAIN -> MainMenu(
                    session, name, landscape, gameOn, os, mode, settings,
                    onMode = ::changeMode,
                    onUpdate = { update -> app.updateSettings(update) },
                    onRotate = {
                        menu = false
                        onRotate()
                    },
                    onKeyboard = {
                        menu = false
                        keyboardTab = KeyboardTab.IME
                        keyboardOpen.value = true
                    },
                    onPage = { page = it },
                    onClose = { menu = false },
                    onDisconnect = {
                        menu = false
                        confirmExit = true
                    },
                )
                Page.VIDEO -> SubPage(stringResource(R.string.cat_video), { page = Page.MAIN }) {
                    VideoCategoryPage(
                        session = session,
                        view = view,
                        os = os,
                        settings = settings,
                        onUpdate = { update -> app.updateSettings(update) },
                        onClose = { menu = false },
                    )
                }
                Page.AUDIO -> SubPage(stringResource(R.string.cat_audio), { page = Page.MAIN }) {
                    AudioCategoryPage(session)
                }
                Page.MOUSE_TOUCH -> SubPage(stringResource(R.string.cat_mouse_touch), { page = Page.MAIN }) {
                    MouseTouchCategoryPage(
                        session = session,
                        os = os,
                        mode = mode,
                        settings = settings,
                        onMode = ::changeMode,
                        onUpdate = { update -> app.updateSettings(update) },
                    )
                }
                Page.KEYBOARD -> SubPage(stringResource(R.string.cat_keyboard), { page = Page.MAIN }) {
                    KeyboardCategoryPage(
                        session = session,
                        os = os,
                        actions = actions,
                        settings = settings,
                        onUpdate = { update -> app.updateSettings(update) },
                        onSendCombo = { codes ->
                            kb.chord(codes)
                            menu = false
                        },
                        onSendAction = { a ->
                            session.system(a)
                            menu = false
                        },
                        onClose = { menu = false },
                    )
                }
                Page.ON_SCREEN_KEYS -> SubPage(stringResource(R.string.cat_on_screen_keys), { page = Page.MAIN }) {
                    SessionControlsPageSection(
                        os = os,
                        settings = settings,
                        onUpdate = { update -> app.updateSettings(update) },
                    )
                    if (os != OsKind.ANDROID && os != OsKind.IOS) {
                        MenuSection(stringResource(R.string.game_layouts))
                        GamePage(
                            session.code,
                            onEdit = { l ->
                                menu = false
                                keyboardOpen.value = false
                                app.games.setDevice(session.code, on = true, layout = l.id)
                                editor = view.newEditor(l)
                            },
                            onClose = { menu = false },
                        )
                    } else {
                        ToggleRow(
                            title = stringResource(R.string.nav_keys),
                            desc = stringResource(R.string.nav_keys_desc),
                            checked = settings.navKeys,
                        ) { v -> app.updateSettings { it.copy(navKeys = v) } }
                    }
                }
                Page.HELP -> SubPage(stringResource(R.string.menu_help), { page = Page.MAIN }) {
                    GestureHelp(gm)
                }
            }
        }
    }

    if (confirmExit) {
        ConfirmDialog(
            title = stringResource(R.string.disconnect_title),
            text = stringResource(R.string.disconnect_text, name.ifBlank { Code.format(session.code) }),
            confirm = stringResource(R.string.disconnect),
            destructive = true,
            onDismiss = { confirmExit = false },
            onConfirm = {
                confirmExit = false
                onExit()
            },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SessionControlsPageSection(
    os: OsKind,
    settings: Settings,
    onUpdate: ((Settings) -> Settings) -> Unit,
) {
    MenuSection(stringResource(R.string.on_screen_controls_section))
    Text(
        stringResource(R.string.control_entry),
        style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier.padding(start = 24.dp, end = 24.dp, top = 6.dp, bottom = 4.dp),
    )
    FlowRow(Modifier.padding(horizontal = 20.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FilterChip(
            selected = !settings.floatingBall,
            onClick = { onUpdate { it.copy(floatingBall = false) } },
            label = { Text(stringResource(R.string.control_entry_virtual_keys)) },
        )
        FilterChip(
            selected = settings.floatingBall,
            onClick = { onUpdate { it.copy(floatingBall = true) } },
            label = { Text(stringResource(R.string.control_entry_floating_ball)) },
        )
    }
    Text(
        stringResource(if (settings.floatingBall) R.string.control_entry_floating_ball_desc else R.string.control_entry_virtual_keys_desc),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = 24.dp, vertical = 2.dp),
    )
    ToggleRow(
        title = stringResource(R.string.virtual_scrollbar),
        desc = stringResource(R.string.virtual_scrollbar_desc),
        checked = settings.virtualScrollbar,
    ) { v -> onUpdate { it.copy(virtualScrollbar = v) } }
    if (os != OsKind.ANDROID && os != OsKind.IOS) {
        ToggleRow(
            title = stringResource(R.string.virtual_mouse_buttons),
            desc = stringResource(R.string.virtual_mouse_buttons_desc),
            checked = settings.virtualMouseButtons,
        ) { v -> onUpdate { it.copy(virtualMouseButtons = v) } }
    }
}

private const val GAME_TIPS = "game"

private const val PRIVACY_NOTICE = "privacy"

private const val VIRTUAL_NOTICE = "virtualDisplay"

@Composable
internal fun FloatingWheel(
    compact: Boolean, bottomInset: Dp, speed: Int, x: Float, y: Float,
    onMove: (Float, Float) -> Unit, onWheel: (Int) -> Unit,
) {
    val density = LocalDensity.current
    val move by rememberUpdatedState(onMove)
    val currentX by rememberUpdatedState(x)
    val currentY by rememberUpdatedState(y)
    val view = LocalView.current
    BoxWithConstraints(
        Modifier.fillMaxSize()
            .windowInsetsPadding(WindowInsets.safeDrawing)
            .padding(bottom = bottomInset)
            .padding(start = 8.dp, end = 72.dp, top = 8.dp, bottom = 8.dp),
    ) {
        val height = wheelHeight(compact)
        if (maxHeight >= height && maxWidth >= wheelWidth) {
            val travelX = with(density) { (maxWidth - wheelWidth).toPx() }
            val travelY = with(density) { (maxHeight - height).toPx() }
            VirtualScrollbar(
                speedPercent = speed, compact = compact, onWheel = onWheel,
                modifier = Modifier
                    .offset { IntOffset((x * travelX).roundToInt(), (y * travelY).roundToInt()) }
                    .pointerInput(travelX, travelY) {
                        awaitEachGesture {
                            // Observe without consuming so ordinary swipes and arrow taps stay immediate.
                            val down = awaitFirstDown(false, PointerEventPass.Initial)
                            val slop = viewConfiguration.touchSlop
                            val movedOrReleased = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
                                var waiting = true
                                while (waiting) {
                                    val change = awaitPointerEvent(PointerEventPass.Initial).changes.singleOrNull()
                                    waiting = change != null && change.id == down.id && change.pressed &&
                                        (change.position - down.position).getDistance() < slop
                                }
                                true
                            }
                            if (movedOrReleased != null) return@awaitEachGesture
                            view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                            var px = currentX * travelX
                            var py = currentY * travelY
                            while (true) {
                                val changes = awaitPointerEvent(PointerEventPass.Initial).changes
                                changes.forEach { it.consume() }
                                val change = changes.firstOrNull { it.id == down.id } ?: break
                                if (!change.pressed) break
                                val delta = change.position - change.previousPosition
                                px = (px + delta.x).coerceIn(0f, travelX)
                                py = (py + delta.y).coerceIn(0f, travelY)
                                move(if (travelX > 0) px / travelX else currentX, if (travelY > 0) py / travelY else currentY)
                            }
                        }
                    },
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun MenuHandle(
    bottomInset: androidx.compose.ui.unit.Dp,
    keepOpen: Boolean,
    doubleTapKeyboard: Boolean,
    onClick: () -> Unit,
    onDoubleTap: () -> Unit,
) {
    val density = LocalDensity.current
    var right by rememberSaveable { mutableStateOf(true) }
    var fy by rememberSaveable { mutableFloatStateOf(0.35f) }
    val interaction = remember { MutableInteractionSource() }
    val hovered by interaction.collectIsHoveredAsState()
    val pressed by interaction.collectIsPressedAsState()
    val focused by interaction.collectIsFocusedAsState()
    val size = 48.dp
    BoxWithConstraints(
        Modifier
            .fillMaxSize()
            // safeDrawing 已包含输入法高度，和键盘上方的按键栏取并集，横屏时不重复扣掉键盘。
            .windowInsetsPadding(WindowInsets.safeDrawing.union(WindowInsets(bottom = bottomInset))),
    ) {
        val maxX = with(density) { (maxWidth - size).toPx().coerceAtLeast(0f) }
        val maxY = with(density) { (maxHeight - size).toPx().coerceAtLeast(0f) }
        val margin = ((maxWidth - size) / 2).coerceIn(0.dp, 8.dp)
        val restX = with(density) { if (right) maxX - margin.toPx() else margin.toPx() }
        val rest = Offset(restX, fy * maxY)
        var drag by remember(maxX, maxY) { mutableStateOf<Offset?>(null) }
        val busy = keepOpen || hovered || pressed || focused || drag != null
        var collapsed by remember { mutableStateOf(false) }
        LaunchedEffect(busy) {
            collapsed = false
            if (!busy) {
                delay(1800)
                collapsed = true
            }
        }
        val reveal by animateFloatAsState(if (collapsed) 0f else 1f, tween(160), label = "menu")
        val progress = if (drag == null) reveal else 1f
        val width = lerp(4.dp, size, progress)
        // 展开时热区一直延伸到边缘，否则指针停在细线上会反复触发展开和收起。
        val gap = if (drag == null) margin * progress else 0.dp
        val hitWidth = maxOf(24.dp, width + gap)
        val x = if (right) with(density) { (maxWidth - hitWidth).toPx() } else 0f
        Box(
            Modifier
                .offset { IntOffset((drag?.x ?: x).roundToInt(), (drag?.y ?: rest.y).roundToInt()) }
                .size(hitWidth, size)
                .systemGestureExclusion()
                .pointerInput(maxX, maxY, rest) {
                    detectDragGestures(
                        onDragStart = { drag = rest },
                        onDragEnd = {
                            val pos = drag ?: return@detectDragGestures
                            right = pos.x >= maxX / 2
                            if (maxY > 0f) fy = pos.y / maxY
                            drag = null
                        },
                        onDragCancel = { drag = null },
                    ) { change, amount ->
                        change.consume()
                        val pos = (drag ?: rest) + amount
                        drag = Offset(pos.x.coerceIn(0f, maxX), pos.y.coerceIn(0f, maxY))
                    }
                }
                .combinedClickable(
                    interactionSource = interaction, indication = null, role = Role.Button,
                    onClick = onClick, onDoubleClick = if (doubleTapKeyboard) onDoubleTap else null,
                ),
            contentAlignment = if (right) Alignment.CenterEnd else Alignment.CenterStart,
        ) {
            Box(
                Modifier.offset(x = if (right) -gap else gap)
                    .size(width, size)
                    .alpha(if (pressed || drag != null || focused) 1f else 0.72f)
                    .clip(CircleShape)
                    .background(Color.Black.copy(alpha = 0.55f))
                    .border(1.dp, Color.White.copy(alpha = 0.25f), CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    Modifier.size(30.dp, lerp(40.dp, 30.dp, progress)).clip(RoundedCornerShape(8.dp)).background(Color(0xFFF5FBF7)),
                    contentAlignment = Alignment.Center,
                ) {
                    androidx.compose.foundation.Image(
                        painterResource(R.drawable.ic_airhand_logo),
                        stringResource(R.string.menu),
                        Modifier.size(22.dp),
                        alpha = progress,
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun StatsHud(session: RemoteSession) {
    val stats by session.stats.collectAsState()
    val encoder by session.encoder.collectAsState()
    val decoder by session.decoderStats.collectAsState()
    val video by session.videoSize.collectAsState()
    val st = stats
    val dec = decoder
    val none = "--"
    val (w, h) = video ?: st?.takeIf { it.width > 0 }?.let { it.width to it.height } ?: (0 to 0)
    val link = st?.let { stringResource(if (it.direct) R.string.hud_path_direct else R.string.hud_path_relayed) } ?: none
    val codec = (dec?.codec ?: encoder?.codec)?.label ?: none
    val fps = st?.let { "%.1f fps".format(Locale.US, it.fps) } ?: none
    val resolution = if (w > 0) "$w×$h" else none
    val bitrate = st?.kbps?.takeIf { it > 0f }?.let {
        if (it >= 1000f) "%.1f Mbps".format(Locale.US, it / 1000f) else "${it.roundToInt()} kbps"
    } ?: none
    val hardware = dec?.let { stringResource(if (it.hardware) R.string.hud_decoder_hw else R.string.hud_decoder_sw) } ?: none
    val decodeTime = dec?.decodeMs?.let { "%.1f ms".format(Locale.US, it) } ?: none
    val rtt = st?.rttMs?.let { "${it.roundToInt()} ms" } ?: none
    val jitter = st?.jitterMs?.let { "%.1f ms".format(Locale.US, it) } ?: none
    val stall = st?.let { "%.1f%%".format(Locale.US, it.stallPct) } ?: none

    Box(
        Modifier
            .widthIn(max = 680.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(Color.Black.copy(alpha = 0.65f))
            .border(1.dp, Color.White.copy(alpha = 0.22f), RoundedCornerShape(10.dp))
            .padding(horizontal = 12.dp, vertical = 7.dp),
    ) {
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            HudItem(stringResource(R.string.hud_connection), link)
            HudItem(stringResource(R.string.hud_codec), codec)
            HudItem(stringResource(R.string.hud_fps), fps)
            HudItem(stringResource(R.string.hud_resolution), resolution)
            HudItem(stringResource(R.string.hud_bitrate), bitrate)
            HudItem(stringResource(R.string.hud_decoder), hardware)
            HudItem(stringResource(R.string.hud_decode_time), decodeTime)
            HudItem(stringResource(R.string.hud_rtt), rtt)
            HudItem(stringResource(R.string.hud_jitter), jitter)
            HudItem(stringResource(R.string.hud_stall), stall)
        }
    }
}

@Composable
private fun HudItem(label: String, value: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(
            "$label: ",
            color = Color.White.copy(alpha = 0.7f),
            fontSize = 11.sp,
            lineHeight = 14.sp,
            maxLines = 1,
        )
        Text(
            value,
            color = Color.White,
            fontSize = 11.sp,
            lineHeight = 14.sp,
            fontWeight = FontWeight.SemiBold,
            style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
            maxLines = 1,
        )
    }
}

@Composable
internal fun ControlHeader(hostOs: String, name: String, details: String, safety: String?, landscape: Boolean, onClose: () -> Unit) {
    var expanded by remember(landscape) { mutableStateOf(!landscape) }
    Row(Modifier.padding(horizontal = 13.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        OsAvatar(hostOs, 40.dp, name = name, badgeRing = MaterialTheme.colorScheme.surface)
        Spacer(Modifier.width(8.dp))
        Row(
            Modifier.weight(1f).heightIn(min = 48.dp).clickable { expanded = !expanded },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text(name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                safety?.let {
                    Text(stringResource(R.string.session_safety, it), style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            Icon(if (expanded) Icons.Outlined.ExpandLess else Icons.Outlined.ExpandMore, null)
        }
        IconButton(onClick = onClose) { Icon(Icons.Outlined.Close, stringResource(R.string.close)) }
    }
    if (expanded) {
        Text(details, Modifier.padding(horizontal = 13.dp), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    Spacer(Modifier.height(8.dp))
}

@Composable
private fun MainMenu(
    session: RemoteSession,
    name: String,
    landscape: Boolean,
    gameOn: Boolean,
    os: OsKind,
    mode: UiMode,
    settings: Settings,
    onMode: (UiMode) -> Unit,
    onUpdate: ((Settings) -> Settings) -> Unit,
    onRotate: () -> Unit,
    onKeyboard: () -> Unit,
    onPage: (Page) -> Unit,
    onClose: () -> Unit,
    onDisconnect: () -> Unit,
) {
    val stats by session.stats.collectAsState()
    val video by session.videoSize.collectAsState()
    val encoder by session.encoder.collectAsState()
    val audioOn by session.audioOn.collectAsState()
    val hostMute by session.hostMute.collectAsState()
    val avSyncOn by session.avSyncOn.collectAsState()
    val mouseLock by session.mouseLock.collectAsState()
    val hostOs by session.hostOs.collectAsState()
    val safety by session.safety.collectAsState()
    val privacy by session.privacyState.collectAsState()
    val virtualDisplay by session.virtualDisplayState.collectAsState()

    val parts = listOfNotNull(
        if (session.viewOnly) stringResource(R.string.view_only) else null,
        encoder?.codec?.label,
        (video ?: stats?.takeIf { it.width > 0 }?.let { it.width to it.height })?.let { "${it.first}×${it.second}" },
        stats?.let { "${it.fps.roundToInt()} fps" },
        stats?.rttMs?.let { stringResource(R.string.latency_ms, it.roundToInt()) },
        stats?.let { if (it.kbps >= 1000) "%.1f Mbps".format(it.kbps / 1000) else "${it.kbps.roundToInt()} kbps" },
        stats?.let { stringResource(if (it.direct) R.string.path_direct else R.string.path_relayed) },
    )
    ControlHeader(hostOs, name.ifBlank { Code.format(session.code) },
        parts.joinToString(" · ") { it.replace(' ', '\u00A0') }.ifEmpty { Code.format(session.code) }, safety, landscape, onClose)

    ControlPanel(
        viewOnly = session.viewOnly, landscape = landscape, audioOn = audioOn,
        mode = mode, wheel = settings.virtualScrollbar,
        mouseButtons = settings.virtualMouseButtons.takeUnless { os == OsKind.ANDROID || os == OsKind.IOS },
        onMode = onMode, onWheel = { v -> onUpdate { it.copy(virtualScrollbar = v) } },
        onMouseButtons = { v -> onUpdate { it.copy(virtualMouseButtons = v) } },
        onKeyboard = onKeyboard, onRotate = onRotate, onAudio = { session.setAudio(!audioOn) },
        onDisconnect = onDisconnect, onPage = onPage,
        activePages = buildSet {
            if (privacy?.confirmed == true || virtualDisplay == VirtualDisplayState.ON) add(Page.VIDEO)
            if ((avSyncOn && audioOn) || hostMute?.on == true) add(Page.AUDIO)
            if (mouseLock) add(Page.MOUSE_TOUCH)
            if (gameOn) add(Page.ON_SCREEN_KEYS)
        },
    )
}

@Composable
internal fun ControlPanel(
    viewOnly: Boolean, landscape: Boolean, audioOn: Boolean,
    mode: UiMode, wheel: Boolean, mouseButtons: Boolean?,
    onMode: (UiMode) -> Unit, onWheel: (Boolean) -> Unit, onMouseButtons: (Boolean) -> Unit,
    onKeyboard: () -> Unit, onRotate: () -> Unit, onAudio: () -> Unit,
    onDisconnect: () -> Unit, onPage: (Page) -> Unit, activePages: Set<Page>,
) {
    val c = MaterialTheme.colorScheme
    Column(Modifier.fillMaxWidth().padding(horizontal = 13.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            val cell = Modifier.weight(1f).fillMaxHeight()
            if (!viewOnly) Action(Icons.Outlined.Keyboard, stringResource(R.string.menu_keyboard), Modifier.weight(1.2f).fillMaxHeight(), onClick = onKeyboard)
            Action(
                if (audioOn) Icons.AutoMirrored.Outlined.VolumeUp else Icons.AutoMirrored.Outlined.VolumeOff,
                stringResource(if (audioOn) R.string.menu_sound_on else R.string.menu_sound_off),
                cell, active = audioOn, onClick = onAudio,
            )
            Action(
                if (landscape) Icons.Outlined.StayCurrentPortrait else Icons.Outlined.StayCurrentLandscape,
                stringResource(R.string.controls_rotate), cell, onClick = onRotate,
            )
            Action(Icons.Outlined.LinkOff, stringResource(R.string.controls_leave), cell, danger = true, onClick = onDisconnect)
        }
        if (!viewOnly) {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(c.surfaceContainerHigh)) {
                Row(Modifier.fillMaxWidth().padding(7.dp).clip(RoundedCornerShape(12.dp))
                    .background(c.surface).padding(3.dp).selectableGroup()) {
                    listOf(UiMode.TOUCH, UiMode.TRACKPAD).forEach { item ->
                        val selected = item == mode
                        Row(Modifier.weight(1f).heightIn(min = 46.dp).clip(RoundedCornerShape(10.dp))
                            .background(if (selected) c.primaryContainer else Color.Transparent)
                            .selectable(selected, role = Role.Tab) { if (!selected) onMode(item) }.padding(6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally)) {
                            Icon(if (item == UiMode.TOUCH) Icons.Outlined.TouchApp else Icons.Outlined.Mouse,
                                null, modifier = Modifier.size(19.dp))
                            Text(stringResource(if (item == UiMode.TOUCH) R.string.mode_touch else R.string.mode_trackpad),
                                style = MaterialTheme.typography.labelLarge)
                        }
                    }
                }
                if (mouseButtons != null) {
                    ControlSwitch(stringResource(R.string.virtual_mouse_buttons), mouseButtons, onMouseButtons)
                    HorizontalDivider(Modifier.padding(horizontal = 14.dp))
                }
                ControlSwitch(stringResource(R.string.virtual_scrollbar), wheel, onWheel)
            }
        }
        Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(c.surfaceContainerHigh)) {
            @Composable
            fun destination(page: Page, icon: ImageVector, title: Int) {
                if (page != Page.VIDEO) HorizontalDivider(Modifier.padding(start = 48.dp, end = 12.dp))
                Row(Modifier.fillMaxWidth().heightIn(min = 50.dp).clickable { onPage(page) }.padding(horizontal = 14.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Icon(icon, null, Modifier.size(22.dp), tint = c.onSurfaceVariant)
                    Text(stringResource(title), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
                    if (page in activePages) Box(Modifier.size(7.dp).background(c.primary, CircleShape))
                    Icon(Icons.Outlined.ChevronRight, null, tint = c.onSurfaceVariant, modifier = Modifier.size(20.dp))
                }
            }
            destination(Page.VIDEO, Icons.Outlined.HighQuality, R.string.cat_video)
            destination(Page.AUDIO, Icons.AutoMirrored.Outlined.VolumeUp, R.string.cat_audio)
            if (!viewOnly) {
                destination(Page.MOUSE_TOUCH, Icons.Outlined.Mouse, R.string.cat_mouse_touch)
                destination(Page.KEYBOARD, Icons.Outlined.KeyboardCommandKey, R.string.cat_keyboard)
                destination(Page.ON_SCREEN_KEYS, Icons.Outlined.SportsEsports, R.string.cat_on_screen_keys)
                destination(Page.HELP, Icons.AutoMirrored.Outlined.HelpOutline, R.string.menu_help)
            }
        }
    }
}

@Composable
private fun ControlSwitch(title: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 50.dp).toggleable(checked, role = Role.Switch, onValueChange = onChange)
        .padding(horizontal = 14.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        Switch(checked = checked, onCheckedChange = null)
    }
}

@Composable
private fun ModeCard(icon: ImageVector, title: String, desc: String, selected: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val c = MaterialTheme.colorScheme
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(16.dp),
        color = if (selected) c.primaryContainer else c.surfaceContainerHigh,
        border = if (selected) androidx.compose.foundation.BorderStroke(2.dp, c.primary) else null,
        modifier = modifier,
    ) {
        Column(Modifier.padding(14.dp)) {
            Icon(icon, null, tint = if (selected) c.primary else c.onSurfaceVariant)
            Spacer(Modifier.height(6.dp))
            Text(title, style = MaterialTheme.typography.titleSmall)
            Text(desc, style = MaterialTheme.typography.bodySmall, color = c.onSurfaceVariant)
        }
    }
}

@Composable
private fun Action(
    icon: ImageVector,
    label: String,
    modifier: Modifier,
    active: Boolean = false,
    danger: Boolean = false,
    onClick: () -> Unit,
) {
    val c = MaterialTheme.colorScheme
    Column(
        modifier.heightIn(min = 68.dp).clip(RoundedCornerShape(14.dp))
            .background(if (active) c.primaryContainer else c.surfaceContainerHigh)
            .clickable(onClick = onClick).padding(horizontal = 2.dp, vertical = 9.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterVertically),
    ) {
        Icon(icon, null, Modifier.size(23.dp), tint = if (danger) c.error else c.onSurface)
        Text(label, style = MaterialTheme.typography.labelMedium.copy(letterSpacing = 0.sp), textAlign = TextAlign.Center,
            color = if (danger) c.error else c.onSurface)
    }
}

@Composable
private fun SubPage(title: String, onBack: () -> Unit, content: @Composable () -> Unit) {
    Row(Modifier.padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Outlined.ArrowBack, stringResource(R.string.back)) }
        Text(title, style = MaterialTheme.typography.titleMedium)
    }
    Spacer(Modifier.height(4.dp))
    content()
}

@Composable
private fun SwapCtrlCommand(session: RemoteSession) {
    val on by session.swapCtrlCommand.collectAsState()
    ListItem(
        headlineContent = { Text(stringResource(R.string.swap_ctrl_command)) },
        supportingContent = { Text(stringResource(R.string.swap_ctrl_command_desc)) },
        trailingContent = { Switch(checked = on, onCheckedChange = session::setSwapCtrlCommand) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier
            .fillMaxWidth()
            .clickable { session.setSwapCtrlCommand(!on) }
            .padding(horizontal = 8.dp),
    )
    HorizontalDivider(Modifier.padding(vertical = 8.dp, horizontal = 16.dp))
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Shortcuts(os: OsKind, onSend: (List<String>) -> Unit, panel: Boolean = false) {
    if (!ShortcutDefaults.supports(os)) return
    val store = AirhandApp.instance.shortcuts
    val saved by store.flow.collectAsState()
    val items = store.list(os, saved)
    val context = LocalContext.current
    val labels = remember(os) { ShortcutDefaults.forOs(os).associate { it.id to it.label } }
    fun defaultName(item: SavedShortcut): String? = labels[item.id]?.let { context.getString(it) }
    fun name(item: SavedShortcut): String = item.title ?: defaultName(item) ?: item.id
    var editing by remember(os) { mutableStateOf(false) }
    var selected by remember(os) { mutableStateOf<SavedShortcut?>(null) }
    fun move(index: Int, by: Int) = store.save(os, items.toMutableList().apply { add(index + by, removeAt(index)) })

    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        TextButton(onClick = { selected = SavedShortcut.custom() }) { Text(stringResource(R.string.shortcut_add)) }
        Spacer(Modifier.weight(1f))
        TextButton(onClick = { editing = !editing }) {
            Text(stringResource(if (editing) R.string.shortcut_done else R.string.shortcut_edit))
        }
    }
    if (panel && !editing) {
        FlowRow(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            items.forEach { item -> Key(name(item), compact = true, feedback = true) { onSend(item.codes) } }
        }
    } else items.forEachIndexed { index, item ->
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                name(item),
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f)
                    .clickable { if (editing) selected = item else onSend(item.codes) }
                    .padding(horizontal = 8.dp, vertical = 12.dp),
            )
            if (editing) {
                IconButton(onClick = { move(index, -1) }, enabled = index > 0) {
                    Icon(Icons.Outlined.ArrowUpward, stringResource(R.string.shortcut_move_up))
                }
                IconButton(onClick = { move(index, 1) }, enabled = index < items.lastIndex) {
                    Icon(Icons.Outlined.ArrowDownward, stringResource(R.string.shortcut_move_down))
                }
                if (item.custom) {
                    IconButton(onClick = { store.save(os, items.filterNot { it.id == item.id }) }) {
                        Icon(Icons.Outlined.Delete, stringResource(R.string.delete))
                    }
                } else {
                    Spacer(Modifier.size(48.dp))
                }
            }
        }
    }
    selected?.let { item ->
        ShortcutDialog(
            os,
            item,
            isNew = items.none { it.id == item.id },
            defaultName = defaultName(item),
            onDismiss = { selected = null },
            onSave = { changed ->
                store.save(os, if (items.any { it.id == changed.id }) items.map { if (it.id == changed.id) changed else it } else items + changed)
                selected = null
            },
        )
    }
}

@Composable
private fun ShortcutDialog(
    os: OsKind,
    item: SavedShortcut,
    isNew: Boolean,
    defaultName: String?,
    onDismiss: () -> Unit,
    onSave: (SavedShortcut) -> Unit,
) {
    val context = LocalContext.current
    val text: (Int) -> String = { context.getString(it) }
    fun keysName(codes: List<String>) = codes.joinToString("+") { keyLabel(it, os == OsKind.MAC, text) }
    var title by remember { mutableStateOf(item.title ?: defaultName.orEmpty()) }
    var codes by remember { mutableStateOf(item.codes) }
    var picking by remember { mutableStateOf(false) }
    if (picking) {
        KeyPicker(
            initial = codes,
            onStick = null,
            onPick = {
                codes = SavedShortcut.ordered(it)
                if (title.isBlank()) title = keysName(codes)
                picking = false
            },
            onDismiss = { picking = false },
            keyboardOnly = true,
            macKeys = os == OsKind.MAC,
            maxKeys = SavedShortcut.MAX_KEYS,
        )
        return
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(if (isNew) R.string.shortcut_add else R.string.shortcut_edit)) },
        text = {
            Column {
                OutlinedTextField(
                    value = title,
                    onValueChange = { title = it },
                    label = { Text(stringResource(R.string.shortcut_name)) },
                    singleLine = true,
                )
                TextButton(onClick = { picking = true }) {
                    Text(if (codes.isEmpty()) stringResource(R.string.shortcut_pick) else keysName(codes))
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    val name = title.trim()
                    onSave(item.copy(title = name.takeUnless { it == defaultName }, codes = codes))
                },
                enabled = title.isNotBlank() && codes.isNotEmpty(),
            ) { Text(stringResource(R.string.save)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
fun actionLabel(a: SystemAction): String = stringResource(
    when (a) {
        SystemAction.BACK -> R.string.action_back
        SystemAction.HOME -> R.string.action_home
        SystemAction.RECENTS -> R.string.action_recents
        SystemAction.NOTIFICATIONS -> R.string.action_notifications
        SystemAction.QUICK_SETTINGS -> R.string.action_quick_settings
        SystemAction.SCREENSHOT -> R.string.action_screenshot
        SystemAction.LOCK_SCREEN -> R.string.action_lock_screen
        SystemAction.POWER_MENU -> R.string.action_power_menu
        SystemAction.VOLUME_UP -> R.string.action_volume_up
        SystemAction.VOLUME_DOWN -> R.string.action_volume_down
    },
)

@Composable
private fun SystemActions(actions: List<SystemAction>, onSend: (SystemAction) -> Unit) {
    actions.forEach { a ->
        Text(
            actionLabel(a),
            style = MaterialTheme.typography.bodyLarge,
            modifier = Modifier
                .fillMaxWidth()
                .clickable { onSend(a) }
                .padding(horizontal = 24.dp, vertical = 14.dp),
        )
    }
}

@Composable
private fun Displays(session: RemoteSession, onDone: () -> Unit) {
    val displays by session.displays.collectAsState()
    val current by session.currentDisplay.collectAsState()
    val virtualIndex by session.virtualDisplayIndex.collectAsState()
    displays.forEach { d ->
        val tags = buildList {
            if (d.primary) add(stringResource(R.string.display_primary))
            if (d.index == virtualIndex) add(stringResource(R.string.virtual_tag))
        }.joinToString(" · ")
        Row(
            Modifier
                .fillMaxWidth()
                .clickable {
                    session.selectDisplay(d.index)
                    onDone()
                }
                .padding(horizontal = 16.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            RadioButton(selected = d.index == current, onClick = null)
            Spacer(Modifier.width(12.dp))
            Column {
                Text(
                    stringResource(R.string.display_n, d.index + 1) + if (tags.isNotEmpty()) " · $tags" else "",
                    style = MaterialTheme.typography.bodyLarge,
                )
                Text("${d.width} × ${d.height}", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Quality(session: RemoteSession) {
    val q by session.quality.collectAsState()
    val hello by session.hello.collectAsState()
    val encoder by session.encoder.collectAsState()
    Text(stringResource(R.string.hud_resolution), modifier = Modifier.padding(horizontal = 24.dp))
    FlowRow(Modifier.padding(horizontal = 20.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        listOf(-1, 0, 540, 720, 1080, 1440, 2160).forEach { short ->
            FilterChip(selected = (q.resolution ?: if (q.maxShort == 0) 0 else -1) == short, onClick = { session.setQuality(q.copy(resolution = short)) },
                label = { Text(when (short) {
                    -1 -> stringResource(R.string.quality_auto)
                    0 -> stringResource(R.string.quality_native)
                    else -> "${short}p"
                }) })
        }
    }
    val current = Preset.match(q)
    Preset.entries.forEach { p ->
        Row(
            Modifier
                .fillMaxWidth()
                .clickable { session.setQuality(p.quality(q.codec).copy(resolution = q.resolution)) }
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            RadioButton(selected = p == current, onClick = null)
            Spacer(Modifier.width(12.dp))
            Column {
                Text(presetName(p), style = MaterialTheme.typography.bodyLarge)
                Text(presetDesc(p), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
    HorizontalDivider(Modifier.padding(vertical = 8.dp, horizontal = 16.dp))
    Text(stringResource(R.string.codec), style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp))
    val hostCodecs = hello?.codecs ?: listOf(Codec.H264)
    FlowRow(Modifier.padding(horizontal = 20.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Codec.PRIORITY.reversed().forEach { c ->
            val ok = c in hostCodecs && c in VideoDecoder.decodable
            FilterChip(
                selected = q.codec == c,
                onClick = { session.setCodec(c) },
                enabled = ok,
                label = { Text(c.label) },
            )
        }
    }
    encoder?.let { e ->
        Text(
            stringResource(R.string.encoder_info, e.codec.label, e.width, e.height, e.name, stringResource(if (e.hardware) R.string.hardware else R.string.software)),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
        )
    }
}

@Composable
private fun VideoCategoryPage(
    session: RemoteSession,
    view: RemoteView,
    os: OsKind,
    settings: Settings,
    onUpdate: ((Settings) -> Settings) -> Unit,
    onClose: () -> Unit,
) {
    val displays by session.displays.collectAsState()
    val privacy by session.privacyState.collectAsState()
    val virtualDisplay by session.virtualDisplayState.collectAsState()

    ToggleRow(
        title = stringResource(R.string.show_stats),
        desc = stringResource(R.string.show_stats_desc),
        checked = settings.showStats,
    ) { v -> onUpdate { it.copy(showStats = v) } }
    ToggleRow(
        title = stringResource(R.string.auto_rotate),
        desc = stringResource(R.string.auto_rotate_desc),
        checked = settings.autoRotate,
    ) { v -> onUpdate { it.copy(autoRotate = v) } }
    if (view.zoomed) {
        MenuRow(stringResource(R.string.menu_fit), stringResource(R.string.menu_fit_desc)) {
            view.fit()
            onClose()
        }
    }

    MenuSection(stringResource(R.string.menu_quality))
    Quality(session)

    if (displays.size > 1) {
        MenuSection(stringResource(R.string.menu_displays))
        Displays(session, onDone = onClose)
    }

    if (privacy != null && !session.viewOnly) {
        val status = when (privacy) {
            PrivacyState.STARTING -> R.string.privacy_pending
            PrivacyState.SCREEN_ONLY -> R.string.privacy_partial
            PrivacyState.FAILED -> R.string.privacy_error
            PrivacyState.ON -> R.string.on
            else -> R.string.off
        }
        MenuSection(stringResource(R.string.privacy_toggle) + " · " + stringResource(status))
        Privacy(session, os)
    }

    if (virtualDisplay != null && !session.viewOnly) {
        MenuSection(stringResource(R.string.virtual_section))
        VirtualDisplaySection(session)
    }
}

@Composable
private fun AudioCategoryPage(session: RemoteSession) {
    val audioOn by session.audioOn.collectAsState()
    val hostMute by session.hostMute.collectAsState()
    val avSyncOn by session.avSyncOn.collectAsState()
    ToggleRow(
        title = stringResource(R.string.play_audio),
        desc = stringResource(R.string.play_audio_desc),
        checked = audioOn,
    ) { v -> session.setAudio(v) }
    hostMute?.let {
        ToggleRow(
            title = stringResource(R.string.host_mute),
            desc = stringResource(if (it.failed) R.string.host_mute_failed else R.string.host_mute_desc),
            checked = it.on,
            onChange = session::setHostMute,
        )
        val autoMute by session.autoHostMute.collectAsState()
        ToggleRow(
            title = stringResource(R.string.auto_host_mute),
            desc = stringResource(R.string.auto_host_mute_hint),
            checked = autoMute,
            onChange = session::setAutoHostMute,
        )
    }
    ToggleRow(
        title = stringResource(R.string.av_sync),
        desc = stringResource(R.string.av_sync_desc),
        checked = avSyncOn,
        enabled = audioOn,
    ) { v -> session.setAvSync(v) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MouseTouchCategoryPage(
    session: RemoteSession,
    os: OsKind,
    mode: UiMode,
    settings: Settings,
    onMode: (UiMode) -> Unit,
    onUpdate: ((Settings) -> Settings) -> Unit,
) {
    val mouseLock by session.mouseLock.collectAsState()
    val lockable = os != OsKind.ANDROID && os != OsKind.IOS

    Row(Modifier.padding(horizontal = 16.dp, vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        ModeCard(Icons.Outlined.Mouse, stringResource(R.string.mode_trackpad), stringResource(R.string.mode_trackpad_short), mode == UiMode.TRACKPAD, Modifier.weight(1f)) {
            onMode(UiMode.TRACKPAD)
        }
        ModeCard(
            Icons.Outlined.TouchApp,
            stringResource(R.string.mode_touch),
            stringResource(if (os == OsKind.ANDROID) R.string.mode_touch_phone_short else R.string.mode_touch_short),
            mode == UiMode.TOUCH,
            Modifier.weight(1f),
        ) { onMode(UiMode.TOUCH) }
    }
    Spacer(Modifier.height(6.dp))
    if (lockable) {
        ToggleRow(
            title = stringResource(if (mouseLock) R.string.menu_mouse_lock_on else R.string.menu_mouse_lock_off),
            desc = stringResource(R.string.menu_mouse_lock_desc),
            checked = mouseLock,
        ) { v -> session.mouseLock.value = v }
    }
    ToggleRow(
        title = stringResource(R.string.local_cursor),
        desc = stringResource(R.string.local_cursor_desc),
        checked = settings.localCursor,
    ) { v -> onUpdate { it.copy(localCursor = v) } }

    MenuSection(stringResource(R.string.scroll_section_mouse))
    PercentSliderRow(
        label = stringResource(R.string.wheel_speed),
        value = settings.wheelSpeed,
        min = Settings.WHEEL_SPEED_MIN,
        max = Settings.WHEEL_SPEED_MAX,
        step = Settings.WHEEL_SPEED_STEP,
    ) { v -> onUpdate { it.copy(wheelSpeed = v) } }
    Text(
        stringResource(R.string.wheel_mode),
        style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier.padding(start = 24.dp, end = 24.dp, top = 6.dp, bottom = 4.dp),
    )
    FlowRow(Modifier.padding(horizontal = 20.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        WheelMode.entries.forEach { m ->
            FilterChip(
                selected = settings.wheelMode == m,
                onClick = { onUpdate { it.copy(wheelMode = m) } },
                label = { Text(wheelModeName(m)) },
            )
        }
    }
    Text(
        wheelModeDesc(settings.wheelMode),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = 24.dp, vertical = 2.dp),
    )
    ToggleRow(
        title = stringResource(R.string.smooth_wheel),
        desc = stringResource(R.string.smooth_wheel_desc),
        checked = settings.smoothWheel,
    ) { v -> onUpdate { it.copy(smoothWheel = v) } }
    ToggleRow(
        title = stringResource(R.string.reverse_wheel),
        desc = stringResource(R.string.reverse_wheel_desc),
        checked = settings.reverseWheel,
    ) { v -> onUpdate { it.copy(reverseWheel = v) } }

    MenuSection(stringResource(R.string.scroll_section_touch))
    PercentSliderRow(
        label = stringResource(R.string.touch_scroll_speed),
        value = settings.touchScrollSpeed,
        min = Settings.TOUCH_SCROLL_MIN,
        max = Gestures.maxScrollPercent(LocalDensity.current.density, Settings.TOUCH_SCROLL_STEP),
        step = Settings.TOUCH_SCROLL_STEP,
    ) { v -> onUpdate { it.copy(touchScrollSpeed = v) } }
    ToggleRow(
        title = stringResource(R.string.touch_scroll_fling),
        desc = stringResource(R.string.touch_scroll_fling_desc),
        checked = settings.touchScrollFling,
    ) { v -> onUpdate { it.copy(touchScrollFling = v) } }
}

@Composable
private fun KeyboardCategoryPage(
    session: RemoteSession,
    os: OsKind,
    actions: List<SystemAction>,
    settings: Settings,
    onUpdate: ((Settings) -> Settings) -> Unit,
    onSendCombo: (List<String>) -> Unit,
    onSendAction: (SystemAction) -> Unit,
    onClose: () -> Unit,
) {
    ToggleRow(
        title = stringResource(R.string.double_tap_keyboard),
        desc = stringResource(R.string.double_tap_keyboard_desc),
        checked = settings.doubleTapKeyboard,
    ) { v -> onUpdate { it.copy(doubleTapKeyboard = v) } }

    MenuSection(stringResource(R.string.menu_clipboard))
    ClipboardActions(session, onDone = onClose)

    MenuSection(stringResource(R.string.menu_shortcuts))
    if (actions.isNotEmpty()) {
        SystemActions(actions, onSendAction)
    } else {
        if (ShortcutDefaults.supports(os)) ShortcutCaptureRow(session)
        if (os == OsKind.MAC) SwapCtrlCommand(session)
        Shortcuts(os, onSendCombo)
    }

    GamepadSection(session, os)
}

@Composable
private fun GamepadSection(session: RemoteSession, os: OsKind) {
    val state by session.gamepadState.collectAsState()
    val detail by session.gamepadDetail.collectAsState()
    val enabled by session.gamepadEnabled.collectAsState()
    val pads by session.localPads.collectAsState()
    val s = state ?: return
    val ctx = LocalContext.current
    MenuSection(stringResource(R.string.gamepads))
    ListItem(
        headlineContent = { Text(stringResource(R.string.gamepad_toggle)) },
        supportingContent = {
            Text(
                Messages.gamepadHint(ctx, s, os, detail),
                color = if (s == GamepadSupport.READY) Color.Unspecified else MaterialTheme.colorScheme.error,
            )
        },
        trailingContent = { Switch(checked = enabled, onCheckedChange = session::setGamepadEnabled) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier
            .fillMaxWidth()
            .clickable { session.setGamepadEnabled(!enabled) }
            .padding(horizontal = 8.dp),
    )
    Text(
        if (pads.isEmpty()) {
            stringResource(R.string.gamepad_none)
        } else {
            pads.joinToString("\n") {
                ctx.getString(if (it.rumble) R.string.gamepad_item else R.string.gamepad_no_rumble, it.pad + 1, it.name)
            }
        },
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp),
    )
}

@Composable
private fun MenuSection(title: String) {
    HorizontalDivider(Modifier.padding(vertical = 8.dp, horizontal = 16.dp))
    Text(
        title,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp),
    )
}

@Composable
private fun PercentSliderRow(label: String, value: Int, min: Int, max: Int, step: Int, onChange: (Int) -> Unit) {
    var shown by remember(value, min, max) { mutableIntStateOf(value.coerceIn(min, max)) }
    Column(Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 4.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Text(label, style = MaterialTheme.typography.bodyMedium)
            Text(
                stringResource(R.string.percent, shown),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.primary,
            )
        }
        Slider(
            value = shown.toFloat(),
            onValueChange = { shown = snapPercent(it, min, max, step) },
            onValueChangeFinished = { if (shown != value) onChange(shown) },
            valueRange = min.toFloat()..max.toFloat(),
        )
    }
}

@Composable
internal fun ToggleRow(title: String, desc: String, checked: Boolean, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    ListItem(
        headlineContent = { Text(title) },
        supportingContent = { Text(desc) },
        trailingContent = { Switch(checked = checked, onCheckedChange = onChange, enabled = enabled) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier
            .fillMaxWidth()
            .alpha(if (enabled) 1f else 0.45f)
            .clickable(enabled = enabled) { onChange(!checked) }
            .padding(horizontal = 8.dp),
    )
}

@Composable
private fun ClipboardActions(session: RemoteSession, onDone: () -> Unit) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val sync by session.clipboardSync.collectAsState()
    ToggleRow(
        title = stringResource(R.string.clipboard_sync),
        desc = stringResource(R.string.clipboard_sync_desc),
        checked = sync,
    ) { session.setClipboardSync(it) }
    HorizontalDivider(Modifier.padding(vertical = 4.dp, horizontal = 16.dp))
    fun withText(f: (String) -> Unit) {
        val t = app.clipboard.read()
        if (t.isNullOrEmpty()) {
            android.widget.Toast.makeText(ctx, R.string.problem_no_clipboard_text, android.widget.Toast.LENGTH_SHORT).show()
        } else {
            f(t)
            onDone()
        }
    }
    MenuRow(stringResource(R.string.clipboard_send), stringResource(R.string.clipboard_send_desc)) {
        withText {
            session.sendClipboard(it)
            android.widget.Toast.makeText(ctx, R.string.clipboard_sent, android.widget.Toast.LENGTH_SHORT).show()
        }
    }
    MenuRow(stringResource(R.string.clipboard_type), stringResource(R.string.clipboard_type_desc)) {
        withText { session.typeText(it) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VirtualDisplaySection(session: RemoteSession) {
    val state by session.virtualDisplayState.collectAsState()
    val detail by session.virtualDisplayDetail.collectAsState()
    val vdW by session.virtualDisplayWidth.collectAsState()
    val vdH by session.virtualDisplayHeight.collectAsState()
    val prefW by session.virtualWidth.collectAsState()
    val prefH by session.virtualHeight.collectAsState()
    val matchMode by session.activeMatchScreenMode.collectAsState()
    val screenSize by session.screenSizePx.collectAsState()
    val s = state ?: return

    var wInput by remember { mutableStateOf(if (!matchMode.enabled && prefW > 0) prefW.toString() else "") }
    var hInput by remember { mutableStateOf(if (!matchMode.enabled && prefH > 0) prefH.toString() else "") }
    LaunchedEffect(prefW, prefH, matchMode) {
        if (matchMode.enabled) {
            wInput = ""
            hInput = ""
        } else {
            wInput = if (prefW > 0) prefW.toString() else ""
            hInput = if (prefH > 0) prefH.toString() else ""
        }
    }

    val privacy by session.privacyState.collectAsState()
    val required = s.active && privacy?.active == true
    val hint = when (s) {
        VirtualDisplayState.UNAVAILABLE -> stringResource(R.string.virtual_unavailable)
        VirtualDisplayState.STARTING -> stringResource(R.string.virtual_starting)
        VirtualDisplayState.ON -> if (vdW > 0 && vdH > 0) {
            stringResource(R.string.virtual_on, vdW, vdH)
        } else {
            stringResource(R.string.virtual_on_auto)
        }
        VirtualDisplayState.FAILED -> stringResource(R.string.virtual_failed, detail ?: "—")
        VirtualDisplayState.OFF -> stringResource(R.string.virtual_off)
    }

    ListItem(
        headlineContent = { Text(stringResource(R.string.virtual_toggle)) },
        supportingContent = {
            Text(if (required) hint + "\n" + stringResource(R.string.privacy_required) else hint, color = if (s == VirtualDisplayState.FAILED) MaterialTheme.colorScheme.error else Color.Unspecified)
        },
        trailingContent = { Switch(checked = s.active, onCheckedChange = { session.setVirtualDisplay(it) }, enabled = s.usable && !required) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = s.usable && !required) { session.setVirtualDisplay(!s.active) }
            .padding(horizontal = 8.dp),
    )

    if (s.usable) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 4.dp)) {
            val host by session.hello.collectAsState()
            val side by session.virtualPosition.collectAsState()
            Text(stringResource(R.string.virtual_position), style = MaterialTheme.typography.titleSmall)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(stringResource(R.string.virtual_auto), "←", "→", "↑", "↓").forEachIndexed { i, label ->
                    FilterChip(selected = side == i, onClick = { session.setVirtualPosition(i) },
                        enabled = s != VirtualDisplayState.STARTING, label = { Text(label) })
                }
            }
            if (host?.platform == OsKind.WINDOWS) {
                val scale by session.virtualScale.collectAsState()
                Text(stringResource(R.string.virtual_scale), style = MaterialTheme.typography.titleSmall)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (percent in listOf(0, 100, 125, 150, 175, 200)) {
                        FilterChip(selected = scale == percent, onClick = { session.setVirtualScale(percent) },
                            enabled = s != VirtualDisplayState.STARTING,
                            label = { Text(if (percent == 0) stringResource(R.string.virtual_auto) else "$percent%") })
                    }
                }
            }
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(stringResource(R.string.virtual_resolution), style = MaterialTheme.typography.titleSmall)
                Text(
                    stringResource(R.string.virtual_res_hint),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Spacer(Modifier.height(6.dp))
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val (autoW, autoH) = VirtualDisplayRes.PRESETS.first()
                FilterChip(
                    selected = !matchMode.enabled && prefW == autoW && prefH == autoH,
                    onClick = {
                        wInput = ""
                        hInput = ""
                        if (s.active) session.setVirtualDisplay(true, autoW, autoH) else session.setVirtualResolution(autoW, autoH)
                    },
                    label = { Text(stringResource(R.string.virtual_auto)) },
                )
                listOf(PhoneScreenMode.LANDSCAPE, PhoneScreenMode.PORTRAIT).forEach { mode ->
                    val label = stringResource(
                        if (mode == PhoneScreenMode.LANDSCAPE) R.string.virtual_phone_landscape else R.string.virtual_phone_portrait,
                    )
                    val res = screenSize?.let {
                        val (ow, oh) = VirtualDisplayRes.orient(it.first, it.second, mode.landscape)
                        VirtualDisplayRes.fitScreen(ow, oh)
                    }
                    FilterChip(
                        selected = matchMode == mode,
                        onClick = {
                            wInput = ""
                            hInput = ""
                            session.setMatchScreenMode(mode, activate = s.active)
                        },
                        label = {
                            Text(res?.let { "$label ${it.first}×${it.second}" } ?: label)
                        },
                    )
                }
                VirtualDisplayRes.PRESETS.drop(1).forEach { (w, h) ->
                    val selected = !matchMode.enabled && prefW == w && prefH == h
                    FilterChip(
                        selected = selected,
                        onClick = {
                            wInput = w.toString()
                            hInput = h.toString()
                            if (s.active) session.setVirtualDisplay(true, w, h) else session.setVirtualResolution(w, h)
                        },
                        label = { Text("${w}×${h}") },
                    )
                }
            }
            Spacer(Modifier.height(8.dp))
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedTextField(
                    value = wInput,
                    onValueChange = { v -> wInput = v.filter { it.isDigit() }.take(4) },
                    label = { Text(stringResource(R.string.virtual_width)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(1f),
                )
                Text("×", color = MaterialTheme.colorScheme.onSurfaceVariant)
                OutlinedTextField(
                    value = hInput,
                    onValueChange = { v -> hInput = v.filter { it.isDigit() }.take(4) },
                    label = { Text(stringResource(R.string.virtual_height)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(1f),
                )
                Button(onClick = {
                    val w = wInput.toIntOrNull()
                    val h = hInput.toIntOrNull()
                    if (w != null && h != null && w > 0 && h > 0) {
                        session.setVirtualDisplay(true, w, h)
                    } else {
                        session.setVirtualDisplay(true, 0, 0)
                    }
                }) {
                    Text(stringResource(R.string.virtual_apply))
                }
            }
            Spacer(Modifier.height(8.dp))
        }
    }
}

@Composable
private fun Privacy(session: RemoteSession, os: OsKind) {
    val state by session.privacyState.collectAsState()
    val detail by session.privacyDetail.collectAsState()
    val s = state ?: run {
        Text(
            stringResource(R.string.session_reconnecting),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 24.dp, vertical = 12.dp),
        )
        return
    }
    val mac = os == OsKind.MAC
    val usable = s.usable
    val hint = when (s) {
        PrivacyState.UNAVAILABLE ->
            stringResource(if (mac) R.string.privacy_unavailable_mac else R.string.privacy_unavailable)
        PrivacyState.NOT_ALLOWED -> stringResource(R.string.privacy_not_allowed)
        PrivacyState.STARTING -> stringResource(if (mac) R.string.privacy_starting_mac else R.string.privacy_starting)
        PrivacyState.ON -> stringResource(R.string.privacy_on)
        PrivacyState.SCREEN_ONLY -> stringResource(R.string.privacy_screen_only)
        PrivacyState.FAILED -> stringResource(R.string.privacy_failed, detail ?: "—")
        PrivacyState.OFF -> stringResource(if (mac) R.string.privacy_off_mac else R.string.privacy_off)
    }
    ListItem(
        headlineContent = { Text(stringResource(R.string.privacy_toggle)) },
        supportingContent = {
            Text(hint, color = if (s == PrivacyState.FAILED) MaterialTheme.colorScheme.error else Color.Unspecified)
        },
        trailingContent = { Switch(checked = s.confirmed, onCheckedChange = session::setPrivacy, enabled = usable && s != PrivacyState.STARTING) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = usable && s != PrivacyState.STARTING) { session.setPrivacy(!s.confirmed) }
            .padding(horizontal = 8.dp),
    )
    val auto by session.privacyOnConnect.collectAsState()
    ToggleRow(stringResource(R.string.auto_privacy), stringResource(R.string.auto_privacy_hint),
        checked = auto, enabled = usable || auto, onChange = session::setPrivacyOnConnect)
    if (usable) {
        HorizontalDivider(Modifier.padding(vertical = 8.dp, horizontal = 16.dp))
        Text(
            stringResource(R.string.privacy_note),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp),
        )
    }
}

@Composable
private fun MenuRow(title: String, desc: String, onClick: () -> Unit) {
    Column(
        Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 24.dp, vertical = 12.dp),
    ) {
        Text(title, style = MaterialTheme.typography.bodyLarge)
        Text(desc, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

private fun gestureList(mode: Gestures.Mode): List<Pair<Int, Int>> = when (mode) {
    Gestures.Mode.TRACKPAD -> listOf(
        R.string.g_slide to R.string.g_move_pointer,
        R.string.g_tap to R.string.g_left_click,
        R.string.g_hold_release to R.string.g_right_click,
        R.string.g_hold_slide to R.string.g_drag,
        R.string.g_two_tap to R.string.g_right_click,
        R.string.g_two_slide to R.string.g_scroll,
        R.string.g_pinch to R.string.g_zoom,
        R.string.g_three_tap to R.string.g_keyboard,
    )
    Gestures.Mode.TOUCH -> listOf(
        R.string.g_tap to R.string.g_click_there,
        R.string.g_long_press to R.string.g_right_click_there,
        R.string.g_slide to R.string.g_drag,
        R.string.g_two_slide to R.string.g_scroll,
        R.string.g_pinch to R.string.g_zoom_pan,
        R.string.g_two_tap to R.string.g_right_click,
        R.string.g_three_tap to R.string.g_keyboard,
    )
    Gestures.Mode.PASSTHROUGH -> listOf(
        R.string.g_touch to R.string.g_same_as_phone,
        R.string.g_pinch to R.string.g_zoom_pan_local,
        R.string.g_nav_keys to R.string.g_nav_keys_desc,
        R.string.g_three_tap to R.string.g_keyboard,
    )
    Gestures.Mode.MULTITOUCH -> listOf(
        R.string.g_touch to R.string.g_same_as_phone,
        R.string.g_fingers to R.string.g_fingers_desc,
        R.string.g_nav_keys to R.string.g_nav_keys_desc,
        R.string.g_menu_keyboard to R.string.g_keyboard,
    )
}

@Composable
private fun GestureHelp(mode: Gestures.Mode) {
    gestureList(mode).forEach { (g, a) ->
        Row(Modifier.padding(horizontal = 24.dp, vertical = 8.dp)) {
            Text(stringResource(g), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.width(130.dp))
            Text(stringResource(a), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun GestureTips(mode: Gestures.Mode, onDone: () -> Unit) {
    Box(
        Modifier
            .fillMaxSize()
            .background(Color.Black.copy(alpha = 0.6f))
            .clickable(onClick = onDone),
        contentAlignment = Alignment.Center,
    ) {
        Surface(shape = RoundedCornerShape(24.dp), color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.widthIn(max = 420.dp).padding(24.dp)) {
            Column(Modifier.padding(vertical = 20.dp)) {
                Text(
                    stringResource(
                        when (mode) {
                            Gestures.Mode.TRACKPAD -> R.string.tips_trackpad
                            Gestures.Mode.TOUCH -> R.string.tips_touch
                            Gestures.Mode.PASSTHROUGH, Gestures.Mode.MULTITOUCH -> R.string.tips_passthrough
                        },
                    ),
                    style = MaterialTheme.typography.titleMedium,
                    modifier = Modifier.padding(horizontal = 24.dp),
                )
                Spacer(Modifier.height(8.dp))
                GestureHelp(mode)
                Text(
                    stringResource(R.string.tips_menu),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
                )
                Button(onClick = onDone, modifier = Modifier.align(Alignment.End).padding(horizontal = 20.dp)) {
                    Text(stringResource(R.string.got_it))
                }
            }
        }
    }
}

@Composable
private fun KeysBar(
    kb: KeyboardController,
    os: OsKind,
    compact: Boolean = false,
    tab: KeyboardTab = KeyboardTab.IME,
    actions: List<SystemAction> = emptyList(),
    onTab: (KeyboardTab) -> Unit,
    onSystemAction: (SystemAction) -> Unit,
    onHide: () -> Unit,
    modifier: Modifier,
) {
    val meta = if (os == OsKind.MAC) "⌘" else if (os == OsKind.ANDROID) "◯" else "Win"
    Column(modifier.fillMaxWidth().background(Color(0xFF111822))) {
        when (tab) {
            KeyboardTab.IME -> {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .height(if (compact) 34.dp else 42.dp)
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Key("Esc", compact) { kb.press("Escape") }
                    Key("Tab", compact) { kb.press("Tab") }
                    ModKey("Ctrl", kb, KeyboardController.Mod.CTRL, compact)
                    ModKey(if (os == OsKind.MAC) "⌥" else "Alt", kb, KeyboardController.Mod.ALT, compact)
                    ModKey("⇧", kb, KeyboardController.Mod.SHIFT, compact)
                    ModKey(meta, kb, KeyboardController.Mod.META, compact)
                    for ((label, code) in NAV_BAR_KEYS) Key(label, compact) { kb.press(code) }
                    for (i in 1..12) Key("F$i", compact) { kb.press("F$i") }
                }
            }
            KeyboardTab.PC -> {
                VirtualPcKeyboard(
                    kb = kb,
                    os = os,
                    compact = compact,
                    modifier = Modifier.weight(1f),
                )
            }
            KeyboardTab.SHORTCUTS -> {
                CompositionLocalProvider(LocalContentColor provides Color.White) {
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .weight(1f)
                            .verticalScroll(rememberScrollState())
                            .padding(bottom = 8.dp),
                    ) {
                        when {
                            ShortcutDefaults.supports(os) -> Shortcuts(os, kb::chord, panel = true)
                            actions.isNotEmpty() -> SystemActions(actions, onSystemAction)
                            else -> Text(
                                stringResource(R.string.kb_shortcuts_empty),
                                color = Color.White.copy(alpha = 0.65f),
                                style = MaterialTheme.typography.bodyMedium,
                                modifier = Modifier.padding(horizontal = 24.dp, vertical = 20.dp),
                            )
                        }
                    }
                }
            }
        }
        KeyboardTabBar(
            selected = tab,
            compact = compact,
            onSelect = onTab,
            onHide = onHide,
        )
        if (tab != KeyboardTab.IME) {
            Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars))
        }
    }
}

private val NAV_BAR_KEYS = listOf(
    "←" to "ArrowLeft", "↑" to "ArrowUp", "↓" to "ArrowDown", "→" to "ArrowRight",
    "Del" to "Delete", "Home" to "Home", "End" to "End", "PgUp" to "PageUp", "PgDn" to "PageDown",
)

@Composable
private fun KeyChipBox(
    compact: Boolean,
    minWidth: androidx.compose.ui.unit.Dp,
    bg: Color,
    border: Modifier = Modifier,
    click: Modifier,
    content: @Composable () -> Unit,
) {
    Box(
        Modifier
            .padding(horizontal = 2.dp, vertical = if (compact) 3.dp else 4.dp)
            .widthIn(min = minWidth)
            .height(if (compact) 30.dp else 36.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(bg)
            .then(border)
            .then(click)
            .padding(horizontal = if (compact) 8.dp else 10.dp),
        contentAlignment = Alignment.Center,
    ) { content() }
}

@Composable
private fun Key(label: String, compact: Boolean = false, feedback: Boolean = false, onClick: () -> Unit) {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    var flashSerial by remember { mutableIntStateOf(0) }
    val view = LocalView.current
    LaunchedEffect(flashSerial) {
        if (flashSerial > 0) {
            delay(220)
            flashSerial = 0
        }
    }
    val click = if (feedback) Modifier.clickable(interactionSource = interaction, indication = null) {
        onClick()
        view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
        flashSerial++
    } else Modifier.clickable(onClick = onClick)
    KeyChipBox(
        compact = compact,
        minWidth = if (compact) 40.dp else 44.dp,
        bg = if (feedback && (pressed || flashSerial > 0)) Color(0xFF474A53) else Color(0xFF303E50),
        click = click,
    ) {
        Text(label, color = Color.White, fontSize = if (compact) 13.sp else 14.sp)
    }
}

@Composable
private fun ModKey(label: String, kb: KeyboardController, m: KeyboardController.Mod, compact: Boolean = false) {
    val st = kb.state(m)
    KeyChipBox(
        compact = compact,
        minWidth = if (compact) 44.dp else 48.dp,
        bg = when (st) {
            KeyboardController.Sticky.LOCK -> Brand.accent
            KeyboardController.Sticky.ONCE -> Brand.accent.copy(alpha = 0.45f)
            KeyboardController.Sticky.OFF -> Color(0xFF303E50)
        },
        border = if (st == KeyboardController.Sticky.LOCK) Modifier.border(2.dp, Color.White.copy(alpha = 0.7f), RoundedCornerShape(8.dp)) else Modifier,
        click = Modifier.clickable { kb.toggle(m) },
    ) {
        Text(label, color = Color.White, fontSize = if (compact) 13.sp else 14.sp, fontWeight = if (st != KeyboardController.Sticky.OFF) FontWeight.Bold else FontWeight.Normal)
    }
}

@Composable
private fun AndroidNavBar(actions: List<SystemAction>, onAction: (SystemAction) -> Unit, modifier: Modifier) {
    Row(
        modifier
            .fillMaxWidth()
            .background(Color.Black)
            .windowInsetsPadding(WindowInsets.navigationBars),
        horizontalArrangement = Arrangement.SpaceEvenly,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (a in actions) {
            val symbol = when (a) {
                SystemAction.BACK -> "◁"
                SystemAction.HOME -> "○"
                else -> "▢"
            }
            NavKey(symbol, actionLabel(a)) { onAction(a) }
        }
    }
}

@Composable
private fun NavKey(symbol: String, desc: String, onClick: () -> Unit) {
    Box(
        Modifier
            .size(width = 72.dp, height = 44.dp)
            .clip(RoundedCornerShape(22.dp))
            .clickable(onClickLabel = desc, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Text(symbol, color = Color.White, fontSize = 22.sp)
    }
}

@Composable
private fun NoticePill(text: String, onDismiss: () -> Unit) {
    AnimatedVisibility(true, enter = fadeIn(), exit = fadeOut()) {
        Surface(shape = RoundedCornerShape(14.dp), color = Color(0xE6261E10)) {
            Row(Modifier.padding(start = 12.dp, top = 6.dp, bottom = 6.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Outlined.WarningAmber, null, tint = Brand.warn, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text(text, color = Color.White, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f, fill = false))
                IconButton(onClick = onDismiss, modifier = Modifier.size(32.dp)) {
                    Icon(Icons.Outlined.Close, stringResource(R.string.close), tint = Color.White, modifier = Modifier.size(16.dp))
                }
            }
        }
    }
}
