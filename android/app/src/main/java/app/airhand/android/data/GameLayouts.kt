package app.airhand.android.data

import android.content.Context
import androidx.annotation.StringRes
import app.airhand.android.R
import app.airhand.android.core.optStringOrNull
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID

object GameBind {
    const val MOUSE = "mouse:"
    const val WHEEL_UP = "wheel:up"
    const val WHEEL_DOWN = "wheel:down"
    const val PAD = "pad:"

    val MOUSE_BUTTONS = listOf("left", "right", "middle", "back", "forward")

    val PAD_BUTTONS = listOf("a", "b", "x", "y", "lb", "rb", "lt", "rt", "back", "start", "guide", "ls", "rs", "up", "down", "left", "right")

    val WASD = listOf("KeyW", "KeyA", "KeyS", "KeyD")
    val ARROWS = listOf("ArrowUp", "ArrowLeft", "ArrowDown", "ArrowRight")

    val DPAD = listOf(pad("up"), pad("left"), pad("down"), pad("right"))

    const val MAX_BINDS = 3

    fun mouse(button: String) = MOUSE + button

    fun pad(button: String) = PAD + button

    fun mouseButton(token: String): String? =
        if (token.startsWith(MOUSE)) token.removePrefix(MOUSE).takeIf { it in MOUSE_BUTTONS } else null

    fun padButton(token: String): String? =
        if (token.startsWith(PAD)) token.removePrefix(PAD).takeIf { it in PAD_BUTTONS } else null

    fun wheel(token: String): Int = when (token) {
        WHEEL_UP -> 120
        WHEEL_DOWN -> -120
        else -> 0
    }

    fun valid(token: String): Boolean =
        mouseButton(token) != null || wheel(token) != 0 || padButton(token) != null ||
            (token.length in 1..32 && token.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' })
}

enum class KeyMode(val id: String) {
    HOLD("hold"),

    TOGGLE("toggle");

    companion object {
        fun of(id: String?) = entries.firstOrNull { it.id == id } ?: HOLD
    }
}

sealed interface GameControl {
    val id: Int

    val x: Float
    val y: Float

    val size: Float

    fun at(x: Float, y: Float): GameControl
    fun sized(size: Float): GameControl
    fun withId(id: Int): GameControl
    fun toJson(): JSONObject

    val usesPad: Boolean
}

enum class PadStick(val id: String) {
    LEFT("left"),
    RIGHT("right");

    companion object {
        fun of(id: String?) = entries.firstOrNull { it.id == id }
    }
}

data class GameKey(
    override val id: Int,
    override val x: Float,
    override val y: Float,
    override val size: Float = DEFAULT,
    val binds: List<String>,
    val label: String = "",
    val mode: KeyMode = KeyMode.HOLD,
    val look: Boolean = false,
) : GameControl {
    override fun at(x: Float, y: Float) = copy(x = x.coerceIn(0f, 1f), y = y.coerceIn(0f, 1f))
    override fun sized(size: Float) = copy(size = size.coerceIn(MIN, MAX))
    override fun withId(id: Int) = copy(id = id)
    override val usesPad: Boolean get() = binds.any { GameBind.padButton(it) != null }

    override fun toJson(): JSONObject = JSONObject()
        .put("type", "key")
        .put("id", id)
        .put("x", x.toDouble())
        .put("y", y.toDouble())
        .put("size", size.toDouble())
        .put("binds", JSONArray(binds))
        .put("label", label)
        .put("mode", mode.id)
        .put("look", look)

    companion object {
        const val MIN = 40f
        const val MAX = 120f
        const val DEFAULT = 60f

        const val MAX_LABEL = 8
    }
}

data class GameStick(
    override val id: Int,
    override val x: Float,
    override val y: Float,
    override val size: Float = DEFAULT,
    val keys: List<String> = GameBind.WASD,
    val sprint: String? = null,
    val floating: Boolean = true,
    val analog: PadStick? = null,
) : GameControl {
    override fun at(x: Float, y: Float) = copy(x = x.coerceIn(0f, 1f), y = y.coerceIn(0f, 1f))
    override fun sized(size: Float) = copy(size = size.coerceIn(MIN, MAX))
    override fun withId(id: Int) = copy(id = id)
    override val usesPad: Boolean
        get() = analog != null || keys.any { GameBind.padButton(it) != null } || sprint?.let(GameBind::padButton) != null

    val sprintKeys: List<String> get() = if (analog != null) PAD_SPRINT_KEYS else SPRINT_KEYS

    fun kind(keys: List<String>, analog: PadStick?): GameStick {
        val s = copy(keys = keys, analog = analog)
        return if (sprint == null || sprint in s.sprintKeys) s else s.copy(sprint = null)
    }

    override fun toJson(): JSONObject = JSONObject()
        .put("type", "stick")
        .put("id", id)
        .put("x", x.toDouble())
        .put("y", y.toDouble())
        .put("size", size.toDouble())
        .put("keys", JSONArray(keys))
        .put("sprint", sprint ?: JSONObject.NULL)
        .put("floating", floating)
        .put("analog", analog?.id ?: JSONObject.NULL)

    companion object {
        const val MIN = 100f
        const val MAX = 240f
        const val DEFAULT = 150f

        val SPRINT_KEYS = listOf("ShiftLeft", "ControlLeft", "AltLeft")

        val PAD_SPRINT_KEYS = listOf(GameBind.pad("ls"), GameBind.pad("rs"))
    }
}

data class GameLayout(
    val id: String,
    val name: String,
    val controls: List<GameControl> = emptyList(),
    val opacity: Float = DEFAULT_OPACITY,
    val look: Float = 1f,
    val haptics: Boolean = true,
) {
    fun control(id: Int): GameControl? = controls.firstOrNull { it.id == id }
    fun nextId(): Int = (controls.maxOfOrNull { it.id } ?: 0) + 1

    val usesPad: Boolean get() = controls.any { it.usesPad }
    fun with(c: GameControl) = copy(controls = controls.map { if (it.id == c.id) c else it })
    fun without(id: Int) = copy(controls = controls.filter { it.id != id })
    fun plus(c: GameControl) = copy(controls = controls + c)

    fun toJson(): JSONObject = JSONObject()
        .put("id", id)
        .put("name", name)
        .put("opacity", opacity.toDouble())
        .put("look", look.toDouble())
        .put("haptics", haptics)
        .put("controls", JSONArray(controls.map { it.toJson() }))

    companion object {
        const val DEFAULT_OPACITY = 0.6f
        const val MIN_OPACITY = 0.15f
        const val MIN_LOOK = 0.25f
        const val MAX_LOOK = 4f

        fun parse(o: JSONObject): GameLayout? {
            val id = o.optString("id").takeIf { it.isNotBlank() } ?: return null
            val list = o.optJSONArray("controls") ?: JSONArray()
            val controls = (0 until list.length())
                .mapNotNull { i -> list.optJSONObject(i)?.let(::parseControl) }
                .distinctBy { it.id }
            return GameLayout(
                id = id,
                name = o.optString("name"),
                controls = controls,
                opacity = o.float("opacity", DEFAULT_OPACITY).coerceIn(MIN_OPACITY, 1f),
                look = o.float("look", 1f).coerceIn(MIN_LOOK, MAX_LOOK),
                haptics = o.optBoolean("haptics", true),
            )
        }

        fun parseControl(o: JSONObject): GameControl? {
            val id = o.optInt("id", -1).takeIf { it >= 0 } ?: return null
            val x = o.float("x", 0.5f).coerceIn(0f, 1f)
            val y = o.float("y", 0.5f).coerceIn(0f, 1f)
            return when (o.optString("type")) {
                "key" -> {
                    val binds = o.optJSONArray("binds").strings().filter(GameBind::valid).distinct().take(GameBind.MAX_BINDS)
                    if (binds.isEmpty()) return null
                    GameKey(
                        id = id,
                        x = x,
                        y = y,
                        size = o.float("size", GameKey.DEFAULT).coerceIn(GameKey.MIN, GameKey.MAX),
                        binds = binds,
                        label = o.optString("label").take(GameKey.MAX_LABEL),
                        mode = KeyMode.of(o.optStringOrNull("mode")),
                        look = o.optBoolean("look", false),
                    )
                }
                "stick" -> {
                    val keys = o.optJSONArray("keys").strings()
                    GameStick(
                        id = id,
                        x = x,
                        y = y,
                        size = o.float("size", GameStick.DEFAULT).coerceIn(GameStick.MIN, GameStick.MAX),
                        keys = if (keys.size == 4 && keys.all(GameBind::valid)) keys else GameBind.WASD,
                        sprint = o.optStringOrNull("sprint")?.takeIf(GameBind::valid),
                        floating = o.optBoolean("floating", true),
                        analog = PadStick.of(o.optStringOrNull("analog")),
                    )
                }
                else -> null
            }
        }
    }
}

private fun JSONObject.float(key: String, default: Float): Float =
    optDouble(key, default.toDouble()).toFloat().takeIf { it.isFinite() } ?: default

private fun JSONArray?.strings(): List<String> =
    if (this == null) emptyList() else (0 until length()).mapNotNull { optString(it).takeIf { s -> s.isNotEmpty() } }

enum class GameTemplate(@StringRes val title: Int, @StringRes val desc: Int) {
    SHOOTER(R.string.game_tpl_shooter, R.string.game_tpl_shooter_desc),
    SKILLS(R.string.game_tpl_skills, R.string.game_tpl_skills_desc),
    ARROWS(R.string.game_tpl_arrows, R.string.game_tpl_arrows_desc),
    GAMEPAD(R.string.game_tpl_gamepad, R.string.game_tpl_gamepad_desc),
    BLANK(R.string.game_tpl_blank, R.string.game_tpl_blank_desc);

    fun controls(): List<GameControl> {
        val out = ArrayList<GameControl>()
        fun key(x: Float, y: Float, size: Float, vararg binds: String, look: Boolean = false) {
            out += GameKey(out.size + 1, x, y, size, binds.toList(), look = look)
        }

        fun stick(x: Float, y: Float, keys: List<String>, sprint: String?) {
            out += GameStick(out.size + 1, x, y, GameStick.DEFAULT, keys, sprint)
        }

        fun pad(x: Float, y: Float, size: Float, button: String) = key(x, y, size, GameBind.pad(button))

        fun analog(x: Float, y: Float, size: Float, which: PadStick) {
            out += GameStick(out.size + 1, x, y, size, analog = which)
        }
        when (this) {
            SHOOTER -> {
                stick(0.15f, 0.68f, GameBind.WASD, "ShiftLeft")
                key(0.84f, 0.72f, 84f, GameBind.mouse("left"), look = true)
                key(0.84f, 0.46f, 56f, GameBind.mouse("right"))
                key(0.95f, 0.56f, 60f, "Space")
                key(0.95f, 0.84f, 52f, "KeyC")
                key(0.71f, 0.84f, 52f, "KeyR")
                key(0.30f, 0.80f, 52f, "KeyE")
                key(0.28f, 0.58f, 52f, "KeyQ")
                key(0.42f, 0.10f, 44f, "Digit1")
                key(0.50f, 0.10f, 44f, "Digit2")
                key(0.58f, 0.10f, 44f, "Digit3")
                key(0.07f, 0.12f, 44f, "Tab")
                key(0.17f, 0.12f, 44f, "Escape")
            }
            SKILLS -> {
                key(0.60f, 0.86f, 60f, "KeyQ")
                key(0.70f, 0.86f, 60f, "KeyW")
                key(0.80f, 0.86f, 60f, "KeyE")
                key(0.90f, 0.86f, 60f, "KeyR")
                key(0.80f, 0.66f, 52f, "KeyD")
                key(0.90f, 0.66f, 52f, "KeyF")
                for (i in 1..4) key(0.06f + 0.07f * (i - 1), 0.86f, 48f, "Digit$i")
                key(0.06f, 0.66f, 48f, "KeyB")
                key(0.13f, 0.66f, 48f, "Space")
                key(0.06f, 0.12f, 44f, "Tab")
                key(0.13f, 0.12f, 44f, "Escape")
            }
            ARROWS -> {
                stick(0.15f, 0.68f, GameBind.ARROWS, null)
                key(0.80f, 0.80f, 64f, "KeyZ")
                key(0.91f, 0.62f, 64f, "KeyX")
                key(0.69f, 0.62f, 56f, "KeyC")
                key(0.80f, 0.44f, 56f, "Space")
                key(0.44f, 0.10f, 48f, "Escape")
                key(0.56f, 0.10f, 48f, "Enter")
            }
            GAMEPAD -> {
                analog(0.12f, 0.58f, 140f, PadStick.LEFT)
                out += GameStick(out.size + 1, 0.30f, 0.80f, 110f, GameBind.DPAD, floating = false)
                analog(0.64f, 0.80f, 110f, PadStick.RIGHT)
                pad(0.875f, 0.76f, 54f, "a")
                pad(0.949f, 0.60f, 54f, "b")
                pad(0.801f, 0.60f, 54f, "x")
                pad(0.875f, 0.44f, 54f, "y")
                pad(0.06f, 0.11f, 50f, "lt")
                pad(0.15f, 0.11f, 50f, "lb")
                pad(0.82f, 0.11f, 50f, "rb")
                pad(0.91f, 0.11f, 50f, "rt")
                pad(0.42f, 0.11f, 40f, "back")
                pad(0.50f, 0.11f, 40f, "guide")
                pad(0.58f, 0.11f, 40f, "start")
                pad(0.27f, 0.45f, 42f, "ls")
                pad(0.52f, 0.66f, 42f, "rs")
            }
            BLANK -> {}
        }
        return out
    }

    fun build(id: String, name: String) = GameLayout(id, name, controls())
}

data class DeviceGame(val on: Boolean = false, val layout: String? = null)

data class GameData(val layouts: List<GameLayout>, val devices: Map<String, DeviceGame> = emptyMap()) {
    fun layoutFor(code: String): GameLayout? =
        devices[code]?.layout?.let { id -> layouts.firstOrNull { it.id == id } } ?: layouts.firstOrNull()

    fun isOn(code: String): Boolean = devices[code]?.on == true

    fun toJson(): JSONObject = JSONObject()
        .put("layouts", JSONArray(layouts.map { it.toJson() }))
        .put(
            "devices",
            JSONArray(devices.map { (code, d) -> JSONObject().put("code", code).put("on", d.on).put("layout", d.layout ?: JSONObject.NULL) }),
        )

    companion object {
        const val MAX_DEVICES = 100

        fun parse(o: JSONObject): GameData {
            val ls = o.optJSONArray("layouts") ?: JSONArray()
            val ds = o.optJSONArray("devices") ?: JSONArray()
            val devices = LinkedHashMap<String, DeviceGame>()
            for (i in 0 until ds.length()) {
                val d = ds.optJSONObject(i) ?: continue
                val code = d.optString("code").takeIf { it.isNotBlank() } ?: continue
                devices[code] = DeviceGame(d.optBoolean("on"), d.optStringOrNull("layout"))
            }
            return GameData(
                layouts = (0 until ls.length()).mapNotNull { i -> ls.optJSONObject(i)?.let(GameLayout::parse) }.distinctBy { it.id },
                devices = devices,
            )
        }
    }
}

class GameStore(private val context: Context) {
    private val file = File(context.filesDir, "game.json")
    private val _flow = MutableStateFlow(load())
    val flow: StateFlow<GameData> = _flow.asStateFlow()
    val value: GameData get() = _flow.value

    private fun load(): GameData =
        JsonFile.read(file)?.let { runCatching { GameData.parse(JSONObject(it)) }.getOrNull() }
            ?: GameData(listOf(GameTemplate.SHOOTER, GameTemplate.SKILLS, GameTemplate.ARROWS).map { it.build(newId(), context.getString(it.title)) })

    @Synchronized
    private fun update(f: (GameData) -> GameData) {
        val next = f(_flow.value)
        if (next == _flow.value) return
        _flow.value = next
        JsonFile.write(file, next.toJson().toString())
    }

    fun save(l: GameLayout) = update { d ->
        d.copy(layouts = if (d.layouts.any { it.id == l.id }) d.layouts.map { if (it.id == l.id) l else it } else d.layouts + l)
    }

    fun delete(id: String) = update { d -> d.copy(layouts = d.layouts.filter { it.id != id }) }

    fun rename(id: String, name: String) = update { d ->
        d.copy(layouts = d.layouts.map { if (it.id == id) it.copy(name = name.trim()) else it })
    }

    fun create(t: GameTemplate): GameLayout {
        val l = t.build(newId(), uniqueName(context.getString(t.title)))
        save(l)
        return l
    }

    fun duplicate(l: GameLayout): GameLayout {
        val c = l.copy(id = newId(), name = uniqueName(context.getString(R.string.game_copy_name, l.name)))
        save(c)
        return c
    }

    fun setDevice(code: String, on: Boolean? = null, layout: String? = null) = update { d ->
        val old = d.devices[code] ?: DeviceGame()
        val now = DeviceGame(on ?: old.on, layout ?: old.layout)
        val devices = LinkedHashMap(d.devices)
        devices.remove(code)
        devices[code] = now
        while (devices.size > GameData.MAX_DEVICES) devices.remove(devices.keys.first())
        d.copy(devices = devices)
    }

    private fun uniqueName(base: String): String {
        val names = value.layouts.map { it.name }.toSet()
        if (base !in names) return base
        return (2..999).map { "$base $it" }.firstOrNull { it !in names } ?: base
    }

    private fun newId(): String = UUID.randomUUID().toString().replace("-", "").take(12)
}
