package app.airhand.android.ui.session

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ScreenOrientationTest {
    @Test
    fun landscapeUntilTheRemotePictureIsKnown() {
        assertTrue(ScreenOrientation().landscape)
    }

    @Test
    fun followsTheRemotePicture() {
        val o = ScreenOrientation()
        o.remote(1080, 2400)
        assertFalse(o.landscape)
        o.remote(2400, 1080)
        assertTrue(o.landscape)
        o.remote(1000, 1000)
        assertTrue(o.landscape)
    }

    @Test
    fun ignoresEmptySizes() {
        val o = ScreenOrientation()
        o.remote(1080, 2400)
        o.remote(0, 0)
        assertFalse(o.landscape)
    }

    @Test
    fun theMenuSwitchesToTheOtherOrientation() {
        val o = ScreenOrientation()
        o.toggle()
        assertFalse(o.landscape)
        o.toggle()
        assertTrue(o.landscape)
    }

    @Test
    fun theChoiceStaysWhileTheRemoteKeepsItsOrientation() {
        val o = ScreenOrientation()
        o.remote(1920, 1080)
        o.toggle()
        o.remote(1280, 720)
        assertFalse(o.landscape)
    }

    @Test
    fun followsTheRemoteAgainWhenItRotates() {
        val o = ScreenOrientation()
        o.remote(1080, 2400)
        o.toggle()
        assertTrue(o.landscape)
        o.remote(2400, 1080)
        assertTrue(o.landscape)
        o.remote(1080, 2400)
        assertFalse(o.landscape)
    }
}
