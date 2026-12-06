package app.airhand.android.ui.session

import android.view.HapticFeedbackConstants
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowLeft
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Keyboard
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material.icons.outlined.KeyboardCommandKey
import androidx.compose.material.icons.outlined.KeyboardHide
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.LockOpen
import androidx.compose.material.icons.outlined.Menu
import androidx.compose.material.icons.outlined.StayCurrentLandscape
import androidx.compose.material.icons.outlined.StayCurrentPortrait
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.airhand.android.R
import app.airhand.android.controller.Input
import app.airhand.android.core.OsKind
import app.airhand.android.ui.theme.Brand
import kotlinx.coroutines.delay
import kotlin.math.abs
import kotlin.math.roundToInt

internal enum class KeyboardTab { IME, PC, SHORTCUTS }

internal object VirtualScrollMath {
    private const val EDGE_THRESHOLD = 0.72f

    fun dragWheelDelta(
        dragDyPx: Float,
        density: Float,
        speedPercent: Int,
        acc: Float,
    ): Pair<Int, Float> {
        val scale = (3.8f / density.coerceAtLeast(1f)) * (speedPercent.coerceIn(5, 400) / 100f)
        val nextAcc = acc - dragDyPx * scale
        val step = nextAcc.toInt()
        return step to (nextAcc - step)
    }

    fun edgeNormalized(offsetPx: Float, maxTravelPx: Float): Float {
        if (maxTravelPx <= 0f) return 0f
        return (offsetPx / maxTravelPx).coerceIn(-1f, 1f)
    }

    fun edgeAutoScrollStep(normalized: Float, speedPercent: Int): Int {
        val absNorm = abs(normalized)
        if (absNorm < EDGE_THRESHOLD) return 0
        val edgeFraction = ((absNorm - EDGE_THRESHOLD) / (1f - EDGE_THRESHOLD)).coerceIn(0f, 1f)
        val mag = (edgeFraction * 90f * (speedPercent.coerceIn(5, 400) / 100f) + 24f).roundToInt()
        return if (normalized < 0f) mag else -mag
    }

    fun arrowStep(up: Boolean, speedPercent: Int): Int {
        val mag = (120f * (speedPercent.coerceIn(25, 200) / 100f)).roundToInt().coerceAtLeast(30)
        return if (up) mag else -mag
    }
}

@Composable
internal fun VirtualScrollbar(
    speedPercent: Int,
    compact: Boolean,
    onWheel: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val density = LocalDensity.current
    val view = LocalView.current
    val currentOnWheel by rememberUpdatedState(onWheel)
    val currentSpeed by rememberUpdatedState(speedPercent)
    var thumbOffsetPx by remember { mutableFloatStateOf(0f) }
    var dragging by remember { mutableStateOf(false) }

    val width = 30.dp
    val totalHeight = if (compact) 128.dp else 156.dp
    val buttonHeight = if (compact) 26.dp else 30.dp
    val thumbHeight = if (compact) 30.dp else 38.dp
    val maxTravelPx = with(density) {
        ((totalHeight - buttonHeight * 2 - thumbHeight) / 2f).coerceAtLeast(0.dp).toPx()
    }
    val edgeNorm = VirtualScrollMath.edgeNormalized(thumbOffsetPx, maxTravelPx)
    val edgeDir = when {
        !dragging -> 0
        edgeNorm <= -0.72f -> -1
        edgeNorm >= 0.72f -> 1
        else -> 0
    }

    LaunchedEffect(dragging, edgeDir) {
        if (!dragging || edgeDir == 0) return@LaunchedEffect
        while (true) {
            delay(40)
            val norm = VirtualScrollMath.edgeNormalized(thumbOffsetPx, maxTravelPx)
            val step = VirtualScrollMath.edgeAutoScrollStep(norm, currentSpeed)
            if (step != 0) currentOnWheel(step)
        }
    }

    Column(
        modifier
            .width(width)
            .height(totalHeight)
            .clip(RoundedCornerShape(15.dp))
            .background(Color(0xB8121622))
            .border(
                width = 1.dp,
                color = if (dragging) Brand.accent.copy(alpha = 0.85f) else Color.White.copy(alpha = 0.22f),
                shape = RoundedCornerShape(15.dp),
            ),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier
                .fillMaxWidth()
                .height(buttonHeight)
                .clickable {
                    view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    currentOnWheel(VirtualScrollMath.arrowStep(up = true, speedPercent = currentSpeed))
                },
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Outlined.KeyboardArrowUp,
                stringResource(R.string.virtual_scroll_up),
                tint = Color.White.copy(alpha = 0.85f),
                modifier = Modifier.size(16.dp),
            )
        }
        Box(
            Modifier
                .weight(1f)
                .fillMaxWidth()
                .pointerInput(maxTravelPx) {
                    var acc = 0f
                    detectVerticalDragGestures(
                        onDragStart = {
                            dragging = true
                            acc = 0f
                        },
                        onDragEnd = {
                            dragging = false
                            thumbOffsetPx = 0f
                            acc = 0f
                        },
                        onDragCancel = {
                            dragging = false
                            thumbOffsetPx = 0f
                            acc = 0f
                        },
                        onVerticalDrag = { change, dragAmount ->
                            change.consume()
                            thumbOffsetPx = (thumbOffsetPx + dragAmount).coerceIn(-maxTravelPx, maxTravelPx)
                            val (step, rem) = VirtualScrollMath.dragWheelDelta(
                                dragDyPx = dragAmount,
                                density = density.density,
                                speedPercent = currentSpeed,
                                acc = acc,
                            )
                            acc = rem
                            if (step != 0) currentOnWheel(step)
                        },
                    )
                },
            contentAlignment = Alignment.Center,
        ) {
            Box(
                Modifier
                    .width(2.dp)
                    .fillMaxHeight()
                    .padding(vertical = 4.dp)
                    .clip(CircleShape)
                    .background(Color.White.copy(alpha = 0.16f)),
            )
            Box(
                Modifier
                    .offset { IntOffset(0, thumbOffsetPx.roundToInt()) }
                    .width(14.dp)
                    .height(thumbHeight)
                    .clip(CircleShape)
                    .background(if (dragging) Brand.accent else Color.White.copy(alpha = 0.7f)),
            )
        }
        Box(
            Modifier
                .fillMaxWidth()
                .height(buttonHeight)
                .clickable {
                    view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    currentOnWheel(VirtualScrollMath.arrowStep(up = false, speedPercent = currentSpeed))
                },
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Outlined.KeyboardArrowDown,
                stringResource(R.string.virtual_scroll_down),
                tint = Color.White.copy(alpha = 0.85f),
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

@Composable
internal fun VirtualMouseBar(
    dragLocked: Boolean,
    onButton: (String, Boolean) -> Unit,
    onDragLockChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val view = LocalView.current
    val currentOnButton by rememberUpdatedState(onButton)
    val currentOnDragLockChange by rememberUpdatedState(onDragLockChange)
    val currentDragLocked by rememberUpdatedState(dragLocked)
    val heldButtons = remember { mutableSetOf<String>() }

    DisposableEffect(Unit) {
        onDispose {
            heldButtons.toList().forEach { b -> currentOnButton(b, false) }
            heldButtons.clear()
        }
    }

    Surface(
        modifier = modifier.height(38.dp),
        shape = RoundedCornerShape(19.dp),
        color = Color(0xC8121622),
        border = androidx.compose.foundation.BorderStroke(1.dp, Color.White.copy(alpha = 0.22f)),
    ) {
        Row(
            Modifier.padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            MouseHoldButton(
                label = stringResource(R.string.mouse_btn_left),
                desc = stringResource(R.string.mouse_btn_left_desc),
                onPress = {
                    view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    if (currentDragLocked) {
                        currentOnDragLockChange(false)
                    } else {
                        heldButtons += Input.LEFT
                        currentOnButton(Input.LEFT, true)
                    }
                },
                onRelease = {
                    if (heldButtons.remove(Input.LEFT)) {
                        currentOnButton(Input.LEFT, false)
                    }
                },
            )
            MouseHairline()
            Row(
                Modifier
                    .height(30.dp)
                    .clip(RoundedCornerShape(15.dp))
                    .background(if (dragLocked) Brand.accent.copy(alpha = 0.85f) else Color.Transparent)
                    .clickable(onClickLabel = stringResource(R.string.mouse_btn_drag_desc)) {
                        view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                        heldButtons.remove(Input.LEFT)
                        currentOnDragLockChange(!dragLocked)
                    }
                    .padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Icon(
                    if (dragLocked) Icons.Outlined.Lock else Icons.Outlined.LockOpen,
                    stringResource(R.string.mouse_btn_drag_desc),
                    tint = Color.White,
                    modifier = Modifier.size(13.dp),
                )
                Text(
                    stringResource(R.string.mouse_btn_drag),
                    color = Color.White,
                    fontSize = 12.sp,
                    fontWeight = if (dragLocked) FontWeight.Bold else FontWeight.Medium,
                    maxLines = 1,
                )
            }
            MouseHairline()
            MouseHoldButton(
                label = stringResource(R.string.mouse_btn_middle),
                desc = stringResource(R.string.mouse_btn_middle_desc),
                onPress = {
                    view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    heldButtons += Input.MIDDLE
                    currentOnButton(Input.MIDDLE, true)
                },
                onRelease = {
                    if (heldButtons.remove(Input.MIDDLE)) {
                        currentOnButton(Input.MIDDLE, false)
                    }
                },
            )
            MouseHairline()
            MouseHoldButton(
                label = stringResource(R.string.mouse_btn_right),
                desc = stringResource(R.string.mouse_btn_right_desc),
                onPress = {
                    view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    heldButtons += Input.RIGHT
                    currentOnButton(Input.RIGHT, true)
                },
                onRelease = {
                    if (heldButtons.remove(Input.RIGHT)) {
                        currentOnButton(Input.RIGHT, false)
                    }
                },
            )
        }
    }
}

@Composable
private fun MouseHairline() {
    Box(
        Modifier
            .width(1.dp)
            .height(16.dp)
            .background(Color.White.copy(alpha = 0.16f)),
    )
}

@Composable
private fun MouseHoldButton(
    label: String,
    desc: String,
    onPress: () -> Unit,
    onRelease: () -> Unit,
) {
    var pressed by remember { mutableStateOf(false) }
    val currentPress by rememberUpdatedState(onPress)
    val currentRelease by rememberUpdatedState(onRelease)

    Box(
        Modifier
            .height(30.dp)
            .clip(RoundedCornerShape(15.dp))
            .background(if (pressed) Color.White.copy(alpha = 0.24f) else Color.Transparent)
            .pointerInput(desc) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = true)
                    down.consume()
                    pressed = true
                    currentPress()
                    waitForUpOrCancellation()
                    pressed = false
                    currentRelease()
                }
            }
            .padding(horizontal = 11.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            label,
            color = Color.White,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
        )
    }
}

@Composable
internal fun RightQuickRail(
    viewOnly: Boolean,
    compactOnly: Boolean,
    keyboardOpen: Boolean,
    activeTab: KeyboardTab,
    landscape: Boolean,
    onMenu: () -> Unit,
    onKeyboard: () -> Unit,
    onShortcuts: () -> Unit,
    onRotate: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val view = LocalView.current
    val density = LocalDensity.current
    val currentOnMenu by rememberUpdatedState(onMenu)
    val swipeThresholdPx = with(density) { 24.dp.toPx() }
    val shape = RoundedCornerShape(topStart = 18.dp, bottomStart = 18.dp)

    Surface(
        modifier = modifier
            .systemGestureExclusion()
            .pointerInput(swipeThresholdPx) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                    val startX = down.position.x
                    val startY = down.position.y
                    var swiped = false
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        val change = event.changes.firstOrNull { it.id == down.id } ?: break
                        if (swiped) {
                            change.consume()
                            if (!change.pressed) break
                            continue
                        }
                        if (!change.pressed) break
                        val dx = change.position.x - startX
                        val dy = change.position.y - startY
                        if (dx < -swipeThresholdPx && abs(dx) > abs(dy) * 1.3f) {
                            swiped = true
                            change.consume()
                            view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                            currentOnMenu()
                        }
                    }
                }
            },
        shape = shape,
        color = Color(0xC0121622),
        border = androidx.compose.foundation.BorderStroke(1.dp, Color.White.copy(alpha = 0.22f)),
    ) {
        Column(
            Modifier.width(42.dp).padding(vertical = 4.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            RailButton(
                icon = if (compactOnly) Icons.AutoMirrored.Outlined.KeyboardArrowLeft else Icons.Outlined.Menu,
                desc = stringResource(R.string.menu),
                active = false,
                onClick = onMenu,
            )
            if (!compactOnly) {
                if (!viewOnly) {
                    RailHairline()
                    RailButton(
                        icon = Icons.Outlined.Keyboard,
                        desc = stringResource(R.string.menu_keyboard),
                        active = keyboardOpen && activeTab != KeyboardTab.SHORTCUTS,
                        onClick = onKeyboard,
                    )
                    RailHairline()
                    RailButton(
                        icon = Icons.Outlined.KeyboardCommandKey,
                        desc = stringResource(R.string.menu_shortcuts),
                        active = keyboardOpen && activeTab == KeyboardTab.SHORTCUTS,
                        onClick = onShortcuts,
                    )
                }
                RailHairline()
                RailButton(
                    icon = if (landscape) Icons.Outlined.StayCurrentPortrait else Icons.Outlined.StayCurrentLandscape,
                    desc = stringResource(if (landscape) R.string.menu_to_portrait else R.string.menu_to_landscape),
                    active = false,
                    onClick = onRotate,
                )
            }
        }
    }
}

@Composable
private fun RailHairline() {
    Box(
        Modifier
            .width(22.dp)
            .height(1.dp)
            .background(Color.White.copy(alpha = 0.14f)),
    )
}

@Composable
private fun RailButton(
    icon: ImageVector,
    desc: String,
    active: Boolean,
    onClick: () -> Unit,
) {
    val view = LocalView.current
    Box(
        Modifier
            .size(34.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(if (active) Brand.accent.copy(alpha = 0.8f) else Color.Transparent)
            .clickable(onClickLabel = desc) {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                onClick()
            },
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, desc, tint = Color.White, modifier = Modifier.size(20.dp))
    }
}

@Composable
internal fun RightEdgeSwipeZone(
    onOpenMenu: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val density = LocalDensity.current
    val view = LocalView.current
    val currentOpen by rememberUpdatedState(onOpenMenu)
    val swipeThresholdPx = with(density) { 24.dp.toPx() }

    Box(
        modifier
            .width(22.dp)
            .height(150.dp)
            .systemGestureExclusion()
            .pointerInput(swipeThresholdPx) {
                var totalX = 0f
                var totalY = 0f
                var fired = false
                detectHorizontalDragGestures(
                    onDragStart = {
                        totalX = 0f
                        totalY = 0f
                        fired = false
                    },
                    onHorizontalDrag = { change, dragAmount ->
                        change.consume()
                        totalX += dragAmount
                        if (!fired && totalX < -swipeThresholdPx && abs(totalX) > abs(totalY) * 1.2f) {
                            fired = true
                            view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                            currentOpen()
                        }
                    },
                )
            },
        contentAlignment = Alignment.CenterEnd,
    ) {
        Box(
            Modifier
                .padding(end = 3.dp)
                .width(4.dp)
                .height(44.dp)
                .clip(CircleShape)
                .background(Color.White.copy(alpha = 0.35f)),
        )
    }
}

@Composable
internal fun VirtualPcKeyboard(
    kb: KeyboardController,
    os: OsKind,
    compact: Boolean,
    modifier: Modifier = Modifier,
) {
    var symLayer by remember { mutableStateOf(false) }
    val shifted = kb.state(KeyboardController.Mod.SHIFT) != KeyboardController.Sticky.OFF
    val metaLabel = when (os) {
        OsKind.MAC -> "⌘"
        OsKind.ANDROID -> "◯"
        else -> "Win"
    }
    val altLabel = if (os == OsKind.MAC) "⌥" else "Alt"
    val keyGap = if (compact) 3.dp else 4.dp
    val topRowHeight = if (compact) 28.dp else 32.dp

    Column(
        modifier
            .fillMaxWidth()
            .background(Color(0xFF161A24))
            .padding(horizontal = 4.dp, vertical = if (compact) 3.dp else 5.dp),
        verticalArrangement = Arrangement.spacedBy(keyGap),
    ) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(topRowHeight)
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            for ((label, code) in PC_TOP_STRIP) {
                PcMiniKey(label, compact) { kb.press(code) }
            }
            for (i in 1..12) {
                PcMiniKey("F$i", compact) { kb.press("F$i") }
            }
        }

        if (!symLayer) {
            Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(keyGap)) {
                val digits = if (shifted) PC_DIGIT_SHIFTED else PC_DIGIT_NORMAL
                for (i in 0..9) {
                    val code = "Digit${(i + 1) % 10}"
                    PcGridKey(digits[i], compact, modifier = Modifier.weight(1f).fillMaxHeight()) { kb.press(code) }
                }
                PcGridKey("⌫", compact, special = true, modifier = Modifier.weight(1.35f).fillMaxHeight()) { kb.press("Backspace") }
            }
            Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(keyGap)) {
                for (ch in "QWERTYUIOP") {
                    val label = if (shifted) ch.toString() else ch.lowercase()
                    PcGridKey(label, compact, modifier = Modifier.weight(1f).fillMaxHeight()) { kb.press("Key$ch") }
                }
            }
            Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(keyGap)) {
                for (ch in "ASDFGHJKL") {
                    val label = if (shifted) ch.toString() else ch.lowercase()
                    PcGridKey(label, compact, modifier = Modifier.weight(1f).fillMaxHeight()) { kb.press("Key$ch") }
                }
                PcGridKey("↵", compact, special = true, modifier = Modifier.weight(1.45f).fillMaxHeight()) { kb.press("Enter") }
            }
            Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(keyGap)) {
                PcModKey("⇧", kb, KeyboardController.Mod.SHIFT, compact, Modifier.weight(1.35f).fillMaxHeight())
                for (ch in "ZXCVBNM") {
                    val label = if (shifted) ch.toString() else ch.lowercase()
                    PcGridKey(label, compact, modifier = Modifier.weight(1f).fillMaxHeight()) { kb.press("Key$ch") }
                }
                PcGridKey(if (shifted) "<" else ",", compact, modifier = Modifier.weight(1f).fillMaxHeight()) { kb.press("Comma") }
                PcGridKey(if (shifted) ">" else ".", compact, modifier = Modifier.weight(1f).fillMaxHeight()) { kb.press("Period") }
                PcGridKey(if (shifted) "?" else "/", compact, modifier = Modifier.weight(1f).fillMaxHeight()) { kb.press("Slash") }
            }
        } else {
            Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(keyGap)) {
                for ((normal, shiftLabel, code) in PC_SYM_ROW1) {
                    PcGridKey(if (shifted) shiftLabel else normal, compact, modifier = Modifier.weight(1f).fillMaxHeight()) {
                        kb.press(code)
                    }
                }
            }
            Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(keyGap)) {
                for (i in 1..10) {
                    PcGridKey("F$i", compact, modifier = Modifier.weight(1f).fillMaxHeight()) { kb.press("F$i") }
                }
            }
            Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(keyGap)) {
                for ((label, code) in PC_SYM_ROW3) {
                    PcGridKey(label, compact, special = code == "Enter", modifier = Modifier.weight(1f).fillMaxHeight()) {
                        kb.press(code)
                    }
                }
            }
            Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(keyGap)) {
                PcModKey("⇧", kb, KeyboardController.Mod.SHIFT, compact, Modifier.weight(1.2f).fillMaxHeight())
                PcGridKey("Caps", compact, special = true, modifier = Modifier.weight(1.1f).fillMaxHeight()) { kb.press("CapsLock") }
                PcGridKey("Tab", compact, special = true, modifier = Modifier.weight(1.1f).fillMaxHeight()) { kb.press("Tab") }
                PcGridKey("Esc", compact, special = true, modifier = Modifier.weight(1.1f).fillMaxHeight()) { kb.press("Escape") }
                PcGridKey("Pause", compact, special = true, modifier = Modifier.weight(1.1f).fillMaxHeight()) { kb.press("Pause") }
                PcGridKey("Menu", compact, special = true, modifier = Modifier.weight(1.1f).fillMaxHeight()) { kb.press("ContextMenu") }
                PcGridKey("⌫", compact, special = true, modifier = Modifier.weight(1.5f).fillMaxHeight()) { kb.press("Backspace") }
            }
        }

        Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(keyGap)) {
            PcModKey("Ctrl", kb, KeyboardController.Mod.CTRL, compact, Modifier.weight(1.15f).fillMaxHeight())
            PcModKey(metaLabel, kb, KeyboardController.Mod.META, compact, Modifier.weight(1.1f).fillMaxHeight())
            PcModKey(altLabel, kb, KeyboardController.Mod.ALT, compact, Modifier.weight(1.1f).fillMaxHeight())
            PcGridKey(
                stringResource(if (symLayer) R.string.kb_pc_abc else R.string.kb_pc_sym),
                compact,
                special = true,
                modifier = Modifier.weight(1.2f).fillMaxHeight(),
            ) { symLayer = !symLayer }
            PcGridKey(
                stringResource(R.string.kb_pc_space),
                compact,
                modifier = Modifier.weight(2.3f).fillMaxHeight(),
            ) { kb.press("Space") }
            PcGridKey("←", compact, special = true, modifier = Modifier.weight(0.85f).fillMaxHeight()) { kb.press("ArrowLeft") }
            PcGridKey("↑", compact, special = true, modifier = Modifier.weight(0.85f).fillMaxHeight()) { kb.press("ArrowUp") }
            PcGridKey("↓", compact, special = true, modifier = Modifier.weight(0.85f).fillMaxHeight()) { kb.press("ArrowDown") }
            PcGridKey("→", compact, special = true, modifier = Modifier.weight(0.85f).fillMaxHeight()) { kb.press("ArrowRight") }
        }
    }
}

private val PC_DIGIT_NORMAL = listOf("1", "2", "3", "4", "5", "6", "7", "8", "9", "0")
private val PC_DIGIT_SHIFTED = listOf("!", "@", "#", "$", "%", "^", "&", "*", "(", ")")

private val PC_TOP_STRIP = listOf(
    "Esc" to "Escape",
    "Tab" to "Tab",
    "PrtSc" to "PrintScreen",
    "Ins" to "Insert",
    "Del" to "Delete",
    "Home" to "Home",
    "End" to "End",
    "PgUp" to "PageUp",
    "PgDn" to "PageDown",
)

private val PC_SYM_ROW1 = listOf(
    Triple("`", "~", "Backquote"),
    Triple("-", "_", "Minus"),
    Triple("=", "+", "Equal"),
    Triple("[", "{", "BracketLeft"),
    Triple("]", "}", "BracketRight"),
    Triple("\\", "|", "Backslash"),
    Triple(";", ":", "Semicolon"),
    Triple("'", "\"", "Quote"),
    Triple(",", "<", "Comma"),
    Triple(".", ">", "Period"),
    Triple("/", "?", "Slash"),
)

private val PC_SYM_ROW3 = listOf(
    "F11" to "F11",
    "F12" to "F12",
    "Ins" to "Insert",
    "Del" to "Delete",
    "Home" to "Home",
    "End" to "End",
    "PgUp" to "PageUp",
    "PgDn" to "PageDown",
    "Prt" to "PrintScreen",
    "↵" to "Enter",
)

@Composable
private fun PcMiniKey(label: String, compact: Boolean, onClick: () -> Unit) {
    val view = LocalView.current
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    Box(
        Modifier
            .height(if (compact) 26.dp else 28.dp)
            .clip(RoundedCornerShape(6.dp))
            .background(if (pressed) Color(0xFF474E66) else Color(0xFF282E40))
            .clickable(interactionSource = interaction, indication = null) {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                onClick()
            }
            .padding(horizontal = 9.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(label, color = Color.White, fontSize = if (compact) 11.sp else 12.sp, maxLines = 1)
    }
}

@Composable
private fun PcGridKey(
    label: String,
    compact: Boolean,
    special: Boolean = false,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val view = LocalView.current
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val base = if (special) Color(0xFF242A3A) else Color(0xFF31384C)
    Box(
        modifier
            .clip(RoundedCornerShape(7.dp))
            .background(if (pressed) Color(0xFF525A74) else base)
            .clickable(interactionSource = interaction, indication = null) {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                onClick()
            },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            label,
            color = Color.White,
            fontSize = if (compact) 12.sp else 13.sp,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
            softWrap = false,
        )
    }
}

@Composable
private fun PcModKey(
    label: String,
    kb: KeyboardController,
    mod: KeyboardController.Mod,
    compact: Boolean,
    modifier: Modifier = Modifier,
) {
    val view = LocalView.current
    val st = kb.state(mod)
    val bg = when (st) {
        KeyboardController.Sticky.LOCK -> Brand.accent
        KeyboardController.Sticky.ONCE -> Brand.accent.copy(alpha = 0.5f)
        KeyboardController.Sticky.OFF -> Color(0xFF242A3A)
    }
    Box(
        modifier
            .clip(RoundedCornerShape(7.dp))
            .background(bg)
            .then(if (st == KeyboardController.Sticky.LOCK) Modifier.border(1.5.dp, Color.White.copy(alpha = 0.75f), RoundedCornerShape(7.dp)) else Modifier)
            .clickable {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                kb.toggle(mod)
            },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            label,
            color = Color.White,
            fontSize = if (compact) 12.sp else 13.sp,
            fontWeight = if (st != KeyboardController.Sticky.OFF) FontWeight.Bold else FontWeight.Medium,
            maxLines = 1,
        )
    }
}

@Composable
internal fun KeyboardTabBar(
    selected: KeyboardTab,
    compact: Boolean,
    onSelect: (KeyboardTab) -> Unit,
    onHide: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val barHeight = if (compact) 36.dp else 42.dp
    Column(modifier.fillMaxWidth().background(Color(0xFF141822))) {
        HorizontalDivider(color = Color.White.copy(alpha = 0.1f))
        Row(
            Modifier
                .fillMaxWidth()
                .height(barHeight)
                .padding(horizontal = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            KeyboardTabChip(
                icon = Icons.Outlined.Keyboard,
                label = stringResource(R.string.kb_tab_ime),
                selected = selected == KeyboardTab.IME,
                compact = compact,
                onClick = { onSelect(KeyboardTab.IME) },
            )
            KeyboardTabChip(
                icon = Icons.Outlined.Computer,
                label = stringResource(R.string.kb_tab_pc),
                selected = selected == KeyboardTab.PC,
                compact = compact,
                onClick = { onSelect(KeyboardTab.PC) },
            )
            KeyboardTabChip(
                icon = Icons.Outlined.KeyboardCommandKey,
                label = stringResource(R.string.kb_tab_shortcuts),
                selected = selected == KeyboardTab.SHORTCUTS,
                compact = compact,
                onClick = { onSelect(KeyboardTab.SHORTCUTS) },
            )
            IconButton(
                onClick = onHide,
                modifier = Modifier.size(if (compact) 34.dp else 38.dp),
            ) {
                Icon(Icons.Outlined.KeyboardHide, stringResource(R.string.hide_keyboard), tint = Color.White, modifier = Modifier.size(19.dp))
            }
        }
    }
}

@Composable
private fun RowScope.KeyboardTabChip(
    icon: ImageVector,
    label: String,
    selected: Boolean,
    compact: Boolean,
    onClick: () -> Unit,
) {
    val view = LocalView.current
    Row(
        Modifier
            .weight(1f)
            .height(if (compact) 28.dp else 32.dp)
            .clip(RoundedCornerShape(9.dp))
            .background(if (selected) Brand.accent.copy(alpha = 0.25f) else Color.White.copy(alpha = 0.06f))
            .border(
                width = 1.dp,
                color = if (selected) Brand.accent.copy(alpha = 0.75f) else Color.Transparent,
                shape = RoundedCornerShape(9.dp),
            )
            .clickable {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                onClick()
            }
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center,
    ) {
        Icon(
            icon,
            null,
            tint = if (selected) Brand.accent else Color.White.copy(alpha = 0.7f),
            modifier = Modifier.size(if (compact) 14.dp else 15.dp),
        )
        Spacer(Modifier.width(5.dp))
        Text(
            label,
            color = if (selected) Color.White else Color.White.copy(alpha = 0.72f),
            fontSize = if (compact) 12.sp else 13.sp,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
internal fun RightSideDrawer(
    visible: Boolean,
    onDismiss: () -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    val density = LocalDensity.current
    val currentDismiss by rememberUpdatedState(onDismiss)
    val dismissThresholdPx = with(density) { 56.dp.toPx() }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val landscape = maxWidth > maxHeight
        val drawerWidth = minOf(360.dp, maxWidth * (if (landscape) 0.56f else 0.86f))

        AnimatedVisibility(
            visible = visible,
            enter = fadeIn(),
            exit = fadeOut(),
        ) {
            Box(
                Modifier
                    .fillMaxSize()
                    .background(Color.Black.copy(alpha = 0.45f))
                    .pointerInput(Unit) {
                        awaitEachGesture {
                            val down = awaitFirstDown(requireUnconsumed = false)
                            val up = waitForUpOrCancellation()
                            if (up != null) {
                                up.consume()
                                currentDismiss()
                            } else {
                                down.consume()
                            }
                        }
                    },
            )
        }

        AnimatedVisibility(
            visible = visible,
            enter = slideInHorizontally(initialOffsetX = { it }),
            exit = slideOutHorizontally(targetOffsetX = { it }),
            modifier = Modifier.align(Alignment.CenterEnd),
        ) {
            Surface(
                modifier = Modifier
                    .width(drawerWidth)
                    .fillMaxHeight()
                    .pointerInput(dismissThresholdPx) {
                        awaitEachGesture {
                            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                            val startX = down.position.x
                            val startY = down.position.y
                            var fired = false
                            while (true) {
                                val event = awaitPointerEvent(PointerEventPass.Initial)
                                val change = event.changes.firstOrNull { it.id == down.id } ?: break
                                if (fired) {
                                    change.consume()
                                    if (!change.pressed) break
                                    continue
                                }
                                if (!change.pressed) break
                                val dx = change.position.x - startX
                                val dy = change.position.y - startY
                                if (dx > dismissThresholdPx && abs(dx) > abs(dy) * 1.4f) {
                                    fired = true
                                    change.consume()
                                    currentDismiss()
                                }
                            }
                        }
                    },
                shape = RoundedCornerShape(topStart = 24.dp, bottomStart = 24.dp),
                color = MaterialTheme.colorScheme.surfaceContainer,
                tonalElevation = 6.dp,
            ) {
                Column(
                    Modifier
                        .fillMaxSize()
                        .windowInsetsPadding(WindowInsets.safeDrawing)
                        .imePadding(),
                    content = content,
                )
            }
        }
    }
}
