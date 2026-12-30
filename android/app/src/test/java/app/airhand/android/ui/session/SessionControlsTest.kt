package app.airhand.android.ui.session

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionControlsTest {
    @Test
    fun onlyDeliberateLeftSwipesOpenControls() {
        assertTrue(shouldOpenControls(-32f, 8f, 24f))
        assertEquals(false, shouldOpenControls(-32f, 35f, 24f))
        assertEquals(false, shouldOpenControls(-20f, 0f, 24f))
        assertEquals(false, shouldOpenControls(32f, 0f, 24f))
    }

    @Test
    fun dragDownScrollsDownAndAccumulatesSubPixelDeltas() {
        var acc = 0f
        var total = 0
        repeat(4) {
            val (step, rem) = VirtualScrollMath.dragWheelDelta(
                dragDyPx = 1f,
                density = 2f,
                speedPercent = 100,
                acc = acc,
            )
            total += step
            acc = rem
        }
        assertTrue("expected negative wheel total when dragging down, got $total", total < 0)

        val (upStep, _) = VirtualScrollMath.dragWheelDelta(
            dragDyPx = -20f,
            density = 2f,
            speedPercent = 100,
            acc = 0f,
        )
        assertTrue("expected positive wheel step when dragging up, got $upStep", upStep > 0)
    }

    @Test
    fun edgeAutoScrollDeadzoneAndPolarity() {
        assertEquals(0, VirtualScrollMath.edgeAutoScrollStep(0f, 100))
        assertEquals(0, VirtualScrollMath.edgeAutoScrollStep(0.71f, 100))
        assertEquals(0, VirtualScrollMath.edgeAutoScrollStep(-0.71f, 100))

        val topStep = VirtualScrollMath.edgeAutoScrollStep(-1f, 100)
        val bottomStep = VirtualScrollMath.edgeAutoScrollStep(1f, 100)
        assertTrue("expected positive wheel at top edge, got $topStep", topStep > 0)
        assertTrue("expected negative wheel at bottom edge, got $bottomStep", bottomStep < 0)
        assertEquals(0f, VirtualScrollMath.edgeNormalized(10f, 0f), 0.0001f)
    }

    @Test
    fun arrowStepPolarity() {
        val up = VirtualScrollMath.arrowStep(up = true, speedPercent = 100)
        val down = VirtualScrollMath.arrowStep(up = false, speedPercent = 100)
        assertTrue("expected positive arrowStep up, got $up", up > 0)
        assertTrue("expected negative arrowStep down, got $down", down < 0)
        assertEquals(-up, down)
    }
}
