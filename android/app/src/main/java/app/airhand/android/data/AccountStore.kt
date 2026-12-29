package app.airhand.android.data

import android.content.Context
import android.util.AtomicFile
import app.airhand.android.controller.ControllerClient
import app.airhand.android.controller.Resume
import app.airhand.android.core.Code
import app.airhand.android.core.Native
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeout
import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
import java.io.File
import java.net.URLEncoder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

internal fun JSONObject.optStr(key: String): String =
    if (!has(key) || isNull(key)) "" else optString(key, "")

internal fun JSONObject.optStrOrNull(key: String): String? =
    if (!has(key) || isNull(key)) null else optString(key, "").takeIf { it.isNotEmpty() }

internal fun parseCodeString(o: JSONObject): String = when (val c = o.opt("code")) {
    is Number -> "%06d".format(c.toInt())
    is String -> c.filter(Char::isDigit).let { if (it.length == 6) it else c }
    else -> ""
}

internal fun hashAndroidMachineId(raw: ByteArray): String? {
    if (raw.isEmpty()) return null
    val digest = java.security.MessageDigest.getInstance("SHA-256").apply {
        update("airhand-machine-id:v1:android:".toByteArray(Charsets.UTF_8))
        update(raw)
    }.digest()
    return digest.joinToString("") { "%02x".format(it) }
}

data class AccountUser(
    val id: String,
    val username: String,
    val displayName: String,
    val role: String,
    val disabled: Boolean = false,
    val hasPassword: Boolean = true,
    val email: String = "",
    val emailVerified: Boolean = false,
) {
    val label: String get() = displayName.takeIf { it.isNotBlank() } ?: username

    fun toJson(): JSONObject = JSONObject()
        .put("id", id)
        .put("username", username)
        .put("displayName", displayName)
        .put("role", role)
        .put("disabled", disabled)
        .put("hasPassword", hasPassword)
        .put("email", email)
        .put("emailVerified", emailVerified)

    companion object {
        fun parse(o: JSONObject): AccountUser = AccountUser(
            id = o.optStr("id"),
            username = o.optStr("username"),
            displayName = o.optStr("displayName"),
            role = o.optStr("role").ifBlank { "user" },
            disabled = o.optBoolean("disabled", false),
            hasPassword = o.optBoolean("hasPassword", true),
            email = o.optStr("email"),
            emailVerified = o.optBoolean("emailVerified", false),
        )
    }
}

data class AccountSession(
    val token: String,
    val apiUrl: String?,
    val server: String,
    val user: AccountUser,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("token", token)
        .put("apiUrl", apiUrl ?: JSONObject.NULL)
        .put("server", server)
        .put("user", user.toJson())

    companion object {
        fun parse(o: JSONObject): AccountSession? {
            val token = o.optStr("token")
            val userObj = o.optJSONObject("user") ?: return null
            if (token.isBlank()) return null
            return AccountSession(
                token = token,
                apiUrl = o.optStrOrNull("apiUrl"),
                server = o.optStr("server"),
                user = AccountUser.parse(userObj),
            )
        }
    }
}

data class HostBinding(
    val deviceId: String,
    val deviceToken: String,
    val ownerUserId: String,
    val hostKey: String,
    val server: String = "",
) {
    fun toJson(): JSONObject = JSONObject()
        .put("deviceId", deviceId)
        .put("deviceToken", deviceToken)
        .put("ownerUserId", ownerUserId)
        .put("hostKey", hostKey)
        .put("server", server)

    companion object {
        fun parse(o: JSONObject): HostBinding? {
            val deviceId = o.optStr("deviceId")
            val deviceToken = o.optStr("deviceToken")
            if (deviceId.isBlank() || deviceToken.isBlank()) return null
            return HostBinding(
                deviceId = deviceId,
                deviceToken = deviceToken,
                ownerUserId = o.optStr("ownerUserId"),
                hostKey = o.optStr("hostKey"),
                server = o.optStr("server"),
            )
        }
    }
}

data class OAuthProviders(
    val google: Boolean = false,
    val github: Boolean = false,
    val wechat: Boolean = false,
) {
    val any: Boolean get() = google || github || wechat

    companion object {
        fun parse(o: JSONObject?): OAuthProviders = if (o == null) OAuthProviders() else OAuthProviders(
            google = o.optBoolean("google", false),
            github = o.optBoolean("github", false),
            wechat = o.optBoolean("wechat", false),
        )
    }
}

data class EmailAuthStatus(
    val configured: Boolean = false,
    val verifyOnRegister: Boolean = false,
    val verifyOnLogin: Boolean = false,
    val passwordResetEnabled: Boolean = false,
) {
    companion object {
        fun parse(o: JSONObject?): EmailAuthStatus = if (o == null) EmailAuthStatus() else EmailAuthStatus(
            configured = o.optBoolean("configured", false),
            verifyOnRegister = o.optBoolean("verifyOnRegister", false),
            verifyOnLogin = o.optBoolean("verifyOnLogin", false),
            passwordResetEnabled = o.optBoolean("passwordResetEnabled", false),
        )
    }
}

data class LoginChallenge(
    val requiresEmailVerification: Boolean,
    val challengeToken: String,
    val maskedEmail: String = "",
    val needsEmailBinding: Boolean = false,
    val expiresInSecs: Long = 600L,
    val cooldownSecs: Long = 60L,
) {
    companion object {
        fun parse(o: JSONObject): LoginChallenge = LoginChallenge(
            requiresEmailVerification = o.optBoolean("requiresEmailVerification", false),
            challengeToken = o.optStr("challengeToken"),
            maskedEmail = o.optStr("maskedEmail"),
            needsEmailBinding = o.optBoolean("needsEmailBinding", false),
            expiresInSecs = o.optLong("expiresInSecs", 600L),
            cooldownSecs = o.optLong("cooldownSecs", 60L),
        )
    }
}

sealed class LoginResult {
    data class SignedIn(val session: AccountSession) : LoginResult()
    data class Challenge(val challenge: LoginChallenge) : LoginResult()
}

data class SendEmailCodeResult(
    val ok: Boolean = true,
    val expiresInSecs: Long = 600L,
    val cooldownSecs: Long = 60L,
) {
    companion object {
        fun parse(o: JSONObject): SendEmailCodeResult = SendEmailCodeResult(
            ok = o.optBoolean("ok", true),
            expiresInSecs = o.optLong("expiresInSecs", 600L),
            cooldownSecs = o.optLong("cooldownSecs", 60L),
        )
    }
}

data class ServerInfo(
    val needsSetup: Boolean = false,
    val registrationMode: String = "open",
    val guestRelayKbps: Long = 0L,
    val publicApiUrl: String? = null,
    val oauth: OAuthProviders = OAuthProviders(),
    val email: EmailAuthStatus = EmailAuthStatus(),
) {
    companion object {
        fun parse(o: JSONObject): ServerInfo = ServerInfo(
            needsSetup = o.optBoolean("needsSetup", false),
            registrationMode = o.optStr("registrationMode").ifBlank { "open" },
            guestRelayKbps = o.optLong("guestRelayKbps", 0L),
            publicApiUrl = o.optStrOrNull("publicApiUrl"),
            oauth = OAuthProviders.parse(o.optJSONObject("oauth")),
            email = EmailAuthStatus.parse(o.optJSONObject("email")),
        )
    }
}

data class BrowserLoginStart(
    val ticketId: String,
    val pollSecret: String,
    val expiresInSecs: Long,
    val loginUrl: String,
    val resolvedApiUrl: String?,
)

data class ServerAccountMeta(
    val userId: String,
    val username: String,
) {
    companion object {
        fun parse(o: JSONObject?): ServerAccountMeta? {
            if (o == null) return null
            val userId = o.optStr("userId")
            val username = o.optStr("username")
            if (userId.isBlank() && username.isBlank()) return null
            return ServerAccountMeta(userId = userId, username = username)
        }
    }
}

data class OwnedDevice(
    val id: String,
    val code: String,
    val hostName: String,
    val hostOs: String,
    val alias: String?,
    val groupId: String?,
    val hostKey: String?,
    val online: Boolean,
    val activeSessions: Int,
    val liveName: String?,
    val liveOs: String?,
    val lastSeenAt: Long,
    val prefsRaw: String? = null,
) {
    val label: String
        get() = alias?.takeIf { it.isNotBlank() }
            ?: liveName?.takeIf { it.isNotBlank() }
            ?: hostName.ifBlank { Code.format(code) }

    val displayOs: String
        get() = liveOs?.takeIf { it.isNotBlank() } ?: hostOs

    fun prefsObject(): JSONObject? = prefsRaw?.let { runCatching { JSONObject(it) }.getOrNull() }

    fun parsedPrefs(): DevicePrefs? = DevicePrefs.parse(prefsObject())

    companion object {
        fun parse(o: JSONObject): OwnedDevice = OwnedDevice(
            id = o.optStr("id"),
            code = parseCodeString(o),
            hostName = o.optStr("hostname"),
            hostOs = o.optStr("os"),
            alias = o.optStrOrNull("alias"),
            groupId = o.optStrOrNull("groupId"),
            hostKey = o.optStrOrNull("hostKey"),
            online = o.optBoolean("online", false),
            activeSessions = o.optInt("activeSessions", 0),
            liveName = o.optStrOrNull("liveName"),
            liveOs = o.optStrOrNull("liveOs"),
            lastSeenAt = o.optLong("lastSeenAt", 0L),
            prefsRaw = o.optJSONObject("prefs")?.toString(),
        )
    }
}

data class CloudSavedDevice(
    val id: String,
    val groupId: String?,
    val code: String,
    val alias: String,
    val hostName: String,
    val hostOs: String,
    val hostKey: String,
    val resume: String?,
    val updatedAt: Long,
    val prefsRaw: String? = null,
) {
    val label: String
        get() = alias.takeIf { it.isNotBlank() }
            ?: hostName.ifBlank { Code.format(code) }

    fun prefsObject(): JSONObject? = prefsRaw?.let { runCatching { JSONObject(it) }.getOrNull() }

    fun parsedPrefs(): DevicePrefs? = DevicePrefs.parse(prefsObject())

    companion object {
        fun parse(o: JSONObject): CloudSavedDevice = CloudSavedDevice(
            id = o.optStr("id"),
            groupId = o.optStrOrNull("groupId"),
            code = parseCodeString(o),
            alias = o.optStr("alias"),
            hostName = o.optStr("hostName"),
            hostOs = o.optStr("hostOs"),
            hostKey = o.optStr("hostKey"),
            resume = Resume.fromJson(o.optJSONArray("resumeToken")),
            updatedAt = o.optLong("updatedAt", 0L),
            prefsRaw = o.optJSONObject("prefs")?.toString(),
        )
    }
}

data class DeviceGroup(
    val id: String,
    val name: String,
    val sortOrder: Int,
    val createdAt: Long,
) {
    companion object {
        fun parse(o: JSONObject): DeviceGroup = DeviceGroup(
            id = o.optStr("id"),
            name = o.optStr("name"),
            sortOrder = o.optInt("sortOrder", 0),
            createdAt = o.optLong("createdAt", 0L),
        )
    }
}

data class CloudSnapshot(
    val ownedDevices: List<OwnedDevice> = emptyList(),
    val savedDevices: List<CloudSavedDevice> = emptyList(),
    val groups: List<DeviceGroup> = emptyList(),
) {
    fun applyDeviceStatus(
        deviceId: String,
        code: String,
        online: Boolean,
        name: String,
        os: String,
    ): CloudSnapshot {
        val normCode = Code.digits(code)
        var changed = false
        val updated = ownedDevices.map { d ->
            val match = (deviceId.isNotBlank() && d.id == deviceId) || (normCode.isNotBlank() && d.code == normCode)
            if (!match) {
                d
            } else {
                changed = true
                d.copy(
                    online = online,
                    liveName = if (online && name.isNotBlank()) name else null,
                    liveOs = if (online && os.isNotBlank()) os else null,
                    activeSessions = if (online) d.activeSessions else 0,
                )
            }
        }
        return if (changed) copy(ownedDevices = updated) else this
    }

    companion object {
        fun parse(o: JSONObject): CloudSnapshot {
            val ownedArr = o.optJSONArray("ownedDevices") ?: JSONArray()
            val savedArr = o.optJSONArray("savedDevices") ?: JSONArray()
            val groupArr = o.optJSONArray("groups") ?: JSONArray()
            return CloudSnapshot(
                ownedDevices = (0 until ownedArr.length()).mapNotNull { i ->
                    ownedArr.optJSONObject(i)?.let(OwnedDevice::parse)
                },
                savedDevices = (0 until savedArr.length()).mapNotNull { i ->
                    savedArr.optJSONObject(i)?.let(CloudSavedDevice::parse)
                },
                groups = (0 until groupArr.length()).mapNotNull { i ->
                    groupArr.optJSONObject(i)?.let(DeviceGroup::parse)
                }.sortedWith(compareBy<DeviceGroup> { it.sortOrder }.thenBy { it.createdAt }),
            )
        }
    }
}

data class AccountState(
    val loading: Boolean = false,
    val session: AccountSession? = null,
    val serverInfo: ServerInfo? = null,
    val hostBinding: HostBinding? = null,
    val hostKey: String? = null,
    val cloud: CloudSnapshot = CloudSnapshot(),
    val apiUrl: String? = null,
    val serverAccount: ServerAccountMeta? = null,
    val browserLoginPending: Boolean = false,
    val error: String? = null,
    val lastSyncAt: Long? = null,
) {
    val signedIn: Boolean get() = session != null
}

data class LocalDeviceIdentity(
    val deviceId: String? = null,
    val code: String? = null,
    val hostKey: String? = null,
) {
    private val normDeviceId = deviceId?.trim().orEmpty()
    private val normCode = normalizeCode(code)
    private val normHostKey = hostKey?.trim()?.lowercase().orEmpty()

    fun matches(deviceId: String? = null, code: String? = null, hostKey: String? = null): Boolean {
        val candId = deviceId?.trim().orEmpty()
        if (normDeviceId.isNotEmpty() && candId.isNotEmpty() && candId == normDeviceId) return true
        val candKey = hostKey?.trim()?.lowercase().orEmpty()
        if (normHostKey.isNotEmpty() && candKey.isNotEmpty() && candKey == normHostKey) return true
        val candCode = normalizeCode(code)
        if (normCode.isNotEmpty() && candCode.isNotEmpty() && candCode == normCode) return true
        return false
    }

    companion object {
        private fun normalizeCode(raw: String?): String {
            val trimmed = raw?.trim().orEmpty()
            return if (trimmed.length == 6 && trimmed.all(Char::isDigit) && trimmed != "000000") trimmed else ""
        }
    }
}

const val UNGROUPED_DEVICE_FILTER = "__ungrouped__"

sealed class UnifiedDevice {
    abstract val key: String
    abstract val code: String
    abstract val groupId: String?

    data class Owned(val device: OwnedDevice) : UnifiedDevice() {
        override val key: String = "owned-${device.id}"
        override val code: String = device.code
        override val groupId: String? = device.groupId
    }

    data class CloudSaved(val device: CloudSavedDevice) : UnifiedDevice() {
        override val key: String = "csaved-${device.id}"
        override val code: String = device.code
        override val groupId: String? = device.groupId
    }

    data class Local(val device: SavedDevice) : UnifiedDevice() {
        override val key: String = "local-${device.code}"
        override val code: String = device.code
        override val groupId: String? = null
    }
}

fun UnifiedDevice.matchesGroupFilter(selectedGroup: String?): Boolean = when (selectedGroup) {
    null -> true
    UNGROUPED_DEVICE_FILTER -> groupId.isNullOrBlank()
    else -> groupId == selectedGroup
}

fun mergeUnifiedDevices(
    signedIn: Boolean,
    cloud: CloudSnapshot,
    localDevices: List<SavedDevice>,
    localIdentity: LocalDeviceIdentity,
): List<UnifiedDevice> {
    val normKey = { k: String? -> k?.trim()?.lowercase().orEmpty() }
    val seenCodes = HashSet<String>()
    val seenHostKeys = HashSet<String>()
    val out = ArrayList<UnifiedDevice>()

    if (signedIn) {
        for (d in cloud.ownedDevices) {
            val hk = normKey(d.hostKey)
            if (d.code.isNotEmpty()) seenCodes.add(d.code)
            if (hk.isNotEmpty()) seenHostKeys.add(hk)
            if (localIdentity.matches(deviceId = d.id, code = d.code, hostKey = d.hostKey)) continue
            out.add(UnifiedDevice.Owned(d))
        }
        for (d in cloud.savedDevices) {
            val hk = normKey(d.hostKey)
            if (localIdentity.matches(code = d.code, hostKey = d.hostKey)) {
                if (d.code.isNotEmpty()) seenCodes.add(d.code)
                if (hk.isNotEmpty()) seenHostKeys.add(hk)
                continue
            }
            if ((d.code.isNotEmpty() && d.code in seenCodes) || (hk.isNotEmpty() && hk in seenHostKeys)) continue
            if (d.code.isNotEmpty()) seenCodes.add(d.code)
            if (hk.isNotEmpty()) seenHostKeys.add(hk)
            out.add(UnifiedDevice.CloudSaved(d))
        }
    }

    for (d in localDevices) {
        val hk = normKey(d.hostKey)
        if (
            localIdentity.matches(code = d.code, hostKey = d.hostKey) ||
            (d.code.isNotEmpty() && d.code in seenCodes) ||
            (hk.isNotEmpty() && hk in seenHostKeys)
        ) {
            continue
        }
        if (d.code.isNotEmpty()) seenCodes.add(d.code)
        if (hk.isNotEmpty()) seenHostKeys.add(hk)
        out.add(UnifiedDevice.Local(d))
    }

    return out
}

class AccountException(val code: String, override val message: String) : Exception(message)

object AccountAuthRules {
    val USERNAME_REGEX = Regex("^[A-Za-z0-9][A-Za-z0-9_.-]{2,31}$")
    val EMAIL_REGEX = Regex("^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$")
    const val MIN_PASSWORD_LEN = 8
    const val MAX_PASSWORD_LEN = 128

    fun isValidUsername(username: String): Boolean = USERNAME_REGEX.matches(username.trim())

    fun isValidEmail(email: String): Boolean {
        val trimmed = email.trim()
        return trimmed.length in 3..128 && EMAIL_REGEX.matches(trimmed)
    }

    fun isValidPassword(password: String): Boolean = password.length in MIN_PASSWORD_LEN..MAX_PASSWORD_LEN

    fun normalizeRegistrationMode(raw: String?): String = when (raw?.trim()?.lowercase()) {
        "invite", "invite_only" -> "invite"
        "admin_only", "closed" -> "admin_only"
        else -> "open"
    }
}

internal fun shouldAutoBindHost(
    session: AccountSession?,
    hostBinding: HostBinding?,
    currentServer: String,
    force: Boolean,
): Boolean {
    if (session == null) return false
    if (session.server.isNotBlank() && session.server != currentServer) return false
    if (force) return true
    return hostBinding == null ||
        hostBinding.deviceId.isBlank() ||
        hostBinding.ownerUserId != session.user.id ||
        (hostBinding.server.isNotBlank() && hostBinding.server != currentServer)
}

class AccountManager(context: Context, private val settings: SettingsStore) {
    private val appContext = context.applicationContext
    private val deviceCache = File(context.cacheDir, "account-device-list.json")
    private val sessionFile = File(context.filesDir, "account_session.json")
    private val bindingFile = File(context.filesDir, "host_binding.json")
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val bindMutex = Mutex()
    private val cachedMachineId: String? by lazy { resolveMachineId() }

    private fun resolveMachineId(): String? {
        val widevine = runCatching {
            val uuid = java.util.UUID(-0x121074568629b532L, -0x5c37d8232ae2de13L)
            val drm = android.media.MediaDrm(uuid)
            try {
                drm.getPropertyByteArray(android.media.MediaDrm.PROPERTY_DEVICE_UNIQUE_ID)
            } finally {
                if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.P) {
                    drm.close()
                } else {
                    @Suppress("DEPRECATION")
                    drm.release()
                }
            }
        }.getOrNull()?.takeIf { it.isNotEmpty() }
        if (widevine != null) return hashAndroidMachineId(widevine)
        val androidId = runCatching {
            android.provider.Settings.Secure.getString(
                appContext.contentResolver,
                android.provider.Settings.Secure.ANDROID_ID,
            )
        }.getOrNull()?.trim()?.takeIf { it.isNotEmpty() }?.lowercase()?.toByteArray(Charsets.UTF_8)
        return androidId?.let(::hashAndroidMachineId)
    }

    private val _state = MutableStateFlow(initialState())
    val state: StateFlow<AccountState> = _state.asStateFlow()

    private var pollJob: Job? = null

    var onAuthTokenForController: ((String?) -> Unit)? = null
    var onHostBindingChanged: ((HostBinding?) -> Unit)? = null

    private inline fun <T> readMatchingFile(
        file: File,
        currentServer: String,
        parse: (JSONObject) -> T?,
        serverOf: (T) -> String,
    ): T? {
        val loaded = SecretFile.read(file)?.let {
            runCatching { parse(JSONObject(it)) }.getOrNull()
        }?.takeIf { serverOf(it).isBlank() || serverOf(it) == currentServer }
        if (loaded == null && file.exists()) AtomicFile(file).delete()
        return loaded
    }

    private fun writeOrDelete(file: File, json: JSONObject?) {
        if (json == null) AtomicFile(file).delete() else SecretFile.write(file, json.toString())
    }

    // Only restore display metadata. Authorization and preferences must come from the server.
    private fun cachedDevices(session: AccountSession, server: String): CloudSnapshot = runCatching {
        val data = JSONObject(SecretFile.read(deviceCache) ?: return CloudSnapshot())
        if (data.optString("owner") != session.user.id || data.optString("server") != server ||
            System.currentTimeMillis() - data.optLong("savedAt") !in 0L..86_400_000L) return CloudSnapshot()
        CloudSnapshot.parse(data)
    }.getOrDefault(CloudSnapshot())

    private fun cacheDevices(obj: JSONObject, session: AccountSession, server: String) {
        val data = JSONObject().put("owner", session.user.id).put("server", server)
            .put("savedAt", System.currentTimeMillis())
        val fields = listOf("id", "code", "hostname", "os", "hostName", "hostOs", "alias", "groupId", "hostKey",
            "lastSeenAt", "updatedAt", "name", "sortOrder")
        for (key in listOf("ownedDevices", "savedDevices", "groups")) {
            val rows = obj.optJSONArray(key) ?: continue
            val clean = JSONArray()
            for (i in 0 until rows.length()) {
                val row = rows.optJSONObject(i) ?: continue
                val display = JSONObject()
                for (field in fields) if (row.has(field)) display.put(field, row.opt(field))
                clean.put(display)
            }
            data.put(key, clean)
        }
        writeOrDelete(deviceCache, data)
    }

    private fun initialState(): AccountState {
        val currentServer = settings.value.server
        val savedSession = readMatchingFile(sessionFile, currentServer, AccountSession::parse) { it.server }
        val savedBinding = readMatchingFile(bindingFile, currentServer, HostBinding::parse) { it.server }
        return AccountState(
            session = savedSession,
            cloud = savedSession?.let { cachedDevices(it, currentServer) } ?: CloudSnapshot(),
            hostBinding = savedBinding,
            apiUrl = savedSession?.apiUrl,
        )
    }

    private fun saveSession(session: AccountSession?) = writeOrDelete(sessionFile, session?.toJson())

    private fun saveBinding(binding: HostBinding?) = writeOrDelete(bindingFile, binding?.toJson())

    private suspend fun rpcRaw(
        op: String,
        params: JSONObject = JSONObject(),
        token: String? = _state.value.session?.token,
        apiUrl: String? = _state.value.apiUrl ?: _state.value.session?.apiUrl ?: _state.value.serverInfo?.publicApiUrl,
    ): Any? {
        val s = settings.value
        val req = JSONObject()
        val it = params.keys()
        while (it.hasNext()) {
            val k = it.next()
            req.put(k, params.get(k))
        }
        req.put("server", s.server)
        req.put("fingerprint", s.fingerprint)
        req.put("trusts", s.trustsJson())
        req.put("apiUrl", apiUrl ?: JSONObject.NULL)
        req.put("token", token ?: JSONObject.NULL)
        req.put("op", op)
        val reqJson = req.toString()

        val raw = try {
            withTimeout(35_000L) {
                suspendCancellableCoroutine<String> { cont ->
                    val future = rpcExecutor.submit {
                        try {
                            val res = Native.accountCall(reqJson)
                            if (cont.isActive) cont.resume(res)
                        } catch (t: Throwable) {
                            if (cont.isActive) cont.resumeWithException(t)
                        }
                    }
                    cont.invokeOnCancellation { future.cancel(true) }
                }
            }
        } catch (_: TimeoutCancellationException) {
            throw AccountException("timeout", "Account request timed out")
        }

        val parsed = runCatching { JSONTokener(raw).nextValue() as? JSONObject }.getOrNull()
            ?: throw AccountException("invalid_response", "Invalid native account response")
        parsed.optJSONObject("learnedTrust")?.let { lt ->
            val srv = lt.optString("server", "").trim()
            val fp = lt.optString("fp", "").trim()
            val cur = settings.value
            if (srv.isNotEmpty() && fp.isNotEmpty() && cur.server.trim().equals(srv, ignoreCase = true) &&
                cur.fingerprint.isBlank() && cur.learnedFp == null
            ) {
                settings.learnTrust(srv, fp)
            }
        }
        if (parsed.has("err") && !parsed.isNull("err")) {
            val err = parsed.optJSONObject("err")
            throw AccountException(
                code = err?.optStr("code")?.ifBlank { "account_error" } ?: "account_error",
                message = err?.optStr("message")?.ifBlank { "Account request failed" } ?: "Account request failed",
            )
        }
        return parsed.opt("ok")
    }

    suspend fun payment(action: String, valueKey: String? = null, value: String? = null): JSONObject {
        val request = JSONObject().put("action", action)
        if (valueKey != null) request.put(valueKey, value)
        return rpcObj("payment", JSONObject().put("request", request))
    }

    private suspend fun rpcObj(
        op: String,
        params: JSONObject = JSONObject(),
        token: String? = _state.value.session?.token,
        apiUrl: String? = _state.value.apiUrl ?: _state.value.session?.apiUrl ?: _state.value.serverInfo?.publicApiUrl,
    ): JSONObject = (rpcRaw(op, params, token, apiUrl) as? JSONObject)
        ?: throw AccountException("invalid_response", "Expected object response for $op")

    private fun applyAuthenticatedSession(token: String, user: AccountUser, resolvedApi: String? = null) {
        val api = resolvedApi ?: _state.value.apiUrl ?: _state.value.serverInfo?.publicApiUrl
        val session = AccountSession(
            token = token,
            apiUrl = api,
            server = settings.value.server,
            user = user,
        )
        saveSession(session)
        _state.update {
            it.copy(
                session = session,
                cloud = if (it.session?.user?.id == user.id && it.session?.server == session.server) it.cloud else CloudSnapshot(),
                apiUrl = api ?: it.apiUrl,
                error = null,
            )
        }
        onAuthTokenForController?.invoke(token)
    }

    private fun clearLocalSession(error: String? = null) {
        pollJob?.cancel()
        pollJob = null
        saveSession(null)
        writeOrDelete(deviceCache, null)
        _state.update {
            it.copy(
                loading = false,
                session = null,
                cloud = CloudSnapshot(),
                browserLoginPending = false,
                error = error,
                lastSyncAt = null,
            )
        }
        onAuthTokenForController?.invoke(null)
    }

    private fun handleRpcFailure(e: AccountException, clearOnUnauthorized: Boolean = true): Nothing {
        if (clearOnUnauthorized && e.code == "unauthorized") {
            clearLocalSession(e.message)
        } else {
            _state.update { it.copy(loading = false, error = e.message) }
        }
        throw e
    }

    suspend fun resolveApiUrl(): String? {
        val res = runCatching { rpcObj("resolveApiUrl") }.getOrNull() ?: return _state.value.apiUrl
        val url = res.optStrOrNull("url")
        if (url != null) {
            _state.update { st ->
                val sess = st.session?.let { if (it.apiUrl == null) it.copy(apiUrl = url) else it }
                if (sess != null && sess != st.session) saveSession(sess)
                st.copy(apiUrl = st.apiUrl ?: url, session = sess ?: st.session)
            }
        }
        return url ?: _state.value.apiUrl
    }

    suspend fun resolveHostKey(): String? {
        val existing = _state.value.hostKey ?: _state.value.hostBinding?.hostKey?.takeIf { it.isNotBlank() }
        if (existing != null) return existing
        val key = runCatching {
            rpcObj("publicKey", JSONObject().put("identity", settings.identity())).optStrOrNull("hostKey")
        }.getOrNull()
        if (key != null) {
            _state.update { it.copy(hostKey = key) }
        }
        return key
    }

    suspend fun refreshServerInfo(): ServerInfo {
        return try {
            val info = ServerInfo.parse(rpcObj("serverInfo"))
            _state.update {
                it.copy(
                    serverInfo = info,
                    apiUrl = it.apiUrl ?: info.publicApiUrl,
                )
            }
            info
        } catch (e: AccountException) {
            _state.update { it.copy(error = e.message) }
            throw e
        }
    }

    suspend fun restore() {
        resolveHostKey()
        runCatching { refreshServerInfo() }
        val current = _state.value.session ?: return
        if (current.server.isNotBlank() && current.server != settings.value.server) {
            clearLocalSession()
            return
        }
        _state.update { it.copy(loading = true, error = null) }
        try {
            val me = rpcObj("me", token = current.token, apiUrl = current.apiUrl)
            val userObj = me.optJSONObject("user") ?: throw AccountException("invalid_response", "Missing user in /me")
            val updated = current.copy(user = AccountUser.parse(userObj), apiUrl = _state.value.apiUrl ?: current.apiUrl)
            saveSession(updated)
            _state.update { it.copy(session = updated, loading = false, error = null) }
            onAuthTokenForController?.invoke(updated.token)
            autoBindThisDevice(force = false)
            refreshDevices()
        } catch (e: AccountException) {
            _state.update { it.copy(loading = false) }
            if (e.code == "unauthorized") {
                clearLocalSession()
            } else {
                _state.update { it.copy(error = e.message) }
            }
        }
    }

    private suspend fun finishAuthResponse(res: JSONObject): AccountSession {
        val token = res.optStr("sessionToken")
        val userObj = res.optJSONObject("user")
            ?: throw AccountException("invalid_response", "Missing user in auth response")
        if (token.isBlank()) throw AccountException("invalid_response", "Missing session token")
        val api = resolveApiUrl()
        applyAuthenticatedSession(token, AccountUser.parse(userObj), api)
        autoBindThisDevice(force = true)
        refreshDevices()
        _state.update { it.copy(loading = false, error = null) }
        return _state.value.session!!
    }

    private suspend inline fun <T> runAuth(cancelBrowser: Boolean = true, block: () -> T): T {
        if (cancelBrowser) cancelBrowserLogin()
        _state.update { it.copy(loading = true, error = null) }
        return try {
            block()
        } catch (e: AccountException) {
            _state.update { it.copy(loading = false, error = e.message) }
            throw e
        }
    }

    private fun JSONObject.putNonBlank(key: String, raw: String?): JSONObject = apply {
        raw?.trim()?.takeIf { it.isNotEmpty() }?.let { put(key, it) }
    }

    suspend fun loginPassword(
        username: String,
        password: String,
        lang: String? = null,
    ): LoginResult = runAuth {
        val body = JSONObject()
            .put("username", username.trim())
            .put("password", password)
            .put("clientType", "android")
            .put("clientName", settings.deviceName())
            .putNonBlank("lang", lang)
        val res = rpcObj("loginPassword", body, token = null)
        if (res.optBoolean("requiresEmailVerification", false)) {
            _state.update { it.copy(loading = false, error = null) }
            LoginResult.Challenge(LoginChallenge.parse(res))
        } else {
            LoginResult.SignedIn(finishAuthResponse(res))
        }
    }

    suspend fun sendEmailCode(
        purpose: String,
        email: String? = null,
        challengeToken: String? = null,
        lang: String? = null,
    ): SendEmailCodeResult {
        _state.update { it.copy(error = null) }
        return try {
            val body = JSONObject().put("purpose", purpose.trim())
                .putNonBlank("email", email)
                .putNonBlank("challengeToken", challengeToken)
                .putNonBlank("lang", lang)
            SendEmailCodeResult.parse(rpcObj("sendEmailCode", body, token = null))
        } catch (e: AccountException) {
            _state.update { it.copy(error = e.message) }
            throw e
        }
    }

    suspend fun verifyLoginEmail(
        challengeToken: String,
        code: String,
        email: String? = null,
    ): AccountSession = runAuth {
        val body = JSONObject()
            .put("challengeToken", challengeToken.trim())
            .put("code", code.trim())
            .putNonBlank("email", email)
        finishAuthResponse(rpcObj("verifyLoginEmail", body, token = null))
    }

    suspend fun confirmPasswordReset(
        email: String,
        code: String,
        newPassword: String,
    ) = runAuth(cancelBrowser = false) {
        val body = JSONObject()
            .put("email", email.trim())
            .put("code", code.trim())
            .put("newPassword", newPassword)
        rpcObj("confirmPasswordReset", body, token = null)
        _state.update { it.copy(loading = false, error = null) }
    }

    suspend fun registerPassword(
        username: String,
        password: String,
        displayName: String? = null,
        inviteCode: String? = null,
        email: String? = null,
        emailCode: String? = null,
    ): AccountSession = runAuth {
        val body = JSONObject()
            .put("username", username.trim())
            .put("password", password)
            .put("clientType", "android")
            .put("clientName", settings.deviceName())
            .putNonBlank("displayName", displayName)
            .putNonBlank("inviteCode", inviteCode)
            .putNonBlank("email", email)
            .putNonBlank("emailCode", emailCode)
        finishAuthResponse(rpcObj("registerPassword", body, token = null))
    }

    suspend fun completeSetup(
        username: String,
        password: String,
        displayName: String? = null,
    ): AccountSession = runAuth {
        val body = JSONObject()
            .put("username", username.trim())
            .put("password", password)
            .putNonBlank("displayName", displayName)
        finishAuthResponse(rpcObj("completeSetup", body, token = null)).also {
            runCatching { refreshServerInfo() }
        }
    }

    suspend fun startBrowserLogin(): BrowserLoginStart {
        cancelBrowserLogin()
        _state.update { it.copy(loading = true, error = null) }
        try {
            val api = resolveApiUrl()
            val res = rpcObj(
                "startBrowserLogin",
                JSONObject().put("clientName", settings.deviceName()),
                token = null,
                apiUrl = api,
            )
            val start = BrowserLoginStart(
                ticketId = res.optStr("ticketId"),
                pollSecret = res.optStr("pollSecret"),
                expiresInSecs = res.optLong("expiresInSecs", 300L),
                loginUrl = res.optStr("loginUrl"),
                resolvedApiUrl = api,
            )
            _state.update { it.copy(loading = false, browserLoginPending = true, error = null) }
            startPollLoop(start)
            return start
        } catch (e: AccountException) {
            _state.update { it.copy(loading = false, browserLoginPending = false, error = e.message) }
            throw e
        }
    }

    fun oauthUrl(provider: String, start: BrowserLoginStart): String {
        val base = (start.resolvedApiUrl ?: _state.value.apiUrl ?: start.loginUrl.substringBefore("/manage/login").substringBefore("/login")).trimEnd('/')
        return buildOauthUrl(base, provider, start.ticketId)
    }

    private fun startPollLoop(start: BrowserLoginStart) {
        pollJob?.cancel()
        pollJob = scope.launch {
            val deadline = System.currentTimeMillis() + start.expiresInSecs.coerceAtLeast(30L) * 1000L
            while (isActive && System.currentTimeMillis() < deadline) {
                delay(2_000L)
                val res = try {
                    rpcObj(
                        "pollBrowserLogin",
                        JSONObject()
                            .put("ticketId", start.ticketId)
                            .put("pollSecret", start.pollSecret),
                        token = null,
                        apiUrl = start.resolvedApiUrl,
                    )
                } catch (e: AccountException) {
                    _state.update { it.copy(browserLoginPending = false, error = e.message) }
                    return@launch
                }
                when (res.optStr("status")) {
                    "approved" -> {
                        val token = res.optStrOrNull("token")
                        val userObj = res.optJSONObject("user")
                        if (token != null && userObj != null) {
                            applyAuthenticatedSession(token, AccountUser.parse(userObj), start.resolvedApiUrl)
                            _state.update { it.copy(browserLoginPending = false, error = null) }
                            autoBindThisDevice(force = true)
                            runCatching { refreshDevices() }
                            return@launch
                        }
                    }
                    "expired", "cancelled", "rejected" -> {
                        _state.update { it.copy(browserLoginPending = false, error = res.optStr("status")) }
                        return@launch
                    }
                }
            }
            _state.update { it.copy(browserLoginPending = false) }
        }
    }

    fun cancelBrowserLogin() {
        pollJob?.cancel()
        pollJob = null
        _state.update { it.copy(browserLoginPending = false) }
    }

    suspend fun logout() {
        val (tok, api) = bindMutex.withLock {
            val sess = _state.value.session
            val t = sess?.token
            val a = sess?.apiUrl ?: _state.value.apiUrl
            val boundId = _state.value.hostBinding?.deviceId?.takeIf { it.isNotBlank() }
            if (!t.isNullOrBlank() && boundId != null) {
                runCatching {
                    rpcRaw("unbindOwned", JSONObject().put("id", boundId), token = t, apiUrl = a)
                }.onFailure { e ->
                    android.util.Log.w("AirhandAccount", "auto-unbind failed on logout: ${e.message}")
                }
            }
            if (_state.value.hostBinding != null) {
                saveBinding(null)
                _state.update { it.copy(hostBinding = null) }
                onHostBindingChanged?.invoke(null)
            }
            clearLocalSession()
            t to a
        }
        if (!tok.isNullOrBlank()) {
            runCatching { rpcRaw("logout", token = tok, apiUrl = api) }
        }
    }

    suspend fun refreshDevices(): CloudSnapshot {
        val owner = _state.value.session ?: return CloudSnapshot()
        val server = settings.value.server
        return try {
            val obj = rpcObj("listDevices")
            if (_state.value.session?.token != owner.token || server != settings.value.server) return _state.value.cloud
            if (!obj.has("ownedDevices") && !obj.has("savedDevices")) return _state.value.cloud
            runCatching { cacheDevices(obj, owner, server) }
            val snap = CloudSnapshot.parse(obj)
            _state.update {
                if (it.session?.token != owner.token) return@update it
                it.copy(
                    cloud = snap,
                    error = null,
                    lastSyncAt = System.currentTimeMillis(),
                )
            }
            snap
        } catch (e: AccountException) {
            if (_state.value.session?.token != owner.token || server != settings.value.server) return _state.value.cloud
            handleRpcFailure(e)
        }
    }

    private suspend fun autoBindThisDevice(force: Boolean) {
        bindMutex.withLock {
            val sess = _state.value.session ?: return
            val currentServer = settings.value.server
            if (!shouldAutoBindHost(sess, _state.value.hostBinding, currentServer, force)) return
            val hostKey = resolveHostKey()
            val machineId = cachedMachineId?.takeIf { it.isNotBlank() } ?: hostKey?.takeIf { it.isNotBlank() }
            val res = runCatching {
                rpcObj(
                    "bindHost",
                    JSONObject()
                        .put("hostname", settings.deviceName())
                        .put("os", ControllerClient.osName())
                        .put("alias", JSONObject.NULL)
                        .put("hostKey", hostKey ?: JSONObject.NULL)
                        .put("machineId", machineId ?: JSONObject.NULL)
                        .put("identity", settings.identity()),
                    token = sess.token,
                    apiUrl = sess.apiUrl ?: _state.value.apiUrl ?: _state.value.serverInfo?.publicApiUrl,
                )
            }.getOrElse { e ->
                android.util.Log.w("AirhandAccount", "auto-bind failed: ${e.message}")
                return
            }
            val devObj = res.optJSONObject("device") ?: return
            val token = res.optStr("deviceToken")
            if (token.isBlank()) return
            val dev = OwnedDevice.parse(devObj)
            if (_state.value.session?.user?.id != sess.user.id || settings.value.server != currentServer) return
            val binding = HostBinding(
                deviceId = dev.id,
                deviceToken = token,
                ownerUserId = sess.user.id,
                hostKey = dev.hostKey ?: hostKey.orEmpty(),
                server = currentServer,
            )
            saveBinding(binding)
            _state.update {
                it.copy(
                    hostBinding = binding,
                    hostKey = binding.hostKey.ifBlank { it.hostKey },
                )
            }
            onHostBindingChanged?.invoke(binding)
        }
    }

    suspend fun unbindOwnedDevice(id: String) {
        _state.update { it.copy(loading = true, error = null) }
        try {
            rpcRaw("unbindOwned", JSONObject().put("id", id))
            val wasThis = _state.value.hostBinding?.deviceId == id
            if (wasThis) {
                saveBinding(null)
            }
            _state.update {
                it.copy(
                    loading = false,
                    hostBinding = if (wasThis) null else it.hostBinding,
                    cloud = it.cloud.copy(ownedDevices = it.cloud.ownedDevices.filterNot { d -> d.id == id }),
                    error = null,
                )
            }
            if (wasThis) {
                onHostBindingChanged?.invoke(null)
            }
            runCatching { refreshDevices() }
        } catch (e: AccountException) {
            handleRpcFailure(e)
        }
    }

    private suspend inline fun <T> runRpc(block: () -> T): T = try {
        block()
    } catch (e: AccountException) {
        handleRpcFailure(e)
    }

    private suspend fun rpcRefresh(op: String, params: JSONObject) = runRpc {
        rpcObj(op, params)
        refreshDevices()
    }

    suspend fun renameOwnedDevice(id: String, alias: String?) {
        rpcRefresh("updateOwned", JSONObject().put("id", id).put("alias", alias?.trim() ?: ""))
    }

    suspend fun moveOwnedDevice(id: String, groupId: String?) {
        rpcRefresh("updateOwned", JSONObject().put("id", id).put("groupId", groupId ?: JSONObject.NULL))
    }

    suspend fun renameSavedDevice(id: String, alias: String?) {
        rpcRefresh("updateSaved", JSONObject().put("id", id).put("alias", alias?.trim() ?: ""))
    }

    suspend fun moveSavedDevice(id: String, groupId: String?) {
        rpcRefresh("updateSaved", JSONObject().put("id", id).put("groupId", groupId ?: JSONObject.NULL))
    }

    suspend fun deleteSavedDevice(id: String) = runRpc {
        rpcRaw("deleteSaved", JSONObject().put("id", id))
        _state.update { st ->
            st.copy(cloud = st.cloud.copy(savedDevices = st.cloud.savedDevices.filterNot { it.id == id }))
        }
        runCatching { refreshDevices() }
    }

    suspend fun createGroup(name: String): DeviceGroup = runRpc {
        val g = DeviceGroup.parse(rpcObj("createGroup", JSONObject().put("name", name.trim())))
        refreshDevices()
        g
    }

    suspend fun renameGroup(id: String, name: String) {
        rpcRefresh("updateGroup", JSONObject().put("id", id).put("name", name.trim()))
    }

    suspend fun deleteGroup(id: String) = runRpc {
        rpcRaw("deleteGroup", JSONObject().put("id", id))
        refreshDevices()
    }

    private class PendingPrefs(
        val code: String,
        val hostName: String,
        val hostOs: String,
        val hostKey: String?,
        val resume: String?,
        val prefs: DevicePrefs,
    ) {
        @Volatile
        var job: Job? = null
    }

    private val pendingPrefs = ConcurrentHashMap<String, PendingPrefs>()

    private fun normalizeCode(code: String): String {
        val digits = Code.digits(code)
        return if (digits.length == 6) digits else code
    }

    private fun findOwned(cloud: CloudSnapshot, code: String, key: String?): OwnedDevice? {
        if (!key.isNullOrBlank()) {
            cloud.ownedDevices.firstOrNull { it.hostKey == key }?.let { return it }
        }
        return cloud.ownedDevices.firstOrNull { code.isNotEmpty() && it.code == code }
    }

    private fun findSaved(cloud: CloudSnapshot, code: String, key: String?): CloudSavedDevice? {
        if (!key.isNullOrBlank()) {
            cloud.savedDevices.firstOrNull { it.hostKey == key }?.let { return it }
        }
        return cloud.savedDevices.firstOrNull { code.isNotEmpty() && it.code == code }
    }

    fun resolveCloudPrefs(code: String, hostKey: String?): DevicePrefs? {
        val normCode = normalizeCode(code)
        val key = hostKey?.takeIf { it.isNotBlank() }
        val cloud = _state.value.cloud
        findOwned(cloud, normCode, key)?.let { return it.parsedPrefs() }
        return findSaved(cloud, normCode, key)?.parsedPrefs()
    }

    fun syncDevicePrefsAsync(
        code: String,
        hostName: String,
        hostOs: String,
        hostKey: String?,
        resume: String?,
        prefs: DevicePrefs,
    ) {
        if (_state.value.session == null) return
        val normCode = normalizeCode(code)
        val key = hostKey?.takeIf { it.isNotBlank() }
        _state.update { st ->
            val owned = findOwned(st.cloud, normCode, key)
            if (owned != null) {
                val patched = DevicePrefs.patchCloudJson(owned.prefsObject(), prefs).toString()
                st.copy(
                    cloud = st.cloud.copy(
                        ownedDevices = st.cloud.ownedDevices.map {
                            if (it.id == owned.id) it.copy(prefsRaw = patched) else it
                        },
                    ),
                )
            } else {
                val saved = findSaved(st.cloud, normCode, key)
                if (saved != null) {
                    val patched = DevicePrefs.patchCloudJson(saved.prefsObject(), prefs).toString()
                    st.copy(
                        cloud = st.cloud.copy(
                            savedDevices = st.cloud.savedDevices.map {
                                if (it.id == saved.id) it.copy(prefsRaw = patched) else it
                            },
                        ),
                    )
                } else {
                    st
                }
            }
        }
        val entry = PendingPrefs(normCode, hostName, hostOs, key, resume, prefs)
        val job = scope.launch(start = CoroutineStart.LAZY) {
            delay(400)
            pendingPrefs.remove(normCode, entry)
            pushDevicePrefs(entry)
        }
        entry.job = job
        pendingPrefs.put(normCode, entry)?.job?.cancel()
        job.start()
    }

    fun flushDevicePrefsAsync(code: String) {
        val normCode = normalizeCode(code)
        val pending = pendingPrefs.remove(normCode) ?: return
        pending.job?.cancel()
        scope.launch { pushDevicePrefs(pending) }
    }

    private suspend fun pushDevicePrefs(p: PendingPrefs) {
        val sess = _state.value.session ?: return
        val cloud = _state.value.cloud
        val owned = findOwned(cloud, p.code, p.hostKey)
        if (owned != null) {
            val body = DevicePrefs.patchCloudJson(owned.prefsObject(), p.prefs)
            runCatching {
                val updated = rpcObj(
                    "updateOwned",
                    JSONObject().put("id", owned.id).put("prefs", body),
                    token = sess.token,
                    apiUrl = sess.apiUrl,
                )
                val nextRaw = updated.optJSONObject("prefs")?.toString() ?: body.toString()
                _state.update { st ->
                    st.copy(
                        cloud = st.cloud.copy(
                            ownedDevices = st.cloud.ownedDevices.map {
                                if (it.id == owned.id) it.copy(prefsRaw = nextRaw) else it
                            },
                        ),
                    )
                }
            }
            return
        }
        val saved = findSaved(cloud, p.code, p.hostKey)
        if (saved != null) {
            val body = DevicePrefs.patchCloudJson(saved.prefsObject(), p.prefs)
            runCatching {
                val updated = rpcObj(
                    "updateSaved",
                    JSONObject().put("id", saved.id).put("prefs", body),
                    token = sess.token,
                    apiUrl = sess.apiUrl,
                )
                val nextRaw = updated.optJSONObject("prefs")?.toString() ?: body.toString()
                _state.update { st ->
                    st.copy(
                        cloud = st.cloud.copy(
                            savedDevices = st.cloud.savedDevices.map {
                                if (it.id == saved.id) it.copy(prefsRaw = nextRaw) else it
                            },
                        ),
                    )
                }
            }
            return
        }
        val key = p.hostKey?.takeIf { it.isNotBlank() } ?: return
        val codeInt = p.code.toIntOrNull()?.takeIf { it > 0 } ?: return
        runCatching {
            val body = DevicePrefs.patchCloudJson(null, p.prefs)
            val params = JSONObject()
                .put("code", codeInt)
                .put("alias", "")
                .put("hostName", p.hostName)
                .put("hostOs", p.hostOs)
                .put("hostKey", key)
                .put("prefs", body)
            val resumeArr = Resume.toJson(p.resume)
            if (resumeArr != JSONObject.NULL) params.put("resumeToken", resumeArr)
            rpcObj("upsertSaved", params, token = sess.token, apiUrl = sess.apiUrl)
            runCatching { refreshDevices() }
        }
    }

    fun syncSavedToCloudAsync(
        code: String,
        hostName: String,
        hostOs: String,
        hostKey: String?,
        resume: String?,
        prefs: JSONObject? = null,
    ) {
        val sess = _state.value.session ?: return
        val key = hostKey?.takeIf { it.isNotBlank() } ?: return
        val codeInt = Code.digits(code).toIntOrNull() ?: return
        if (codeInt <= 0) return

        val codeStr = "%06d".format(codeInt)
        val cloud = _state.value.cloud
        val existingOwned = findOwned(cloud, codeStr, key)
        val existingSaved = findSaved(cloud, codeStr, key)
        val localPrefs = DevicePrefs.parse(prefs)
        if (existingOwned != null && existingSaved == null) {
            if (localPrefs != null && (localPrefs.updatedAt ?: 0L) > (existingOwned.parsedPrefs()?.updatedAt ?: 0L)) {
                val patched = DevicePrefs.patchCloudJson(existingOwned.prefsObject(), localPrefs)
                scope.launch {
                    runCatching {
                        rpcObj(
                            "updateOwned",
                            JSONObject().put("id", existingOwned.id).put("prefs", patched),
                            token = sess.token,
                            apiUrl = sess.apiUrl,
                        )
                        refreshDevices()
                    }
                }
            }
            return
        }

        scope.launch {
            runCatching {
                val params = JSONObject()
                    .put("code", codeInt)
                    .put("alias", existingSaved?.alias ?: "")
                    .put("hostName", hostName)
                    .put("hostOs", hostOs)
                    .put("hostKey", key)
                if (existingSaved?.groupId != null) params.put("groupId", existingSaved.groupId)
                val resumeArr = Resume.toJson(resume)
                if (resumeArr != JSONObject.NULL) params.put("resumeToken", resumeArr)
                if (localPrefs != null) {
                    val cloudTs = existingSaved?.parsedPrefs()?.updatedAt ?: 0L
                    if (existingSaved?.prefsObject() == null || (localPrefs.updatedAt ?: 0L) > cloudTs) {
                        params.put("prefs", DevicePrefs.patchCloudJson(existingSaved?.prefsObject(), localPrefs))
                    }
                }
                rpcObj("upsertSaved", params, token = sess.token, apiUrl = sess.apiUrl)
                refreshDevices()
            }
        }
    }

    fun onServerMeta(apiUrl: String?, account: ServerAccountMeta?) {
        _state.update { st ->
            val cleanUrl = apiUrl?.takeIf { it.isNotBlank() }
            val nextSession = st.session?.let { s ->
                if (s.apiUrl == null && cleanUrl != null) s.copy(apiUrl = cleanUrl) else s
            }
            if (nextSession != null && nextSession != st.session) saveSession(nextSession)
            st.copy(
                apiUrl = cleanUrl ?: st.apiUrl,
                session = nextSession ?: st.session,
                serverAccount = account ?: st.serverAccount,
            )
        }
    }

    fun onHostAuthChanged(account: ServerAccountMeta?) {
        _state.update { it.copy(serverAccount = account) }
    }

    fun onHostUnbound(deviceId: String) {
        val current = _state.value.hostBinding
        if (current != null && (deviceId.isBlank() || current.deviceId == deviceId)) {
            saveBinding(null)
            _state.update {
                it.copy(
                    hostBinding = null,
                    cloud = it.cloud.copy(ownedDevices = it.cloud.ownedDevices.filterNot { d -> d.id == current.deviceId }),
                )
            }
            onHostBindingChanged?.invoke(null)
        }
        if (_state.value.session != null) {
            scope.launch { runCatching { refreshDevices() } }
        }
    }

    fun onDeviceStatus(deviceId: String, code: String, online: Boolean, name: String, os: String) {
        _state.update { st ->
            st.copy(cloud = st.cloud.applyDeviceStatus(deviceId, code, online, name, os))
        }
    }

    fun onHostRegistered(hostKey: String?) {
        val key = hostKey?.takeIf { it.isNotBlank() } ?: return
        _state.update { st ->
            if (st.hostKey == key) st else st.copy(hostKey = key)
        }
    }

    fun onServerSwitched(newServer: String) {
        if (_state.value.session?.server != newServer) {
            clearLocalSession()
        }
        val b = _state.value.hostBinding
        if (b != null && b.server != newServer) {
            saveBinding(null)
            _state.update { it.copy(hostBinding = null, hostKey = null, serverInfo = null, apiUrl = null, serverAccount = null) }
            onHostBindingChanged?.invoke(null)
        } else {
            _state.update { it.copy(serverInfo = null, apiUrl = null, serverAccount = null) }
        }
        scope.launch {
            resolveHostKey()
            runCatching { refreshServerInfo() }
        }
    }

    companion object {
        private val rpcExecutor = Executors.newFixedThreadPool(4) { r ->
            Thread(r, "airhand-account-rpc").apply { isDaemon = true }
        }

        internal fun buildOauthUrl(base: String, provider: String, ticketId: String): String {
            val encodedProvider = URLEncoder.encode(provider.trim(), "UTF-8")
            val encodedTicket = URLEncoder.encode(ticketId, "UTF-8")
            return "${base.trimEnd('/')}/api/auth/oauth/$encodedProvider/start?ticketId=$encodedTicket"
        }
    }
}
