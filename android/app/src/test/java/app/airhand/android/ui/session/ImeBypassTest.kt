package app.airhand.android.ui.session

import android.view.KeyEvent
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ImeBypassTest {
    private val b = ShortcutKeys()

    private fun down(keyCode: Int, shortcut: Boolean, repeatCount: Int = 0): Boolean =
        b.early(keyCode, true, shortcut).also { if (it) b.sent(keyCode, repeatCount) }

    private fun up(keyCode: Int): Boolean = b.handle(1, keyCode, KeyEvent.ACTION_UP, 0, 0, system = false) { true }

    @Test
    fun ctrlCGoesFirstEvenWhenCtrlIsReleasedFirst() {
        assertTrue(down(KeyEvent.KEYCODE_CTRL_LEFT, true))
        assertTrue(down(KeyEvent.KEYCODE_C, true))
        assertTrue(up(KeyEvent.KEYCODE_CTRL_LEFT))
        assertTrue(up(KeyEvent.KEYCODE_C))
    }

    @Test
    fun shiftStaysWithTheIme() {
        assertFalse(down(KeyEvent.KEYCODE_SHIFT_LEFT, false))
        assertFalse(up(KeyEvent.KEYCODE_SHIFT_LEFT))
    }

    @Test
    fun repeatsDontMoveTheRelease() {
        assertFalse(down(KeyEvent.KEYCODE_A, false))
        assertTrue(down(KeyEvent.KEYCODE_CTRL_LEFT, true))
        assertTrue(down(KeyEvent.KEYCODE_A, true, repeatCount = 3))
        assertFalse(up(KeyEvent.KEYCODE_A))
        assertTrue(up(KeyEvent.KEYCODE_CTRL_LEFT))
    }

    @Test
    fun focusLossForgetsKeys() {
        assertTrue(down(KeyEvent.KEYCODE_META_LEFT, true))
        b.clear()
        assertFalse(up(KeyEvent.KEYCODE_META_LEFT))
    }
}
