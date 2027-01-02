package app.airhand.android.controller

import app.airhand.android.core.Codec
import app.airhand.android.core.GamepadSupport
import app.airhand.android.core.OsKind
import app.airhand.android.core.PrivacyState
import app.airhand.android.core.Quality
import app.airhand.android.core.SystemAction
import app.airhand.android.core.VirtualDisplayConfig
import app.airhand.android.core.VirtualDisplayState
import app.airhand.android.data.SavedDevice
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class ProtocolTest {
    private val repo = File(System.getProperty("airhand.repo") ?: "../..")
    private val fixture = JSONObject(repo.resolve("crates/airhand-link/tests/protocol.json").readText())

    private fun bytes(hex: String) = ByteArray(hex.length / 2) { hex.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
    private fun hex(b: ByteArray, from: Int) = b.drop(from).joinToString("") { "%02x".format(it) }

    private fun same(a: Any?, b: Any?): Boolean = when {
        a is JSONObject && b is JSONObject -> a.length() == b.length() && a.keys().asSequence().all { key ->
            b.has(key) && same(a.get(key), b.get(key))
        }
        a is JSONArray && b is JSONArray -> a.length() == b.length() && (0 until a.length()).all { same(a.get(it), b.get(it)) }
        a is Number && b is Number -> a.toDouble() == b.toDouble()
        else -> a == b
    }

    private fun assertSame(want: Any?, have: Any?) = assertTrue("want $want\nhave $have", same(want, have))

    @Test
    fun mediaPacketsParse() {
        val media = fixture.getJSONArray("media")
        assertTrue(media.length() >= 7)
        assertTrue((0 until media.length()).any { Media.headerLen(bytes(media.getJSONObject(it).getString("hex"))) > Media.HEADER })
        for (i in 0 until media.length()) {
            val m = media.getJSONObject(i)
            val name = m.getString("name")
            val b = bytes(m.getString("hex"))
            assertEquals(name, m.getInt("kind"), Media.kind(b))
            assertEquals(name, m.getString("payload"), hex(b, Media.payload(b)))
            when (Media.kind(b)) {
                Media.VIDEO -> {
                    assertEquals(name, Media.VIDEO_HEADER, Media.headerLen(b))
                    assertEquals(
                        name,
                        Media.Video(
                            m.getInt("seq"), m.getBoolean("key"), Codec.fromWire(m.getString("codec"))!!,
                            m.getInt("width"), m.getInt("height"), m.getLong("captureUs"), m.optInt("stream", 0),
                        ),
                        Media.video(b),
                    )
                }
                Media.AUDIO -> assertEquals(name, Media.Audio(m.getInt("seq"), m.getBoolean("start"), m.getLong("captureUs")), Media.audio(b))
                else -> {
                    val s = m.optJSONObject("shape")
                    val shape = s?.let { Media.Shape(it.getInt("width"), it.getInt("height"), it.getInt("hotX"), it.getInt("hotY")) }
                    assertEquals(
                        name,
                        Media.Cursor(
                            m.getBoolean("visible"), shape, m.getInt("slot"), m.getBoolean("cached"),
                            inFrame = m.getBoolean("inFrame"),
                        ),
                        Media.cursor(b),
                    )
                }
            }
        }
        assertEquals(0, Media.kind(ByteArray(10)))
        val first = bytes(media.getJSONObject(0).getString("hex"))
        assertEquals(media.getJSONObject(0).optInt("stream", 0), Media.stream(first))
        first[2] = 9
        assertEquals(null, Media.video(first))
        assertEquals(media.getJSONObject(0).getInt("seq"), Media.seq(first))
        for (bad in listOf(23, 27, 200)) {
            val p = bytes(media.getJSONObject(0).getString("hex"))
            p[3] = bad.toByte()
            assertEquals("头的长度 $bad", 0, Media.kind(p))
        }
    }

    @Test
    fun cursorBoundsKeepHotspotWhenDesktopImageIsPadded() {
        val px = IntArray(64 * 64)
        val shape = Media.Shape(64, 64, 32, 24)
        assertNull(RemoteSession.cursorBounds(px, shape))
        for (row in 12..35) px[row * 64 + 32] = 0xff000000.toInt()
        px[12 * 64 + 29] = 0x80ffffff.toInt()
        px[35 * 64 + 35] = 0xffffffff.toInt()
        assertEquals(Media.Shape(7, 24, 3, 12), RemoteSession.cursorBounds(px, shape))
        assertEquals(Media.Shape(7, 24, -29, -12), RemoteSession.cursorBounds(px, shape.copy(hotX = 0, hotY = 0)))
        assertNull(RemoteSession.cursorBounds(IntArray(5), shape))
    }

    @Test
    fun cursorPixelsRejectOverflowAndConvertRgba() {
        val hdr = ByteArray(Media.HEADER)
        hdr[0] = Media.CURSOR.toByte()
        hdr[3] = Media.HEADER.toByte()
        val valid = hdr + byteArrayOf(0x11, 0x22, 0x33, 0xff.toByte(), 0x44, 0x55, 0x66, 0x80.toByte())
        val px = RemoteSession.parseCursorPixels(valid, 2, 1)!!
        assertEquals(2, px.size)
        assertEquals((0xff shl 24) or (0x11 shl 16) or (0x22 shl 8) or 0x33, px[0])
        assertEquals((0x80 shl 24) or (0x44 shl 16) or (0x55 shl 8) or 0x66, px[1])

        assertNull(RemoteSession.parseCursorPixels(valid, 0, 1))
        assertNull(RemoteSession.parseCursorPixels(valid, -1, 1))
        assertNull(RemoteSession.parseCursorPixels(valid, 513, 1))
        assertNull(RemoteSession.parseCursorPixels(valid, 1, 513))
        assertNull(RemoteSession.parseCursorPixels(valid, 65535, 65535))
        assertNull(RemoteSession.parseCursorPixels(hdr + byteArrayOf(1, 2, 3), 1, 1))
    }

    @Test
    fun inputEventsMatchRust() {
        val want = fixture.getJSONArray("input")
        val have = listOf(
            Input.move(0.5f, 0.25f),
            Input.delta(-3, 7),
            Input.button(Input.RIGHT, true),
            Input.wheel(0, -120),
            Input.key("KeyA", false),
            Input.text("你好"),
            Input.releaseAll(),
            Input.touch(1, Input.DOWN, 0.25f, 0.75f),
            Input.system(SystemAction.BACK),
            Input.gamepad(1, PadState(buttons = XInput.A or XInput.DPAD_UP, rightTrigger = 255, leftX = -32768, leftY = 32767, rightY = -1)),
            Input.gamepadRemoved(1),
        )
        assertEquals(want.length(), have.size)
        for (i in have.indices) assertSame(want.get(i), have[i])
    }

    @Test
    fun commandsMatchRust() {
        val want = (0 until fixture.getJSONArray("commands").length()).map { fixture.getJSONArray("commands").getJSONObject(it) }
            .associateBy { it.getString("cmd") }
        val events = JSONArray().put(Input.delta(1, 2)).put(Input.releaseAll())
        assertSame(want["input"], Commands.input(3, events))
        assertSame(want["settings"], Commands.settings(3, Quality(60, 8000, 1080, true, Codec.H265)))
        assertSame(want["keyframe"], Commands.keyframe(3))
        assertSame(want["display"], Commands.display(3, 1))
        assertSame(want["audio"], Commands.audio(3, true))
        assertSame(want["mic"], Commands.mic(3, true))
        assertFalse(Commands.mic(3, false).getBoolean("enabled"))
        assertSame(want["hostMute"], Commands.hostMute(3, true))
        assertSame(want["clipboard"], Commands.clipboard(3, "hi"))
        assertSame(want["clipboardSync"], Commands.clipboardSync(3, false))
        assertSame(want["privacy"], Commands.privacy(3, true))
        assertSame(want["virtualDisplay"], Commands.virtualDisplay(3, true, 1920, 1080))
        assertSame(want["disconnect"], Commands.disconnect(3))
        assertSame(want["terminalOpen"], Commands.terminalOpen(3, 1, 120, 40, "0f".repeat(16) to 4096L))
        assertSame(want["terminalInput"], Commands.terminalInput(3, 1, "ls\r"))
        assertSame(want["terminalResize"], Commands.terminalResize(3, 1, 80, 24))
        assertSame(want["terminalAck"], Commands.terminalAck(3, 1, 8192))
        assertSame(want["terminalClose"], Commands.terminalClose(3, 1))
        assertTrue(Commands.terminalOpen(3, 2, 80, 24, null).isNull("resume"))
        val local = Commands.terminalOpen(3, 37, 60, 25, "0f".repeat(16) to (1L shl 39), screen = 1L shl 42)
        assertEquals("openScreen", local.getString("cmd"))
        assertEquals(37, local.getInt("term"))
        assertEquals(1L shl 42, local.getLong("screen"))
        assertEquals(1L shl 39, local.getJSONObject("resume").getLong("offset"))
        assertEquals(
            setOf("ack", "application", "camera", "clipboardCleared", "mic", "unlockPin", "view"),
            want.keys - setOf(
                "input", "settings", "keyframe", "display", "audio", "hostMute", "clipboard", "clipboardSync", "privacy", "virtualDisplay", "disconnect",
                "terminalOpen", "terminalInput", "terminalResize", "terminalAck", "terminalClose",
            ),
        )
    }

    @Test
    fun deviceActionsAreOneShotAndPlatformSpecific() {
        for (os in listOf(OsKind.WINDOWS, OsKind.MAC, OsKind.LINUX)) {
            assertEquals(listOf("lockScreen", "restart", "shutdown"), DeviceAction.forHost(os).map { it.wire })
        }
        assertEquals(listOf("lockScreen", "powerMenu"), DeviceAction.forHost(OsKind.ANDROID).map { it.wire })
        assertTrue(DeviceAction.forHost(OsKind.IOS).isEmpty())
        assertTrue(DeviceAction.forHost(OsKind.UNKNOWN).isEmpty())

        val device = SavedDevice("123456", hostKey = "ab".repeat(32), resume = "01".repeat(16))
        val cmd = Commands.deviceAction(device, DeviceAction.RESTART)
        assertEquals("deviceAction", cmd.getString("cmd"))
        assertEquals("restart", cmd.getString("action"))
        assertEquals(device.code, cmd.getString("code"))
        assertEquals(device.hostKey, cmd.getString("hostKey"))
        assertEquals(device.resume, Resume.fromJson(cmd.getJSONArray("resume")))
        assertFalse(cmd.has("sid") || cmd.has("pairing"))
        assertTrue(runCatching { Commands.deviceAction(device.copy(hostKey = null), DeviceAction.SHUTDOWN) }.isFailure)
    }

    @Test
    fun deviceActionsNeedExplicitAcknowledgement() {
        fun reply(status: String) = DeviceAction.problem(JSONObject().put("ok", status))
        assertNull(reply("accepted"))
        assertEquals("deviceActionUnavailable", reply("unavailable")?.kind)
        assertEquals("deviceActionFailed", reply("failed")?.kind)
        assertEquals("deviceActionUnknown", reply("somethingNew")?.kind)
        assertEquals("deviceActionUnknown", DeviceAction.problem(null)?.kind)
        for (kind in listOf("hostOffline", "hostKeyChanged", "pairingRequired", "kicked")) {
            assertEquals(kind, DeviceAction.problem(JSONObject().put("err", JSONObject().put("kind", kind)))?.kind)
        }
    }

    @Test
    fun terminalConnectOption() {
        val q = Quality(30, 4000, 1080, true, Codec.H264)
        assertTrue(Commands.connect("123456", null, q, terminal = true).getBoolean("terminal"))
        assertFalse(Commands.connect("123456", null, q).has("terminal"))
        val viewer = Commands.connect("123456", null, q, viewOnly = true)
        assertTrue(viewer.getBoolean("viewOnly"))
        assertFalse(viewer.has("terminal"))
        assertFalse(Commands.connect("123456", null, q).has("viewOnly"))
    }

    @Test
    fun virtualDisplayConnectOption() {
        val q = Quality(30, 4000, 1080, true, Codec.H264)
        val vdCmd = Commands.connect("123456", null, q, virtualDisplay = VirtualDisplayConfig(on = true, width = 2560, height = 1440))
        assertSame(JSONObject().put("on", true).put("width", 2560).put("height", 1440), vdCmd.getJSONObject("virtualDisplay"))
        assertFalse(Commands.connect("123456", null, q).has("virtualDisplay"))
    }

    @Test
    fun virtualDisplayStatesMatchRust() {
        assertEquals(
            listOf("unavailable", "off", "starting", "on", "failed"),
            VirtualDisplayState.entries.map { it.wire },
        )
        for (s in VirtualDisplayState.entries) assertEquals(s, VirtualDisplayState.fromWire(s.wire))
        assertEquals(VirtualDisplayState.UNAVAILABLE, VirtualDisplayState.fromWire("somethingNew"))
        assertEquals(VirtualDisplayState.UNAVAILABLE, VirtualDisplayState.fromWire(null))
        assertEquals(listOf(VirtualDisplayState.STARTING, VirtualDisplayState.ON), VirtualDisplayState.entries.filter { it.active })
        assertEquals(
            listOf(VirtualDisplayState.OFF, VirtualDisplayState.STARTING, VirtualDisplayState.ON, VirtualDisplayState.FAILED),
            VirtualDisplayState.entries.filter { it.usable },
        )
    }

    @Test
    fun terminalInputChunks() {
        val s = "ab\uD83D\uDE42cd"
        assertEquals(2, TerminalSession.cut(s, 3))
        assertEquals(2, TerminalSession.cut(s, 2))
        assertEquals(4, TerminalSession.cut(s, 4))
        assertEquals(s.length, TerminalSession.cut(s, 99))
        val long = "命令\uD83D\uDE42".repeat(1000) + "\r"
        for (max in listOf(1, 2, 3, 7, 64, 4096)) {
            val parts = TerminalSession.chunks(long, max)
            assertEquals("max $max", long, parts.joinToString(""))
            for (p in parts) {
                assertTrue("max $max: ${p.length}", p.length <= maxOf(max, 2))
                assertFalse(Character.isHighSurrogate(p.last()))
                assertFalse(Character.isLowSurrogate(p.first()))
            }
        }
        assertEquals(emptyList<String>(), TerminalSession.chunks("", 10))
    }

    @Test
    fun privacyStatesMatchRust() {
        assertEquals(
            listOf("unavailable", "notAllowed", "off", "starting", "on", "failed", "screenOnly"),
            PrivacyState.entries.map { it.wire },
        )
        for (s in PrivacyState.entries) assertEquals(s, PrivacyState.fromWire(s.wire))
        assertEquals(PrivacyState.UNAVAILABLE, PrivacyState.fromWire("somethingNew"))
        assertEquals(PrivacyState.UNAVAILABLE, PrivacyState.fromWire(null))
        assertEquals(listOf(PrivacyState.STARTING, PrivacyState.ON, PrivacyState.SCREEN_ONLY), PrivacyState.entries.filter { it.active })
        assertEquals(
            listOf(PrivacyState.OFF, PrivacyState.STARTING, PrivacyState.ON, PrivacyState.FAILED, PrivacyState.SCREEN_ONLY),
            PrivacyState.entries.filter { it.usable },
        )
    }

    @Test
    fun gamepadStatesMatchRust() {
        assertEquals(
            listOf("unsupported", "noDriver", "noPermission", "ready", "failed"),
            GamepadSupport.entries.map { it.wire },
        )
        for (s in GamepadSupport.entries) assertEquals(s, GamepadSupport.fromWire(s.wire))
        assertEquals(GamepadSupport.UNSUPPORTED, GamepadSupport.fromWire("somethingNew"))
        assertEquals(listOf(GamepadSupport.READY, GamepadSupport.FAILED), GamepadSupport.entries.filter { it.usable })
    }

    @Test
    fun gamepadStatesConvertAndCoalesce() {
        assertEquals(-32768, PadState.stick(-1f))
        assertEquals(32767, PadState.stick(1f))
        assertEquals(16384, PadState.stick(0.5f))
        assertEquals(255, PadState.trigger(2f))
        val rest = PadState()
        assertTrue(rest.differs(null))
        assertTrue(PadState(leftX = 1).differs(rest))
        assertFalse(PadState(leftX = 1000 + PadState.STICK_STEP - 1).differs(PadState(leftX = 1000)))
        assertTrue(PadState(buttons = XInput.B).differs(rest))
        val pending = ArrayList<Any>()
        for (e in listOf(
            Input.gamepad(0, PadState(leftX = 1)), Input.gamepad(0, PadState(leftX = 2)),
            Input.gamepad(0, PadState(buttons = XInput.A, leftX = 3)), Input.gamepad(1, PadState(buttons = XInput.A)),
        )) {
            Input.append(pending, e)
        }
        assertSame(
            JSONArray().put(Input.gamepad(0, PadState(leftX = 2))).put(Input.gamepad(0, PadState(buttons = XInput.A, leftX = 3)))
                .put(Input.gamepad(1, PadState(buttons = XInput.A))),
            JSONArray(pending),
        )
    }

    @Test
    fun connectOptionsMatchRust() {
        val want = fixture.getJSONObject("connectOptions")
        val resume = Resume.fromJson(want.getJSONArray("resume"))
        val have = Commands.options(resume, Quality(60, 8000, 1080, true, Codec.H265), "ab".repeat(32), "482913", audio = true, privacy = true)
        assertSame(want, have)
        val cmd = Commands.connect("123 456", resume, Quality(60, 8000, 1080, true, Codec.H265), "ab".repeat(32), "482913", audio = true, privacy = true)
        assertEquals("connect", cmd.getString("cmd"))
        assertEquals("123 456", cmd.getString("code"))
        assertSame(want, JSONObject(cmd.toString()).apply { remove("cmd"); remove("code") })
    }

    @Test
    fun movesCoalesceWithoutCrossingClicks() {
        val pending = ArrayList<Any>()
        for (e in listOf(
            Input.move(0.1f, 0.1f), Input.move(0.2f, 0.3f),
            Input.delta(1, 2), Input.delta(3, -1), Input.button(Input.RIGHT, false), Input.delta(1, 1),
        )) {
            Input.append(pending, e)
        }
        assertSame(
            JSONArray().put(Input.move(0.2f, 0.3f)).put(Input.delta(4, 1)).put(Input.button(Input.RIGHT, false)).put(Input.delta(1, 1)),
            JSONArray(pending),
        )
    }

    @Test
    fun resumeTokenRoundtrip() {
        val hex = "000102030405060708090a0b0c0d0eff"
        val json = Resume.toJson(hex) as JSONArray
        assertEquals(16, json.length())
        assertEquals(255, json.getInt(15))
        assertEquals(hex, Resume.fromJson(json))
        assertEquals(JSONObject.NULL, Resume.toJson(null))
        assertEquals(JSONObject.NULL, Resume.toJson("12"))
        assertNull(Resume.fromJson(JSONArray().put(1)))
    }
}
