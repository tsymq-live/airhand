package app.airhand.android.core

import org.json.JSONArray
import org.json.JSONObject

enum class Codec(val id: Int, val wire: String, val mime: String, val label: String) {
    H264(0, "h264", "video/avc", "H.264"),
    H265(1, "h265", "video/hevc", "H.265 / HEVC"),
    AV1(2, "av1", "video/av01", "AV1");

    companion object {
        fun fromWire(s: String?): Codec? = entries.firstOrNull { it.wire.equals(s, ignoreCase = true) }
        fun fromId(id: Int): Codec? = entries.firstOrNull { it.id == id }

        val PRIORITY = listOf(AV1, H265, H264)
    }
}

data class Quality(
    val fps: Int,
    val kbps: Int,
    val maxShort: Int,
    val adaptive: Boolean = true,
    val codec: Codec = Codec.H264,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("fps", fps)
        .put("bitrateKbps", kbps)
        .put("maxShort", maxShort)
        .put("adaptive", adaptive)
        .put("codec", codec.wire)

    companion object {
        fun parse(o: JSONObject?): Quality? {
            if (o == null) return null
            val fps = (o.opt("fps") as? Number)?.toInt() ?: return null
            val kbps = (o.opt("bitrateKbps") as? Number)?.toInt() ?: return null
            val maxShort = (o.opt("maxShort") as? Number)?.toInt() ?: return null
            if (fps !in 1..120 || kbps !in 100..100_000 || maxShort < 0) return null
            val adaptive = (o.opt("adaptive") as? Boolean) ?: true
            val codec = (o.opt("codec") as? String)?.let(Codec::fromWire) ?: Codec.H264
            return Quality(fps, kbps, maxShort, adaptive, codec)
        }
    }
}

enum class Preset(val id: String, val fps: Int, val kbps: Int, val maxShort: Int) {
    SAVER("saver", 24, 1200, 720),
    BALANCED("balanced", 30, 4000, 1080),
    SMOOTH("smooth", 60, 8000, 1080),
    HD("hd", 60, 16000, 1440),
    NATIVE("native", 60, 30000, 0);

    fun quality(codec: Codec) =
        Quality(fps, kbps, maxShort, true, codec)

    companion object {
        val DEFAULT = BALANCED
        fun of(id: String?) = entries.firstOrNull { it.id == id } ?: DEFAULT
        fun match(q: Quality) = entries.firstOrNull { it.fps == q.fps && it.kbps == q.kbps && it.maxShort == q.maxShort }
    }
}

data class Problem(
    val kind: String,
    val detail: String? = null,
    val server: Int? = null,
    val client: Int? = null,
    val peer: Int? = null,
    val ours: Int? = null,
) {
    val isFinal get() = kind in FINAL

    val needsPairing get() =
        kind == "pairingRequired" || kind == "pairingFailed" || kind == "pairingUnavailable" || kind == "hostKeyChanged"

    companion object {
        private val FINAL = setOf(
            "kicked", "codeChanged", "guestRelayDisabled", "hostKeyChanged", "pairingRequired", "pairingFailed", "pairingUnavailable", "peerIncompatible",
        )

        fun parse(o: JSONObject?): Problem = if (o == null) Problem("failed", "?") else Problem(
            kind = o.optString("kind", "failed"),
            detail = o.optStringOrNull("detail"),
            server = if (o.has("server")) o.optInt("server") else null,
            client = if (o.has("client")) o.optInt("client") else null,
            peer = if (o.has("peer")) o.optInt("peer") else null,
            ours = if (o.has("ours")) o.optInt("ours") else null,
        )
    }
}

sealed interface ServerState {
    data object Connecting : ServerState
    data object Connected : ServerState
    data class Disconnected(val reason: Problem) : ServerState

    companion object {
        fun parse(o: JSONObject): ServerState = when (o.optString("state")) {
            "connected" -> Connected
            "disconnected" -> Disconnected(Problem.parse(o.optJSONObject("reason")))
            else -> Connecting
        }
    }
}

data class DisplayInfo(val index: Int, val name: String, val width: Int, val height: Int, val primary: Boolean) {
    fun toJson(): JSONObject = JSONObject()
        .put("index", index).put("name", name).put("x", 0).put("y", 0)
        .put("width", width).put("height", height).put("primary", primary)

    companion object {
        fun parse(o: JSONObject) = DisplayInfo(
            o.optInt("index"), o.optString("name"), o.optInt("width"), o.optInt("height"), o.optBoolean("primary"),
        )

        fun parseList(a: JSONArray?): List<DisplayInfo> =
            if (a == null) emptyList() else (0 until a.length()).map { parse(a.getJSONObject(it)) }
    }
}

data class HostHello(
    val hostname: String,
    val os: String,
    val version: String,
    val displays: List<DisplayInfo>,
    val current: Int,
    val codecs: List<Codec>,
    val platform: OsKind,
    val touch: Boolean,
    val actions: List<SystemAction>,
)

enum class SystemAction(val wire: String) {
    BACK("back"),
    HOME("home"),
    RECENTS("recents"),
    NOTIFICATIONS("notifications"),
    QUICK_SETTINGS("quickSettings"),
    SCREENSHOT("screenshot"),
    LOCK_SCREEN("lockScreen"),
    POWER_MENU("powerMenu"),
    VOLUME_UP("volumeUp"),
    VOLUME_DOWN("volumeDown");

    companion object {
        fun fromWire(s: String?) = entries.firstOrNull { it.wire == s }
    }
}

data class EncoderInfo(val codec: Codec, val name: String, val hardware: Boolean, val width: Int, val height: Int)

data class Notice(
    val kind: String,
    val detail: String? = null,
    val screen: Boolean = false,
    val input: Boolean = false,
    val active: Boolean = false,
)

data class Stats(
    val fps: Float,
    val kbps: Float,
    val rttMs: Float?,
    val width: Int,
    val height: Int,
    val direct: Boolean,
    val jitterMs: Float?,
    val stallPct: Float,
)

data class DecoderStats(
    val codec: Codec,
    val name: String,
    val hardware: Boolean,
    val decodeMs: Float?,
)

enum class OsKind(val wire: String) {
    WINDOWS("windows"), MAC("mac"), LINUX("linux"), ANDROID("android"), IOS("ios"), UNKNOWN("");

    val isPhone: Boolean get() = this == ANDROID || this == IOS

    companion object {
        fun fromWire(s: String?): OsKind = entries.firstOrNull { it.wire == s && s.isNotEmpty() } ?: UNKNOWN

        fun of(os: String?): OsKind {
            val s = os?.lowercase() ?: return UNKNOWN
            return when {
                s.startsWith("android") -> ANDROID
                s.startsWith("ios") || s.startsWith("ipados") -> IOS
                s.contains("windows") -> WINDOWS
                s.contains("mac") || s.contains("os x") -> MAC
                s.isNotBlank() -> LINUX
                else -> UNKNOWN
            }
        }
    }
}

enum class PrivacyState(val wire: String) {
    UNAVAILABLE("unavailable"),

    NOT_ALLOWED("notAllowed"),
    OFF("off"),

    STARTING("starting"),
    ON("on"),

    FAILED("failed");

    val active get() = this == ON || this == STARTING

    val usable get() = this != UNAVAILABLE && this != NOT_ALLOWED

    companion object {
        fun fromWire(s: String?): PrivacyState = entries.firstOrNull { it.wire == s } ?: UNAVAILABLE
    }
}

enum class VirtualDisplayState(val wire: String) {
    UNAVAILABLE("unavailable"),
    OFF("off"),
    STARTING("starting"),
    ON("on"),
    FAILED("failed");

    val active get() = this == ON || this == STARTING

    val usable get() = this != UNAVAILABLE

    companion object {
        fun fromWire(s: String?): VirtualDisplayState = entries.firstOrNull { it.wire == s } ?: UNAVAILABLE
    }
}

data class VirtualDisplayConfig(
    val on: Boolean = true,
    val width: Int = 0,
    val height: Int = 0,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("on", on)
        .put("width", width)
        .put("height", height)
}

object VirtualDisplayRes {
    const val MIN_WIDTH = 640
    const val MAX_WIDTH = 7680
    const val MIN_HEIGHT = 480
    const val MAX_HEIGHT = 4320

    val PRESETS: List<Pair<Int, Int>> = listOf(
        0 to 0,
        1280 to 720,
        1600 to 900,
        1920 to 1080,
        1920 to 1200,
        2560 to 1440,
        2560 to 1600,
        3440 to 1440,
        3840 to 2160,
    )

    fun sanitize(width: Int?, height: Int?): Pair<Int, Int>? {
        if (width == null || height == null || width <= 0 || height <= 0) return null
        val w = width.coerceIn(MIN_WIDTH, MAX_WIDTH) and -2
        val h = height.coerceIn(MIN_HEIGHT, MAX_HEIGHT) and -2
        return w to h
    }

    fun clamp(width: Int, height: Int): Pair<Int, Int> = sanitize(width, height) ?: (0 to 0)
}

enum class GamepadSupport(val wire: String) {
    UNSUPPORTED("unsupported"),

    NO_DRIVER("noDriver"),

    NO_PERMISSION("noPermission"),
    READY("ready"),

    FAILED("failed");

    val usable get() = this == READY || this == FAILED

    companion object {
        fun fromWire(s: String?): GamepadSupport = entries.firstOrNull { it.wire == s } ?: UNSUPPORTED
    }
}

object Code {
    fun parse(input: String): String? {
        val digits = input.filter { !it.isWhitespace() && it != '-' }
        if (digits.length != 6 || !digits.all { it in '0'..'9' } || digits[0] == '0') return null
        return digits
    }

    fun find(text: String?): String? {
        if (text == null || text.length > 200) return null
        val m = Regex("(?<!\\d)([1-9]\\d{2})[\\s-]?(\\d{3})(?!\\d)").find(text) ?: return null
        return m.groupValues[1] + m.groupValues[2]
    }

    fun format(code: String): String = if (code.length == 6) code.substring(0, 3) + " " + code.substring(3) else code

    fun digits(input: String): String = input.filter { it in '0'..'9' }
}

fun JSONObject.optStringOrNull(key: String): String? = if (has(key) && !isNull(key)) optString(key) else null

fun hex(b: ByteArray): String = b.joinToString("") { "%02x".format(it) }
