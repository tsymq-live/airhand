package app.airhand.android.data

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AccountStoreTest {
    @Test
    fun parseSessionBindingAndDevicesHandlesNullJsonValues() {
        val sessJson = JSONObject()
            .put("token", "ahs_tok")
            .put("apiUrl", JSONObject.NULL)
            .put("server", "relay.example.com:4433")
            .put(
                "user",
                JSONObject()
                    .put("id", "u1")
                    .put("username", "alice")
                    .put("displayName", JSONObject.NULL)
                    .put("role", "user")
                    .put("disabled", false)
                    .put("hasPassword", true),
            )
        val session = AccountSession.parse(sessJson)!!
        assertEquals("ahs_tok", session.token)
        assertNull(session.apiUrl)
        assertEquals("alice", session.user.label)

        val binding = HostBinding.parse(
            JSONObject()
                .put("deviceId", "d1")
                .put("deviceToken", "ahd_dev")
                .put("ownerUserId", "u1")
                .put("hostKey", "abcd")
                .put("server", "relay.example.com:4433"),
        )!!
        assertEquals("d1", binding.deviceId)
        assertEquals("ahd_dev", binding.deviceToken)

        val snap = CloudSnapshot.parse(
            JSONObject()
                .put(
                    "ownedDevices",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "d1")
                            .put("code", 123456)
                            .put("hostname", "Workstation")
                            .put("os", "windows")
                            .put("alias", JSONObject.NULL)
                            .put("groupId", JSONObject.NULL)
                            .put("hostKey", "abcd")
                            .put("online", true)
                            .put("activeSessions", 1)
                            .put("liveName", "Workstation Live")
                            .put("liveOs", "Windows 11")
                            .put("lastSeenAt", 1700000000L),
                    ),
                )
                .put(
                    "savedDevices",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "s1")
                            .put("groupId", "g1")
                            .put("code", 654321)
                            .put("alias", "")
                            .put("hostName", "Mac Mini")
                            .put("hostOs", "macos")
                            .put("hostKey", "ef01")
                            .put("resumeToken", JSONArray((0 until 16).toList()))
                            .put("updatedAt", 1700000001L),
                    ),
                )
                .put(
                    "groups",
                    JSONArray()
                        .put(JSONObject().put("id", "g2").put("name", "Lab").put("sortOrder", 2).put("createdAt", 20L))
                        .put(JSONObject().put("id", "g1").put("name", "Home").put("sortOrder", 1).put("createdAt", 10L)),
                ),
        )

        assertEquals(1, snap.ownedDevices.size)
        assertNull(snap.ownedDevices[0].alias)
        assertNull(snap.ownedDevices[0].groupId)
        assertEquals("123456", snap.ownedDevices[0].code)
        assertEquals("Workstation Live", snap.ownedDevices[0].label)

        assertEquals("654321", snap.savedDevices[0].code)
        assertEquals("000102030405060708090a0b0c0d0e0f", snap.savedDevices[0].resume)
        assertEquals(listOf("g1", "g2"), snap.groups.map { it.id })

        val updated = snap.applyDeviceStatus("d1", "123456", online = false, name = "", os = "")
        assertFalse(updated.ownedDevices[0].online)
        assertNull(updated.ownedDevices[0].liveName)
        assertEquals("Workstation", updated.ownedDevices[0].label)
        assertTrue(updated.applyDeviceStatus("d1", "123456", online = true, name = "Studio", os = "Windows").ownedDevices[0].online)
    }

    @Test
    fun parseDevicePrefsOnOwnedAndSavedDevices() {
        val snap = CloudSnapshot.parse(
            JSONObject()
                .put(
                    "ownedDevices",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "d1")
                            .put("code", 111222)
                            .put("hostname", "Owned-Box")
                            .put("os", "windows")
                            .put(
                                "prefs",
                                JSONObject()
                                    .put("privacy", true)
                                    .put("audio", false)
                                    .put("codec", "av1")
                                    .put("note", "keep-me")
                                    .put("updatedAt", 5000L),
                            ),
                    ),
                )
                .put(
                    "savedDevices",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "s1")
                            .put("code", 333444)
                            .put("alias", "Friend")
                            .put("hostName", "Friend-PC")
                            .put("hostOs", "macos")
                            .put("hostKey", "abcd")
                            .put(
                                "prefs",
                                JSONObject()
                                    .put("touchMode", "touch")
                                    .put("swapCtrlCommand", true)
                                    .put("tvScale", "stretch")
                                    .put("updatedAt", 6000L),
                            ),
                    ),
                ),
        )
        val ownedPrefs = snap.ownedDevices[0].parsedPrefs()!!
        assertTrue(ownedPrefs.privacy == true)
        assertFalse(ownedPrefs.audio!!)
        assertEquals("av1", ownedPrefs.codec)
        assertEquals(5000L, ownedPrefs.updatedAt)
        assertEquals("keep-me", snap.ownedDevices[0].prefsObject()!!.getString("note"))

        val savedPrefs = snap.savedDevices[0].parsedPrefs()!!
        assertEquals("touch", savedPrefs.touchMode)
        assertEquals(true, savedPrefs.swapCtrlCommand)
        assertEquals("stretch", savedPrefs.tvScale)
        assertEquals(6000L, savedPrefs.updatedAt)
    }

    @Test
    fun accountAuthRulesValidationAndModeNormalization() {
        assertTrue(AccountAuthRules.isValidUsername("alice_01"))
        assertTrue(AccountAuthRules.isValidUsername("a.b-c"))
        assertFalse(AccountAuthRules.isValidUsername("_alice"))
        assertFalse(AccountAuthRules.isValidUsername("ab"))
        assertFalse(AccountAuthRules.isValidUsername("user@name"))

        assertFalse(AccountAuthRules.isValidPassword("1234567"))
        assertTrue(AccountAuthRules.isValidPassword("12345678"))
        assertFalse(AccountAuthRules.isValidPassword("x".repeat(129)))

        assertEquals("invite", AccountAuthRules.normalizeRegistrationMode("invite"))
        assertEquals("invite", AccountAuthRules.normalizeRegistrationMode("invite_only"))
        assertEquals("admin_only", AccountAuthRules.normalizeRegistrationMode("admin_only"))
        assertEquals("admin_only", AccountAuthRules.normalizeRegistrationMode("closed"))
        assertEquals("open", AccountAuthRules.normalizeRegistrationMode("open"))
        assertEquals("open", AccountAuthRules.normalizeRegistrationMode(null))

        assertTrue(AccountAuthRules.isValidEmail("alice@example.com"))
        assertFalse(AccountAuthRules.isValidEmail("invalid"))
        assertFalse(AccountAuthRules.isValidEmail("a@b"))
        assertFalse(AccountAuthRules.isValidEmail("a b@example.com"))
    }

    @Test
    fun parseServerInfoEmailAndLoginChallenge() {
        val info = ServerInfo.parse(
            JSONObject()
                .put("needsSetup", false)
                .put("registrationMode", "open")
                .put(
                    "email",
                    JSONObject()
                        .put("configured", true)
                        .put("verifyOnRegister", true)
                        .put("verifyOnLogin", true)
                        .put("passwordResetEnabled", true),
                ),
        )
        assertTrue(info.email.configured)
        assertTrue(info.email.verifyOnRegister)
        assertTrue(info.email.verifyOnLogin)
        assertTrue(info.email.passwordResetEnabled)

        val challenge = LoginChallenge.parse(
            JSONObject()
                .put("requiresEmailVerification", true)
                .put("challengeToken", "chal_123")
                .put("maskedEmail", "a***@example.com")
                .put("needsEmailBinding", false)
                .put("expiresInSecs", 600L)
                .put("cooldownSecs", 60L),
        )
        assertTrue(challenge.requiresEmailVerification)
        assertEquals("chal_123", challenge.challengeToken)
        assertEquals("a***@example.com", challenge.maskedEmail)
        assertFalse(challenge.needsEmailBinding)
        assertEquals(60L, challenge.cooldownSecs)

        val user = AccountUser.parse(
            JSONObject()
                .put("id", "u9")
                .put("username", "mia")
                .put("email", "mia@example.com")
                .put("emailVerified", true),
        )
        assertEquals("mia@example.com", user.email)
        assertTrue(user.emailVerified)
    }

    @Test
    fun localDeviceIdentityMatchesByIdKeyAndCode() {
        val local = LocalDeviceIdentity(deviceId = "dev-self", code = "482913", hostKey = "AA11BB22")

        assertTrue(local.matches(deviceId = "dev-self", code = "000000", hostKey = null))
        assertTrue(local.matches(deviceId = "other-id", code = "999999", hostKey = "aa11bb22"))
        assertTrue(local.matches(deviceId = null, code = "482913", hostKey = "cc33"))
        assertFalse(local.matches(deviceId = null, code = "123456", hostKey = "cc33"))

        val partial = LocalDeviceIdentity(deviceId = "", code = "000000", hostKey = "")
        assertFalse(partial.matches(deviceId = "", code = "000000", hostKey = ""))
        assertFalse(partial.matches(deviceId = "dev-other", code = "482913", hostKey = "aa11bb22"))
    }

    @Test
    fun hashAndroidMachineIdProducesStableDigest() {
        assertNull(hashAndroidMachineId(byteArrayOf()))
        val a = hashAndroidMachineId("widevine-unique-id-1".toByteArray(Charsets.UTF_8))
        val b = hashAndroidMachineId("widevine-unique-id-1".toByteArray(Charsets.UTF_8))
        val c = hashAndroidMachineId("widevine-unique-id-2".toByteArray(Charsets.UTF_8))
        assertEquals(a, b)
        assertEquals(64, a?.length)
        assertNotEquals(a, c)
    }

    @Test
    fun shouldAutoBindHostHandlesSignedOutMatchingAndMismatchCases() {
        val sess = AccountSession(
            token = "ahs_tok",
            apiUrl = null,
            server = "relay.example.com:4433",
            user = AccountUser(id = "u1", username = "alice", displayName = "Alice", role = "user"),
        )
        val matchingBinding = HostBinding(
            deviceId = "d1",
            deviceToken = "ahd_dev",
            ownerUserId = "u1",
            hostKey = "hk1",
            server = "relay.example.com:4433",
        )

        assertFalse(shouldAutoBindHost(null, null, "relay.example.com:4433", force = false))
        assertFalse(shouldAutoBindHost(null, null, "relay.example.com:4433", force = true))
        assertFalse(shouldAutoBindHost(sess, null, "other.example.com:4433", force = true))

        assertTrue(shouldAutoBindHost(sess, null, "relay.example.com:4433", force = false))
        assertFalse(shouldAutoBindHost(sess, matchingBinding, "relay.example.com:4433", force = false))
        assertTrue(shouldAutoBindHost(sess, matchingBinding, "relay.example.com:4433", force = true))

        assertTrue(shouldAutoBindHost(sess, matchingBinding.copy(deviceId = ""), "relay.example.com:4433", force = false))
        assertTrue(shouldAutoBindHost(sess, matchingBinding.copy(ownerUserId = "u2"), "relay.example.com:4433", force = false))
        assertTrue(shouldAutoBindHost(sess, matchingBinding.copy(server = "other.example.com:4433"), "relay.example.com:4433", force = false))
    }

    @Test
    fun buildOauthUrlUsesTicketIdAndOmitsPollSecret() {
        val url = AccountManager.buildOauthUrl("https://auth.example.com:8443/", "github", "tkt+123/45")
        assertEquals(
            "https://auth.example.com:8443/api/auth/oauth/github/start?ticketId=tkt%2B123%2F45",
            url,
        )
        assertFalse(url.contains("poll_secret"))
        assertFalse(url.contains("?ticket="))
    }

    @Test
    fun mergeUnifiedDevicesDeduplicatesFiltersSelfAndMatchesGroups() {
        val selfOwned = OwnedDevice(
            id = "own-self",
            code = "100001",
            hostName = "Pixel",
            hostOs = "Android",
            alias = null,
            groupId = null,
            hostKey = "AA11",
            online = true,
            activeSessions = 0,
            liveName = null,
            liveOs = null,
            lastSeenAt = 1L,
        )
        val ownedMac = OwnedDevice(
            id = "own-mac",
            code = "200002",
            hostName = "MacBook",
            hostOs = "macOS",
            alias = null,
            groupId = "grp-work",
            hostKey = "BB22",
            online = true,
            activeSessions = 0,
            liveName = null,
            liveOs = null,
            lastSeenAt = 2L,
        )
        val savedDupByCode = CloudSavedDevice(
            id = "sav-dup-code",
            groupId = null,
            code = "200002",
            alias = "",
            hostName = "DupCode",
            hostOs = "macOS",
            hostKey = "CC33",
            resume = null,
            updatedAt = 3L,
        )
        val savedDupByKey = CloudSavedDevice(
            id = "sav-dup-key",
            groupId = null,
            code = "300003",
            alias = "",
            hostName = "DupKey",
            hostOs = "macOS",
            hostKey = "bb22",
            resume = null,
            updatedAt = 4L,
        )
        val savedUnique = CloudSavedDevice(
            id = "sav-linux",
            groupId = null,
            code = "400004",
            alias = "",
            hostName = "Linux-Box",
            hostOs = "Linux",
            hostKey = "DD44",
            resume = null,
            updatedAt = 5L,
        )
        val localSelf = SavedDevice(code = "100001", hostName = "Self", hostOs = "Android", hostKey = "aa11")
        val localDupCode = SavedDevice(code = "400004", hostName = "DupLocal", hostOs = "Linux", hostKey = "EE55")
        val localDupKey = SavedDevice(code = "500005", hostName = "DupKeyLocal", hostOs = "macOS", hostKey = "dd44")
        val localUnique = SavedDevice(code = "600006", hostName = "Win-PC", hostOs = "Windows", hostKey = "FF66")

        val cloud = CloudSnapshot(
            ownedDevices = listOf(selfOwned, ownedMac),
            savedDevices = listOf(savedDupByCode, savedDupByKey, savedUnique),
            groups = listOf(DeviceGroup("grp-work", "Work", 0, 1L)),
        )
        val localDevices = listOf(localSelf, localDupCode, localDupKey, localUnique)
        val identity = LocalDeviceIdentity(deviceId = "own-self", code = "100001", hostKey = "aa11")

        // Signed-in: Owned -> CloudSaved -> Local, deduplicated by code and case-insensitive hostKey, excluding self
        val merged = mergeUnifiedDevices(
            signedIn = true,
            cloud = cloud,
            localDevices = localDevices,
            localIdentity = identity,
        )
        assertEquals(
            listOf("owned-own-mac", "csaved-sav-linux", "local-600006"),
            merged.map { it.key },
        )

        // Signed-out: ignores cloud devices and returns only non-self local devices
        val signedOut = mergeUnifiedDevices(
            signedIn = false,
            cloud = cloud,
            localDevices = localDevices,
            localIdentity = identity,
        )
        assertEquals(
            listOf("local-400004", "local-500005", "local-600006"),
            signedOut.map { it.key },
        )

        // Group filtering: null = All, UNGROUPED_DEVICE_FILTER = ungrouped cloud + local, specific group = matching group
        assertEquals(3, merged.count { it.matchesGroupFilter(null) })
        assertEquals(
            listOf("csaved-sav-linux", "local-600006"),
            merged.filter { it.matchesGroupFilter(UNGROUPED_DEVICE_FILTER) }.map { it.key },
        )
        assertEquals(
            listOf("owned-own-mac"),
            merged.filter { it.matchesGroupFilter("grp-work") }.map { it.key },
        )
    }
}
