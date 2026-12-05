package app.airhand.android.ui.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.airhand.android.data.GameControl
import app.airhand.android.data.GameLayout
import kotlin.math.abs
import kotlin.math.hypot

class LayoutEditor(
    val original: GameLayout,
    private val geo: GameGeometry,
    private val slop: Float,
    private val redraw: () -> Unit,
    private val tick: () -> Unit = {},
) {
    var layout by mutableStateOf(original)
        private set

    var selected by mutableStateOf<Int?>(null)

    var settings by mutableStateOf(false)

    var canUndo by mutableStateOf(false)
        private set

    val dirty: Boolean get() = layout != original

    var dragging: Int? = null
        private set

    var guideX: Float? = null
        private set
    var guideY: Float? = null
        private set

    private val history = ArrayList<GameLayout>()

    private fun push(l: GameLayout) {
        history += l
        if (history.size > MAX_UNDO) history.removeAt(0)
        canUndo = true
    }

    fun snapshot() = push(layout)

    fun change(record: Boolean = true, f: (GameLayout) -> GameLayout) {
        val next = f(layout)
        if (next == layout) return
        if (record) push(layout)
        layout = next
        redraw()
    }

    fun update(id: Int, record: Boolean = true, f: (GameControl) -> GameControl) = change(record) { l ->
        l.control(id)?.let { l.with(geo.inside(f(it))) } ?: l
    }

    fun undo() {
        if (history.isEmpty()) return
        layout = history.removeAt(history.lastIndex)
        canUndo = history.isNotEmpty()
        if (selected?.let(layout::control) == null) selected = null
        redraw()
    }

    fun add(make: (id: Int) -> GameControl) {
        val c = make(layout.nextId())
        val (x, y) = freeSpot(c.size, geo.left + geo.width * 0.5f, geo.top + geo.height * 0.45f)
        val placed = c.at(x, y)
        change { it.plus(placed) }
        selected = placed.id
        settings = false
    }

    fun duplicate(id: Int) {
        val c = layout.control(id) ?: return
        val copy = c.withId(layout.nextId())
        val (x, y) = freeSpot(c.size, geo.cx(c) + geo.radius(c) * 2.4f, geo.cy(c))
        val placed = copy.at(x, y)
        change { it.plus(placed) }
        selected = placed.id
    }

    fun delete(id: Int) {
        change { it.without(id) }
        if (selected == id) selected = null
    }

    fun freeSpot(size: Float, nearX: Float, nearY: Float): Pair<Float, Float> {
        if (!geo.ready) return 0.5f to 0.5f
        val r = geo.radius(size)
        val gap = 6 * geo.density
        val step = maxOf(r * 0.5f, 4 * geo.density)
        var best: Pair<Float, Float>? = null
        var bestD = Float.MAX_VALUE
        var y = geo.top + r
        while (y <= geo.top + geo.height - r) {
            var x = geo.left + r
            while (x <= geo.left + geo.width - r) {
                val d = hypot(x - nearX, y - nearY)
                if (d < bestD && layout.controls.all { hypot(geo.cx(it) - x, geo.cy(it) - y) >= geo.radius(it) + r + gap }) {
                    best = x to y
                    bestD = d
                }
                x += step
            }
            y += step
        }
        val (px, py) = best ?: (nearX to nearY)
        return geo.place(size, px, py)
    }

    private val fingers = LinkedHashMap<Int, Pair<Float, Float>>()

    private class Pinch(val id: Int, val size: Float, val dist: Float, val before: GameLayout)

    private var pinch: Pinch? = null

    private var pointer: Int? = null
    private var startX = 0f
    private var startY = 0f
    private var grabX = 0f
    private var grabY = 0f
    private var moved = false
    private var before: GameLayout? = null

    fun down(id: Int, x: Float, y: Float) {
        fingers[id] = x to y
        if (fingers.size == 2) {
            startPinch()
            return
        }
        if (fingers.size > 2 || pointer != null) return
        pointer = id
        startX = x
        startY = y
        moved = false
        val c = geo.hit(layout.controls, x, y) { 6 * geo.density }
        dragging = c?.id
        if (c != null) {
            selected = c.id
            settings = false
            grabX = x - geo.cx(c)
            grabY = y - geo.cy(c)
            before = layout
        }
        redraw()
    }

    fun move(id: Int, x: Float, y: Float) {
        if (id in fingers) fingers[id] = x to y
        pinch?.let {
            resize(it)
            return
        }
        if (id != pointer) return
        val c = dragging?.let(layout::control) ?: return
        if (!moved && hypot(x - startX, y - startY) < slop) return
        moved = true
        val others = layout.controls.filter { it.id != c.id }
        val snap = SNAP_DP * geo.density
        val sx = nearest(x - grabX, others.map(geo::cx) + (geo.left + geo.width / 2), snap)
        val sy = nearest(y - grabY, others.map(geo::cy) + (geo.top + geo.height / 2), snap)
        val (fx, fy) = geo.place(c.size, sx ?: (x - grabX), sy ?: (y - grabY))
        val placed = c.at(fx, fy)
        val gx = sx?.takeIf { abs(geo.cx(placed) - it) < 0.5f }
        val gy = sy?.takeIf { abs(geo.cy(placed) - it) < 0.5f }
        if ((gx != null && guideX == null) || (gy != null && guideY == null)) tick()
        guideX = gx
        guideY = gy
        layout = layout.with(placed)
        redraw()
    }

    fun up(id: Int) {
        fingers.remove(id)
        pinch?.let {
            endPinch(it)
            if (fingers.isEmpty()) reset()
            return
        }
        if (id != pointer) return
        if (moved) {
            before?.let(::push)
        } else if (dragging == null) {
            selected = null
            settings = false
        }
        reset()
    }

    fun cancel() {
        pinch?.let(::endPinch)
        if (moved) before?.let(::push)
        fingers.clear()
        reset()
    }

    private fun startPinch() {
        val id = dragging ?: selected ?: return
        val c = layout.control(id) ?: return
        if (moved) before?.let(::push)
        val (a, b) = fingers.values.toList()
        val d = hypot(a.first - b.first, a.second - b.second)
        if (d < 1f) return
        pinch = Pinch(id, c.size, d, layout)
        selected = id
        pointer = null
        dragging = null
        moved = false
        before = null
        guideX = null
        guideY = null
        redraw()
    }

    private fun resize(p: Pinch) {
        if (fingers.size < 2) return
        val c = layout.control(p.id) ?: return
        val (a, b) = fingers.values.toList()
        val d = hypot(a.first - b.first, a.second - b.second)
        val next = geo.inside(c.sized(p.size * d / p.dist))
        if (next == c) return
        layout = layout.with(next)
        redraw()
    }

    private fun endPinch(p: Pinch) {
        if (layout != p.before) push(p.before)
        pinch = null
    }

    val resizing: Int? get() = pinch?.id

    private fun reset() {
        pointer = null
        dragging = null
        moved = false
        before = null
        guideX = null
        guideY = null
        redraw()
    }

    private fun nearest(v: Float, lines: List<Float>, within: Float): Float? =
        lines.minByOrNull { abs(it - v) }?.takeIf { abs(it - v) <= within }

    companion object {
        const val SNAP_DP = 8f
        const val MAX_UNDO = 50
    }
}
