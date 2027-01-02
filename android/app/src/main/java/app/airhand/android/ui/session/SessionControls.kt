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
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.Dp
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.darkColorScheme
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.material.icons.automirrored.rounded.KeyboardReturn
import androidx.compose.material.icons.automirrored.rounded.KeyboardTab
import androidx.compose.material.icons.automirrored.outlined.Backspace
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.KeyboardCapslock
import androidx.compose.material.icons.rounded.KeyboardCommandKey
import androidx.compose.material.icons.rounded.KeyboardOptionKey
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.layout.layout
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowLeft
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.GridView
import androidx.compose.material.icons.outlined.Keyboard
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material.icons.outlined.KeyboardCommandKey
import androidx.compose.material.icons.outlined.KeyboardHide
import androidx.compose.material.icons.outlined.Menu
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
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
import androidx.compose.foundation.Canvas
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.airhand.android.R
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

internal val wheelWidth = 42.dp
internal fun wheelHeight(compact: Boolean) = if (compact) 138.dp else 166.dp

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
    var thumbOffsetPx by remember(compact, density) { mutableFloatStateOf(0f) }
    var dragging by remember(compact, density) { mutableStateOf(false) }

    val width = wheelWidth
    val totalHeight = wheelHeight(compact)
    val buttonHeight = if (compact) 32.dp else 36.dp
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
            .clip(RoundedCornerShape(20.dp))
            .background(Color(0xE017202D))
            .border(
                width = 1.dp,
                color = if (dragging) Brand.accent.copy(alpha = 0.85f) else Color.White.copy(alpha = 0.22f),
                shape = RoundedCornerShape(20.dp),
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
                modifier = Modifier.size(20.dp),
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
                    .width(24.dp)
                    .height(thumbHeight)
                    .clip(CircleShape)
                    .background(if (dragging) Color(0xFF57E1BF) else Color(0xFF516075)),
                contentAlignment = Alignment.Center,
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    repeat(3) {
                        Box(Modifier.size(11.dp, 2.dp).background(if (dragging) Color(0xFF073A32) else Color.White, CircleShape))
                    }
                }
            }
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
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
internal fun FloatingMouseKeys(
    left: Offset, right: Offset,
    onMove: (Boolean, Offset) -> Unit,
    onTap: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    wheel: Offset? = null,
    compact: Boolean = false,
) {
    val density = LocalDensity.current
    val view = LocalView.current
    val move by rememberUpdatedState(onMove)
    val tap by rememberUpdatedState(onTap)
    BoxWithConstraints(modifier) {
        val side = with(density) { 52.dp.toPx() }
        val range = Offset((constraints.maxWidth - side).coerceAtLeast(0f),
            (constraints.maxHeight - side).coerceAtLeast(0f))
        fun location(p: Offset) = Offset(p.x * range.x, p.y * range.y)
        // Both layers start 8 dp inside the safe area. The wheel ends 64 dp above the keys.
        val wheelBounds = wheel?.let {
            val height = with(density) { wheelHeight(compact).toPx() }
            val width = with(density) { wheelWidth.toPx() }
            val travelY = constraints.maxHeight - with(density) { 64.dp.toPx() } - height
            if (travelY < 0) null else Rect(Offset(it.x * range.x, it.y * travelY), Size(width, height))
        }
        fun blocked(point: Offset) = wheelBounds?.overlaps(Rect(point, Size(side, side))) == true
        fun freePosition(point: Offset, other: Offset, leftKey: Boolean): Offset {
            if (!blocked(point) && (point - other).getDistance() >= side) return point
            val home = Offset(if (leftKey) 0f else range.x, range.y)
            return if ((home - other).getDistance() >= side) home else Offset(range.x - home.x, range.y)
        }
        val leftPoint = freePosition(location(left), location(right), true)
        val rightPoint = freePosition(location(right), leftPoint, false)
        for (isLeft in listOf(true, false)) {
            val position by rememberUpdatedState(if (isLeft) leftPoint else rightPoint)
            val other by rememberUpdatedState(if (isLeft) rightPoint else leftPoint)
            val obstacle by rememberUpdatedState(wheelBounds)
            val label = if (isLeft) stringResource(R.string.mouse_btn_left_desc)
                else stringResource(R.string.mouse_btn_right_desc)
            var pressed by remember { mutableStateOf(false) }
            var moving by remember { mutableStateOf(false) }
            Box(
                Modifier.offset { IntOffset(position.x.roundToInt(), position.y.roundToInt()) }
                    .size(52.dp)
                    .clip(CircleShape)
                    .background(if (pressed) Color(0xFF087A65) else Color(0xEA17202D))
                    .border(if (moving) 2.dp else 1.dp,
                        if (moving) Color(0xFF66F4D2) else Color.White.copy(alpha = 0.24f), CircleShape)
                    .semantics {
                        contentDescription = label
                        onClick { tap(isLeft); true }
                    }
                    .pointerInput(isLeft, range) {
                        awaitEachGesture {
                            val down = awaitFirstDown()
                            down.consume()
                            pressed = true
                            try {
                                // Defer the remote click until a short tap is confirmed.
                                val shortTap = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
                                    var valid = false
                                    while (true) {
                                        val event = awaitPointerEvent()
                                        val change = event.changes.singleOrNull() ?: break
                                        if (change.id != down.id || change.isConsumed ||
                                            (change.position - down.position).getDistance() > viewConfiguration.touchSlop) break
                                        change.consume()
                                        if (!change.pressed) { valid = true; break }
                                    }
                                    valid
                                }
                                if (shortTap != null) {
                                    if (shortTap) {
                                        view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                                        tap(isLeft)
                                    }
                                    return@awaitEachGesture
                                }
                                moving = true
                                view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                                var target = position
                                while (true) {
                                    val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                                    change.consume()
                                    if (!change.pressed) break
                                    target += change.position - change.previousPosition
                                    val x = target.x.coerceIn(0f, range.x)
                                    val y = target.y.coerceIn(0f, range.y)
                                    val next = Offset(x, y)
                                    if ((next - other).getDistance() < side ||
                                        obstacle?.overlaps(Rect(next, Size(side, side))) == true) continue
                                    move(isLeft, Offset(x / range.x.coerceAtLeast(1f), y / range.y.coerceAtLeast(1f)))
                                }
                            } finally {
                                pressed = false
                                moving = false
                            }
                        }
                    },
                contentAlignment = Alignment.Center,
            ) {
                Canvas(Modifier.size(24.dp, 34.dp)) {
                    val radius = CornerRadius(size.width / 2)
                    drawRoundRect(Brush.horizontalGradient(listOf(Color(0xFF8798AC),
                        Color(0xFFF8FAFF), Color(0xFFB5C3D2))), cornerRadius = radius)
                    val shell = Path().apply { addRoundRect(RoundRect(Rect(Offset.Zero, size), radius)) }
                    clipPath(shell) {
                        val w = size.width
                        val h = size.height * .46f
                        drawRect(Color(0xFF0A3440), size = Size(w, h))
                        drawRect(Brush.verticalGradient(listOf(Color(0xFF91FFE1), Color(0xFF13B996)), endY = h),
                            Offset(if (isLeft) 0f else w / 2, 0f), Size(w / 2, h))
                        drawLine(Color(0xFF17202D), Offset(w / 2, 0f), Offset(w / 2, h), 1.5.dp.toPx())
                        drawLine(Color(0xFF17202D), Offset(0f, h), Offset(w, h), 1.dp.toPx())
                        drawRoundRect(Color(0xFF17202D), Offset(w * .38f, h * .27f),
                            Size(w * .24f, h * .58f), CornerRadius(w * .12f))
                        drawRoundRect(Color.White, Offset(w * .45f, h * .36f),
                            Size(w * .1f, h * .36f), CornerRadius(w * .05f))
                    }
                }
            }
        }
    }
}

internal fun shouldOpenControls(dx: Float, dy: Float, threshold: Float) =
    dx < -threshold && -dx > abs(dy) * 1.3f

@Composable
private fun Modifier.openControlsOnSwipe(onOpen: () -> Unit): Modifier {
    val view = LocalView.current
    val open by rememberUpdatedState(onOpen)
    return pointerInput(view) {
        val threshold = 24.dp.toPx()
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            while (true) {
                val event = awaitPointerEvent(PointerEventPass.Initial)
                val change = event.changes.singleOrNull() ?: break
                if (!change.pressed || change.id != down.id) break
                val delta = change.position - down.position
                if (abs(delta.y) > viewConfiguration.touchSlop && abs(delta.y) > abs(delta.x)) break
                if (shouldOpenControls(delta.x, delta.y, threshold)) {
                    change.consume()
                    view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    open()
                    break
                }
            }
        }
    }
}

@Composable
internal fun RightQuickRail(
    viewOnly: Boolean,
    compactOnly: Boolean,
    keyboardOpen: Boolean,
    activeTab: KeyboardTab,
    supportsDesktopShortcuts: Boolean,
    onMenu: () -> Unit,
    onKeyboard: () -> Unit,
    onShowDesktop: () -> Unit,
    onShowWindows: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val shape = RoundedCornerShape(topStart = 18.dp, bottomStart = 18.dp)
    Surface(
        modifier = modifier.systemGestureExclusion().openControlsOnSwipe(onMenu),
        shape = shape,
        color = Color(0xEB161B23),
        border = androidx.compose.foundation.BorderStroke(1.dp, Color.White.copy(alpha = 0.22f)),
    ) {
        Column(
            Modifier.width(if (compactOnly) 48.dp else 66.dp).verticalScroll(rememberScrollState()).padding(vertical = 5.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            RailButton(
                icon = if (compactOnly) Icons.AutoMirrored.Outlined.KeyboardArrowLeft else Icons.Outlined.Menu,
                desc = stringResource(R.string.remote_controls_operations),
                active = false,
                iconOnly = compactOnly,
                onClick = onMenu,
            )
            if (!compactOnly) {
                if (!viewOnly) {
                    RailButton(
                        icon = Icons.Outlined.Keyboard,
                        desc = stringResource(R.string.menu_keyboard),
                        active = keyboardOpen && activeTab != KeyboardTab.SHORTCUTS,
                        onClick = onKeyboard,
                    )
                }
                if (!viewOnly && supportsDesktopShortcuts) {
                    RailButton(Icons.Outlined.Computer, stringResource(R.string.remote_controls_show_desktop), false, onShowDesktop)
                    RailButton(Icons.Outlined.GridView, stringResource(R.string.remote_controls_all_windows), false, onShowWindows)
                }
            }
        }
    }
}

@Composable
private fun RailButton(
    icon: ImageVector,
    desc: String,
    active: Boolean,
    onClick: () -> Unit,
    iconOnly: Boolean = false,
) {
    val view = LocalView.current
    Column(
        Modifier
            .width(if (iconOnly) 48.dp else 60.dp)
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(if (active) Brand.accent.copy(alpha = 0.8f) else Color.Transparent)
            .clickable(onClickLabel = desc) {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                onClick()
            }
            .padding(horizontal = 4.dp, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Icon(icon, if (iconOnly) desc else null, tint = Color.White, modifier = Modifier.size(23.dp))
        if (!iconOnly) Text(desc, color = Color.White.copy(alpha = 0.92f), fontSize = 11.sp, lineHeight = 14.sp, textAlign = TextAlign.Center)
    }
}

@Composable
internal fun RightEdgeSwipeZone(
    onOpenMenu: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Box(
        modifier.width(22.dp).height(150.dp).systemGestureExclusion().openControlsOnSwipe(onOpenMenu),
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
    var functions by remember { mutableStateOf(false) }
    var symLayer by remember { mutableStateOf(false) }
    val shifted = kb.state(KeyboardController.Mod.SHIFT) != KeyboardController.Sticky.OFF
    val metaLabel = when (os) {
        OsKind.MAC -> "⌘"
        OsKind.ANDROID -> "◯"
        else -> "Win"
    }
    val altLabel = if (os == OsKind.MAC) "⌥" else "Alt"
    val keyGap = 3.dp
    val topRowHeight = if (compact) 30.dp else 36.dp

    Column(
        modifier
            .fillMaxWidth()
            .background(Color(0xFF111822))
            .padding(horizontal = 4.dp, vertical = if (compact) 3.dp else 5.dp),
        verticalArrangement = Arrangement.spacedBy(keyGap),
    ) {
        Row(
            Modifier.fillMaxWidth().height(topRowHeight),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            PcMiniKey("Fn", compact, Modifier.width(44.dp), functions) { functions = !functions }
            BoxWithConstraints(Modifier.weight(1f)) {
                val keys = if (functions) PC_FUNCTION_KEYS else PC_TOP_STRIP
                val visible = ((maxWidth.value + 4) / 48).toInt().coerceIn(1, keys.size)
                val fits = visible == keys.size
                val keyWidth = (maxWidth - 4.dp * (visible - 1)) / visible
                val scroll = rememberScrollState()
                LaunchedEffect(functions) { scroll.scrollTo(0) }
                Row(
                    if (fits) Modifier.fillMaxWidth() else Modifier.horizontalScroll(scroll),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    for ((label, code) in keys) {
                        PcMiniKey(label, compact, if (fits) Modifier.weight(1f) else Modifier.width(keyWidth)) {
                            kb.press(code)
                        }
                    }
                }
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

private val PC_FUNCTION_KEYS = (1..12).map { "F$it" to "F$it" }
private val PC_TOP_STRIP = listOf(
    "Esc" to "Escape",
    "Tab" to "Tab",
    "Del" to "Delete",
    "Home" to "Home",
    "End" to "End",
    "PgUp" to "PageUp",
    "PgDn" to "PageDown",
    "Ins" to "Insert",
    "PrtSc" to "PrintScreen",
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

// Keep physical directions fixed even when the interface uses right-to-left text.
@Composable
internal fun KeyFace(label: String, compact: Boolean, active: Boolean = false, text: @Composable () -> Unit) {
    val side = if (compact) 19.dp else 21.dp
    if (label == "⇧") {
        Canvas(Modifier.size(side).semantics { contentDescription = "Shift" }) {
            val scale = size.minDimension / 24f
            withTransform({ scale(scale, scale, Offset.Zero) }) {
                val shift = Path().apply {
                    moveTo(12f, 2.5f)
                    lineTo(22f, 13f)
                    lineTo(16.5f, 13f)
                    lineTo(16.5f, 21f)
                    lineTo(7.5f, 21f)
                    lineTo(7.5f, 13f)
                    lineTo(2f, 13f)
                    close()
                }
                if (active) drawPath(shift, Color.White)
                drawPath(shift, Color.White, style = Stroke(1.8f, join = StrokeJoin.Round))
            }
        }
        return
    }
    val icon = when (label) {
        "↵" -> Icons.AutoMirrored.Rounded.KeyboardReturn
        "⌫" -> Icons.AutoMirrored.Outlined.Backspace
        "Tab" -> Icons.AutoMirrored.Rounded.KeyboardTab
        "Caps" -> Icons.Rounded.KeyboardCapslock
        "⌘" -> Icons.Rounded.KeyboardCommandKey
        "⌥" -> Icons.Rounded.KeyboardOptionKey
        "◯" -> Icons.Rounded.RadioButtonUnchecked
        "←", "↑", "↓", "→" -> Icons.Rounded.ArrowUpward
        else -> return text()
    }
    val angle = when (label) {
        "←" -> -90f
        "→" -> 90f
        "↓" -> 180f
        else -> 0f
    }
    val description = when (label) {
        "↵" -> "Enter"
        "⌫" -> "Backspace"
        "⌘" -> "Command"
        "⌥" -> "Option"
        "◯" -> "Meta"
        else -> label
    }
    Icon(icon, description, Modifier.size(if (label == "↵") side + 3.dp else side).rotate(angle), tint = Color.White)
}

// Fit long key names without shrinking the whole row or changing its hit targets.
private fun Modifier.fitKeyLabel() = layout { measurable, constraints ->
    val label = measurable.measure(constraints.copy(maxWidth = Constraints.Infinity))
    val width = minOf(label.width, constraints.maxWidth)
    layout(width, label.height) {
        if (label.width > width) {
            label.placeWithLayer((width - label.width) / 2, 0) {
                scaleX = width.toFloat() / label.width
                scaleY = scaleX
            }
        } else {
            label.place(0, 0)
        }
    }
}

@Composable
private fun PcMiniKey(label: String, compact: Boolean, modifier: Modifier, active: Boolean = false, onClick: () -> Unit) {
    val view = LocalView.current
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    Box(
        modifier.fillMaxHeight()
            .clip(RoundedCornerShape(6.dp))
            .background(if (pressed || active) Color(0xFF087A65) else Color(0xFF243141))
            .clickable(interactionSource = interaction, indication = null) {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                onClick()
            }
            .padding(horizontal = 1.dp),
        contentAlignment = Alignment.Center,
    ) {
        KeyFace(label, compact) {
            Text(label, modifier = Modifier.fitKeyLabel(), color = Color.White, fontSize = if (compact) 12.sp else 13.sp, maxLines = 1)
        }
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
    val base = when {
        label == "↵" -> Color(0xFF087A65)
        special -> Color(0xFF263344)
        else -> Color(0xFF39485B)
    }
    Box(
        modifier
            .clip(RoundedCornerShape(7.dp))
            .background(if (pressed) Color(0xFF607896) else base)
            .clickable(interactionSource = interaction, indication = null) {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                onClick()
            },
        contentAlignment = Alignment.Center,
    ) {
        KeyFace(label, compact) {
            Text(
                label,
                modifier = Modifier.fitKeyLabel(),
                letterSpacing = 0.sp,
                color = Color.White,
                fontSize = if (label.length > 1) 12.sp else if (compact) 15.sp else 17.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                softWrap = false,
            )
        }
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
        KeyboardController.Sticky.LOCK -> Color(0xFF087A65)
        KeyboardController.Sticky.ONCE -> Color(0xFF236657)
        KeyboardController.Sticky.OFF -> Color(0xFF263344)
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
        KeyFace(label, compact, active = st != KeyboardController.Sticky.OFF) {
            Text(
                label,
                modifier = Modifier.fitKeyLabel(),
                letterSpacing = 0.sp,
                color = Color.White,
                fontSize = if (compact) 12.sp else 13.sp,
                fontWeight = if (st != KeyboardController.Sticky.OFF) FontWeight.Bold else FontWeight.Medium,
                maxLines = 1,
            )
        }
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
    Column(modifier.fillMaxWidth().background(Color(0xFF111822))) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(barHeight)
                .padding(horizontal = 5.dp),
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
                modifier = Modifier.size(if (compact) 36.dp else 40.dp),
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
            .height(if (compact) 30.dp else 36.dp)
            .clip(RoundedCornerShape(9.dp))
            .background(if (selected) Color(0xFF163F3C) else Color.Transparent)
            .border(
                width = 1.dp,
                color = if (selected) Color(0xFF347F72) else Color.Transparent,
                shape = RoundedCornerShape(9.dp),
            )
            .clickable {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                onClick()
            }
            .padding(horizontal = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center,
    ) {
        Icon(
            icon,
            null,
            tint = if (selected) Color(0xFF68E7C7) else Color.White.copy(alpha = 0.7f),
            modifier = Modifier.size(if (compact) 14.dp else 15.dp),
        )
        Spacer(Modifier.width(3.dp))
        Text(
            label,
            color = if (selected) Color.White else Color.White.copy(alpha = 0.72f),
            fontSize = 12.sp,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

// Four 61 dp actions, three 6 dp gaps and two 13 dp margins.
internal fun controlsDrawerWidth(available: Dp, endInset: Dp, fontScale: Float): Dp {
    val content = 288.dp * fontScale.coerceIn(1f, 1.15f)
    val limit = (available - 48.dp).coerceAtLeast(0.dp)
    return minOf(content + endInset, limit)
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
        val insets = WindowInsets.safeDrawing.only(WindowInsetsSides.Vertical + WindowInsetsSides.End)
        val endInset = insets.asPaddingValues().calculateEndPadding(LocalLayoutDirection.current)
        val drawerWidth = controlsDrawerWidth(maxWidth, endInset, density.fontScale)
        val edgePx = with(density) { 24.dp.toPx() }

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
            MaterialTheme(colorScheme = ControlsColors) {
                Surface(
                    modifier = Modifier
                        .width(drawerWidth)
                        .fillMaxHeight()
                        .pointerInput(dismissThresholdPx, edgePx) {
                            awaitEachGesture {
                                val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                                val startX = down.position.x
                                val startY = down.position.y
                                // Only the leading edge owns dismissal. Sliders and lists own the rest.
                                if (startX > edgePx) return@awaitEachGesture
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
                                    if (abs(dy) > viewConfiguration.touchSlop && abs(dy) > abs(dx)) break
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
                    contentColor = MaterialTheme.colorScheme.onSurface,
                ) {
                    Column(
                        Modifier
                            .fillMaxSize()
                            .windowInsetsPadding(insets)
                            .imePadding(),
                        content = content,
                    )
                }
            }
        }
    }
}

private val ControlsColors = darkColorScheme(
    primary = Color(0xFF9CC4FF), onPrimary = Color(0xFF082647),
    primaryContainer = Color(0xFF2866D6), onPrimaryContainer = Color.White,
    surface = Color(0xFF191C23), surfaceContainer = Color(0xF7191C23),
    surfaceContainerHigh = Color(0xFF2B303B), surfaceContainerHighest = Color(0xFF393F4C),
    onSurface = Color(0xFFF5F7FC), onSurfaceVariant = Color(0xFFBAC4D6),
    outlineVariant = Color(0xFF414857),
)
