package app.airhand.android.ui.session

import android.view.MotionEvent.ACTION_CANCEL
import android.view.MotionEvent.ACTION_DOWN
import android.view.MotionEvent.ACTION_MOVE
import android.view.MotionEvent.ACTION_POINTER_DOWN
import android.view.MotionEvent.ACTION_UP
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SwipeWheelTest {
    private val notch = 144f
    private val out = ArrayList<Pair<Int, Int>>()
    private val w = SwipeWheel(notch) { h, v, _ -> out += h to v }

    private fun ev(action: Int, x: Float, y: Float, swipeLike: Boolean = true) = w.touch(action, x, y, 0L, swipeLike)

    private fun notch(x: Float, y: Float, dx: Float, dy: Float) {
        assertTrue(ev(ACTION_DOWN, x, y))
        assertTrue(ev(ACTION_MOVE, x + dx / 2, y + dy / 2))
        assertTrue(ev(ACTION_MOVE, x + dx, y + dy))
        assertTrue(ev(ACTION_UP, x + dx, y + dy))
    }

    @Test
    fun oneNotchIsOneWheelStep() {
        w.pointerAt(500f, 300f)
        assertTrue(ev(ACTION_DOWN, 500f, 300f))
        assertTrue(ev(ACTION_MOVE, 500f, 228f))
        assertEquals(emptyList<Pair<Int, Int>>(), out)
        assertTrue(ev(ACTION_MOVE, 500f, 156f))
        assertTrue(ev(ACTION_UP, 500f, 156f))
        assertEquals(listOf(0 to -1), out)

        out.clear()
        notch(500f, 300f, 0f, notch)
        assertEquals(listOf(0 to 1), out)
    }

    @Test
    fun horizontal() {
        w.pointerAt(500f, 300f)
        notch(500f, 300f, -notch, 0f)
        notch(500f, 300f, notch, 0f)
        assertEquals(listOf(1 to 0, -1 to 0), out)
    }

    @Test
    fun mustStartAtTheMousePointer() {
        assertFalse(ev(ACTION_DOWN, 500f, 300f))
        assertFalse(ev(ACTION_MOVE, 500f, 156f))
        assertFalse(ev(ACTION_UP, 500f, 156f))
        w.pointerAt(100f, 100f)
        assertFalse(ev(ACTION_DOWN, 500f, 300f))
        assertFalse(ev(ACTION_MOVE, 500f, 156f))
        assertFalse(ev(ACTION_UP, 500f, 156f))
        w.pointerAt(500.5f, 299.5f)
        notch(500f, 300f, 0f, -notch)
        assertEquals(listOf(0 to -1), out)
    }

    @Test
    fun fingersPassThrough() {
        w.pointerAt(500f, 300f)
        assertFalse(ev(ACTION_DOWN, 500f, 300f, swipeLike = false))
        assertFalse(ev(ACTION_MOVE, 500f, 156f, swipeLike = false))
        assertFalse(ev(ACTION_UP, 500f, 156f, swipeLike = false))
        assertTrue(out.isEmpty())
    }

    @Test
    fun aBrokenSequenceIsSwallowedUntilItEnds() {
        w.pointerAt(500f, 300f)
        assertTrue(ev(ACTION_DOWN, 500f, 300f))
        assertTrue(ev(ACTION_POINTER_DOWN, 500f, 300f, swipeLike = false))
        assertTrue(ev(ACTION_MOVE, 500f, 0f, swipeLike = false))
        assertTrue(ev(ACTION_MOVE, 500f, 156f))
        assertTrue(ev(ACTION_CANCEL, 500f, 156f))
        assertTrue(out.isEmpty())
        assertFalse(ev(ACTION_DOWN, 500f, 300f, swipeLike = false))
        assertFalse(ev(ACTION_UP, 500f, 300f, swipeLike = false))
    }

    @Test
    fun noClickWithoutMovement() {
        w.pointerAt(500f, 300f)
        assertTrue(ev(ACTION_DOWN, 500f, 300f))
        assertTrue(ev(ACTION_UP, 500f, 300f))
        assertTrue(out.isEmpty())
    }

    @Test
    fun shorterNotchesAddUp() {
        w.pointerAt(500f, 300f)
        repeat(4) { notch(500f, 300f, 0f, -notch * 0.75f) }
        assertEquals(listOf(0 to -1, 0 to -1, 0 to -1), out)
    }

    @Test
    fun roundingAndChangingDirection() {
        w.pointerAt(500f, 300f)
        notch(500f, 300f, 0f, -notch + 0.5f)
        assertEquals(listOf(0 to -1), out)

        out.clear()
        assertTrue(ev(ACTION_DOWN, 500f, 300f))
        assertTrue(ev(ACTION_MOVE, 500f, 228f))
        assertTrue(ev(ACTION_MOVE, 500f, 372f))
        assertTrue(ev(ACTION_UP, 500f, 372f))
        assertEquals(listOf(0 to 1), out)
    }
}
