package app.airhand.android.ui.session

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewConfiguration
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import androidx.annotation.RequiresApi
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import app.airhand.android.controller.CursorState
import app.airhand.android.controller.Input
import app.airhand.android.controller.PadState
import app.airhand.android.data.GameLayout
import app.airhand.android.data.GameStick
import app.airhand.android.data.ScaleMode
import app.airhand.android.data.WheelMode
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sign

@SuppressLint("ViewConstructor")
class RemoteView(context: Context, private val host: Host) : FrameLayout(context), SurfaceHolder.Callback {

    interface Host {
        fun onSurface(surface: Surface?, width: Int, height: Int)

        fun onViewport(width: Int, height: Int, zoom: Float, fit: Boolean)
        fun onInput(events: List<Any>, now: Boolean)
        fun onToggleKeyboard()

        fun onScreenPad(state: PadState?, rumble: Boolean)
        val keyboard: KeyboardController
    }

    private val surfaceView = SurfaceView(context)
    private val overlay = Overlay(context)
    private val gameLayer = GameLayer(context, this)

    private var videoW = 0
    private var videoH = 0
    private val content = RectF()
    private val density = resources.displayMetrics.density
    private val viewConfig = ViewConfiguration.get(context)
    private val touchSlop = viewConfig.scaledTouchSlop.toFloat()

    var interactive = true

    var keyboardWanted = false

    private val main = Handler(Looper.getMainLooper())
    private val timers = object : Gestures.Timers {
        override fun after(ms: Long, r: () -> Unit): Any {
            val runnable = Runnable { r() }
            main.postDelayed(runnable, ms)
            return runnable
        }

        override fun cancel(token: Any?) {
            (token as? Runnable)?.let { main.removeCallbacks(it) }
        }
    }

    val gestures = Gestures(object : Gestures.Out {
        override fun toRemote(x: Float, y: Float): Pair<Float, Float>? {
            if (content.width() <= 0f || content.height() <= 0f) return null
            return ((x - content.left) / content.width()).coerceIn(0f, 1f) to ((y - content.top) / content.height()).coerceIn(0f, 1f)
        }

        override fun contentSize() = content.width() to content.height()
        override fun move(nx: Float, ny: Float) {
            overlay.invalidate()
            host.onInput(listOf(Input.move(nx, ny)), false)
        }

        override fun delta(nx: Float, ny: Float) {
            val (w, h) = remoteSize ?: (videoW to videoH)
            sendDelta(nx * w, ny * h)
        }

        override fun button(button: String, down: Boolean) = host.onInput(listOf(Input.button(button, down)), true)
        override fun wheel(dx: Int, dy: Int) = host.onInput(listOf(Input.wheel(dx, dy)), false)
        override fun zoom(factor: Float, fx: Float, fy: Float) = zoomBy(factor, fx, fy)
        override fun pan(dx: Float, dy: Float) = panBy(dx, dy)
        override fun follow() = followCursor()
        override fun haptic() {
            performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
        }

        override fun ripple(x: Float, y: Float) = overlay.ripple(x, y)
        override fun toggleKeyboard() = host.onToggleKeyboard()

        override fun touch(id: Int, phase: String, nx: Float, ny: Float) =
            host.onInput(listOf(Input.touch(id, phase, nx, ny)), phase != Gestures.MOVE)
    }, timers, touchSlop, density)

    private val gameGeo = GameGeometry(density)

    val game: GameControls = GameControls(object : GameControls.Out {
        override fun key(code: String, down: Boolean) = host.onInput(listOf(Input.key(code, down)), true)
        override fun button(button: String, down: Boolean) = host.onInput(listOf(Input.button(button, down)), true)
        override fun wheel(dy: Int) = host.onInput(listOf(Input.wheel(0, dy)), true)
        override fun look(dx: Float, dy: Float) = lookBy(dx, dy)
        override fun pad(state: PadState) = host.onScreenPad(state, game.layout?.haptics != false)
        override fun haptic() {
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
        }

        override fun changed() {
            gameLayer.invalidate()
            if (gameMouse != game.holdsMouse) {
                gameMouse = game.holdsMouse
                updateRelative()
            }
        }
    }, timers, gameGeo, touchSlop)

    private var gameMouse = false

    private var lookGain = 1f

    var editor: LayoutEditor? = null
        set(v) {
            if (field === v) return
            field = v
            if (v != null) {
                game.releaseAll()
                gestures.cancel()
                freeIds.clear()
            }
            updateCapture()
            gameLayer.invalidate()
        }

    init {
        setBackgroundColor(Color.BLACK)
        surfaceView.holder.addCallback(this)
        surfaceView.pivotX = 0f
        surfaceView.pivotY = 0f
        addView(surfaceView, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        addView(overlay, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        addView(gameLayer, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        isFocusable = true
        isFocusableInTouchMode = true
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            defaultFocusHighlightEnabled = false
        }
    }

    private val _videoSurface = MutableStateFlow<Surface?>(null)
    internal val videoSurface = _videoSurface.asStateFlow()

    override fun surfaceCreated(holder: SurfaceHolder) {
        _videoSurface.value = holder.surface
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        // 创建后也会调用一次。这里报告的是缓冲区尺寸，不是缩放后的视图尺寸。
        host.onSurface(holder.surface, width, height)
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        _videoSurface.value = null
        host.onSurface(null, 0, 0)
    }

    /** RIV 在原始画布上合成，再由 SurfaceView 一次缩放到 content。直出视频由 MediaCodec 管理缓冲区。 */
    internal fun setRivBufferSize(size: Pair<Int, Int>?) {
        if (size == null) surfaceView.holder.setSizeFromLayout()
        else surfaceView.holder.setFixedSize(size.first, size.second)
    }

    fun setVideoSize(w: Int, h: Int) {
        if (w == videoW && h == videoH) return
        val keep = zoomed && scaleMode == ScaleMode.FIT && w > 0 && h > 0 && videoW > 0 && videoH > 0 &&
            content.width() > 0f && abs(w.toFloat() / h - videoW.toFloat() / videoH) < 0.02f * videoW / videoH
        val cx = if (keep) (width / 2f - content.left) / content.width() else 0f
        val cy = if (keep) (height / 2f - content.top) / content.height() else 0f
        videoW = w
        videoH = h
        if (keep) zoomAround(cx, cy) else fit()
    }

    private var scaleMode = ScaleMode.FIT
    private var tvCrop = TvCrop.FULL

    internal fun setTvScale(mode: ScaleMode, crop: TvCrop = TvCrop.FULL) {
        if (scaleMode == mode && tvCrop == crop) return
        scaleMode = mode
        tvCrop = crop
        fit()
    }

    fun fit() {
        if (width == 0 || height == 0) return
        if (videoW == 0 || videoH == 0) {
            host.onViewport(width, height, 1f, scaleMode == ScaleMode.FIT)
            return
        }
        if (scaleMode == ScaleMode.AUTO) {
            val frame = tvCrop.frame(videoW, videoH, width, height)
            content.set(frame.left, frame.top, frame.left + frame.width, frame.top + frame.height)
        } else if (scaleMode == ScaleMode.STRETCH) {
            content.set(0f, 0f, width.toFloat(), height.toFloat())
        } else {
            val sx = width.toFloat() / videoW
            val sy = height.toFloat() / videoH
            val s = if (scaleMode == ScaleMode.FILL) max(sx, sy) else min(sx, sy)
            val w = videoW * s
            val h = videoH * s
            content.set((width - w) / 2, (height - h) / 2, (width + w) / 2, (height + h) / 2)
        }
        rel = 1f
        if (scaleMode != ScaleMode.AUTO) clamp()
        apply()
    }

    private var keyboardInset = 0f

    private fun visibleHeight(): Float = (height - keyboardInset).coerceAtLeast(1f)

    fun setKeyboardInset(insetPx: Float) {
        val next = insetPx.coerceAtLeast(0f)
        if (abs(next - keyboardInset) < 1f) return
        val grew = next > keyboardInset
        keyboardInset = next
        if (width == 0 || height == 0 || content.width() <= 0f) return
        if (grew && keyboardInset > 0f && content.height() > visibleHeight()) {
            ensureCursorVisibleAboveKeyboard()
        } else {
            clamp()
            apply()
        }
    }

    private fun ensureCursorVisibleAboveKeyboard() {
        val vh = visibleHeight()
        if (content.height() <= vh) {
            clamp()
            apply()
            return
        }
        val cy = content.top + gestures.cursorY * content.height()
        val margin = min(24f * density, vh * 0.25f)
        var dy = 0f
        if (cy > vh - margin) dy = (vh - margin) - cy
        else if (cy < margin) dy = margin - cy
        if (dy != 0f) content.offset(0f, dy)
        clamp()
        apply()
    }

    private var rel = 1f

    val zoomed: Boolean get() = rel > 1.01f

    private fun fitScale(): Float =
        if (videoW == 0 || videoH == 0 || width == 0) 0f else min(width.toFloat() / videoW, height.toFloat() / videoH)

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        updateGameArea()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (!zoomed || scaleMode != ScaleMode.FIT || oldw == 0 || oldh == 0 || content.width() <= 0f) {
            fit()
            return
        }
        zoomAround((oldw / 2f - content.left) / content.width(), (oldh / 2f - content.top) / content.height())
    }

    private fun zoomAround(cx: Float, cy: Float) {
        val s = fitScale() * rel
        val cw = videoW * s
        val ch = videoH * s
        content.set(width / 2f - cx * cw, height / 2f - cy * ch, width / 2f - cx * cw + cw, height / 2f - cy * ch + ch)
        clamp()
        apply()
    }

    private fun zoomBy(factor: Float, fx: Float, fy: Float) {
        val base = fitScale()
        if (base <= 0f || scaleMode != ScaleMode.FIT) return
        val cur = content.width() / videoW
        val next = (cur * factor).coerceIn(base, base * MAX_ZOOM)
        rel = next / base
        val f = next / cur
        content.set(
            fx - (fx - content.left) * f,
            fy - (fy - content.top) * f,
            fx - (fx - content.left) * f + content.width() * f,
            fy - (fy - content.top) * f + content.height() * f,
        )
        clamp()
        apply()
    }

    private fun panBy(dx: Float, dy: Float) {
        content.offset(dx, dy)
        clamp()
        apply()
    }

    private fun clamp() {
        val w = width.toFloat()
        val vh = visibleHeight()
        if (content.width() <= w) {
            content.offsetTo((w - content.width()) / 2, content.top)
        } else {
            if (content.left > 0) content.offset(-content.left, 0f)
            if (content.right < w) content.offset(w - content.right, 0f)
        }
        if (content.height() <= vh) {
            content.offsetTo(content.left, (vh - content.height()) / 2)
        } else {
            if (content.top > 0) content.offset(0f, -content.top)
            if (content.bottom < vh) content.offset(0f, vh - content.bottom)
        }
    }

    private fun followCursor() {
        val vh = visibleHeight()
        if (!zoomed && !(keyboardInset > 0f && content.height() > vh)) return
        val cx = content.left + gestures.cursorX * content.width()
        val cy = content.top + gestures.cursorY * content.height()
        val mx = width * 0.15f
        val my = min(vh * 0.2f, 32f * density)
        var dx = 0f
        var dy = 0f
        if (content.width() > width) {
            if (cx < mx) dx = mx - cx else if (cx > width - mx) dx = width - mx - cx
        }
        if (content.height() > vh) {
            if (cy < my) dy = my - cy else if (cy > vh - my) dy = vh - my - cy
        }
        if (dx != 0f || dy != 0f) panBy(dx, dy)
    }

    private fun apply() {
        if (width == 0 || height == 0 || content.width() <= 0f || content.height() <= 0f) return
        surfaceView.pivotX = 0f
        surfaceView.pivotY = 0f
        surfaceView.scaleX = content.width() / width
        surfaceView.scaleY = content.height() / height
        surfaceView.translationX = content.left
        surfaceView.translationY = content.top
        overlay.invalidate()
        // 键盘只平移画面，避免每次输入都重建编码器。
        host.onViewport(width, height, if (zoomed) rel else 1f, scaleMode == ScaleMode.FIT)
    }

    var showCursor = true
        set(v) {
            field = v
            overlay.invalidate()
        }

    var localCursor = true
        set(v) {
            field = v
            overlay.invalidate()
        }

    private var cursor = CursorState()

    fun setCursor(c: CursorState) {
        cursor = c
        updateRelative()
        overlay.invalidate()
    }

    var mouseLock = false
        set(v) {
            field = v
            updateRelative()
        }

    private var remoteSize: Pair<Int, Int>? = null

    fun setRemoteSize(w: Int, h: Int) {
        remoteSize = if (w > 0 && h > 0) w to h else null
    }

    private var fracX = 0f
    private var fracY = 0f

    private var hiddenWhilePressed = false

    private fun updateRelative() {
        val pressed = mouseButtons != 0 || gestures.pressing || game.holdsMouse
        val held = pressed && (hiddenWhilePressed || !cursor.visible)
        if (held != hiddenWhilePressed) {
            hiddenWhilePressed = held
            overlay.invalidate()
        }
        val r = interactive && (mouseLock || !cursor.visible || hiddenWhilePressed)
        if (gestures.relative != r) {
            gestures.relative = r
            fracX = 0f
            fracY = 0f
        }
        updateCapture()
    }

    private fun sendDelta(dx: Float, dy: Float) {
        fracX += dx
        fracY += dy
        val ix = fracX.toInt()
        val iy = fracY.toInt()
        if (ix == 0 && iy == 0) return
        fracX -= ix
        fracY -= iy
        host.onInput(listOf(Input.delta(ix, iy)), false)
    }

    private fun lookBy(dx: Float, dy: Float) {
        if (content.width() <= 0f || content.height() <= 0f) return
        val (w, h) = remoteSize ?: (videoW to videoH)
        sendDelta(dx / content.width() * w * lookGain, dy / content.height() * h * lookGain)
    }

    private var mouseSeen = false

    private fun updateCapture() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val want = gestures.relative && mouseSeen && hasWindowFocus() && editor == null
        if (want && !hasPointerCapture()) {
            requestPointerCapture()
        } else if (!want && hasPointerCapture()) {
            releasePointerCapture()
        }
    }

    override fun onResolvePointerIcon(event: MotionEvent, pointerIndex: Int): PointerIcon? {
        if (interactive && showCursor && editor == null && content.contains(event.getX(pointerIndex), event.getY(pointerIndex))) {
            return PointerIcon.getSystemIcon(context, PointerIcon.TYPE_NULL)
        }
        return super.onResolvePointerIcon(event, pointerIndex)
    }

    override fun onCapturedPointerEvent(e: MotionEvent): Boolean {
        if (!interactive) return false
        if (touchpadScroll(e)) return true
        if (e.actionMasked == MotionEvent.ACTION_SCROLL) {
            scroll(e)
            return true
        }
        var dx = e.x
        var dy = e.y
        for (i in 0 until e.historySize) {
            dx += e.getHistoricalX(i)
            dy += e.getHistoricalY(i)
        }
        if (dx != 0f || dy != 0f) sendDelta(dx, dy)
        mouseButtons(e)
        return true
    }

    private inner class Overlay(context: Context) : View(context) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
        private val arrow = Path().apply {
            moveTo(0f, 0f); lineTo(0f, 17f); lineTo(4.2f, 13f); lineTo(7f, 19.5f); lineTo(9.6f, 18.4f)
            lineTo(6.9f, 12.2f); lineTo(12.4f, 12.2f); close()
        }
        private val ripples = ArrayList<Triple<Float, Float, Long>>()

        fun ripple(x: Float, y: Float) {
            ripples += Triple(x, y, SystemClock.uptimeMillis())
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            val now = SystemClock.uptimeMillis()
            val it = ripples.iterator()
            while (it.hasNext()) {
                val (x, y, t) = it.next()
                val k = (now - t) / 350f
                if (k >= 1f) {
                    it.remove()
                    continue
                }
                paint.style = Paint.Style.FILL
                paint.color = Color.WHITE
                paint.alpha = ((1f - k) * 90).toInt()
                canvas.drawCircle(x, y, (18 + 22 * k) * density, paint)
            }
            if (ripples.isNotEmpty()) postInvalidateOnAnimation()

            if (!showCursor || !cursor.visible || hiddenWhilePressed || (cursor.inFrame && !localCursor) || content.width() <= 0f) return
            val x = content.left + gestures.cursorX * content.width()
            val y = content.top + gestures.cursorY * content.height()
            val bmp: Bitmap? = cursor.bitmap
            if (bmp != null) {
                val span = max(bmp.width, bmp.height)
                val s = (content.width() / max(1, videoW)).coerceIn(22 * density / span, 44 * density / span)
                canvas.save()
                canvas.translate(x - cursor.hotX * s, y - cursor.hotY * s)
                canvas.scale(s, s)
                paint.alpha = 255
                canvas.drawBitmap(bmp, 0f, 0f, paint)
                canvas.restore()
            } else {
                canvas.save()
                canvas.translate(x, y)
                canvas.scale(density * 1.15f, density * 1.15f)
                paint.alpha = 255
                paint.style = Paint.Style.FILL
                paint.color = Color.WHITE
                canvas.drawPath(arrow, paint)
                paint.style = Paint.Style.STROKE
                paint.strokeWidth = 1.2f
                paint.color = Color.BLACK
                canvas.drawPath(arrow, paint)
                canvas.restore()
            }
        }
    }

    private var mouseButtons = 0

    private val swipeWheel = SwipeWheel(SwipeWheel.NOTCH_DP * density) { h, v, t ->
        if (editor == null) wheelBy(h.toFloat(), v.toFloat(), t)
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (!interactive) return false
        if (touchpadScroll(e)) return true
        val fromMouse = e.isFromSource(InputDevice.SOURCE_MOUSE)
        if (fromMouse) swipeWheel.pointerAt(e.x, e.y)
        if (!fromMouse && swipeWheel.touch(e.actionMasked, e.x, e.y, e.eventTime, swipeLike(e))) return true
        editor?.let {
            edit(it, e)
            return true
        }
        if (fromMouse) return mouse(e)
        val wasPressing = gestures.pressing
        if (game.layout != null) split(e) else touch(e)
        if (gestures.pressing != wasPressing) updateRelative()
        return true
    }

    private fun touch(e: MotionEvent) {
        val t = e.eventTime
        fun pt(i: Int) = Gestures.P(e.getPointerId(i), e.getX(i), e.getY(i))
        fun pts() = (0 until e.pointerCount).map { pt(it) }
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                gestures.down(pt(0), t)
                overlay.invalidate()
            }
            MotionEvent.ACTION_POINTER_DOWN -> gestures.pointerDown(pt(e.actionIndex), pts(), t)
            MotionEvent.ACTION_MOVE -> gestures.move(pts(), t)
            MotionEvent.ACTION_POINTER_UP -> gestures.pointerUp(pt(e.actionIndex), e.pointerCount - 1, t)
            MotionEvent.ACTION_UP -> gestures.up(pt(e.actionIndex), t)
            MotionEvent.ACTION_CANCEL -> gestures.cancel()
        }
    }

    private val freeIds = ArrayList<Int>()

    private fun split(e: MotionEvent) {
        val t = e.eventTime
        fun pt(i: Int) = Gestures.P(e.getPointerId(i), e.getX(i), e.getY(i))
        fun free() = (0 until e.pointerCount).map(::pt).filter { it.id in freeIds }
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                if (e.actionMasked == MotionEvent.ACTION_DOWN) {
                    game.lift()
                    freeIds.clear()
                }
                val p = pt(e.actionIndex)
                if (game.down(p.id, p.x, p.y)) return
                freeIds += p.id
                val ps = free()
                if (ps.size == 1) {
                    gestures.down(p, t)
                    overlay.invalidate()
                } else {
                    gestures.pointerDown(p, ps, t)
                }
            }
            MotionEvent.ACTION_MOVE -> {
                for (i in 0 until e.pointerCount) {
                    val id = e.getPointerId(i)
                    if (game.owns(id)) game.move(id, e.getX(i), e.getY(i))
                }
                val ps = free()
                if (ps.isNotEmpty()) gestures.move(ps, t)
            }
            MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_UP -> {
                val p = pt(e.actionIndex)
                if (game.up(p.id)) return
                if (freeIds.remove(p.id)) {
                    if (freeIds.isEmpty()) gestures.up(p, t) else gestures.pointerUp(p, freeIds.size, t)
                }
            }
            MotionEvent.ACTION_CANCEL -> {
                game.lift()
                if (freeIds.isNotEmpty()) gestures.cancel()
                freeIds.clear()
            }
        }
    }

    private fun edit(ed: LayoutEditor, e: MotionEvent) {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN ->
                ed.down(e.getPointerId(e.actionIndex), e.getX(e.actionIndex), e.getY(e.actionIndex))
            MotionEvent.ACTION_MOVE -> for (i in 0 until e.pointerCount) ed.move(e.getPointerId(i), e.getX(i), e.getY(i))
            MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_UP -> ed.up(e.getPointerId(e.actionIndex))
            MotionEvent.ACTION_CANCEL -> ed.cancel()
        }
    }

    fun setGame(layout: GameLayout?) {
        if ((layout == null) != (game.layout == null)) {
            gestures.cancel()
            freeIds.clear()
        }
        game.layout = layout
        lookGain = layout?.look ?: 1f
        gestures.lookGain = layout?.look
        updateGestureExclusion()
    }

    fun screenPadGone() = host.onScreenPad(null, false)

    private fun updateGestureExclusion() {
        val l = game.layout
        val rects = if (l == null || !gameGeo.ready) emptyList() else l.controls.map { c ->
            val r = gameGeo.radius(c) * (if (c is GameStick) 1.3f else 1.15f)
            val x = gameGeo.cx(c)
            val y = gameGeo.cy(c)
            Rect((x - r).toInt(), (y - r).toInt(), (x + r).toInt(), (y + r).toInt())
        }
        ViewCompat.setSystemGestureExclusionRects(this, rects)
    }

    fun newEditor(layout: GameLayout): LayoutEditor =
        LayoutEditor(layout, gameGeo, touchSlop, redraw = { gameLayer.invalidate() }, tick = {
            performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
        })

    private fun updateGameArea() {
        val cut = ViewCompat.getRootWindowInsets(this)?.getInsets(WindowInsetsCompat.Type.displayCutout())
        val m = 6 * density
        gameGeo.set(
            (cut?.left ?: 0) + m,
            (cut?.top ?: 0) + m,
            width - (cut?.right ?: 0) - m,
            height - (cut?.bottom ?: 0) - m,
        )
        updateGestureExclusion()
        gameLayer.invalidate()
    }

    override fun onGenericMotionEvent(e: MotionEvent): Boolean {
        if (!interactive) return super.onGenericMotionEvent(e)
        if (touchpadScroll(e)) return true
        if (!e.isFromSource(InputDevice.SOURCE_CLASS_POINTER)) return super.onGenericMotionEvent(e)
        // 鼠标指针停在哪（编辑方案时也记着）：被系统改成滑动的滚轮从这里开始
        if (e.isFromSource(InputDevice.SOURCE_MOUSE)) swipeWheel.pointerAt(e.x, e.y)
        if (editor != null) return true
        when (e.actionMasked) {
            MotionEvent.ACTION_HOVER_MOVE -> {
                moveMouse(e)
                return true
            }
            MotionEvent.ACTION_SCROLL -> {
                scroll(e)
                return true
            }
        }
        return super.onGenericMotionEvent(e)
    }

    private val wheel = MouseWheel()
    private var smoothWheel = false
    private val smooth = SmoothWheel(timers) { dx, dy ->
        host.onInput(listOf(Input.wheel(dx, dy)), false)
    }

    fun setWheel(reverse: Boolean, percent: Int, mode: WheelMode, smoothEnabled: Boolean) {
        wheel.reverse = reverse
        wheel.percent = percent
        wheel.mode = mode
        smoothWheel = smoothEnabled
        if (!smoothEnabled) smooth.cancel()
    }

    fun setTouchScroll(percent: Int, fling: Boolean) {
        gestures.touchScrollPercent = percent
        gestures.touchScrollFling = fling
    }

    private fun scroll(e: MotionEvent) =
        wheelBy(e.getAxisValue(MotionEvent.AXIS_HSCROLL), e.getAxisValue(MotionEvent.AXIS_VSCROLL), e.eventTime)

    private fun touchpadScroll(e: MotionEvent): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) return false
        return handleTouchpadScroll(e.actionMasked, e.classification) {
            if (editor == null) scrollDistances(e)
        }
    }

    /** 每次采样的滚动距离是像素增量（向右 / 向下为正）。按系统滚轮每格的像素数换算，保留小数。 */
    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private fun scrollDistances(e: MotionEvent) {
        val h = viewConfig.scaledHorizontalScrollFactor
        val v = viewConfig.scaledVerticalScrollFactor
        fun sample(x: Float, y: Float, t: Long) {
            if (x != 0f || y != 0f) wheelBy(x / h, -y / v, t)
        }
        val xAxis = MotionEvent.AXIS_GESTURE_SCROLL_X_DISTANCE
        val yAxis = MotionEvent.AXIS_GESTURE_SCROLL_Y_DISTANCE
        for (i in 0 until e.historySize) {
            sample(e.getHistoricalAxisValue(xAxis, i), e.getHistoricalAxisValue(yAxis, i), e.getHistoricalEventTime(i))
        }
        sample(e.getAxisValue(xAxis), e.getAxisValue(yAxis), e.eventTime)
    }

    /** 滚轮滚了 [h] / [v] 格（AXIS_HSCROLL / AXIS_VSCROLL，向右 / 向上为正），[t] 是事件的时间 */
    private fun wheelBy(h: Float, v: Float, t: Long) {
        val (dx, dy) = wheel.steps(h, v, t) ?: return
        if (smoothWheel) smooth.add(dx, dy) else host.onInput(listOf(Input.wheel(dx, dy)), true)
    }

    private fun swipeLike(e: MotionEvent) = e.pointerCount == 1 && e.buttonState == 0 &&
        e.getToolType(0) == MotionEvent.TOOL_TYPE_UNKNOWN && e.isFromSource(InputDevice.SOURCE_TOUCHSCREEN)

    private fun moveMouse(e: MotionEvent) {
        if (!mouseSeen && e.isFromSource(InputDevice.SOURCE_MOUSE)) {
            mouseSeen = true
            updateCapture()
        }
        if (gestures.relative) {
            val dx = e.getAxisValue(MotionEvent.AXIS_RELATIVE_X)
            val dy = e.getAxisValue(MotionEvent.AXIS_RELATIVE_Y)
            if (dx != 0f || dy != 0f) sendDelta(dx, dy)
            return
        }
        if (content.width() <= 0f || content.height() <= 0f) return
        val nx = ((e.x - content.left) / content.width()).coerceIn(0f, 1f)
        val ny = ((e.y - content.top) / content.height()).coerceIn(0f, 1f)
        gestures.setCursor(nx, ny)
        overlay.invalidate()
        host.onInput(listOf(Input.move(nx, ny)), false)
    }

    private fun mouse(e: MotionEvent): Boolean {
        moveMouse(e)
        mouseButtons(e)
        return true
    }

    private fun mouseButtons(e: MotionEvent) {
        val now = if (e.actionMasked == MotionEvent.ACTION_UP || e.actionMasked == MotionEvent.ACTION_CANCEL) 0 else e.buttonState
        val changed = now xor mouseButtons
        val events = ArrayList<Any>()
        for ((bit, name) in MOUSE_BUTTONS) {
            if (changed and bit != 0) events += Input.button(name, now and bit != 0)
        }
        mouseButtons = now
        if (events.isNotEmpty()) host.onInput(events, true)
        if (changed != 0) updateRelative()
    }

    override fun onCheckIsTextEditor(): Boolean = keyboardWanted

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
        if (!keyboardWanted) return null
        RemoteInputConnection.configure(outAttrs)
        return RemoteInputConnection(this, host.keyboard)
    }

    private var showPending = false

    fun showKeyboard() {
        keyboardWanted = true
        requestFocus()
        if (hasWindowFocus()) doShowKeyboard() else showPending = true
    }

    private fun doShowKeyboard() {
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.restartInput(this)
        imm.showSoftInput(this, 0)
        (context as? android.app.Activity)?.window?.let {
            WindowCompat.getInsetsController(it, this).show(WindowInsetsCompat.Type.ime())
        }
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (hasWindowFocus && showPending && keyboardWanted) {
            showPending = false
            post { doShowKeyboard() }
        }
        updateCapture()
        if (!hasWindowFocus) {
            smooth.cancel()
            game.releaseAll()
            releaseHardwareKeys()
        }
    }

    override fun onDetachedFromWindow() {
        shortcutCapture?.focus(false)
        smooth.cancel()
        gestures.cancel()
        super.onDetachedFromWindow()
    }

    fun hideKeyboard() {
        showPending = false
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.hideSoftInputFromWindow(windowToken, 0)
        keyboardWanted = false
    }

    fun hardwareKey(e: KeyEvent): Boolean {
        if (!interactive || editor != null || !hasWindowFocus() || e.keyCode in LOCAL_KEYS) return false
        if (e.device?.isVirtual != false) return false
        return host.keyboard.key(e)
    }

    private val imeBypass = ImeBypass()

    override fun onKeyPreIme(keyCode: Int, event: KeyEvent): Boolean {
        val down = event.action == KeyEvent.ACTION_DOWN
        if (!down && event.action != KeyEvent.ACTION_UP) return super.onKeyPreIme(keyCode, event)
        val shortcut = event.isCtrlPressed || event.isMetaPressed || keyCode in SHORTCUT_MODIFIERS
        if (imeBypass.early(keyCode, down, shortcut) && hardwareKey(event)) {
            if (down) imeBypass.sent(keyCode, event.repeatCount, event.deviceId)
            return true
        }
        return super.onKeyPreIme(keyCode, event)
    }

    /** 只在会话可操作且处于前台时安装。窗口失焦要同步停用，不能等到 Compose 下一帧。 */
    internal var shortcutCapture: ShortcutCapture? = null
        set(value) {
            field?.focus(false)
            field = value
            value?.focus(hasWindowFocus())
        }

    internal fun releaseHardwareKeys(device: Int? = null) {
        host.keyboard.releaseKeys(device)
        if (device == null) imeBypass.clear() else imeBypass.removeDevice(device)
    }

    internal fun beforeIme(event: KeyEvent): Boolean {
        val down = event.action == KeyEvent.ACTION_DOWN
        if (!down && event.action != KeyEvent.ACTION_UP) return false
        val shortcut = event.isCtrlPressed || event.isMetaPressed || event.keyCode in SHORTCUT_MODIFIERS
        if (!imeBypass.early(event.keyCode, down, shortcut) || !hardwareKey(event)) return false
        if (down) imeBypass.sent(event.keyCode, event.repeatCount, event.deviceId)
        return true
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean =
        if (interactive && passKey(event)) host.keyboard.key(event) else super.onKeyDown(keyCode, event)

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean =
        if (interactive && passKey(event)) host.keyboard.key(event) else super.onKeyUp(keyCode, event)

    private fun passKey(e: KeyEvent): Boolean {
        if (e.keyCode in LOCAL_KEYS) return false
        return e.device?.isVirtual == false || keyboardWanted
    }

    companion object {
        const val MAX_ZOOM = 5f
        private val MOUSE_BUTTONS = listOf(
            MotionEvent.BUTTON_PRIMARY to Input.LEFT,
            MotionEvent.BUTTON_SECONDARY to Input.RIGHT,
            MotionEvent.BUTTON_TERTIARY to Input.MIDDLE,
            MotionEvent.BUTTON_BACK to Input.BACK,
            MotionEvent.BUTTON_FORWARD to Input.FORWARD,
        )
        private val LOCAL_KEYS = setOf(
            KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.KEYCODE_VOLUME_MUTE,
            KeyEvent.KEYCODE_POWER, KeyEvent.KEYCODE_HOME, KeyEvent.KEYCODE_APP_SWITCH,
        )

        private val SHORTCUT_MODIFIERS = setOf(
            KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT, KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT,
        )
    }
}

/**
 * Android 14 起，实体触控板的双指滚动可以是鼠标来源的 DOWN → MOVE → UP。
 * x / y 是系统合成的手指位置，不是指针位置，整串都要吃掉。真正的 ACTION_SCROLL 仍按滚轮处理。
 */
@RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
internal inline fun handleTouchpadScroll(action: Int, classification: Int, onMove: () -> Unit): Boolean {
    if (classification != MotionEvent.CLASSIFICATION_TWO_FINGER_SWIPE || action == MotionEvent.ACTION_SCROLL) return false
    if (action == MotionEvent.ACTION_MOVE || action == MotionEvent.ACTION_HOVER_MOVE) onMove()
    return true
}

/**
 * 外接鼠标的滚轮 → 发给对方的滚轮量（120 = 一格，向右 / 向上为正）。高精度滚轮、触控板一次只滚零点几格，
 * 不够 1 的余量留到下一次，换方向时丢掉（和 macOS 被控端一样）。
 *
 * [mode] 为 [WheelMode.ADAPTIVE] 时按拨动速率自动调节增益：慢滚单格 0.5× 精细定位，
 * 连续快速拨动平滑加速至 2.0×，更贴近 macOS 原生鼠标手感；[WheelMode.LINEAR] 保持固定等距步进。
 * 这里默认固定（换算本身）；会话里用的是设置里的（[RemoteView.setWheel]）。
 */
internal class MouseWheel {
    var reverse = false
    var percent = 100
    var mode = WheelMode.LINEAR
    private var restX = 0f
    private var restY = 0f
    private var lastTimeMs = 0L
    private var lastDirX = 0
    private var lastDirY = 0
    private var vel = 0f

    fun steps(h: Float, v: Float, nowMs: Long = 0L): Pair<Int, Int>? {
        val gain = adaptiveGain(h, v, nowMs)
        val k = 120f * (percent / 100f) * gain * (if (reverse) -1 else 1)
        restX = add(restX, h * k)
        restY = add(restY, v * k)
        val dx = restX.toInt()
        val dy = restY.toInt()
        if (dx == 0 && dy == 0) return null
        restX -= dx
        restY -= dy
        return dx to dy
    }

    private fun adaptiveGain(h: Float, v: Float, nowMs: Long): Float {
        if (mode != WheelMode.ADAPTIVE) return 1f
        val mag = max(abs(h), abs(v))
        val reversed = (h != 0f && lastDirX != 0 && h * lastDirX < 0f) ||
            (v != 0f && lastDirY != 0 && v * lastDirY < 0f)
        val dtMs = if (lastTimeMs > 0L && nowMs > lastTimeMs) nowMs - lastTimeMs else ADAPTIVE_RESET_MS + 1L
        if (reversed || dtMs > ADAPTIVE_RESET_MS) {
            vel = 0f
        } else if (mag > 0f) {
            val rate = (mag * 1000f / dtMs.coerceAtLeast(8L)).coerceAtMost(25f)
            vel = if (vel == 0f) rate else vel * 0.6f + rate * 0.4f
        }
        if (nowMs > 0L) lastTimeMs = nowMs
        if (h != 0f) lastDirX = if (h > 0f) 1 else -1
        if (v != 0f) lastDirY = if (v > 0f) 1 else -1
        return (0.5f + vel * 0.125f).coerceIn(0.5f, 2.0f)
    }

    private fun add(rest: Float, d: Float) = if (rest * d < 0f) d else rest + d

    companion object {
        private const val ADAPTIVE_RESET_MS = 300L
    }
}

internal class SwipeWheel(
    private val notchPx: Float,
    private val emit: (h: Int, v: Int, t: Long) -> Unit,
) {
    private var pointerX = Float.NaN
    private var pointerY = Float.NaN

    private var active = false

    private var broken = false
    private var lastX = 0f
    private var lastY = 0f
    private var restX = 0f
    private var restY = 0f

    fun pointerAt(x: Float, y: Float) {
        pointerX = x
        pointerY = y
    }

    fun touch(action: Int, x: Float, y: Float, t: Long, swipeLike: Boolean): Boolean {
        if (action == MotionEvent.ACTION_DOWN) {
            active = swipeLike && abs(x - pointerX) <= POINTER_SLOP_PX && abs(y - pointerY) <= POINTER_SLOP_PX
            broken = false
            lastX = x
            lastY = y
            return active
        }
        if (!active) return false
        if (!swipeLike) broken = true
        if (!broken && (action == MotionEvent.ACTION_MOVE || action == MotionEvent.ACTION_UP)) {
            restX = add(restX, lastX - x)
            restY = add(restY, y - lastY)
            lastX = x
            lastY = y
            val h = notches(restX)
            val v = notches(restY)
            restX -= h * notchPx
            restY -= v * notchPx
            if (h != 0 || v != 0) emit(h, v, t)
        }
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) active = false
        return true
    }

    private fun add(rest: Float, d: Float) = if (rest * d < 0f) d else rest + d

    private fun notches(rest: Float) = ((rest + sign(rest) * notchPx * 0.01f) / notchPx).toInt()

    companion object {
        const val NOTCH_DP = 64f

        private const val POINTER_SLOP_PX = 1f
    }
}

internal class SmoothWheel(
    private val timers: Gestures.Timers,
    private val emit: (Int, Int) -> Unit,
) {
    private var remX = 0f
    private var remY = 0f
    private var token: Any? = null

    fun add(dx: Int, dy: Int) {
        remX = if (remX * dx < 0f) dx.toFloat() else remX + dx
        remY = if (remY * dy < 0f) dy.toFloat() else remY + dy
        if (token == null && (abs(remX) >= 1f || abs(remY) >= 1f)) {
            step()
        }
    }

    fun cancel() {
        timers.cancel(token)
        token = null
        remX = 0f
        remY = 0f
    }

    private fun step() {
        val sx = take(remX)
        val sy = take(remY)
        remX -= sx
        remY -= sy
        if (sx != 0 || sy != 0) emit(sx, sy)
        if (abs(remX) >= 1f || abs(remY) >= 1f) {
            token = timers.after(FRAME_MS) {
                token = null
                step()
            }
        } else {
            remX = 0f
            remY = 0f
            token = null
        }
    }

    private fun take(rem: Float): Int {
        val a = abs(rem)
        if (a < 1f) return 0
        val mag = if (a <= SNAP) a.toInt() else ceil(a * FACTOR).toInt().coerceAtMost(a.toInt())
        return if (rem > 0f) mag else -mag
    }

    companion object {
        private const val FRAME_MS = 16L
        private const val FACTOR = 0.35f
        private const val SNAP = 4f
    }
}
