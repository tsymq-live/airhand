package app.airhand.android.ui.session

import app.airhand.android.core.OsKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ScreenOrientationTest {
    @Test
    fun computersAndUnknownDefaultToLandscape() {
        assertTrue(ScreenOrientation().landscape)
        assertTrue(ScreenOrientation(OsKind.UNKNOWN).landscape)
        assertTrue(ScreenOrientation(OsKind.WINDOWS).landscape)
        assertTrue(ScreenOrientation(OsKind.MAC).landscape)
        assertTrue(ScreenOrientation(OsKind.LINUX).landscape)
    }

    @Test
    fun phonesDefaultToPortrait() {
        assertFalse(ScreenOrientation(OsKind.ANDROID).landscape)
        assertFalse(ScreenOrientation(OsKind.IOS).landscape)
    }

    @Test
    fun remoteOsUpdatesDefaultUntilUserManuallyRotates() {
        val o = ScreenOrientation()
        o.remoteOs(OsKind.UNKNOWN)
        assertTrue(o.landscape)
        o.remoteOs(OsKind.ANDROID)
        assertFalse(o.landscape)
        o.remoteOs(OsKind.UNKNOWN)
        assertFalse(o.landscape)
        o.remoteOs(OsKind.WINDOWS)
        assertTrue(o.landscape)
    }

    @Test
    fun manualToggleLocksOrientationAgainstSubsequentRemoteOsUpdates() {
        val o = ScreenOrientation(OsKind.WINDOWS)
        assertNull(o.chosen)
        o.toggle()
        assertEquals(false, o.chosen)
        assertFalse(o.landscape)

        o.remoteOs(OsKind.WINDOWS)
        assertFalse(o.landscape)
        o.remoteOs(OsKind.ANDROID)
        assertFalse(o.landscape)

        o.toggle()
        assertEquals(true, o.chosen)
        assertTrue(o.landscape)
    }

    @Test
    fun toggleWithExplicitCurrentAndClearChoice() {
        val o = ScreenOrientation(OsKind.ANDROID)
        o.toggle(currentLandscape = false)
        assertEquals(true, o.chosen)
        assertTrue(o.landscape)

        o.clearChoice()
        assertNull(o.chosen)
        assertFalse(o.landscape)

        o.set(true)
        assertEquals(true, o.chosen)
        assertTrue(o.landscape)
        o.set(false)
        assertEquals(false, o.chosen)
        assertFalse(o.landscape)
    }
}
