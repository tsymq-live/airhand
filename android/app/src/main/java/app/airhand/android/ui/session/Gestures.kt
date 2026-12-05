package app.airhand.android.ui.session

import app.airhand.android.controller.Input
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

class Gestures(
    private val out: Out,
    private val timers: Timers,
    private val slop: Float,
    private val density: Float = 1f,
) {

    interface Out {
        fun toRemote(x: Float, y: Float): Pair<Float, Float>?

        fun contentSize(): Pair<Float, Float>
        fun move(nx: Float, ny: Float)

        fun delta(nx: Float, ny: Float)
        fun button(button: String, down: Boolean)
        fun wheel(dx: Int, dy: Int)
        fun zoom(factor: Float, fx: Float, fy: Float)
        fun pan(dx: Float, dy: Float)

        fun follow()
        fun haptic()

        fun ripple(x: Float, y: Float)
        fun toggleKeyboard()

        fun touch(id: Int, phase: String, nx: Float, ny: Float)
    }

    interface Timers {
        fun after(ms: Long, r: () -> Unit): Any
        fun cancel(token: Any?)
    }

    enum class Mode { TRACKPAD, TOUCH, PASSTHROUGH, MULTITOUCH }

    data class P(val id: Int, val x: Float, val y: Float)

    var mode = Mode.TRACKPAD

    var relative = false

    var lookGain: Float? = null

    var touchScrollPercent = 100

    var touchScrollFling = false
        set(v) {
            field = v
            if (!v) stopFling()
        }

    val pressing: Boolean
        get() = dragging

    var cursorX = 0.5f
        private set
    var cursorY = 0.5f
        private set

    fun setCursor(x: Float, y: Float) {
        cursorX = x.coerceIn(0f, 1f)
        cursorY = y.coerceIn(0f, 1f)
    }

    private enum class Kind { NONE, ONE, TWO, MANY, DONE }

    private var kind = Kind.NONE
    private var startX = 0f
    private var startY = 0f
    private var startT = 0L
    private var lastX = 0f
    private var lastY = 0f
    private var lastT = 0L
    private var moved = false
    private var longFired = false
    private var dragging = false

    private var looking = false
    private var doubleTapDrag = false
    private var longTimer: Any? = null

    private var pendingDown = false
    private var downTimer: Any? = null

    private var twoStartT = 0L
    private var twoStartSpan = 0f
    private var twoStartCx = 0f
    private var twoStartCy = 0f
    private var twoLastSpan = 0f
    private var twoLastCx = 0f
    private var twoLastCy = 0f
    private var twoKind = 0
    private var twoMoved = false
    private var maxFingers = 0
    private var wheelAccX = 0f
    private var wheelAccY = 0f
    private var velY = 0f
    private var velX = 0f
    private var flingTimer: Any? = null

    private val touchIds = HashMap<Int, Int>()
    private val touchPos = HashMap<Int, Pair<Float, Float>>()

    private var lastTapT = -10_000L
    private var lastTapX = 0f
    private var lastTapY = 0f

    fun down(p: P, t: Long) {
        stopFling()
        if (mode == Mode.MULTITOUCH) {
            kind = Kind.MANY
            touchIds.clear()
            touchPos.clear()
            touchDown(p)
            out.ripple(p.x, p.y)
            return
        }
        kind = Kind.ONE
        maxFingers = 1
        startX = p.x; startY = p.y; startT = t
        lastX = p.x; lastY = p.y; lastT = t
        moved = false
        longFired = false
        dragging = false
        looking = false
        doubleTapDrag = false
        when (mode) {
            Mode.MULTITOUCH -> {}
            Mode.TRACKPAD -> {
                doubleTapDrag = t - lastTapT < DOUBLE_TAP_MS && hypot(p.x - lastTapX, p.y - lastTapY) < slop * 4
                if (!doubleTapDrag) longTimer = timers.after(LONG_PRESS_MS) { onLongPress() }
            }
            Mode.TOUCH -> {
                if (!relative) {
                    val r = out.toRemote(p.x, p.y) ?: return
                    setCursor(r.first, r.second)
                    out.move(cursorX, cursorY)
                }
                longTimer = timers.after(LONG_PRESS_MS) { onLongPress() }
            }
            Mode.PASSTHROUGH -> {
                val r = out.toRemote(p.x, p.y) ?: return
                setCursor(r.first, r.second)
                pendingDown = true
                downTimer = timers.after(PASSTHROUGH_DELAY_MS) { commitDown() }
            }
        }
    }

    private fun commitDown() {
        if (!pendingDown || kind != Kind.ONE) return
        pendingDown = false
        val r = out.toRemote(startX, startY) ?: return
        out.move(r.first, r.second)
        out.button(LEFT, true)
        dragging = true
        if (lastX != startX || lastY != startY) {
            out.toRemote(lastX, lastY)?.let { out.move(it.first, it.second) }
        }
    }

    private val turning: Boolean get() = relative && lookGain != null

    private fun onLongPress() {
        longTimer = null
        if (kind != Kind.ONE || moved || turning) return
        longFired = true
        out.haptic()
        when (mode) {
            Mode.MULTITOUCH -> {}
            Mode.TRACKPAD -> click(RIGHT)
            Mode.TOUCH -> {
                out.ripple(startX, startY)
                click(RIGHT)
            }
            Mode.PASSTHROUGH -> {}
        }
    }

    private fun click(button: String) {
        if (!relative) out.move(cursorX, cursorY)
        out.button(button, true)
        out.button(button, false)
    }

    fun pointerDown(p: P, ps: List<P>, t: Long) {
        if (mode == Mode.MULTITOUCH) {
            touchDown(p)
            return
        }
        timers.cancel(longTimer)
        longTimer = null
        maxFingers = max(maxFingers, ps.size)
        if (ps.size >= 3) {
            endDrag()
            kind = Kind.MANY
            return
        }
        if (kind == Kind.ONE) {
            if (pendingDown) {
                pendingDown = false
                timers.cancel(downTimer)
            }
            endDrag()
            kind = Kind.TWO
            twoStartT = t
            val (cx, cy, span) = centroid(ps)
            twoStartCx = cx; twoStartCy = cy; twoStartSpan = span
            twoLastCx = cx; twoLastCy = cy; twoLastSpan = span
            twoKind = if (mode == Mode.PASSTHROUGH) 2 else 0
            twoMoved = moved
            wheelAccX = 0f; wheelAccY = 0f
            velX = 0f; velY = 0f
        }
    }

    fun move(ps: List<P>, t: Long) {
        if (mode == Mode.MULTITOUCH) {
            for (p in ps) {
                val id = touchIds[p.id] ?: continue
                if (touchPos[p.id] == (p.x to p.y)) continue
                touchPos[p.id] = p.x to p.y
                out.toRemote(p.x, p.y)?.let { out.touch(id, MOVE, it.first, it.second) }
            }
            return
        }
        when (kind) {
            Kind.ONE -> ps.firstOrNull()?.let { moveOne(it, t) }
            Kind.TWO -> if (ps.size >= 2) moveTwo(ps, t)
            else -> {}
        }
    }

    private fun moveOne(p: P, t: Long) {
        val dx = p.x - lastX
        val dy = p.y - lastY
        val dt = max(1L, t - lastT)
        if (!moved && hypot(p.x - startX, p.y - startY) > slop) {
            moved = true
            timers.cancel(longTimer)
            longTimer = null
            when (mode) {
                Mode.MULTITOUCH -> {}
                Mode.TRACKPAD -> if (doubleTapDrag) {
                    out.haptic()
                    if (!relative) out.move(cursorX, cursorY)
                    out.button(LEFT, true)
                    dragging = true
                }
                Mode.TOUCH -> if (!longFired) {
                    if (relative && lookGain != null) {
                        looking = true
                    } else {
                        if (!relative) out.toRemote(startX, startY)?.let { out.move(it.first, it.second) }
                        out.button(LEFT, true)
                        dragging = true
                    }
                }
                Mode.PASSTHROUGH -> if (pendingDown) {
                    timers.cancel(downTimer)
                    commitDown()
                }
            }
        }
        lastX = p.x; lastY = p.y; lastT = t
        if (!moved && mode != Mode.PASSTHROUGH) return
        when (mode) {
            Mode.MULTITOUCH -> {}
            Mode.TRACKPAD -> {
                val (w, h) = out.contentSize()
                if (w <= 0 || h <= 0) return
                val speed = hypot(dx, dy) / dt
                val gain = accel(speed)
                if (relative) {
                    val g = lookGain ?: gain
                    out.delta(dx / w * g, dy / h * g)
                    return
                }
                setCursor(cursorX + dx / w * gain, cursorY + dy / h * gain)
                out.move(cursorX, cursorY)
                out.follow()
            }
            Mode.TOUCH -> if (dragging || looking) {
                if (relative) {
                    val (w, h) = out.contentSize()
                    val g = lookGain ?: 1f
                    if (w > 0 && h > 0) out.delta(dx / w * g, dy / h * g)
                } else if (dragging) {
                    out.toRemote(p.x, p.y)?.let {
                        setCursor(it.first, it.second)
                        out.move(cursorX, cursorY)
                    }
                }
            }
            Mode.PASSTHROUGH -> {
                val r = out.toRemote(p.x, p.y) ?: return
                setCursor(r.first, r.second)
                if (dragging) out.move(cursorX, cursorY)
            }
        }
    }

    private fun moveTwo(ps: List<P>, t: Long) {
        val (cx, cy, span) = centroid(ps)
        if (twoKind == 0) {
            if (abs(span - twoStartSpan) > slop * 2.5f) {
                twoKind = 2
                twoMoved = true
            } else if (hypot(cx - twoStartCx, cy - twoStartCy) > slop) {
                twoKind = 1
                twoMoved = true
            }
        }
        val dx = cx - twoLastCx
        val dy = cy - twoLastCy
        val dt = max(1L, t - lastT)
        when (twoKind) {
            1 -> {
                val scale = wheelScale()
                wheelAccY += dy * scale
                wheelAccX -= dx * scale
                flushWheel()
                velX = 0.6f * velX + 0.4f * (dx / dt)
                velY = 0.6f * velY + 0.4f * (dy / dt)
            }
            2 -> {
                if (twoLastSpan > 0f && span > 0f) out.zoom(span / twoLastSpan, cx, cy)
                out.pan(dx, dy)
            }
        }
        twoLastCx = cx; twoLastCy = cy; twoLastSpan = span
        lastT = t
    }

    private fun flushWheel() {
        val ix = wheelAccX.toInt()
        val iy = wheelAccY.toInt()
        if (ix != 0 || iy != 0) {
            out.wheel(ix, iy)
            wheelAccX -= ix
            wheelAccY -= iy
        }
    }

    fun pointerUp(p: P, remaining: Int, t: Long) {
        if (mode == Mode.MULTITOUCH) {
            touchUp(p, UP)
            return
        }
        if (kind == Kind.TWO && remaining == 1) {
            val tap = !twoMoved && maxFingers == 2 && t - twoStartT < TWO_TAP_MS
            if (tap) {
                out.haptic()
                if (mode == Mode.TOUCH) {
                    out.toRemote(twoStartCx, twoStartCy)?.let { setCursor(it.first, it.second) }
                }
                if (mode != Mode.PASSTHROUGH) click(RIGHT)
            } else if (twoKind == 1) {
                startFling()
            }
            kind = Kind.DONE
        } else if (kind == Kind.MANY && remaining == 2) {
            if (maxFingers == 3 && t - startT < THREE_TAP_MS) out.toggleKeyboard()
            kind = Kind.DONE
        }
    }

    fun up(p: P, t: Long) {
        if (mode == Mode.MULTITOUCH) {
            touchUp(p, UP)
            for (id in touchIds.keys.toList()) touchUp(P(id, touchPos[id]?.first ?: p.x, touchPos[id]?.second ?: p.y), CANCEL)
            kind = Kind.NONE
            return
        }
        timers.cancel(longTimer)
        longTimer = null
        if (kind == Kind.ONE) {
            if (p.x != lastX || p.y != lastY) moveOne(p, t)
            when (mode) {
                Mode.MULTITOUCH -> {}
                Mode.TRACKPAD -> {
                    if (dragging) {
                        out.button(LEFT, false)
                    } else if (!moved && !longFired && t - startT < TAP_MS) {
                        click(LEFT)
                        lastTapT = t
                        lastTapX = p.x
                        lastTapY = p.y
                    }
                }
                Mode.TOUCH -> {
                    if (dragging) {
                        out.button(LEFT, false)
                    } else if (!longFired && !looking && !(turning && t - startT >= TAP_MS)) {
                        out.ripple(startX, startY)
                        click(LEFT)
                    }
                }
                Mode.PASSTHROUGH -> {
                    if (pendingDown) {
                        pendingDown = false
                        timers.cancel(downTimer)
                        out.ripple(startX, startY)
                        out.toRemote(startX, startY)?.let { out.move(it.first, it.second) }
                        out.button(LEFT, true)
                        out.toRemote(p.x, p.y)?.let { out.move(it.first, it.second) }
                        out.button(LEFT, false)
                    } else if (dragging) {
                        out.toRemote(p.x, p.y)?.let { out.move(it.first, it.second) }
                        out.button(LEFT, false)
                    }
                }
            }
        }
        dragging = false
        looking = false
        kind = Kind.NONE
    }

    fun cancel() {
        stopFling()
        looking = false
        for (id in touchIds.keys.toList()) touchUp(P(id, touchPos[id]?.first ?: 0f, touchPos[id]?.second ?: 0f), CANCEL)
        timers.cancel(longTimer)
        timers.cancel(downTimer)
        pendingDown = false
        endDrag()
        kind = Kind.NONE
    }

    private fun touchDown(p: P) {
        if (p.id in touchIds) return
        val slot = (0 until MAX_TOUCH).firstOrNull { it !in touchIds.values } ?: return
        val r = out.toRemote(p.x, p.y) ?: return
        touchIds[p.id] = slot
        touchPos[p.id] = p.x to p.y
        out.touch(slot, DOWN, r.first, r.second)
    }

    private fun touchUp(p: P, phase: String) {
        val slot = touchIds.remove(p.id) ?: return
        touchPos.remove(p.id)
        val r = out.toRemote(p.x, p.y) ?: (0f to 0f)
        out.touch(slot, phase, r.first, r.second)
    }

    private fun endDrag() {
        if (dragging) {
            out.button(LEFT, false)
            dragging = false
        }
    }

    private fun wheelScale(): Float =
        min(WHEEL_PER_DP / density.coerceAtLeast(1f) * (touchScrollPercent / 100f), WHEEL_PER_PX_MAX)

    private fun startFling() {
        if (!touchScrollFling) return
        val d = density.coerceAtLeast(1f)
        if (hypot(velX, velY) / d < FLING_MIN_DP) return
        val tick = object : () -> Unit {
            override fun invoke() {
                velX *= FLING_DECAY
                velY *= FLING_DECAY
                if (!touchScrollFling || hypot(velX, velY) / d < FLING_STOP_DP) {
                    flingTimer = null
                    return
                }
                val scale = wheelScale()
                wheelAccY += velY * FRAME_MS * scale
                wheelAccX -= velX * FRAME_MS * scale
                flushWheel()
                flingTimer = timers.after(FRAME_MS.toLong(), this)
            }
        }
        flingTimer = timers.after(FRAME_MS.toLong(), tick)
    }

    private fun stopFling() {
        timers.cancel(flingTimer)
        flingTimer = null
    }

    private fun centroid(ps: List<P>): Triple<Float, Float, Float> {
        val a = ps[0]
        val b = ps[1]
        return Triple((a.x + b.x) / 2, (a.y + b.y) / 2, hypot(a.x - b.x, a.y - b.y))
    }

    companion object {
        const val LEFT = Input.LEFT
        const val RIGHT = Input.RIGHT
        const val DOWN = Input.DOWN
        const val MOVE = Input.MOVE
        const val UP = Input.UP
        const val CANCEL = Input.CANCEL

        const val MAX_TOUCH = 10
        const val LONG_PRESS_MS = 450L
        const val TAP_MS = 350L
        const val DOUBLE_TAP_MS = 300L
        const val TWO_TAP_MS = 300L
        const val THREE_TAP_MS = 400L
        const val PASSTHROUGH_DELAY_MS = 60L

        const val WHEEL_PER_DP = 1.5f

        const val WHEEL_PER_PX_MAX = 3f

        fun maxScrollPercent(density: Float, step: Int): Int {
            val exact = WHEEL_PER_PX_MAX * density.coerceAtLeast(1f) / WHEEL_PER_DP * 100f
            return ceil(exact / step - 1e-3f).toInt() * step
        }
        private const val FRAME_MS = 16f
        private const val FLING_MIN_DP = 0.45f
        private const val FLING_STOP_DP = 0.04f
        private const val FLING_DECAY = 0.90f

        fun accel(pxPerMs: Float): Float = min(2.4f, max(0.7f, 0.7f + (pxPerMs - 0.2f) * 0.9f))
    }
}
