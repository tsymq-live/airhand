package app.airhand.android.core

import org.json.JSONArray
import org.json.JSONObject

enum class Codec(val id: Int, val wire: String, val mime: String, val label: String) {
    H264(0, "h264", "video/avc", "H.264"),
    H265(1, "h265", "video/hevc", "H.265 / HEVC"),
    AV1(2, "av1", "video/av01", "AV1"),
    AV1_HIGH(3, "av1High", "", "AV1 4:4:4"),
    RIV(4, "riv", "", "RIV");

    val rivBit get() = when (this) {
        AV1 -> 4
        H265 -> 8
        H264 -> 16
        else -> 0
    }

    companion object {
        fun fromWire(s: String?): Codec? = entries.firstOrNull { it.wire.equals(s, ignoreCase = true) }
        fun fromId(id: Int): Codec? = entries.firstOrNull { it.id == id }

        val VIDEO = listOf(AV1, H265, H264)
        val ANDROID = listOf(RIV) + VIDEO
        val PRIORITY = ANDROID
    }
}

enum class MicState(val wire: String) {
    UNSUPPORTED("unsupported"), NO_DEVICE("noDevice"), READY("ready"), BUSY("busy"), FAILED("failed"),
    STEAM_MISSING("steamMissing"), PREPARING("preparing"), SETUP_FAILED("setupFailed"), NO_DRIVER("noDriver");

    companion object {
        fun fromWire(s: String?): MicState = entries.firstOrNull { it.wire == s } ?: UNSUPPORTED
    }
}

data class Quality(
    val fps: Int,
    val kbps: Int,
    val maxShort: Int,
    val adaptive: Boolean = true,
    val codec: Codec = Codec.H264,
    val rivVideoMask: Int = 0,
    val resolution: Int? = null, // null = legacy, -1 = auto, 0 = native, otherwise fixed short edge
) {
    fun toJson(): JSONObject = JSONObject()
        .put("fps", fps)
        .put("bitrateKbps", kbps)
        .put("maxShort", maxShort)
        .put("adaptive", adaptive)
        .put("codec", codec.wire)
        .apply { if (codec == Codec.RIV) put("rivVideoMask", rivVideoMask) }

    companion object {
        fun parse(o: JSONObject?): Quality? {
            if (o == null) return null
            val fps = (o.opt("fps") as? Number)?.toInt() ?: return null
            val kbps = (o.opt("bitrateKbps") as? Number)?.toInt() ?: return null
            val maxShort = (o.opt("maxShort") as? Number)?.toInt() ?: return null
            if (fps !in 1..120 || kbps !in 100..100_000 || maxShort < 0) return null
            val adaptive = (o.opt("adaptive") as? Boolean) ?: true
            val codec = (o.opt("codec") as? String)?.let(Codec::fromWire) ?: Codec.H264
            return Quality(fps, kbps, maxShort, adaptive, codec, resolution = o.optInt("resolution", -2).takeIf { it in -1..0 || it in 64..65535 })
        }

        fun mbps(kbps: Int): String = if (kbps % 1000 == 0) "${kbps / 1000}" else "%.1f".format(java.util.Locale.US, kbps / 1000f)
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
            "kicked", "codeChanged", "guestRelayDisabled", "sessionLimitReached", "hostKeyChanged", "pairingRequired", "pairingFailed", "pairingUnavailable", "peerIncompatible",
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

/**
 * `direct`：被控端当前是否选用直连传输画面和声音，静止画面也会更新。
 */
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
        private val IOS_WORD = Regex("""\bios\b|\bios\d""")

        fun fromWire(s: String?): OsKind = entries.firstOrNull { it.wire == s && s.isNotEmpty() } ?: UNKNOWN

        fun of(os: String?): OsKind {
            val s = os?.lowercase() ?: return UNKNOWN
            return when {
                s.contains("android") -> ANDROID
                s.startsWith("ios") || s.startsWith("ipados") || s.contains("iphone") || s.contains("ipad") || IOS_WORD.containsMatchIn(s) -> IOS
                s.contains("windows") -> WINDOWS
                s.contains("mac") || s.contains("os x") || s.contains("darwin") -> MAC
                s.isNotBlank() -> LINUX
                else -> UNKNOWN
            }
        }
    }
}

enum class DeviceForm { DESKTOP, LAPTOP, PHONE, TABLET, TV, SERVER }

enum class OsBrand { WINDOWS, APPLE, ANDROID, UBUNTU, LINUX, HARMONY, NONE }

data class DeviceIconSpec(val form: DeviceForm, val brand: OsBrand) {
    companion object {
        private val OS_ANDROID = Regex("""android""")
        private val OS_HARMONY = Regex("""harmonyos|openharmony|鸿蒙""")
        private val OS_IOS = Regex("""ipados|iphone|ipad|\bios\b|\bios\d""")
        private val OS_WINDOWS = Regex("""windows|\bwin(?:10|11|7|8|xp|nt|32|64)\b""")
        private val OS_MACOS = Regex("""macos|mac\s*os|\bos\s*x\b|darwin""")
        private val OS_UBUNTU = Regex("""ubuntu""")
        private val OS_LINUX = Regex(
            """linux|debian|fedora|arch|centos|rhel|red\s*hat|rocky|alma|alpine|opensuse|suse|manjaro|mint|kali|pop!?_?os|gentoo|nixos|deepin|uos|kylin|elementary|zorin|raspbian|armbian|openwrt|freebsd|unix""",
        )

        private val HINT_ANDROID = Regex(
            """\bandroid\b|\bpixel\b|\bredmi\b|\bxiaomi\b|\bhuawei\b|\boppo\b|\bvivo\b|\boneplus\b|\brealme\b|\bhonor\b|\bmeizu\b|\biqoo\b|galaxy\s*(?:s|a|z|note|fold|flip|tab)|小米|红米|华为|荣耀|魅族|一加""",
        )
        private val HINT_HARMONY = Regex("""harmonyos|openharmony|鸿蒙""")
        private val HINT_APPLE = Regex("""iphone|ipad|ipados|\bios\b|macbook|\bimac\b|\bmac\s*(?:mini|studio|pro)\b|\bmacos\b""")
        private val HINT_WINDOWS = Regex("""\bwindows\b|\bwin(?:10|11)\b|\bsurface\b""")
        private val HINT_UBUNTU = Regex("""\bubuntu\b""")
        private val HINT_LINUX = Regex("""\blinux\b|\bdebian\b|\bfedora\b|\barchlinux\b|\bcentos\b|\bmanjaro\b|\bnixos\b|\bpve\b|\bproxmox\b|\braspberry\b""")

        private val TV_HINT = Regex(
            """\btv\b|television|google\s*tv|apple\s*tv|smart\s*tv|fire\s*tv|chromecast|shield|mi\s*box|智慧屏|电视|机顶盒|盒子""",
        )
        private val TABLET_HINT = Regex("""ipad|ipados|\btablet\b|matepad|galaxy\s*tab|mi\s*pad|\bpad\b|\btab\b|平板""")
        private val SERVER_OS = Regex("""server|\bnas\b|truenas|unraid|synology|proxmox|esxi|openwrt|fnos""")
        private val SERVER_HINT = Regex("""\bnas\b|\bserver\b|\bsrv\b|\brack\b|\bpve\b|proxmox|synology|truenas|unraid|qnap|群晖|威联通|飞牛|节点|服务器""")
        private val LAPTOP_HINT = Regex(
            """macbook|laptop|notebook|thinkpad|ideapad|thinkbook|zenbook|vivobook|zephyrus|matebook|magicbook|redmibook|xiaomibook|surface\s*(?:laptop|book)|xps\s*1[34567]|elitebook|probook|spectre|envy|latitude|\bgram\b|ultrabook|笔记本|轻薄本|游戏本""",
        )
        private val PHONE_HINT = Regex("""iphone|\bphone\b|\bandroid\b|\bpixel\b|手机""")
        private val ANDROID_TABLET_OS = Regex("""tablet|\bpad\b""")
        private val IPAD_OS = Regex("""ipados|ipad""")
        private val IOS_OR_IPHONE_OS = Regex("""\bios\b|\bios\d|iphone""")

        fun resolve(os: String?, hostname: String? = null, name: String? = null): DeviceIconSpec {
            val osLower = (os ?: "").trim().lowercase()
            val hintText = "${hostname ?: ""} ${name ?: ""}".lowercase()

            var osIsDesktop = false
            val brand = when {
                OS_ANDROID.containsMatchIn(osLower) -> OsBrand.ANDROID
                OS_HARMONY.containsMatchIn(osLower) -> OsBrand.HARMONY
                OS_IOS.containsMatchIn(osLower) -> OsBrand.APPLE
                OS_WINDOWS.containsMatchIn(osLower) -> {
                    osIsDesktop = true
                    OsBrand.WINDOWS
                }
                OS_MACOS.containsMatchIn(osLower) -> {
                    osIsDesktop = true
                    OsBrand.APPLE
                }
                OS_UBUNTU.containsMatchIn(osLower) -> {
                    osIsDesktop = true
                    OsBrand.UBUNTU
                }
                OS_LINUX.containsMatchIn(osLower) -> {
                    osIsDesktop = true
                    OsBrand.LINUX
                }
                HINT_ANDROID.containsMatchIn(hintText) -> OsBrand.ANDROID
                HINT_HARMONY.containsMatchIn(hintText) -> OsBrand.HARMONY
                HINT_APPLE.containsMatchIn(hintText) -> OsBrand.APPLE
                HINT_WINDOWS.containsMatchIn(hintText) -> OsBrand.WINDOWS
                HINT_UBUNTU.containsMatchIn(hintText) -> OsBrand.UBUNTU
                HINT_LINUX.containsMatchIn(hintText) -> OsBrand.LINUX
                else -> OsBrand.NONE
            }

            val form = when {
                IPAD_OS.containsMatchIn(osLower) -> DeviceForm.TABLET
                OS_ANDROID.containsMatchIn(osLower) -> when {
                    TV_HINT.containsMatchIn(osLower) || TV_HINT.containsMatchIn(hintText) -> DeviceForm.TV
                    ANDROID_TABLET_OS.containsMatchIn(osLower) || TABLET_HINT.containsMatchIn(hintText) -> DeviceForm.TABLET
                    else -> DeviceForm.PHONE
                }
                IOS_OR_IPHONE_OS.containsMatchIn(osLower) -> {
                    if (hintText.contains("ipad")) DeviceForm.TABLET else DeviceForm.PHONE
                }
                OS_HARMONY.containsMatchIn(osLower) -> when {
                    TABLET_HINT.containsMatchIn(osLower) || TABLET_HINT.containsMatchIn(hintText) -> DeviceForm.TABLET
                    TV_HINT.containsMatchIn(osLower) || TV_HINT.containsMatchIn(hintText) -> DeviceForm.TV
                    else -> DeviceForm.PHONE
                }
                SERVER_OS.containsMatchIn(osLower) || SERVER_HINT.containsMatchIn(hintText) -> DeviceForm.SERVER
                LAPTOP_HINT.containsMatchIn(hintText) -> DeviceForm.LAPTOP
                !osIsDesktop && TV_HINT.containsMatchIn(hintText) -> DeviceForm.TV
                !osIsDesktop && TABLET_HINT.containsMatchIn(hintText) -> DeviceForm.TABLET
                !osIsDesktop && PHONE_HINT.containsMatchIn(hintText) -> DeviceForm.PHONE
                else -> DeviceForm.DESKTOP
            }

            return DeviceIconSpec(form = form, brand = brand)
        }
    }
}

enum class PrivacyState(val wire: String) {
    UNAVAILABLE("unavailable"),

    NOT_ALLOWED("notAllowed"),
    OFF("off"),

    STARTING("starting"),
    ON("on"),

    FAILED("failed"),

    SCREEN_ONLY("screenOnly");

    val confirmed get() = this == ON || this == SCREEN_ONLY
    val active get() = confirmed || this == STARTING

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
    val scale: Int = 0,
    val position: Int = 0,
) {
    fun toJson(): JSONObject = JSONObject()
        .apply { if (on && position in 1..4) put("position", position) }
        .apply { if (on && scale > 0) put("scale", scale) }
        .put("on", on)
        .put("width", width)
        .put("height", height)
}

enum class PhoneScreenMode(val wire: String) {
    OFF("off"),
    LANDSCAPE("landscape"),
    PORTRAIT("portrait");

    val enabled: Boolean get() = this != OFF
    val landscape: Boolean get() = this == LANDSCAPE

    companion object {
        fun fromWire(value: Any?): PhoneScreenMode = fromWireNullable(value) ?: OFF

        fun fromWireNullable(value: Any?): PhoneScreenMode? = when (value) {
            is String -> when (value.trim().lowercase()) {
                "off" -> OFF
                "landscape" -> LANDSCAPE
                "portrait" -> PORTRAIT
                else -> null
            }
            is Boolean -> if (value) LANDSCAPE else OFF
            else -> null
        }
    }
}

object VirtualDisplayRes {
    fun needsPortraitPrivacy(width: Int, height: Int, overrideOn: Boolean?, state: PrivacyState?): Boolean =
        width > 0 && height > width && overrideOn != false && (state == null || (state.usable && !state.active))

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

    fun orient(width: Int, height: Int, landscape: Boolean): Pair<Int, Int> {
        val longSide = maxOf(width, height)
        val shortSide = minOf(width, height)
        return if (landscape) longSide to shortSide else shortSide to longSide
    }

    fun fitScreen(width: Int, height: Int): Pair<Int, Int>? {
        if (width <= 0 || height <= 0) return null
        var w = width.toDouble()
        var h = height.toDouble()
        if (w < MIN_WIDTH || h < MIN_HEIGHT) {
            val up = maxOf(MIN_WIDTH / w, MIN_HEIGHT / h)
            w *= up
            h *= up
        }
        if (w > MAX_WIDTH || h > MAX_HEIGHT) {
            val down = minOf(MAX_WIDTH / w, MAX_HEIGHT / h)
            w *= down
            h *= down
        }
        return sanitize(kotlin.math.round(w).toInt(), kotlin.math.round(h).toInt())
    }
}

data class PortraitAutoEffect(
    val virtualDisplayOn: Boolean? = null,
    val privacyOn: Boolean? = null,
)

data class PortraitAutoState(
    val inPortrait: Boolean = false,
    val active: Boolean = false,
    val restoreVirtualActive: Boolean = false,
    val restorePrivacyActive: Boolean = false,
    val ownsVirtualEnable: Boolean = false,
    val ownsVirtualResolution: Boolean = false,
    val ownsPrivacyEnable: Boolean = false,
    val pendingVirtualSync: Boolean = false,
    val pendingPrivacySync: Boolean = false,
) {
    fun effectiveMatchMode(base: PhoneScreenMode): PhoneScreenMode =
        if (active && ownsVirtualResolution) PhoneScreenMode.PORTRAIT else base

    fun wantsVirtualOnConnect(baseVirtualWanted: Boolean): Boolean =
        baseVirtualWanted || (active && (ownsVirtualEnable || restoreVirtualActive))

    fun wantsPrivacyOnConnect(basePrivacyWanted: Boolean): Boolean =
        basePrivacyWanted || (active && (ownsPrivacyEnable || restorePrivacyActive))

    fun onOrientationChanged(
        portrait: Boolean,
        eligible: Boolean,
        currentVirtualActive: Boolean,
        currentPrivacyActive: Boolean,
        baseMatchMode: PhoneScreenMode,
        virtualState: VirtualDisplayState?,
        privacyState: PrivacyState?,
    ): Pair<PortraitAutoState, PortraitAutoEffect> {
        if (!eligible) {
            return PortraitAutoState(inPortrait = portrait) to PortraitAutoEffect()
        }
        if (portrait) {
            if (inPortrait) return this to PortraitAutoEffect()
            if (virtualState == VirtualDisplayState.UNAVAILABLE) {
                return PortraitAutoState(inPortrait = true) to PortraitAutoEffect()
            }
            val ownsVd = !currentVirtualActive
            val ownsRes = !currentVirtualActive || baseMatchMode != PhoneScreenMode.PORTRAIT
            val privacyBlocked = privacyState != null && !privacyState.usable
            val ownsPriv = !currentPrivacyActive && !privacyBlocked
            val needVdCmd = ownsVd || ownsRes
            val vdOn: Boolean?
            val pendingVd: Boolean
            if (needVdCmd) {
                if (virtualState != null) {
                    vdOn = true
                    pendingVd = false
                } else {
                    vdOn = null
                    pendingVd = true
                }
            } else {
                vdOn = null
                pendingVd = false
            }
            val privOn: Boolean?
            val pendingPriv: Boolean
            if (ownsPriv) {
                if (virtualState != null && privacyState != null) {
                    privOn = true
                    pendingPriv = false
                } else {
                    privOn = null
                    pendingPriv = true
                }
            } else {
                privOn = null
                pendingPriv = false
            }
            val next = PortraitAutoState(
                inPortrait = true,
                active = ownsVd || ownsRes || ownsPriv,
                restoreVirtualActive = currentVirtualActive,
                restorePrivacyActive = currentPrivacyActive,
                ownsVirtualEnable = ownsVd,
                ownsVirtualResolution = ownsRes,
                ownsPrivacyEnable = ownsPriv,
                pendingVirtualSync = pendingVd,
                pendingPrivacySync = pendingPriv,
            )
            return next to PortraitAutoEffect(virtualDisplayOn = vdOn, privacyOn = privOn)
        } else {
            if (!active) {
                return PortraitAutoState(inPortrait = false) to PortraitAutoEffect()
            }
            // Rotation never releases a privacy lease.
            val privacyStaysOn = currentPrivacyActive
            val vdOn = when {
                ownsVirtualEnable && !privacyStaysOn -> if (currentVirtualActive) false else null
                ownsVirtualResolution -> if (currentVirtualActive) true else null
                else -> null
            }
            return PortraitAutoState(inPortrait = false) to PortraitAutoEffect(
                virtualDisplayOn = vdOn,
            )
        }
    }

    fun onConnectPrepared(sentVirtual: Boolean, sentPrivacy: Boolean): PortraitAutoState {
        if (!active) return this
        return copy(
            pendingVirtualSync = if (sentVirtual) false else pendingVirtualSync,
            pendingPrivacySync = if (sentPrivacy) false else pendingPrivacySync,
        )
    }

    fun onHostStatus(
        eligible: Boolean,
        virtualState: VirtualDisplayState?,
        privacyState: PrivacyState?,
    ): Pair<PortraitAutoState, PortraitAutoEffect> {
        if (!active || !eligible) return this to PortraitAutoEffect()
        if (virtualState == VirtualDisplayState.UNAVAILABLE) {
            return PortraitAutoState(inPortrait = inPortrait) to PortraitAutoEffect()
        }
        var next = this
        if (virtualState == VirtualDisplayState.FAILED) {
            next = next.copy(pendingVirtualSync = false, pendingPrivacySync = false)
        }
        if (privacyState == PrivacyState.FAILED || (privacyState == PrivacyState.OFF && !next.pendingPrivacySync)) {
            next = next.copy(ownsPrivacyEnable = false, restorePrivacyActive = false, pendingPrivacySync = false)
        }
        if (privacyState != null && !privacyState.usable) {
            next = next.copy(ownsPrivacyEnable = false, pendingPrivacySync = false)
        }
        var vdOn: Boolean? = null
        var privOn: Boolean? = null
        if (next.pendingVirtualSync && virtualState != null && virtualState.usable) {
            next = next.copy(pendingVirtualSync = false)
            if (next.ownsVirtualEnable || next.ownsVirtualResolution) {
                vdOn = true
            }
        }
        if (next.pendingPrivacySync && virtualState != null && virtualState.usable && privacyState != null) {
            next = next.copy(pendingPrivacySync = false)
            if (next.ownsPrivacyEnable && privacyState.usable) {
                if (!privacyState.active) privOn = true
            } else {
                next = next.copy(ownsPrivacyEnable = false)
            }
        }
        next = next.copy(active = next.ownsVirtualEnable || next.ownsVirtualResolution || next.ownsPrivacyEnable)
        return next to PortraitAutoEffect(virtualDisplayOn = vdOn, privacyOn = privOn)
    }

    fun onIneligible(): PortraitAutoState = PortraitAutoState(inPortrait = inPortrait)

    fun onCloudPrefsRefreshed(
        baseVirtualActive: Boolean,
        basePrivacyActive: Boolean,
        baseMatchMode: PhoneScreenMode,
    ): PortraitAutoState {
        if (!active) return this
        val ownsVd = !baseVirtualActive
        val ownsRes = !baseVirtualActive || baseMatchMode != PhoneScreenMode.PORTRAIT
        val ownsPriv = !basePrivacyActive
        return copy(
            active = ownsVd || ownsRes || ownsPriv,
            restoreVirtualActive = baseVirtualActive,
            restorePrivacyActive = basePrivacyActive,
            ownsVirtualEnable = ownsVd,
            ownsVirtualResolution = ownsRes,
            ownsPrivacyEnable = ownsPriv,
            pendingVirtualSync = pendingVirtualSync && (ownsVd || ownsRes),
            pendingPrivacySync = pendingPrivacySync && ownsPriv,
        )
    }

    fun onManualPrivacy(on: Boolean): PortraitAutoState {
        if (!active) return this
        val nextOwnsVd = if (on) false else ownsVirtualEnable
        val nextActive = nextOwnsVd || ownsVirtualResolution
        return copy(
            active = nextActive,
            restorePrivacyActive = on,
            ownsVirtualEnable = nextOwnsVd,
            ownsPrivacyEnable = false,
            pendingPrivacySync = false,
        )
    }

    fun onManualVirtualDisplay(on: Boolean, hasExplicitSize: Boolean): PortraitAutoState {
        if (!active) return this
        if (!on) return PortraitAutoState(inPortrait = inPortrait)
        val nextOwnsRes = if (hasExplicitSize) false else ownsVirtualResolution
        return copy(
            active = nextOwnsRes || ownsPrivacyEnable,
            ownsVirtualEnable = false,
            ownsVirtualResolution = nextOwnsRes,
            pendingVirtualSync = false,
        )
    }

    fun onManualVirtualResolution(): PortraitAutoState {
        if (!active) return this
        return copy(
            active = ownsPrivacyEnable,
            ownsVirtualEnable = false,
            ownsVirtualResolution = false,
            pendingVirtualSync = false,
        )
    }

    fun onManualMatchScreenMode(activate: Boolean): PortraitAutoState {
        if (!active) return this
        val nextOwnsVd = if (activate) false else ownsVirtualEnable
        return copy(
            active = nextOwnsVd || ownsPrivacyEnable,
            ownsVirtualEnable = nextOwnsVd,
            ownsVirtualResolution = false,
            pendingVirtualSync = false,
        )
    }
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
