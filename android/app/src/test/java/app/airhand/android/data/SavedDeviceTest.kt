package app.airhand.android.data

import app.airhand.android.core.Codec
import app.airhand.android.core.PhoneScreenMode
import app.airhand.android.core.Quality
import app.airhand.android.core.VirtualDisplayRes
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SavedDeviceTest {
    @Test
    fun ctrlCommandSwapIsOffByDefaultAndRemembered() {
        val old = SavedDevice.parse(JSONObject().put("code", "482913").put("hostOs", "macOS"))
        assertFalse(old.swapCtrlCommand)
        assertNull(old.effectivePrefs())
        val on = old.copy(swapCtrlCommand = true)
        assertEquals(on, SavedDevice.parse(on.toJson()))
        assertEquals(true, on.effectivePrefs()?.swapCtrlCommand)
    }

    @Test
    fun qualityParseValidatesBoundsAndCodec() {
        val valid = Quality.parse(
            JSONObject()
                .put("fps", 60)
                .put("bitrateKbps", 8000)
                .put("maxShort", 1080)
                .put("adaptive", false)
                .put("codec", "av1"),
        )
        assertEquals(Quality(fps = 60, kbps = 8000, maxShort = 1080, adaptive = false, codec = Codec.AV1), valid)
        assertNull(Quality.parse(JSONObject().put("fps", 0).put("bitrateKbps", 4000).put("maxShort", 1080)))
        assertNull(Quality.parse(JSONObject().put("fps", 60).put("bitrateKbps", 50).put("maxShort", 1080)))
    }

    @Test
    fun devicePrefsRoundTripMergeAndPatchCloudJson() {
        val prefs = DevicePrefs(
            privacy = true,
            audio = false,
            avSync = true,
            gamepad = false,
            quality = Quality(fps = 60, kbps = 16000, maxShort = 1440, adaptive = true, codec = Codec.H265),
            codec = "h265",
            swapCtrlCommand = true,
            displayName = "DISPLAY2",
            touchMode = "touch",
            tvScale = "fill",
            updatedAt = 2000L,
        )
        val parsed = DevicePrefs.parse(prefs.toJson())
        assertEquals(prefs, parsed)

        val local = DevicePrefs(privacy = true, audio = false, codec = "av1", updatedAt = 1500L)
        val cloud = DevicePrefs(privacy = false, avSync = true, touchMode = "trackpad", updatedAt = 2500L)
        val merged = DevicePrefs.merge(local, cloud)!!
        assertEquals(false, merged.privacy)
        assertEquals(false, merged.audio)
        assertEquals(true, merged.avSync)
        assertEquals("av1", merged.codec)
        assertEquals("trackpad", merged.touchMode)
        assertEquals(2500L, merged.updatedAt)

        val existingCloud = JSONObject()
            .put("note", "office mac")
            .put("mouse", "relative")
            .put("mic", true)
            .put("zoom", 1.5)
            .put("privacy", false)
        val patched = DevicePrefs.patchCloudJson(existingCloud, prefs)
        assertEquals("office mac", patched.getString("note"))
        assertEquals("relative", patched.getString("mouse"))
        assertTrue(patched.getBoolean("mic"))
        assertEquals(1.5, patched.getDouble("zoom"), 0.001)
        assertTrue(patched.getBoolean("privacy"))
        assertEquals("DISPLAY2", patched.getString("displayName"))
        assertEquals("fill", patched.getString("tvScale"))
    }

    @Test
    fun virtualDisplayAndClipboardSyncPrefsTest() {
        assertEquals(1920 to 1080, VirtualDisplayRes.sanitize(1921, 1081))
        assertEquals(640 to 4320, VirtualDisplayRes.sanitize(300, 9999))
        assertNull(VirtualDisplayRes.sanitize(0, 1080))
        assertEquals(0 to 0, VirtualDisplayRes.clamp(0, 1080))

        val raw = JSONObject()
            .put("virtualDisplay", true)
            .put("virtualWidth", 2561)
            .put("virtualHeight", 1441)
            .put("clipboardSync", false)
            .put("updatedAt", 1000L)
        val parsed = DevicePrefs.parse(raw)!!
        assertEquals(true, parsed.virtualDisplay)
        assertEquals(2560, parsed.virtualWidth)
        assertEquals(1440, parsed.virtualHeight)
        assertEquals(false, parsed.clipboardSync)
        assertEquals(parsed, DevicePrefs.parse(parsed.toJson()))

        val olderWithCustom = DevicePrefs(virtualDisplay = true, virtualWidth = 1920, virtualHeight = 1080, updatedAt = 100L)
        val newerAuto = DevicePrefs(virtualDisplay = true, updatedAt = 200L)
        val mergedAuto = DevicePrefs.merge(olderWithCustom, newerAuto)!!
        assertEquals(true, mergedAuto.virtualDisplay)
        assertNull(mergedAuto.virtualWidth)
        assertNull(mergedAuto.virtualHeight)

        val newerLegacy = DevicePrefs(audio = false, updatedAt = 300L)
        val mergedLegacy = DevicePrefs.merge(olderWithCustom, newerLegacy)!!
        assertEquals(true, mergedLegacy.virtualDisplay)
        assertEquals(1920, mergedLegacy.virtualWidth)
        assertEquals(1080, mergedLegacy.virtualHeight)
        assertEquals(false, mergedLegacy.audio)

        val existing = JSONObject()
            .put("note", "keep")
            .put("virtualDisplay", true)
            .put("virtualWidth", 1920)
            .put("virtualHeight", 1080)
        val patchedAuto = DevicePrefs.patchCloudJson(existing, DevicePrefs(virtualDisplay = true, clipboardSync = false, updatedAt = 9000L))
        assertEquals("keep", patchedAuto.getString("note"))
        assertTrue(patchedAuto.getBoolean("virtualDisplay"))
        assertFalse(patchedAuto.has("virtualWidth"))
        assertFalse(patchedAuto.has("virtualHeight"))
        assertFalse(patchedAuto.getBoolean("clipboardSync"))
    }

    @Test
    fun virtualMatchScreenPrefDoesNotOverwriteDesktopVirtualDisplayPrefs() {
        val def = DevicePrefs()
        assertNull(def.virtualMatchScreen)
        assertTrue(def.isEmpty())

        val pref = DevicePrefs(virtualMatchScreen = PhoneScreenMode.PORTRAIT, updatedAt = 500L)
        assertFalse(pref.isEmpty())
        val roundtrip = DevicePrefs.parse(pref.toJson())!!
        assertEquals(PhoneScreenMode.PORTRAIT, roundtrip.virtualMatchScreen)
        assertNull(roundtrip.virtualDisplay)
        assertNull(roundtrip.virtualWidth)
        assertNull(roundtrip.virtualHeight)

        val legacyBool = DevicePrefs.parse(JSONObject().put("virtualMatchScreen", true))!!
        assertEquals(PhoneScreenMode.LANDSCAPE, legacyBool.virtualMatchScreen)

        val desktop = DevicePrefs(
            virtualDisplay = true,
            virtualWidth = 2560,
            virtualHeight = 1440,
            updatedAt = 100L,
        )
        val merged = DevicePrefs.merge(desktop, DevicePrefs(virtualMatchScreen = PhoneScreenMode.LANDSCAPE, updatedAt = 200L))!!
        assertEquals(true, merged.virtualDisplay)
        assertEquals(2560, merged.virtualWidth)
        assertEquals(1440, merged.virtualHeight)
        assertEquals(PhoneScreenMode.LANDSCAPE, merged.virtualMatchScreen)

        val patched = DevicePrefs.patchCloudJson(
            desktop.toJson(),
            DevicePrefs(virtualMatchScreen = PhoneScreenMode.OFF, updatedAt = 300L),
        )
        assertTrue(patched.getBoolean("virtualDisplay"))
        assertEquals(2560, patched.getInt("virtualWidth"))
        assertEquals(1440, patched.getInt("virtualHeight"))
        assertEquals("off", patched.getString("virtualMatchScreen"))
    }

    @Test
    fun virtualDisplayScreenResolutionOrientAndFitScreen() {
        assertEquals(2400 to 1080, app.airhand.android.core.VirtualDisplayRes.orient(1080, 2400, landscape = true))
        assertEquals(1080 to 2400, app.airhand.android.core.VirtualDisplayRes.orient(2400, 1080, landscape = false))
        assertEquals(1080 to 2400, app.airhand.android.core.VirtualDisplayRes.fitScreen(1080, 2400))
        assertEquals(2400 to 1080, app.airhand.android.core.VirtualDisplayRes.fitScreen(2400, 1080))
        val odd = app.airhand.android.core.VirtualDisplayRes.fitScreen(2555, 1179)!!
        assertTrue(odd.first % 2 == 0 && odd.second % 2 == 0)
        assertTrue(odd.first in 640..7680 && odd.second in 480..4320)
        val huge = app.airhand.android.core.VirtualDisplayRes.fitScreen(3000, 6000)!!
        assertTrue(huge.first % 2 == 0 && huge.second % 2 == 0)
        assertTrue(huge.first in 640..7680 && huge.second in 480..4320)
        val tiny = app.airhand.android.core.VirtualDisplayRes.fitScreen(320, 480)!!
        assertTrue(tiny.first % 2 == 0 && tiny.second % 2 == 0)
        assertTrue(tiny.first in 640..7680 && tiny.second in 480..4320)
    }

    @Test
    fun savedDeviceRoundTripPreservesIndependentPerDevicePrefs() {
        val dev = SavedDevice(
            code = "123456",
            alias = "Mac Studio",
            hostName = "studio",
            hostOs = "macOS",
            lastUsed = 12345L,
            swapCtrlCommand = true,
            prefs = DevicePrefs(
                privacy = true,
                audio = false,
                codec = "",
                swapCtrlCommand = true,
                touchMode = "trackpad",
                updatedAt = 9999L,
            ),
        )
        val restored = SavedDevice.parse(dev.toJson())
        assertNotNull(restored.prefs)
        assertEquals(dev, restored)
    }
}
