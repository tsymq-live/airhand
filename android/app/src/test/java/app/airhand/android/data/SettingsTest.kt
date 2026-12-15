package app.airhand.android.data

import app.airhand.android.core.PhoneScreenMode
import app.airhand.android.data.AppLanguage
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SettingsTest {
    @Test fun languageFollowsSystemUnlessExplicitlyChosen() {
        assertEquals(AppLanguage.SYSTEM, Settings.parse(JSONObject()).language)
        assertEquals(AppLanguage.SYSTEM, Settings.parse(JSONObject().put("language", "unknown")).language)
        assertEquals(AppLanguage.ENGLISH, AppLanguage.of("en-US"))
        assertEquals(AppLanguage.CHINESE, AppLanguage.of("zh"))
        assertEquals(AppLanguage.CHINESE, AppLanguage.of("zh-CN"))
        for (language in AppLanguage.entries) {
            val saved = Settings(language = language).toJson()
            assertEquals(language, Settings.parse(saved).language)
            assertEquals(language != AppLanguage.SYSTEM, saved.has("language"))
        }
    }

    @Test
    fun viewOnlyIsOptInAndRemembered() {
        assertFalse(Settings.parse(JSONObject()).preferViewOnly)
        val viewer = Settings(preferViewOnly = true)
        assertEquals(viewer, Settings.parse(viewer.toJson()))
    }

    @Test
    fun localCursorIsOnByDefaultAndRemembered() {
        assertTrue(Settings().localCursor)
        assertTrue(Settings.parse(JSONObject().put("navKeys", false)).localCursor)
        val off = Settings(localCursor = false)
        assertFalse(Settings.parse(off.toJson()).localCursor)
        assertEquals(off, Settings.parse(off.toJson()))
    }

    @Test
    fun wheelPreferences() {
        val old = Settings.parse(JSONObject())
        assertFalse(old.reverseWheel)
        assertEquals(100, old.wheelSpeed)
        assertEquals(WheelMode.ADAPTIVE, old.wheelMode)
        assertFalse(old.smoothWheel)
        assertEquals(100, old.touchScrollSpeed)
        assertFalse(old.touchScrollFling)
        val custom = Settings(
            reverseWheel = true,
            wheelSpeed = 5,
            wheelMode = WheelMode.LINEAR,
            smoothWheel = true,
            touchScrollSpeed = 10,
            touchScrollFling = true,
        )
        assertEquals(custom, Settings.parse(custom.toJson()))
        assertEquals(100, Settings.parse(JSONObject().put("wheelSpeed", 0)).wheelSpeed)
        assertEquals(100, Settings.parse(JSONObject().put("touchScrollSpeed", 1)).touchScrollSpeed)
        assertEquals(600, Settings.parse(JSONObject().put("touchScrollSpeed", 600)).touchScrollSpeed)
    }

    @Test
    fun displayAndInteractionPreferences() {
        val def = Settings()
        assertFalse(def.showStats)
        assertFalse(def.autoRotate)
        assertEquals(PhoneScreenMode.OFF, def.matchPhoneScreen)
        assertFalse(def.doubleTapKeyboard)
        val parsedEmpty = Settings.parse(JSONObject())
        assertFalse(parsedEmpty.showStats)
        assertFalse(parsedEmpty.autoRotate)
        assertEquals(PhoneScreenMode.OFF, parsedEmpty.matchPhoneScreen)
        assertFalse(parsedEmpty.doubleTapKeyboard)
        val customLand = Settings(showStats = true, autoRotate = true, matchPhoneScreen = PhoneScreenMode.LANDSCAPE, doubleTapKeyboard = true)
        assertEquals(customLand, Settings.parse(customLand.toJson()))
        val customPort = Settings(matchPhoneScreen = PhoneScreenMode.PORTRAIT)
        assertEquals(customPort, Settings.parse(customPort.toJson()))
        assertEquals(PhoneScreenMode.LANDSCAPE, Settings.parse(JSONObject().put("matchPhoneScreen", true)).matchPhoneScreen)
        assertEquals(PhoneScreenMode.OFF, Settings.parse(JSONObject().put("matchPhoneScreen", false)).matchPhoneScreen)
    }

    @Test
    fun onScreenSessionControlsPreferences() {
        val def = Settings()
        assertFalse(def.floatingBall)
        assertTrue(def.virtualScrollbar)
        assertTrue(def.virtualMouseButtons)
        val parsedEmpty = Settings.parse(JSONObject())
        assertFalse(parsedEmpty.floatingBall)
        assertTrue(parsedEmpty.virtualScrollbar)
        assertTrue(parsedEmpty.virtualMouseButtons)
        val custom = Settings(
            floatingBall = true,
            virtualScrollbar = false,
            virtualMouseButtons = false,
        )
        assertEquals(custom, Settings.parse(custom.toJson()))
    }

    @Test
    fun trustedHostsRoundtripAndLegacyMigration() {
        val s = Settings(
            server = "B.Example.com:4433",
            trustedServer = "a.example.com:4433",
            trustedFp = "aa".repeat(32),
            trustedHosts = mapOf("a.example.com:4433" to "aa".repeat(32), "b.example.com:4433" to "bb".repeat(32)),
        )
        assertEquals("bb".repeat(32), s.learnedFp)
        assertEquals(s, Settings.parse(s.toJson()))
        val trusts = s.trustsJson()
        assertEquals("aa".repeat(32), trusts.getString("a.example.com:4433"))
        assertEquals("bb".repeat(32), trusts.getString("b.example.com:4433"))

        val legacy = JSONObject()
            .put("server", "Legacy.Host:4433")
            .put("trustedServer", "Legacy.Host:4433")
            .put("trustedFp", "cc".repeat(32))
        val migrated = Settings.parse(legacy)
        assertEquals("cc".repeat(32), migrated.learnedFp)
        assertEquals(mapOf("legacy.host:4433" to "cc".repeat(32)), migrated.trustedHosts)
    }

    @Test
    fun secretFileAesGcmRoundtripAndTamperRejection() {
        val kg = javax.crypto.KeyGenerator.getInstance("AES").apply { init(256) }
        val key = kg.generateKey()
        val plaintext = """{"code":123456,"secret":"s3cr3t"}"""
        val enc = SecretFile.encryptWithKey(plaintext, key)
        assertTrue(enc.startsWith("AHK1:"))
        assertEquals(plaintext, SecretFile.decryptWithKey(enc, key))

        val tampered = enc.dropLast(1) + if (enc.last() == '0') '1' else '0'
        assertEquals(null, SecretFile.decryptWithKey(tampered, key))
        assertEquals(null, SecretFile.decryptWithKey("not-encrypted", key))
    }

    @Test
    fun tvDefaultsToAutoCropAndKeepsSavedModes() {
        assertEquals(ScaleMode.AUTO, Settings().tvScale)
        assertEquals(ScaleMode.AUTO, Settings.parse(JSONObject()).tvScale)
        assertEquals(ScaleMode.AUTO, Settings.parse(JSONObject().put("tvScale", "unknown")).tvScale)
        assertEquals(ScaleMode.FIT, Settings.parse(JSONObject().put("tvScale", "fit")).tvScale)
        for (mode in ScaleMode.entries) {
            assertEquals(mode, Settings.parse(Settings(tvScale = mode).toJson()).tvScale)
        }
        assertEquals("auto", DevicePrefs.parse(JSONObject().put("tvScale", "auto"))?.tvScale)
    }
}
