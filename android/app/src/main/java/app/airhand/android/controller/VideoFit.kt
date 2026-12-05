package app.airhand.android.controller

import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

object VideoFit {
    private const val MIN_SHORT = 360
    private const val STEP = 8

    private val ZOOM_STEPS = intArrayOf(720, 1080, 1440, 2160)

    private const val SNAP = 1.04f

    fun zoomMaxShort(srcW: Int, srcH: Int, shownW: Float, shownH: Float): Int {
        val short = min(srcW, srcH)
        if (short <= 0 || !(shownW > 0f && shownH > 0f)) return 0
        val need = short * min(shownW / srcW, shownH / srcH) / SNAP
        val step = ZOOM_STEPS.firstOrNull { it >= need } ?: return 0
        return if (step >= short) 0 else step
    }

    fun maxShort(srcW: Int, srcH: Int, maxShort: Int, fits: (Int, Int) -> Boolean): Int {
        val short = min(srcW, srcH)
        if (short <= 0) return maxShort
        fun ok(s: Int) = sizes(srcW, srcH, s).all { (w, h) -> fits(w, h) }
        val start = if (maxShort in 1 until short) maxShort else short
        if (ok(start)) return maxShort
        var s = (start - 1) / STEP * STEP
        while (s >= MIN_SHORT) {
            if (ok(s)) return s
            s -= STEP
        }
        return maxShort
    }

    fun sizes(srcW: Int, srcH: Int, s: Int): List<Pair<Int, Int>> {
        val short = min(srcW, srcH)
        val scale = if (s in 1 until short) s.toDouble() / short else 1.0
        fun align16(v: Double) = max(16, (v / 16).roundToInt() * 16)
        fun even(v: Double) = max(64, v.roundToInt() and 1.inv())
        return listOf(
            align16(srcW * scale) to align16(srcH * scale),
            even(srcW * scale) to even(srcH * scale),
        )
    }

    fun stricter(a: Int, b: Int): Int = when {
        a == 0 -> b
        b == 0 -> a
        else -> min(a, b)
    }

    fun looser(a: Int, b: Int): Int = if (a == 0 || b == 0) 0 else max(a, b)
}
