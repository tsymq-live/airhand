package app.airhand.android.controller

import app.airhand.android.core.Codec
import app.airhand.android.core.OsKind
import app.airhand.android.core.Problem
import app.airhand.android.core.Quality
import app.airhand.android.core.VirtualDisplayConfig
import app.airhand.android.data.SavedDevice
import org.json.JSONArray
import org.json.JSONObject
import java.nio.ByteBuffer
import java.nio.ByteOrder

object Media {
    const val HEADER = 24
    const val VIDEO_HEADER = 28
    const val VIDEO = 1
    const val CURSOR = 2
    const val AUDIO = 3

    data class Video(
        val seq: Int,
        val key: Boolean,
        val codec: Codec,
        val width: Int,
        val height: Int,
        val captureUs: Long,
        val stream: Int = 0,
    )
    data class Audio(val seq: Int, val start: Boolean, val captureUs: Long)
    data class Shape(val width: Int, val height: Int, val hotX: Int, val hotY: Int)

    data class Cursor(
        val visible: Boolean,
        val shape: Shape?,
        val slot: Int = 0,
        val cached: Boolean = false,
        val inFrame: Boolean = false,
    )

    fun headerLen(b: ByteArray, size: Int = b.size): Int {
        val min = if (size > 0 && (b[0].toInt() and 0xff) == VIDEO) VIDEO_HEADER else HEADER
        if (size < min) return 0
        val n = b[3].toInt() and 0xff
        return if (n >= min && n <= size) n else 0
    }

    fun kind(b: ByteArray, size: Int = b.size): Int = if (headerLen(b, size) == 0) 0 else b[0].toInt() and 0xff

    fun payload(b: ByteArray, size: Int = b.size): Int = headerLen(b, size).takeIf { it > 0 } ?: size

    private fun le(b: ByteArray): ByteBuffer = ByteBuffer.wrap(b).order(ByteOrder.LITTLE_ENDIAN)
    private fun ByteBuffer.u16(i: Int) = getShort(i).toInt() and 0xffff

    fun seq(b: ByteArray, size: Int = b.size): Int = if (size < HEADER) 0 else le(b).getInt(4)

    fun stream(b: ByteArray, size: Int = b.size): Int = if (size < HEADER) 0 else b[12].toInt() and 0xff

    fun video(b: ByteArray, size: Int = b.size): Video? {
        if (headerLen(b, size) == 0) return null
        val bb = le(b)
        return Video(
            seq = bb.getInt(4),
            key = b[1].toInt() and 1 != 0,
            codec = Codec.fromId(b[2].toInt() and 0xff) ?: return null,
            width = bb.u16(8),
            height = bb.u16(10),
            captureUs = bb.getLong(16),
            stream = b[12].toInt() and 0xff,
        )
    }

    fun audio(b: ByteArray): Audio {
        val bb = le(b)
        return Audio(seq = bb.getInt(4), start = b[1].toInt() and 1 != 0, captureUs = bb.getLong(16))
    }

    fun cursor(b: ByteArray): Cursor {
        val bb = le(b)
        val flags = b[1].toInt()
        val shape = if (flags and 2 != 0) Shape(bb.u16(8), bb.u16(10), bb.u16(12), bb.u16(14)) else null
        return Cursor(
            visible = flags and 1 != 0,
            shape = shape,
            slot = b[2].toInt() and 0xff,
            cached = flags and 4 != 0,
            inFrame = flags and 8 != 0,
        )
    }
}

enum class DeviceAction(val wire: String) {
    LOCK_SCREEN("lockScreen"), RESTART("restart"), SHUTDOWN("shutdown"), POWER_MENU("powerMenu");

    companion object {
        fun forHost(os: OsKind): List<DeviceAction> = when (os) {
            OsKind.WINDOWS, OsKind.MAC, OsKind.LINUX -> listOf(LOCK_SCREEN, RESTART, SHUTDOWN)
            OsKind.ANDROID -> listOf(LOCK_SCREEN, POWER_MENU)
            OsKind.IOS, OsKind.UNKNOWN -> emptyList()
        }

        /** 只有收到明确回执才算提交。断线、旧版被控端不认识请求等情况不能当作成功。 */
        fun problem(reply: JSONObject?): Problem? {
            if (reply?.has("err") == true) {
                val error = Problem.parse(reply.optJSONObject("err"))
                return when (error.kind) {
                    "failed", "hostEnded", "hostUnresponsive" -> Problem("deviceActionUnknown")
                    else -> error
                }
            }
            return when (reply?.optString("ok")) {
                "accepted" -> null
                "unavailable" -> Problem("deviceActionUnavailable")
                "failed" -> Problem("deviceActionFailed")
                else -> Problem("deviceActionUnknown")
            }
        }
    }
}

object Commands {
    private fun cmd(name: String, sid: Int): JSONObject = JSONObject().put("cmd", name).put("sid", sid)

    fun deviceAction(code: String, hostKey: String?, resume: String?, action: DeviceAction): JSONObject {
        require(!hostKey.isNullOrBlank())
        return JSONObject()
            .put("cmd", "deviceAction")
            .put("code", code)
            .put("hostKey", hostKey)
            .put("resume", Resume.toJson(resume))
            .put("action", action.wire)
    }

    fun deviceAction(device: SavedDevice, action: DeviceAction): JSONObject =
        deviceAction(device.code, device.hostKey, device.resume, action)

    fun connect(
        code: String,
        resume: String?,
        settings: Quality,
        hostKey: String? = null,
        pairing: String? = null,
        audio: Boolean = false,
        privacy: Boolean = false,
        terminal: Boolean = false,
        virtualDisplay: VirtualDisplayConfig? = null,
        viewOnly: Boolean = false,
    ): JSONObject = options(resume, settings, hostKey, pairing, audio, privacy, virtualDisplay).put("cmd", "connect").put("code", code)
        .apply {
            if (terminal) put("terminal", true)
            if (viewOnly) put("viewOnly", true)
        }

    fun options(
        resume: String?,
        settings: Quality,
        hostKey: String?,
        pairing: String?,
        audio: Boolean,
        privacy: Boolean,
        virtualDisplay: VirtualDisplayConfig? = null,
    ): JSONObject =
        JSONObject()
            .put("resume", Resume.toJson(resume))
            .put("hostKey", hostKey ?: JSONObject.NULL)
            .put("pairing", pairing ?: JSONObject.NULL)
            .put("settings", settings.toJson())
            .put("audio", audio)
            .put("privacy", privacy)
            .apply { if (virtualDisplay != null) put("virtualDisplay", virtualDisplay.toJson()) }

    fun input(sid: Int, events: JSONArray): JSONObject = cmd("input", sid).put("events", events)
    fun settings(sid: Int, q: Quality): JSONObject = cmd("settings", sid).put("settings", q.toJson())
    fun keyframe(sid: Int): JSONObject = cmd("keyframe", sid)
    fun display(sid: Int, index: Int): JSONObject = cmd("display", sid).put("index", index)
    fun audio(sid: Int, enabled: Boolean): JSONObject = cmd("audio", sid).put("enabled", enabled)
    fun mic(sid: Int, enabled: Boolean): JSONObject = cmd("mic", sid).put("enabled", enabled)
    fun hostMute(sid: Int, on: Boolean): JSONObject = cmd("hostMute", sid).put("on", on)

    fun privacy(sid: Int, on: Boolean): JSONObject = cmd("privacy", sid).put("on", on)
    fun virtualDisplay(sid: Int, on: Boolean, width: Int = 0, height: Int = 0, scale: Int = 0, position: Int = 0): JSONObject =
        cmd("virtualDisplay", sid).apply { if (on && position in 1..4) put("position", position) }.apply { if (on && scale > 0) put("scale", scale) }.put("on", on).put("width", width).put("height", height)
    fun clipboard(sid: Int, text: String): JSONObject = cmd("clipboard", sid).put("text", text)
    fun clipboardSync(sid: Int, enabled: Boolean): JSONObject = cmd("clipboardSync", sid).put("enabled", enabled)
    fun disconnect(sid: Int): JSONObject = cmd("disconnect", sid)

    private fun size(cols: Int, rows: Int): JSONObject = JSONObject().put("cols", cols).put("rows", rows)

    fun terminalOpen(sid: Int, term: Int, cols: Int, rows: Int, resume: Pair<String, Long>?, screen: Long? = null): JSONObject =
        cmd(if (screen == null) "terminalOpen" else "openScreen", sid).put("screen", screen).put("term", term).put("size", size(cols, rows))
            .put("resume", resume?.let { JSONObject().put("token", it.first).put("offset", it.second) } ?: JSONObject.NULL)

    fun terminalInput(sid: Int, term: Int, data: String): JSONObject = cmd("terminalInput", sid).put("term", term).put("data", data)
    fun terminalResize(sid: Int, term: Int, cols: Int, rows: Int): JSONObject =
        cmd("terminalResize", sid).put("term", term).put("size", size(cols, rows))

    fun terminalAck(sid: Int, term: Int, offset: Long): JSONObject = cmd("terminalAck", sid).put("term", term).put("offset", offset)
    fun terminalClose(sid: Int, term: Int): JSONObject = cmd("terminalClose", sid).put("term", term)
}

object Resume {
    fun toJson(hex: String?): Any {
        if (hex == null || hex.length != 32) return JSONObject.NULL
        val a = JSONArray()
        for (i in 0 until 16) a.put(hex.substring(i * 2, i * 2 + 2).toIntOrNull(16) ?: return JSONObject.NULL)
        return a
    }

    fun fromJson(a: JSONArray?): String? {
        if (a == null || a.length() != 16) return null
        return (0 until 16).joinToString("") { "%02x".format(a.optInt(it) and 0xff) }
    }
}
