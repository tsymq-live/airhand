package app.airhand.android.ui.session

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Typeface
import android.view.View
import app.airhand.android.data.GameBind
import app.airhand.android.data.GameControl
import app.airhand.android.data.GameKey
import app.airhand.android.data.GameLayout
import app.airhand.android.data.GameStick
import app.airhand.android.data.KeyMode
import kotlin.math.max

@SuppressLint("ViewConstructor")
class GameLayer(context: Context, private val view: RemoteView) : View(context) {
    private val d = resources.displayMetrics.density
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
        color = Color.WHITE
    }
    private val dash = DashPathEffect(floatArrayOf(5 * d, 4 * d), 0f)
    private val str: (Int) -> String = { context.getString(it) }

    private var dots = FloatArray(0)
    private var dotsFor = 0L

    override fun onDraw(canvas: Canvas) {
        val ed = view.editor
        if (ed != null) {
            drawEditor(canvas, ed)
            return
        }
        val l = view.game.layout ?: return
        val geo = view.game.geo
        if (!geo.ready) return
        for (c in l.controls) {
            when (c) {
                is GameKey -> drawKey(canvas, c, l.opacity, pressed = view.game.isDown(c.id))
                is GameStick -> drawStick(canvas, c, l.opacity, view.game.stickState(c.id))
            }
        }
    }

    private fun drawEditor(canvas: Canvas, ed: LayoutEditor) {
        val geo = view.game.geo
        canvas.drawColor(Color.argb(110, 0, 0, 0))
        if (!geo.ready) return
        val key = (width.toLong() shl 32) or height.toLong()
        if (dotsFor != key) {
            val step = 24 * d
            val pts = ArrayList<Float>()
            var y = step / 2
            while (y < height) {
                var x = step / 2
                while (x < width) {
                    pts += x
                    pts += y
                    x += step
                }
                y += step
            }
            dots = pts.toFloatArray()
            dotsFor = key
        }
        line.pathEffect = null
        line.strokeCap = Paint.Cap.ROUND
        line.strokeWidth = 2 * d
        line.color = Color.argb(60, 255, 255, 255)
        canvas.drawPoints(dots, line)
        line.strokeWidth = 1 * d
        line.pathEffect = dash
        line.color = Color.argb(70, 255, 255, 255)
        canvas.drawRect(geo.left, geo.top, geo.left + geo.width, geo.top + geo.height, line)

        val l = ed.layout
        for (c in l.controls) {
            when (c) {
                is GameKey -> drawKey(canvas, c, l.opacity, pressed = false)
                is GameStick -> drawStick(canvas, c, l.opacity, null)
            }
            frame(canvas, c, c.id == ed.selected, c.id == ed.dragging || c.id == ed.resizing)
        }
        line.pathEffect = null
        line.strokeWidth = 1.5f * d
        line.color = ACCENT
        ed.guideX?.let { canvas.drawLine(it, geo.top, it, geo.top + geo.height, line) }
        ed.guideY?.let { canvas.drawLine(geo.left, it, geo.left + geo.width, it, line) }
    }

    private fun frame(canvas: Canvas, c: GameControl, selected: Boolean, dragging: Boolean) {
        val geo = view.game.geo
        val r = geo.radius(c) + 4 * d
        line.strokeWidth = (if (dragging) 3f else if (selected) 2.5f else 1.2f) * d
        line.pathEffect = if (selected) null else dash
        line.color = if (selected) ACCENT else Color.argb(200, 255, 255, 255)
        canvas.drawCircle(geo.cx(c), geo.cy(c), r, line)
        if (selected) {
            fill.color = ACCENT
            fill.alpha = 50
            canvas.drawCircle(geo.cx(c), geo.cy(c), r, fill)
        }
    }

    private fun drawKey(canvas: Canvas, k: GameKey, opacity: Float, pressed: Boolean) {
        val geo = view.game.geo
        val cx = geo.cx(k)
        val cy = geo.cy(k)
        val r0 = geo.radius(k)
        val r = if (pressed) r0 * 0.94f else r0
        val a = opacity
        if (pressed) {
            fill.color = ACCENT
            fill.alpha = (255 * max(a, 0.55f) * 0.9f).toInt()
        } else {
            fill.color = Color.BLACK
            fill.alpha = (255 * a * 0.45f).toInt()
        }
        canvas.drawCircle(cx, cy, r, fill)
        line.pathEffect = null
        line.strokeWidth = 1.5f * d
        line.color = Color.WHITE
        line.alpha = (255 * a * (if (pressed) 0.9f else 0.6f)).toInt()
        canvas.drawCircle(cx, cy, r, line)
        if (k.mode == KeyMode.TOGGLE && pressed) {
            line.color = ACCENT
            line.alpha = 255
            line.strokeWidth = 3 * d
            canvas.drawCircle(cx, cy, r + 3 * d, line)
        }
        val label = GameKeys.caption(k, str)
        text.textSize = r0 * when {
            label.length <= 1 -> 0.72f
            label.length <= 3 -> 0.5f
            else -> 0.4f
        }
        val w = text.measureText(label)
        val maxW = r0 * 1.5f
        if (w > maxW) text.textSize *= maxW / w
        text.color = if (pressed || k.label.isNotBlank()) Color.WHITE else padColor(k.binds) ?: Color.WHITE
        text.alpha = (255 * max(a, 0.45f)).toInt()
        canvas.drawText(label, cx, cy - (text.descent() + text.ascent()) / 2, text)
        text.color = Color.WHITE
        if (k.look) {
            val y = cy + r0 * 0.62f
            val s = max(2.5f * d, r0 * 0.09f)
            line.color = Color.WHITE
            line.alpha = (255 * max(a, 0.45f)).toInt()
            line.strokeWidth = 1.2f * d
            canvas.drawCircle(cx, y, s, line)
            canvas.drawLine(cx - s * 1.8f, y, cx - s * 0.6f, y, line)
            canvas.drawLine(cx + s * 0.6f, y, cx + s * 1.8f, y, line)
        }
        if (k.mode == KeyMode.TOGGLE) {
            val y = cy - r0 * 0.64f
            val s = max(2.2f * d, r0 * 0.07f)
            if (pressed) {
                fill.color = Color.WHITE
                fill.alpha = 255
                canvas.drawCircle(cx, y, s, fill)
            } else {
                line.color = Color.WHITE
                line.alpha = (255 * max(a, 0.45f)).toInt()
                line.strokeWidth = 1.2f * d
                canvas.drawCircle(cx, y, s, line)
            }
        }
    }

    private fun drawStick(canvas: Canvas, s: GameStick, opacity: Float, st: GameControls.StickState?) {
        val geo = view.game.geo
        val r = geo.radius(s)
        val bx = st?.cx ?: geo.cx(s)
        val by = st?.cy ?: geo.cy(s)
        val a = opacity
        if (st != null && s.sprint != null) {
            line.pathEffect = if (st.sprint) null else dash
            line.color = if (st.sprint) ACCENT else Color.WHITE
            line.alpha = if (st.sprint) 255 else (255 * a * 0.6f).toInt()
            line.strokeWidth = (if (st.sprint) 3f else 1.2f) * d
            canvas.drawCircle(bx, by, r * GameControls.SPRINT_IN, line)
            line.pathEffect = null
        }
        fill.color = Color.BLACK
        fill.alpha = (255 * a * (if (st != null) 0.5f else 0.32f)).toInt()
        canvas.drawCircle(bx, by, r, fill)
        line.pathEffect = null
        line.strokeWidth = 1.5f * d
        line.color = Color.WHITE
        line.alpha = (255 * a * 0.6f).toInt()
        canvas.drawCircle(bx, by, r, line)
        if (s.analog != null) {
            drawAnalog(canvas, s, a, st, bx, by, r)
            return
        }
        val labels = GameKeys.stickLabels(s, str)
        val offs = arrayOf(0f to -1f, -1f to 0f, 0f to 1f, 1f to 0f)
        text.textSize = r * 0.2f
        for (i in 0..3) {
            val on = st?.dirs?.get(i) == true
            val lx = bx + offs[i].first * r * 0.72f
            val ly = by + offs[i].second * r * 0.72f
            if (on) {
                fill.color = ACCENT
                fill.alpha = 230
                canvas.drawCircle(lx, ly, r * 0.2f, fill)
            }
            text.alpha = if (on) 255 else (255 * max(a, 0.45f) * 0.85f).toInt()
            canvas.drawText(labels[i], lx, ly - (text.descent() + text.ascent()) / 2, text)
        }
        val kx = st?.kx ?: bx
        val ky = st?.ky ?: by
        fill.color = Color.WHITE
        fill.alpha = (255 * max(a, 0.4f) * (if (st != null) 0.85f else 0.55f)).toInt()
        canvas.drawCircle(kx, ky, r * 0.36f, fill)
    }

    private fun drawAnalog(canvas: Canvas, s: GameStick, a: Float, st: GameControls.StickState?, bx: Float, by: Float, r: Float) {
        line.pathEffect = dash
        line.strokeWidth = 1.2f * d
        line.alpha = (255 * a * 0.45f).toInt()
        canvas.drawCircle(bx, by, r * 0.62f, line)
        line.pathEffect = null
        val kx = st?.kx ?: bx
        val ky = st?.ky ?: by
        val kr = r * 0.36f
        fill.color = Color.WHITE
        fill.alpha = (255 * max(a, 0.4f) * (if (st != null) 0.85f else 0.55f)).toInt()
        canvas.drawCircle(kx, ky, kr, fill)
        text.color = Color.BLACK
        text.alpha = (255 * max(a, 0.5f) * 0.8f).toInt()
        text.textSize = kr * 0.9f
        canvas.drawText(GameKeys.analogLabel(s), kx, ky - (text.descent() + text.ascent()) / 2, text)
        text.color = Color.WHITE
    }

    companion object {
        private val ACCENT = Color.rgb(0x5B, 0x7C, 0xFF)

        private fun padColor(binds: List<String>): Int? = when (binds.singleOrNull()?.let(GameBind::padButton)) {
            "a" -> Color.rgb(0x7E, 0xD3, 0x21)
            "b" -> Color.rgb(0xFF, 0x5A, 0x4E)
            "x" -> Color.rgb(0x4A, 0xA8, 0xFF)
            "y" -> Color.rgb(0xFF, 0xD0, 0x2E)
            else -> null
        }
    }
}
