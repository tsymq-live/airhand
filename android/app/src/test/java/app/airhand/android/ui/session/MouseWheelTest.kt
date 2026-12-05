package app.airhand.android.ui.session

import app.airhand.android.data.WheelMode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MouseWheelTest {
    @Test
    fun oneNotchIs120() {
        val w = MouseWheel()
        assertEquals(0 to 120, w.steps(0f, 1f))
        assertEquals(-120 to 0, w.steps(-1f, 0f))
    }

    @Test
    fun fractionsAddUp() {
        val w = MouseWheel()
        assertNull(w.steps(0f, 0.005f))
        assertEquals(0 to 1, w.steps(0f, 0.005f))
    }

    @Test
    fun changingDirectionDropsTheRest() {
        val w = MouseWheel()
        assertNull(w.steps(0f, 0.005f))
        assertEquals(0 to -1, w.steps(0f, -0.01f))
    }

    @Test
    fun reverseAndSpeed() {
        val w = MouseWheel()
        w.reverse = true
        w.percent = 50
        assertEquals(-60 to -60, w.steps(1f, 1f))
        w.reverse = false
        w.percent = 200
        assertEquals(0 to 240, w.steps(0f, 1f))
        w.percent = 20
        assertEquals(0 to 24, w.steps(0f, 1f))
    }

    @Test
    fun adaptiveModeIsGentleSlowAndFasterFast() {
        val w = MouseWheel()
        w.mode = WheelMode.ADAPTIVE
        w.percent = 100
        assertEquals(0 to 60, w.steps(0f, 1f, nowMs = 1000L))
        assertEquals(0 to 60, w.steps(0f, 1f, nowMs = 1500L))
        val fast1 = w.steps(0f, 1f, nowMs = 1550L)!!.second
        val fast2 = w.steps(0f, 1f, nowMs = 1600L)!!.second
        assertTrue("fast1=$fast1 should exceed 60", fast1 > 100)
        assertTrue("fast2=$fast2 should stay fast", fast2 >= fast1)
        assertEquals(0 to -60, w.steps(0f, -1f, nowMs = 1640L))
    }

    @Test
    fun smoothWheelPreservesTotalAndDropsOnReverse() {
        val timers = GesturesTest.FakeTimers()
        val sent = ArrayList<Pair<Int, Int>>()
        val sw = SmoothWheel(timers) { dx, dy -> sent += dx to dy }
        sw.add(0, 60)
        assertTrue("first micro-step emitted immediately", sent.isNotEmpty() && sent.first().second in 1..59)
        timers.advance(500L)
        assertEquals(60, sent.sumOf { it.second })

        sent.clear()
        sw.add(0, 100)
        sw.add(0, -30)
        timers.advance(500L)
        assertTrue("reverse step emitted negative values", sent.last().second < 0)
    }
}
