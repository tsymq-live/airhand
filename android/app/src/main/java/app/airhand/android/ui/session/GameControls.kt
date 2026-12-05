package app.airhand.android.ui.session

import androidx.annotation.StringRes
import app.airhand.android.R
import app.airhand.android.controller.PadState
import app.airhand.android.controller.XInput
import app.airhand.android.data.GameBind
import app.airhand.android.data.GameControl
import app.airhand.android.data.GameKey
import app.airhand.android.data.GameLayout
import app.airhand.android.data.GameStick
import app.airhand.android.data.KeyMode
import app.airhand.android.data.PadStick
import kotlin.math.hypot

class GameGeometry(val density: Float) {
    var left = 0f
        private set
    var top = 0f
        private set
    var width = 0f
        private set
    var height = 0f
        private set

    fun set(left: Float, top: Float, right: Float, bottom: Float) {
        this.left = left
        this.top = top
        width = (right - left).coerceAtLeast(0f)
        height = (bottom - top).coerceAtLeast(0f)
    }

    val ready: Boolean get() = width > 0f && height > 0f

    fun cx(c: GameControl) = left + c.x * width
    fun cy(c: GameControl) = top + c.y * height
    fun radius(c: GameControl) = radius(c.size)
    fun radius(size: Float) = size * density / 2f

    fun place(size: Float, px: Float, py: Float): Pair<Float, Float> {
        val r = radius(size)
        val x = if (width > 2 * r) (px - left).coerceIn(r, width - r) / width else 0.5f
        val y = if (height > 2 * r) (py - top).coerceIn(r, height - r) / height else 0.5f
        return x to y
    }

    fun inside(c: GameControl): GameControl {
        if (!ready) return c
        val (x, y) = place(c.size, cx(c), cy(c))
        return c.at(x, y)
    }

    fun hit(controls: List<GameControl>, x: Float, y: Float, slack: (GameControl) -> Float): GameControl? {
        var best: GameControl? = null
        var bestK = Float.MAX_VALUE
        for (c in controls) {
            val reach = radius(c) + slack(c)
            val k = hypot(x - cx(c), y - cy(c)) / reach
            if (k <= 1f && k < bestK) {
                best = c
                bestK = k
            }
        }
        return best
    }
}

class GameControls(
    private val out: Out,
    private val timers: Gestures.Timers,
    val geo: GameGeometry,
    private val slop: Float,
) {
    interface Out {
        fun key(code: String, down: Boolean)
        fun button(button: String, down: Boolean)
        fun wheel(dy: Int)

        fun look(dx: Float, dy: Float)

        fun pad(state: PadState)
        fun haptic()

        fun changed()
    }

    var layout: GameLayout? = null
        set(v) {
            if (field == v) return
            releaseAll()
            field = v
            out.changed()
        }

    private class KeyTouch(val key: GameKey, val x0: Float, val y0: Float) {
        var looking = false
        var lx = 0f
        var ly = 0f
        var repeat: Any? = null
    }

    private class StickTouch(val stick: GameStick, val cx: Float, val cy: Float) {
        var x = cx
        var y = cy
        val dirs = BooleanArray(4)
        var sprint = false
        var ax = 0f
        var ay = 0f
    }

    private val touches = HashMap<Int, Any>()

    private val latched = HashMap<Int, List<String>>()

    private val held = HashMap<String, Int>()

    private var padSent = PadState()

    fun owns(pointer: Int) = pointer in touches

    val holdsMouse: Boolean get() = held.keys.any { GameBind.mouseButton(it) != null }

    fun isDown(id: Int): Boolean =
        id in latched || touches.values.any { it is KeyTouch && it.key.id == id && it.key.mode == KeyMode.HOLD }

    class StickState(val cx: Float, val cy: Float, val kx: Float, val ky: Float, val dirs: BooleanArray, val sprint: Boolean)

    fun stickState(id: Int): StickState? {
        val t = touches.values.firstOrNull { it is StickTouch && it.stick.id == id } as? StickTouch ?: return null
        val r = geo.radius(t.stick)
        val dx = t.x - t.cx
        val dy = t.y - t.cy
        val d = hypot(dx, dy)
        val k = if (d > r) r / d else 1f
        return StickState(t.cx, t.cy, t.cx + dx * k, t.cy + dy * k, t.dirs.copyOf(), t.sprint)
    }

    fun down(pointer: Int, x: Float, y: Float): Boolean {
        val l = layout ?: return false
        if (!geo.ready || pointer in touches) return false
        val c = geo.hit(l.controls, x, y, ::slack) ?: return false
        if (c is GameStick && touches.values.any { it is StickTouch && it.stick.id == c.id }) return false
        when (c) {
            is GameKey -> {
                val t = KeyTouch(c, x, y)
                touches[pointer] = t
                if (c.mode == KeyMode.TOGGLE) {
                    val was = latched.remove(c.id)
                    if (was != null) {
                        releaseBinds(was)
                    } else {
                        latched[c.id] = c.binds
                        pressBinds(c.binds)
                    }
                } else {
                    pressBinds(c.binds)
                    if (c.binds.any { GameBind.wheel(it) != 0 }) t.repeat = timers.after(WHEEL_DELAY_MS) { repeatWheel(pointer, t) }
                }
            }
            is GameStick -> {
                val t = if (c.floating) StickTouch(c, x, y) else StickTouch(c, geo.cx(c), geo.cy(c))
                touches[pointer] = t
                steer(t, x, y)
            }
        }
        if (l.haptics) out.haptic()
        out.changed()
        return true
    }

    fun move(pointer: Int, x: Float, y: Float) {
        when (val t = touches[pointer]) {
            is StickTouch -> if (t.x != x || t.y != y) {
                steer(t, x, y)
                out.changed()
            }
            is KeyTouch -> if (t.key.look) {
                if (!t.looking) {
                    if (hypot(x - t.x0, y - t.y0) < slop) return
                    t.looking = true
                } else if (x != t.lx || y != t.ly) {
                    out.look(x - t.lx, y - t.ly)
                }
                t.lx = x
                t.ly = y
            }
        }
    }

    fun up(pointer: Int): Boolean {
        val t = touches.remove(pointer) ?: return false
        endTouch(t)
        out.changed()
        return true
    }

    fun lift() {
        if (touches.isEmpty()) return
        touches.values.toList().forEach(::endTouch)
        touches.clear()
        out.changed()
    }

    fun releaseAll() {
        touches.values.toList().forEach(::endTouch)
        touches.clear()
        latched.values.toList().forEach(::releaseBinds)
        latched.clear()
        for (token in held.keys.toList()) {
            held.remove(token)
            emit(token, false)
        }
        pushPad()
        out.changed()
    }

    private fun endTouch(t: Any) {
        when (t) {
            is KeyTouch -> {
                timers.cancel(t.repeat)
                t.repeat = null
                if (t.key.mode == KeyMode.HOLD) releaseBinds(t.key.binds)
            }
            is StickTouch -> {
                if (t.sprint) t.stick.sprint?.let(::release)
                for (i in 3 downTo 0) if (t.dirs[i]) release(t.stick.keys[i])
                t.sprint = false
                t.dirs.fill(false)
                if (t.stick.analog != null && (t.ax != 0f || t.ay != 0f)) {
                    t.ax = 0f
                    t.ay = 0f
                    pushPad()
                }
            }
        }
    }

    private fun repeatWheel(pointer: Int, t: KeyTouch) {
        if (touches[pointer] !== t) return
        t.key.binds.forEach { GameBind.wheel(it).takeIf { w -> w != 0 }?.let(out::wheel) }
        t.repeat = timers.after(WHEEL_REPEAT_MS) { repeatWheel(pointer, t) }
    }

    private fun slack(c: GameControl): Float {
        val r = geo.radius(c)
        return if (c is GameStick) r * 0.3f else maxOf(r * 0.15f, 6 * geo.density)
    }

    private fun steer(t: StickTouch, x: Float, y: Float) {
        t.x = x
        t.y = y
        val r = geo.radius(t.stick)
        val vx = x - t.cx
        val vy = y - t.cy
        val d = hypot(vx, vy)
        val active = t.dirs.any { it }
        val want = BooleanArray(4)
        val analog = t.stick.analog != null
        if (analog) {
            val m = if (d <= r * ANALOG_DEAD || r <= 0f) 0f else ((d / r).coerceAtMost(1f) - ANALOG_DEAD) / (1f - ANALOG_DEAD)
            t.ax = if (m > 0f) vx / d * m else 0f
            t.ay = if (m > 0f) -vy / d * m else 0f
        } else if (d > r * (if (active) DEAD_OUT else DEAD_IN)) {
            val comp = floatArrayOf(-vy / d, -vx / d, vy / d, vx / d)
            for (i in 0..3) want[i] = comp[i] > if (t.dirs[i]) AXIS_OUT else AXIS_IN
        }
        val sprintKey = t.stick.sprint
        val pushed = if (analog) t.ax != 0f || t.ay != 0f else want.any { it }
        val sprint = sprintKey != null && pushed && d > r * (if (t.sprint) SPRINT_OUT else SPRINT_IN)
        if (t.sprint && !sprint) sprintKey?.let(::release)
        for (i in 0..3) if (t.dirs[i] && !want[i]) release(t.stick.keys[i])
        for (i in 0..3) if (!t.dirs[i] && want[i]) press(t.stick.keys[i])
        if (!t.sprint && sprint) {
            press(sprintKey)
            if (layout?.haptics != false) out.haptic()
        }
        want.copyInto(t.dirs)
        t.sprint = sprint
        if (analog) pushPad()
    }

    private fun pushPad() {
        var buttons = 0
        var lt = 0
        var rt = 0
        for (token in held.keys) {
            when (val b = GameBind.padButton(token) ?: continue) {
                "lt" -> lt = 255
                "rt" -> rt = 255
                else -> buttons = buttons or (XInput.NAMES[b] ?: 0)
            }
        }
        var lx = 0f
        var ly = 0f
        var rx = 0f
        var ry = 0f
        for (t in touches.values) {
            if (t !is StickTouch) continue
            when (t.stick.analog) {
                PadStick.LEFT -> {
                    lx += t.ax
                    ly += t.ay
                }
                PadStick.RIGHT -> {
                    rx += t.ax
                    ry += t.ay
                }
                null -> {}
            }
        }
        val s = PadState(buttons, lt, rt, PadState.stick(lx), PadState.stick(ly), PadState.stick(rx), PadState.stick(ry))
        if (s == padSent) return
        padSent = s
        out.pad(s)
    }

    private fun pressBinds(binds: List<String>) {
        for (b in binds) {
            val w = GameBind.wheel(b)
            if (w != 0) out.wheel(w) else press(b)
        }
    }

    private fun releaseBinds(binds: List<String>) {
        for (b in binds.asReversed()) if (GameBind.wheel(b) == 0) release(b)
    }

    private fun press(token: String) {
        val n = held[token] ?: 0
        held[token] = n + 1
        if (n == 0) emit(token, true)
    }

    private fun release(token: String) {
        val n = held[token] ?: return
        if (n <= 1) {
            held.remove(token)
            emit(token, false)
        } else {
            held[token] = n - 1
        }
    }

    private fun emit(token: String, down: Boolean) {
        if (GameBind.padButton(token) != null) {
            pushPad()
            return
        }
        val b = GameBind.mouseButton(token)
        if (b != null) out.button(b, down) else out.key(token, down)
    }

    companion object {
        const val DEAD_IN = 0.25f
        const val DEAD_OUT = 0.18f

        const val AXIS_IN = 0.383f
        const val AXIS_OUT = 0.30f

        const val SPRINT_IN = 1.15f
        const val SPRINT_OUT = 1.0f

        const val ANALOG_DEAD = 0.06f

        const val WHEEL_DELAY_MS = 350L
        const val WHEEL_REPEAT_MS = 110L
    }
}

object GameKeys {
    data class Group(@StringRes val title: Int, val tokens: List<String>)

    val groups: List<Group> = listOf(
        Group(R.string.game_group_mouse, GameBind.MOUSE_BUTTONS.map(GameBind::mouse) + listOf(GameBind.WHEEL_UP, GameBind.WHEEL_DOWN)),
        Group(
            R.string.game_group_common,
            listOf("Space", "ShiftLeft", "ControlLeft", "AltLeft", "MetaLeft", "Tab", "Escape", "Enter", "Backspace", "CapsLock", "Backquote", "ShiftRight", "ControlRight", "AltRight", "MetaRight"),
        ),
        Group(R.string.game_group_letters, "QWERTYUIOPASDFGHJKLZXCVBNM".map { "Key$it" }),
        Group(R.string.game_group_digits, (1..9).map { "Digit$it" } + listOf("Digit0", "Minus", "Equal")),
        Group(R.string.game_group_function, (1..12).map { "F$it" }),
        Group(R.string.game_group_nav, listOf("ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Insert", "Delete", "Home", "End", "PageUp", "PageDown", "PrintScreen")),
        Group(R.string.game_group_symbols, listOf("BracketLeft", "BracketRight", "Backslash", "Semicolon", "Quote", "Comma", "Period", "Slash")),
        Group(
            R.string.game_group_numpad,
            (0..9).map { "Numpad$it" } + listOf("NumpadAdd", "NumpadSubtract", "NumpadMultiply", "NumpadDivide", "NumpadDecimal", "NumpadEnter"),
        ),
        Group(R.string.game_group_pad, GameBind.PAD_BUTTONS.map(GameBind::pad)),
    )

    private val PAD_NAMES = mapOf(
        "a" to "A", "b" to "B", "x" to "X", "y" to "Y", "lb" to "LB", "rb" to "RB", "lt" to "LT", "rt" to "RT",
        "back" to "Back", "start" to "Start", "guide" to "Xbox", "ls" to "LS", "rs" to "RS",
        "up" to "D↑", "down" to "D↓", "left" to "D←", "right" to "D→",
    )

    private val NAMES = mapOf(
        "Space" to "Space", "ShiftLeft" to "Shift", "ShiftRight" to "R-Shift", "ControlLeft" to "Ctrl", "ControlRight" to "R-Ctrl",
        "AltLeft" to "Alt", "AltRight" to "R-Alt", "MetaLeft" to "Win", "MetaRight" to "R-Win", "Tab" to "Tab", "Escape" to "Esc",
        "Enter" to "Enter", "Backspace" to "⌫", "CapsLock" to "Caps", "Backquote" to "`", "Minus" to "-", "Equal" to "=",
        "ArrowUp" to "↑", "ArrowDown" to "↓", "ArrowLeft" to "←", "ArrowRight" to "→", "Insert" to "Ins", "Delete" to "Del",
        "Home" to "Home", "End" to "End", "PageUp" to "PgUp", "PageDown" to "PgDn", "BracketLeft" to "[", "BracketRight" to "]",
        "Backslash" to "\\", "Semicolon" to ";", "Quote" to "'", "Comma" to ",", "Period" to ".", "Slash" to "/",
        "NumpadAdd" to "N+", "NumpadSubtract" to "N-", "NumpadMultiply" to "N*", "NumpadDivide" to "N/", "NumpadDecimal" to "N.",
        "NumpadEnter" to "N-Enter", "PrintScreen" to "PrtSc", "ScrollLock" to "ScrLk", "Pause" to "Pause", "NumLock" to "NumLk",
        "ContextMenu" to "Menu",
    )

    fun label(token: String, text: (Int) -> String): String {
        GameBind.mouseButton(token)?.let {
            return text(
                when (it) {
                    "left" -> R.string.game_mouse_left
                    "right" -> R.string.game_mouse_right
                    "middle" -> R.string.game_mouse_middle
                    "back" -> R.string.game_mouse_back
                    else -> R.string.game_mouse_forward
                },
            )
        }
        when (token) {
            GameBind.WHEEL_UP -> return text(R.string.game_wheel_up)
            GameBind.WHEEL_DOWN -> return text(R.string.game_wheel_down)
        }
        GameBind.padButton(token)?.let { return PAD_NAMES[it] ?: it }
        NAMES[token]?.let { return it }
        return when {
            token.startsWith("Key") && token.length == 4 -> token.substring(3)
            token.startsWith("Digit") && token.length == 6 -> token.substring(5)
            token.startsWith("Numpad") && token.length == 7 -> "N" + token.substring(6)
            else -> token
        }
    }

    fun label(binds: List<String>, text: (Int) -> String): String = binds.joinToString("+") { label(it, text) }

    fun caption(k: GameKey, text: (Int) -> String): String = k.label.ifBlank { label(k.binds, text) }

    fun stickLabels(s: GameStick, text: (Int) -> String): List<String> = when {
        s.analog != null -> emptyList()
        s.keys == GameBind.DPAD -> listOf("▲", "◀", "▼", "▶")
        else -> s.keys.map { label(it, text) }
    }

    fun analogLabel(s: GameStick): String = if (s.analog == PadStick.RIGHT) "R" else "L"

    fun stickName(s: GameStick, text: (Int) -> String): String = when {
        s.analog == PadStick.LEFT -> text(R.string.game_pad_left_stick)
        s.analog == PadStick.RIGHT -> text(R.string.game_pad_right_stick)
        s.keys == GameBind.DPAD -> text(R.string.game_pad_dpad)
        s.keys == GameBind.WASD -> "WASD"
        s.keys == GameBind.ARROWS -> "↑←↓→"
        else -> stickLabels(s, text).joinToString("")
    }

    fun summary(l: GameLayout, text: (Int) -> String): String =
        l.controls.joinToString(" · ") {
            when (it) {
                is GameKey -> caption(it, text)
                is GameStick -> if (it.analog != null || it.keys == GameBind.DPAD) {
                    stickName(it, text)
                } else {
                    text(R.string.game_stick) + " " + stickName(it, text)
                }
            }
        }

}
