package app.airhand.android.data

import android.content.Context
import android.os.Build
import android.provider.Settings as SystemSettings
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import android.util.Log
import app.airhand.android.BuildConfig
import app.airhand.android.core.PhoneScreenMode
import app.airhand.android.core.UpdateChannel
import app.airhand.android.core.VirtualDisplayRes
import app.airhand.android.core.optStringOrNull
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal object JsonFile {
    fun read(file: File): String? = try {
        if (file.exists()) String(AtomicFile(file).readFully(), Charsets.UTF_8) else null
    } catch (e: Exception) {
        Log.w("airhand", "can't read ${file.name}: $e")
        null
    }

    fun write(file: File, text: String) {
        val af = AtomicFile(file)
        val out = af.startWrite()
        try {
            out.write(text.toByteArray(Charsets.UTF_8))
            af.finishWrite(out)
        } catch (e: Exception) {
            af.failWrite(out)
            Log.w("airhand", "can't write ${file.name}: $e")
        }
    }
}

internal object SecretFile {
    private const val PREFIX = "AHK1:"
    private const val KEY_ALIAS = "airhand_secret_file_v1"
    private const val GCM_IV_BYTES = 12
    private const val GCM_TAG_BITS = 128
    private const val GCM_TAG_BYTES = 16
    private const val HEX = "0123456789abcdef"

    private fun encodeHex(bytes: ByteArray): String {
        val out = CharArray(bytes.size * 2)
        for (i in bytes.indices) {
            val v = bytes[i].toInt() and 0xff
            out[i * 2] = HEX[v ushr 4]
            out[i * 2 + 1] = HEX[v and 0x0f]
        }
        return String(out)
    }

    private fun decodeHex(hex: String): ByteArray? {
        if (hex.length % 2 != 0) return null
        val out = ByteArray(hex.length / 2)
        for (i in out.indices) {
            val hi = Character.digit(hex[i * 2], 16)
            val lo = Character.digit(hex[i * 2 + 1], 16)
            if (hi < 0 || lo < 0) return null
            out[i] = ((hi shl 4) or lo).toByte()
        }
        return out
    }

    internal fun encryptWithKey(plaintext: String, key: SecretKey): String {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val iv = cipher.iv
        require(iv != null && iv.size == GCM_IV_BYTES) { "unexpected GCM IV length" }
        val ct = cipher.doFinal(plaintext.toByteArray(Charsets.UTF_8))
        val combined = ByteArray(iv.size + ct.size)
        System.arraycopy(iv, 0, combined, 0, iv.size)
        System.arraycopy(ct, 0, combined, iv.size, ct.size)
        return PREFIX + encodeHex(combined)
    }

    internal fun decryptWithKey(encoded: String, key: SecretKey): String? {
        if (!encoded.startsWith(PREFIX)) return null
        val combined = decodeHex(encoded.substring(PREFIX.length)) ?: return null
        if (combined.size <= GCM_IV_BYTES + GCM_TAG_BYTES) return null
        return runCatching {
            val iv = combined.copyOfRange(0, GCM_IV_BYTES)
            val ct = combined.copyOfRange(GCM_IV_BYTES, combined.size)
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(GCM_TAG_BITS, iv))
            String(cipher.doFinal(ct), Charsets.UTF_8)
        }.getOrNull()
    }

    @Synchronized
    private fun getOrCreateKey(): SecretKey? = runCatching {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(KEY_ALIAS, null) as? SecretKey)?.let { return@runCatching it }
        val kg = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        kg.init(
            KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setRandomizedEncryptionRequired(true)
                .build(),
        )
        kg.generateKey()
    }.getOrNull()

    fun read(file: File): String? {
        val raw = JsonFile.read(file) ?: return null
        if (raw.startsWith(PREFIX)) {
            val key = getOrCreateKey() ?: return null
            return decryptWithKey(raw, key)
        }
        if (getOrCreateKey() != null) write(file, raw)
        return raw
    }

    fun write(file: File, text: String) {
        val payload = getOrCreateKey()?.let { key ->
            runCatching { encryptWithKey(text, key) }.getOrNull()
        } ?: text
        JsonFile.write(file, payload)
    }
}

enum class TouchMode(val id: String) {
    AUTO("auto"), TRACKPAD("trackpad"), TOUCH("touch");

    companion object {
        fun of(id: String?) = entries.firstOrNull { it.id == id } ?: AUTO
    }
}

/** 与 res/xml/locales_config.xml 一致。空标签表示跟随系统，不是固定用系统当前的语言。 */
enum class AppLanguage(val tag: String) {
    SYSTEM(""), ENGLISH("en"), CHINESE("zh-CN");

    companion object {
        fun of(tag: String?) = when (tag?.substringBefore('-')) {
            "en" -> ENGLISH
            "zh" -> CHINESE
            else -> SYSTEM
        }
    }
}

enum class ScaleMode(val id: String) {
    AUTO("auto"), FIT("fit"), FILL("fill"), STRETCH("stretch");

    companion object {
        fun of(id: String?) = entries.firstOrNull { it.id == id } ?: AUTO
    }
}

enum class WheelMode(val id: String) {
    ADAPTIVE("adaptive"), LINEAR("linear");

    companion object {
        fun of(id: String?) = entries.firstOrNull { it.id == id } ?: ADAPTIVE
    }
}

data class Settings(
    val server: String = BuildConfig.DEFAULT_SERVER,
    val fingerprint: String = BuildConfig.DEFAULT_SERVER_FP,
    val trustedServer: String = "",
    val trustedFp: String = "",
    val trustedHosts: Map<String, String> = emptyMap(),
    val deviceName: String = "",
    /** Android 12 及以下的界面语言；Android 13 起由系统保存。 */
    val language: AppLanguage = AppLanguage.SYSTEM,
    val preset: String = "balanced",
    val touchMode: TouchMode = TouchMode.AUTO,
    val audio: Boolean = true,
    val avSync: Boolean = false,
    val codec: String = "",
    val tvScale: ScaleMode = ScaleMode.AUTO,
    val navKeys: Boolean = true,
    val showStats: Boolean = false,
    val autoRotate: Boolean = false,
    val doubleTapKeyboard: Boolean = false,
    val localCursor: Boolean = true,
    val reverseWheel: Boolean = false,
    val wheelSpeed: Int = 100,
    val wheelMode: WheelMode = WheelMode.ADAPTIVE,
    val smoothWheel: Boolean = false,
    val touchScrollSpeed: Int = 100,
    val touchScrollFling: Boolean = false,
    val tipsSeen: Set<String> = emptySet(),
    val identity: String = "",
    val updateProxy: String = "",
    val updateChannel: UpdateChannel = UpdateChannel.STABLE,
    val checkUpdates: Boolean = true,
    val terminalFont: Int = TERMINAL_FONT_DEFAULT,
    val terminalAutoKeyboard: Boolean = false,
    val terminalHaptics: Boolean = true,
    val preferTerminal: Boolean = false,
    val preferViewOnly: Boolean = false,
    val floatingBall: Boolean = false,
    val virtualScrollbar: Boolean = true,
    val virtualMouseButtons: Boolean = true,
    val matchPhoneScreen: PhoneScreenMode = PhoneScreenMode.OFF,
) {
    val learnedFp: String?
        get() {
            val cur = server.trim()
            if (cur.isEmpty()) return null
            return trustedHosts[cur.lowercase()]?.takeIf { it.isNotBlank() }
                ?: trustedFp.takeIf { it.isNotBlank() && trustedServer.trim().equals(cur, ignoreCase = true) }
        }

    fun trustsJson(): JSONObject = JSONObject().apply {
        if (trustedServer.isNotBlank() && trustedFp.isNotBlank()) {
            put(trustedServer.trim().lowercase(), trustedFp.trim())
        }
        trustedHosts.forEach { (k, v) ->
            val nk = k.trim().lowercase()
            val nv = v.trim()
            if (nk.isNotEmpty() && nv.isNotEmpty()) put(nk, nv)
        }
    }

    fun toJson(): JSONObject = JSONObject()
        .put("server", server)
        .put("fingerprint", fingerprint)
        .put("trustedServer", trustedServer)
        .put("trustedFp", trustedFp)
        .put(
            "trustedHosts",
            JSONObject().apply {
                trustedHosts.forEach { (k, v) ->
                    val nk = k.trim().lowercase()
                    val nv = v.trim()
                    if (nk.isNotEmpty() && nv.isNotEmpty()) put(nk, nv)
                }
            },
        )
        .put("deviceName", deviceName)
        .put("language", language.tag.ifEmpty { null })
        .put("preset", preset)
        .put("touchMode", touchMode.id)
        .put("audio", audio)
        .put("avSync", avSync)
        .put("codec", codec)
        .put("tvScale", tvScale.id)
        .put("navKeys", navKeys)
        .put("showStats", showStats)
        .put("autoRotate", autoRotate)
        .put("doubleTapKeyboard", doubleTapKeyboard)
        .put("localCursor", localCursor)
        .put("reverseWheel", reverseWheel)
        .put("wheelSpeed", wheelSpeed)
        .put("wheelMode", wheelMode.id)
        .put("smoothWheel", smoothWheel)
        .put("touchScrollSpeed", touchScrollSpeed)
        .put("touchScrollFling", touchScrollFling)
        .put("tipsSeen", JSONArray(tipsSeen.toList()))
        .put("identity", identity)
        .put("updateProxy", updateProxy)
        .put("updateChannel", updateChannel.id)
        .put("checkUpdates", checkUpdates)
        .put("terminalFont", terminalFont)
        .put("terminalAutoKeyboard", terminalAutoKeyboard)
        .put("terminalHaptics", terminalHaptics)
        .put("preferTerminal", preferTerminal)
        .put("preferViewOnly", preferViewOnly)
        .put("floatingBall", floatingBall)
        .put("virtualScrollbar", virtualScrollbar)
        .put("virtualMouseButtons", virtualMouseButtons)
        .put("matchPhoneScreen", matchPhoneScreen.wire)

    companion object {
        const val WHEEL_SPEED_MIN = 5
        const val WHEEL_SPEED_MAX = 200
        const val WHEEL_SPEED_STEP = 5
        const val TOUCH_SCROLL_MIN = 5
        const val TOUCH_SCROLL_STEP = 5

        const val TOUCH_SCROLL_MAX = 1000

        const val TERMINAL_FONT_MIN = 8
        const val TERMINAL_FONT_MAX = 28
        const val TERMINAL_FONT_DEFAULT = 13

        fun parse(o: JSONObject): Settings {
            val d = Settings()
            val tips = o.optJSONArray("tipsSeen")
            val trustedServer = o.optString("trustedServer", "")
            val trustedFp = o.optString("trustedFp", "")
            val parsedHosts = LinkedHashMap<String, String>()
            val hostsObj = o.optJSONObject("trustedHosts")
            if (hostsObj != null) {
                val keys = hostsObj.keys()
                while (keys.hasNext()) {
                    val k = keys.next()
                    val norm = k.trim().lowercase()
                    val fp = hostsObj.optString(k, "").trim()
                    if (norm.isNotEmpty() && fp.isNotEmpty()) parsedHosts[norm] = fp
                }
            } else if (trustedServer.isNotBlank() && trustedFp.isNotBlank()) {
                parsedHosts[trustedServer.trim().lowercase()] = trustedFp.trim()
            }
            return Settings(
                server = o.optString("server", d.server).ifBlank { d.server },
                fingerprint = o.optString("fingerprint", d.fingerprint),
                trustedServer = trustedServer,
                trustedFp = trustedFp,
                trustedHosts = parsedHosts,
                deviceName = o.optString("deviceName", ""),
                language = AppLanguage.of(o.optStringOrNull("language")),
                preset = o.optString("preset", d.preset),
                touchMode = TouchMode.of(o.optStringOrNull("touchMode")),
                audio = o.optBoolean("audio", d.audio),
                avSync = o.optBoolean("avSync", d.avSync),
                codec = o.optString("codec", d.codec),
                tvScale = ScaleMode.of(o.optStringOrNull("tvScale")),
                navKeys = o.optBoolean("navKeys", d.navKeys),
                showStats = o.optBoolean("showStats", d.showStats),
                autoRotate = o.optBoolean("autoRotate", d.autoRotate),
                doubleTapKeyboard = o.optBoolean("doubleTapKeyboard", d.doubleTapKeyboard),
                localCursor = o.optBoolean("localCursor", d.localCursor),
                reverseWheel = o.optBoolean("reverseWheel", d.reverseWheel),
                wheelSpeed = o.optInt("wheelSpeed", d.wheelSpeed).takeIf { it in WHEEL_SPEED_MIN..WHEEL_SPEED_MAX } ?: d.wheelSpeed,
                wheelMode = WheelMode.of(o.optStringOrNull("wheelMode")),
                smoothWheel = o.optBoolean("smoothWheel", d.smoothWheel),
                touchScrollSpeed = o.optInt("touchScrollSpeed", d.touchScrollSpeed).takeIf { it in TOUCH_SCROLL_MIN..TOUCH_SCROLL_MAX } ?: d.touchScrollSpeed,
                touchScrollFling = o.optBoolean("touchScrollFling", d.touchScrollFling),
                tipsSeen = if (tips == null) emptySet() else (0 until tips.length()).map { tips.getString(it) }.toSet(),
                identity = o.optString("identity", ""),
                updateProxy = app.airhand.android.core.UpdateProxy.normalize(o.optString("updateProxy", "")).orEmpty(),
                updateChannel = UpdateChannel.of(o.optStringOrNull("updateChannel")),
                checkUpdates = o.optBoolean("checkUpdates", d.checkUpdates),
                terminalFont = o.optInt("terminalFont", d.terminalFont)
                    .takeIf { it in TERMINAL_FONT_MIN..TERMINAL_FONT_MAX } ?: d.terminalFont,
                terminalAutoKeyboard = o.optBoolean("terminalAutoKeyboard", d.terminalAutoKeyboard),
                terminalHaptics = o.optBoolean("terminalHaptics", d.terminalHaptics),
                preferTerminal = o.optBoolean("preferTerminal", d.preferTerminal),
                preferViewOnly = o.optBoolean("preferViewOnly", d.preferViewOnly),
                floatingBall = o.optBoolean("floatingBall", d.floatingBall),
                virtualScrollbar = o.optBoolean("virtualScrollbar", d.virtualScrollbar),
                virtualMouseButtons = o.optBoolean("virtualMouseButtons", d.virtualMouseButtons),
                matchPhoneScreen = PhoneScreenMode.fromWire(o.opt("matchPhoneScreen")),
            )
        }
    }
}

class SettingsStore(context: Context) {
    private val file = File(context.filesDir, "settings.json")
    private val _flow = MutableStateFlow(load())
    val flow: StateFlow<Settings> = _flow.asStateFlow()
    val value: Settings get() = _flow.value

    private val systemName: String = defaultDeviceName(context)

    private fun load(): Settings =
        JsonFile.read(file)?.let { runCatching { Settings.parse(JSONObject(it)) }.getOrNull() } ?: Settings()

    @Synchronized
    fun update(f: (Settings) -> Settings) {
        val next = f(_flow.value)
        if (next == _flow.value) return
        _flow.value = next
        JsonFile.write(file, next.toJson().toString())
    }

    fun learnTrust(server: String, fp: String) {
        val srv = server.trim()
        val f = fp.trim()
        if (srv.isEmpty() || f.isEmpty()) return
        val norm = srv.lowercase()
        update { it.copy(trustedServer = srv, trustedFp = f, trustedHosts = it.trustedHosts + (norm to f)) }
    }

    fun deviceName(): String = value.deviceName.trim().ifEmpty { systemName }

    @Synchronized
    fun identity(): String {
        value.identity.takeIf { it.length == 64 }?.let { return it }
        val bytes = ByteArray(32).also { java.security.SecureRandom().nextBytes(it) }
        val hex = bytes.joinToString("") { "%02x".format(it) }
        update { it.copy(identity = hex) }
        return hex
    }

    @Synchronized
    fun learnIdentity(key: String) {
        if (value.identity.length != 64 && key.length == 64) update { it.copy(identity = key) }
    }

    companion object {
        fun defaultDeviceName(context: Context): String {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N_MR1) {
                runCatching {
                    SystemSettings.Global.getString(context.contentResolver, SystemSettings.Global.DEVICE_NAME)
                }.getOrNull()?.takeIf { it.isNotBlank() }?.let { return it }
            }
            val model = Build.MODEL ?: ""
            val maker = Build.MANUFACTURER ?: ""
            return if (model.startsWith(maker, ignoreCase = true)) model
            else "${maker.replaceFirstChar { it.uppercase() }} $model".trim()
        }
    }
}

data class DevicePrefs(
    val privacy: Boolean? = null,
    val autoHostMute: Boolean? = null,
    val autoPrivacy: Boolean? = null,
    val virtualScale: Int? = null,
    val virtualDisplay: Boolean? = null,
    val virtualWidth: Int? = null,
    val virtualHeight: Int? = null,
    val virtualMatchScreen: PhoneScreenMode? = null,
    val audio: Boolean? = null,
    val avSync: Boolean? = null,
    val clipboardSync: Boolean? = null,
    val gamepad: Boolean? = null,
    val quality: app.airhand.android.core.Quality? = null,
    val codec: String? = null,
    val swapCtrlCommand: Boolean? = null,
    val displayName: String? = null,
    val touchMode: String? = null,
    val tvScale: String? = null,
    val updatedAt: Long? = null,
) {
    fun isEmpty(): Boolean =
        privacy == null &&
        autoHostMute == null &&
        autoPrivacy == null &&
        virtualScale == null &&
            virtualDisplay == null &&
            VirtualDisplayRes.sanitize(virtualWidth, virtualHeight) == null &&
            virtualMatchScreen == null &&
            audio == null &&
            avSync == null &&
            clipboardSync == null &&
            gamepad == null &&
            quality == null &&
            codec == null &&
            swapCtrlCommand == null &&
            displayName == null &&
            touchMode == null &&
            tvScale == null

    fun toJson(): JSONObject = JSONObject().apply {
        privacy?.let { put("privacy", it) }
        autoHostMute?.let { put("autoHostMute", it) }
        autoPrivacy?.let { put("autoPrivacy", it) }
        virtualScale?.let { put("virtualScale", it) }
        virtualDisplay?.let { put("virtualDisplay", it) }
        VirtualDisplayRes.sanitize(virtualWidth, virtualHeight)?.let { (w, h) ->
            put("virtualWidth", w)
            put("virtualHeight", h)
        }
        virtualMatchScreen?.let { put("virtualMatchScreen", it.wire) }
        audio?.let { put("audio", it) }
        avSync?.let { put("avSync", it) }
        clipboardSync?.let { put("clipboardSync", it) }
        gamepad?.let { put("gamepad", it) }
        quality?.let { put("quality", it.toJson().put("resolution", it.resolution)) }
        codec?.let { put("codec", it) }
        swapCtrlCommand?.let { put("swapCtrlCommand", it) }
        displayName?.let { put("displayName", it) }
        touchMode?.let { put("touchMode", it) }
        tvScale?.let { put("tvScale", it) }
        updatedAt?.takeIf { it > 0L }?.let { put("updatedAt", it) }
    }

    companion object {
        private val TOUCH_MODES = setOf("trackpad", "touch")
        private val TV_SCALES = setOf("auto", "fit", "fill", "stretch")

        private fun optRoundedInt(o: JSONObject, key: String): Int? {
            val n = o.opt(key) as? Number ?: return null
            val d = n.toDouble()
            return if (d.isFinite()) kotlin.math.round(d).toInt() else null
        }

        fun parse(o: JSONObject?): DevicePrefs? {
            if (o == null) return null
            val privacy = o.opt("privacy") as? Boolean
            val autoHostMute = o.opt("autoHostMute") as? Boolean
            val autoPrivacy = o.opt("autoPrivacy") as? Boolean
            val virtualScale = optRoundedInt(o, "virtualScale")?.takeIf { it in listOf(0, 100, 125, 150, 175, 200) }
            val virtualDisplay = o.opt("virtualDisplay") as? Boolean
            val virtualRes = VirtualDisplayRes.sanitize(
                optRoundedInt(o, "virtualWidth"),
                optRoundedInt(o, "virtualHeight"),
            )
            val virtualMatchScreen = PhoneScreenMode.fromWireNullable(o.opt("virtualMatchScreen"))
            val audio = o.opt("audio") as? Boolean
            val avSync = o.opt("avSync") as? Boolean
            val clipboardSync = o.opt("clipboardSync") as? Boolean
            val gamepad = o.opt("gamepad") as? Boolean
            val quality = app.airhand.android.core.Quality.parse(o.optJSONObject("quality"))
            val codecRaw = o.opt("codec") as? String
            val codec = when {
                codecRaw == null -> null
                codecRaw.isEmpty() -> ""
                else -> app.airhand.android.core.Codec.fromWire(codecRaw)?.wire
            }
            val swapCtrlCommand = o.opt("swapCtrlCommand") as? Boolean
            val displayName = (o.opt("displayName") as? String)?.trim()?.takeIf { it.isNotEmpty() }?.take(128)
            val touchMode = (o.opt("touchMode") as? String)?.lowercase()?.takeIf { it in TOUCH_MODES }
            val tvScale = (o.opt("tvScale") as? String)?.lowercase()?.takeIf { it in TV_SCALES }
            val updatedAt = (o.opt("updatedAt") as? Number)?.toLong()?.takeIf { it > 0L }
            return DevicePrefs(
                privacy = privacy,
                autoHostMute = autoHostMute,
                autoPrivacy = autoPrivacy,
                virtualScale = virtualScale,
                virtualDisplay = virtualDisplay,
                virtualWidth = virtualRes?.first,
                virtualHeight = virtualRes?.second,
                virtualMatchScreen = virtualMatchScreen,
                audio = audio,
                avSync = avSync,
                clipboardSync = clipboardSync,
                gamepad = gamepad,
                quality = quality,
                codec = codec,
                swapCtrlCommand = swapCtrlCommand,
                displayName = displayName,
                touchMode = touchMode,
                tvScale = tvScale,
                updatedAt = updatedAt,
            ).takeIf { !it.isEmpty() }
        }

        fun merge(local: DevicePrefs?, cloud: DevicePrefs?): DevicePrefs? {
            if (local == null || local.isEmpty()) return cloud?.takeIf { !it.isEmpty() }
            if (cloud == null || cloud.isEmpty()) return local
            val lt = local.updatedAt ?: 0L
            val ct = cloud.updatedAt ?: 0L
            val (primary, secondary) = if (lt > ct) local to cloud else cloud to local
            val ts = maxOf(lt, ct).takeIf { it > 0L }
            val pRes = VirtualDisplayRes.sanitize(primary.virtualWidth, primary.virtualHeight)
            val sRes = VirtualDisplayRes.sanitize(secondary.virtualWidth, secondary.virtualHeight)
            val primaryOwnsVirtual = primary.virtualDisplay != null || pRes != null
            val mergedRes = if (primaryOwnsVirtual) pRes else sRes
            return DevicePrefs(
                privacy = primary.privacy ?: secondary.privacy,
                autoHostMute = primary.autoHostMute ?: secondary.autoHostMute,
                autoPrivacy = primary.autoPrivacy ?: secondary.autoPrivacy,
                virtualScale = primary.virtualScale ?: secondary.virtualScale,
                virtualDisplay = primary.virtualDisplay ?: secondary.virtualDisplay,
                virtualWidth = mergedRes?.first,
                virtualHeight = mergedRes?.second,
                virtualMatchScreen = primary.virtualMatchScreen ?: secondary.virtualMatchScreen,
                audio = primary.audio ?: secondary.audio,
                avSync = primary.avSync ?: secondary.avSync,
                clipboardSync = primary.clipboardSync ?: secondary.clipboardSync,
                gamepad = primary.gamepad ?: secondary.gamepad,
                quality = primary.quality ?: secondary.quality,
                codec = primary.codec ?: secondary.codec,
                swapCtrlCommand = primary.swapCtrlCommand ?: secondary.swapCtrlCommand,
                displayName = primary.displayName ?: secondary.displayName,
                touchMode = primary.touchMode ?: secondary.touchMode,
                tvScale = primary.tvScale ?: secondary.tvScale,
                updatedAt = ts,
            ).takeIf { !it.isEmpty() }
        }

        fun patchCloudJson(existing: JSONObject?, next: DevicePrefs): JSONObject {
            val out = if (existing != null) JSONObject(existing.toString()) else JSONObject()
            next.privacy?.let { out.put("privacy", it) }
            next.autoHostMute?.let { out.put("autoHostMute", it) }
            next.autoPrivacy?.let { out.put("autoPrivacy", it) }
            next.virtualScale?.let { out.put("virtualScale", it) }
            next.virtualDisplay?.let { out.put("virtualDisplay", it) }
            val vr = VirtualDisplayRes.sanitize(next.virtualWidth, next.virtualHeight)
            if (vr != null) {
                out.put("virtualWidth", vr.first)
                out.put("virtualHeight", vr.second)
            } else if (next.virtualDisplay != null) {
                out.remove("virtualWidth")
                out.remove("virtualHeight")
            }
            next.virtualMatchScreen?.let { out.put("virtualMatchScreen", it.wire) }
            next.audio?.let { out.put("audio", it) }
            next.avSync?.let { out.put("avSync", it) }
            next.clipboardSync?.let { out.put("clipboardSync", it) }
            next.gamepad?.let { out.put("gamepad", it) }
            next.quality?.let { out.put("quality", it.toJson().put("resolution", it.resolution)) }
            next.codec?.let { out.put("codec", it) }
            next.swapCtrlCommand?.let { out.put("swapCtrlCommand", it) }
            next.displayName?.let { out.put("displayName", it) }
            next.touchMode?.let { out.put("touchMode", it) }
            next.tvScale?.let { out.put("tvScale", it) }
            next.updatedAt?.takeIf { it > 0L }?.let { out.put("updatedAt", it) }
            return out
        }
    }
}

data class SavedDevice(
    val code: String,
    val alias: String? = null,
    val hostName: String = "",
    val hostOs: String = "",
    val resume: String? = null,
    val lastUsed: Long = 0,
    val hostKey: String? = null,
    val swapCtrlCommand: Boolean = false,
    val prefs: DevicePrefs? = null,
) {
    fun title(): String = alias?.takeIf { it.isNotBlank() } ?: hostName.takeIf { it.isNotBlank() } ?: ""

    fun effectivePrefs(): DevicePrefs? = when {
        prefs == null && swapCtrlCommand -> DevicePrefs(swapCtrlCommand = true)
        prefs != null && prefs.swapCtrlCommand == null && swapCtrlCommand -> prefs.copy(swapCtrlCommand = true)
        else -> prefs
    }

    fun toJson(): JSONObject = JSONObject()
        .put("code", code)
        .put("alias", alias ?: JSONObject.NULL)
        .put("hostName", hostName)
        .put("hostOs", hostOs)
        .put("resume", resume ?: JSONObject.NULL)
        .put("lastUsed", lastUsed)
        .put("hostKey", hostKey ?: JSONObject.NULL)
        .put("swapCtrlCommand", swapCtrlCommand)
        .apply {
            prefs?.takeIf { !it.isEmpty() }?.let { put("prefs", it.toJson()) }
        }

    companion object {
        fun parse(o: JSONObject) = SavedDevice(
            code = o.getString("code"),
            alias = o.optStringOrNull("alias"),
            hostName = o.optString("hostName"),
            hostOs = o.optString("hostOs"),
            resume = o.optStringOrNull("resume"),
            lastUsed = o.optLong("lastUsed"),
            hostKey = o.optStringOrNull("hostKey"),
            swapCtrlCommand = o.optBoolean("swapCtrlCommand"),
            prefs = DevicePrefs.parse(o.optJSONObject("prefs")),
        )
    }
}

class DeviceStore(context: Context) {
    private val file = File(context.filesDir, "devices.json")
    private val _flow = MutableStateFlow(load())
    val flow: StateFlow<List<SavedDevice>> = _flow.asStateFlow()

    private fun load(): List<SavedDevice> {
        val text = JsonFile.read(file) ?: return emptyList()
        return runCatching {
            val a = JSONArray(text)
            (0 until a.length()).mapNotNull { runCatching { SavedDevice.parse(a.getJSONObject(it)) }.getOrNull() }
        }.getOrDefault(emptyList()).sortedByDescending { it.lastUsed }
    }

    @Synchronized
    private fun set(list: List<SavedDevice>) {
        val sorted = list.sortedByDescending { it.lastUsed }.take(MAX)
        _flow.value = sorted
        JsonFile.write(file, JSONArray(sorted.map { it.toJson() }).toString())
    }

    fun get(code: String): SavedDevice? = _flow.value.firstOrNull { it.code == code }

    @Synchronized
    fun connected(
        code: String,
        hostName: String,
        hostOs: String,
        resume: String,
        hostKey: String?,
        prefs: DevicePrefs? = null,
    ) {
        val old = get(code)
        val mergedPrefs = prefs?.takeIf { !it.isEmpty() } ?: old?.prefs
        val d = (old ?: SavedDevice(code)).copy(
            hostName = hostName.ifBlank { old?.hostName ?: "" },
            hostOs = hostOs.ifBlank { old?.hostOs ?: "" },
            resume = resume,
            lastUsed = System.currentTimeMillis(),
            hostKey = hostKey?.takeIf { it.isNotBlank() } ?: old?.hostKey,
            swapCtrlCommand = mergedPrefs?.swapCtrlCommand ?: (old?.swapCtrlCommand ?: false),
            prefs = mergedPrefs,
        )
        set(_flow.value.filter { it.code != code } + d)
    }

    @Synchronized
    fun savePrefs(
        code: String,
        prefs: DevicePrefs,
        hostName: String = "",
        hostOs: String = "",
        hostKey: String? = null,
    ) {
        val old = get(code)
        val nextPrefs = prefs.takeIf { !it.isEmpty() }
        val d = (old ?: SavedDevice(
            code = code,
            hostName = hostName,
            hostOs = hostOs,
            lastUsed = System.currentTimeMillis(),
            hostKey = hostKey?.takeIf { it.isNotBlank() },
        )).copy(
            hostName = (old?.hostName ?: "").ifBlank { hostName },
            hostOs = (old?.hostOs ?: "").ifBlank { hostOs },
            hostKey = old?.hostKey?.takeIf { it.isNotBlank() } ?: hostKey?.takeIf { it.isNotBlank() },
            swapCtrlCommand = nextPrefs?.swapCtrlCommand ?: (old?.swapCtrlCommand ?: false),
            prefs = nextPrefs,
        )
        set(_flow.value.filter { it.code != code } + d)
    }

    @Synchronized
    fun rename(code: String, alias: String?) {
        set(_flow.value.map { if (it.code == code) it.copy(alias = alias?.trim()?.ifEmpty { null }) else it })
    }

    @Synchronized
    fun setSwapCtrlCommand(code: String, on: Boolean) {
        val now = System.currentTimeMillis()
        set(_flow.value.map {
            if (it.code == code) {
                val nextPrefs = (it.effectivePrefs() ?: DevicePrefs()).copy(
                    swapCtrlCommand = on,
                    updatedAt = now,
                )
                it.copy(swapCtrlCommand = on, prefs = nextPrefs)
            } else {
                it
            }
        })
    }

    @Synchronized
    fun delete(code: String) = set(_flow.value.filter { it.code != code })

    @Synchronized
    fun restore(d: SavedDevice) = set(_flow.value.filter { it.code != d.code } + d)

    @Synchronized
    fun clear() = set(emptyList())

    companion object {
        const val MAX = 50
    }
}

data class HostCode(val code: Int, val secret: String)

class HostCodeStore(context: Context) {
    private val file = File(context.filesDir, "host.json")

    @Synchronized
    fun load(): HostCode? = SecretFile.read(file)?.let {
        runCatching {
            val o = JSONObject(it)
            HostCode(o.getInt("code"), o.getString("secret"))
        }.getOrNull()
    }

    @Synchronized
    fun save(c: HostCode?) {
        if (c == null) {
            AtomicFile(file).delete()
        } else {
            SecretFile.write(file, JSONObject().put("code", c.code).put("secret", c.secret).toString())
        }
    }
}

data class PairedDevice(val key: String, val name: String, val since: Long)

data class Pairing(val code: String, val locked: Boolean, val paired: List<PairedDevice>) {
    fun toJson(): JSONObject = JSONObject()
        .put("code", code)
        .put("locked", locked)
        .put("paired", JSONArray(paired.map { JSONObject().put("key", it.key).put("name", it.name).put("since", it.since) }))

    companion object {
        fun parse(o: JSONObject): Pairing {
            val list = o.optJSONArray("paired") ?: JSONArray()
            return Pairing(
                code = o.optString("code"),
                locked = o.optBoolean("locked"),
                paired = (0 until list.length()).mapNotNull { i ->
                    list.optJSONObject(i)?.let { PairedDevice(it.optString("key"), it.optString("name"), it.optLong("since")) }
                },
            )
        }
    }
}

class PairingStore(context: Context) {
    private val file = File(context.filesDir, "pairing.json")
    private val _flow = MutableStateFlow(load())
    val flow: StateFlow<Pairing?> = _flow.asStateFlow()
    val value: Pairing? get() = _flow.value

    private fun load(): Pairing? = JsonFile.read(file)?.let { runCatching { Pairing.parse(JSONObject(it)) }.getOrNull() }

    @Synchronized
    fun save(p: Pairing?) {
        if (p == null) AtomicFile(file).delete() else JsonFile.write(file, p.toJson().toString())
        _flow.value = p
    }

    @Synchronized
    fun forget() {
        value?.let { save(it.copy(paired = emptyList())) }
    }
}
