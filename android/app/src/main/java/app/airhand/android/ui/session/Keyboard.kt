package app.airhand.android.ui.session

import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.airhand.android.controller.Input
import app.airhand.android.controller.KeyMap

class KeyboardController(
    private val swapCtrlCommand: () -> Boolean = { false },
    private val send: (List<Any>) -> Unit,
) {
    enum class Mod(val code: String, val flag: Int) {
        CTRL("ControlLeft", KeyEvent.META_CTRL_ON),
        ALT("AltLeft", KeyEvent.META_ALT_ON),
        SHIFT("ShiftLeft", KeyEvent.META_SHIFT_ON),
        META("MetaLeft", KeyEvent.META_META_ON),
    }

    enum class Sticky { OFF, ONCE, LOCK }

    val mods = mutableStateMapOf<Mod, Sticky>()

    private data class Held(val sent: String, val device: Int)
    private val held = LinkedHashMap<String, Held>()

    private val tapped = HashSet<String>()

    var composing by mutableStateOf("")

    fun state(m: Mod): Sticky = mods[m] ?: Sticky.OFF

    fun toggle(m: Mod) {
        mods[m] = when (state(m)) {
            Sticky.OFF -> Sticky.ONCE
            Sticky.ONCE -> Sticky.LOCK
            Sticky.LOCK -> Sticky.OFF
        }
    }

    private fun active(): List<Mod> = Mod.entries.filter { state(it) != Sticky.OFF }

    private fun consumeOnce() {
        Mod.entries.forEach { if (state(it) == Sticky.ONCE) mods[it] = Sticky.OFF }
    }

    fun press(code: String, extraShift: Boolean = false) {
        val codes = active().map { it.code }.toMutableList()
        if (extraShift && Mod.SHIFT.code !in codes) codes += Mod.SHIFT.code
        send(Input.chord(codes + code))
        consumeOnce()
    }

    fun chord(codes: List<String>) = send(Input.chord(codes))

    fun text(s: String) {
        if (s.isEmpty()) return
        val withMods = active().any { it != Mod.SHIFT }
        if (withMods || (state(Mod.SHIFT) != Sticky.OFF && s.length == 1)) {
            for (c in s) {
                val k = KeyMap.forChar(c)
                if (k != null) press(k.first, k.second) else send(listOf(Input.text(c.toString())))
            }
            return
        }
        val parts = s.split('\n')
        parts.forEachIndexed { i, part ->
            if (part.isNotEmpty()) send(listOf(Input.text(part)))
            if (i < parts.size - 1) press("Enter")
        }
    }

    fun key(e: KeyEvent): Boolean {
        val code = KeyMap.code(e.keyCode) ?: return false
        when (e.action) {
            KeyEvent.ACTION_DOWN -> keyDown(code, e.metaState, e.deviceId)
            KeyEvent.ACTION_UP -> keyUp(code, e.deviceId)
            else -> return false
        }
        return true
    }

    internal fun keyDown(code: String, metaState: Int = 0, device: Int = 0) {
        if (code in MODIFIER_CODES) {
            send(listOf(Input.key(held.getOrPut(code) { Held(mapped(code), device) }.sent, true)))
            return
        }
        val physical = heldModifiers(held.keys)
        val extra = LinkedHashSet<String>()
        for (m in Mod.entries) {
            if (state(m) != Sticky.OFF) extra += m.code
            if (metaState and m.flag != 0 && side(m.code) !in physical) extra += mapped(m.code)
        }
        val remote = heldModifiers(held.values.map { it.sent })
        extra.removeAll { side(it) in remote }
        if (extra.isEmpty()) {
            held[code] = Held(code, device)
            tapped -= code
            send(listOf(Input.key(code, true)))
        } else {
            held -= code
            tapped += code
            send(Input.chord(extra.toList() + code))
        }
        consumeOnce()
    }

    internal fun keyUp(code: String, device: Int = 0) {
        if (tapped.remove(code)) return
        val key = held[code]?.takeIf { it.device == device } ?: return
        held.remove(code)
        send(listOf(Input.key(key.sent, false)))
    }

    fun releaseKeys(device: Int? = null) {
        tapped.clear()
        if (held.isEmpty()) return
        val keys = held.values.filter { device == null || it.device == device }
        if (keys.isEmpty()) return
        held.values.removeAll { device == null || it.device == device }
        send(keys.asReversed().map { Input.key(it.sent, false) })
    }

    private fun mapped(code: String): String = if (swapCtrlCommand()) CTRL_COMMAND_SWAP[code] ?: code else code

    private fun side(code: String): String = code.removeSuffix("Left").removeSuffix("Right")

    private fun heldModifiers(codes: Collection<String>): Set<String> = codes.filter { it in MODIFIER_CODES }.mapTo(HashSet(), ::side)

    companion object {
        private val MODIFIER_CODES = setOf(
            "ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight",
        )
        private val CTRL_COMMAND_SWAP = mapOf(
            "ControlLeft" to "MetaLeft", "MetaLeft" to "ControlLeft",
            "ControlRight" to "MetaRight", "MetaRight" to "ControlRight",
        )
    }
}

internal class ImeBypass {
    private val keys = HashMap<Int, Int>()

    fun early(keyCode: Int, down: Boolean, shortcut: Boolean): Boolean = if (down) shortcut else keys.remove(keyCode) != null

    fun sent(keyCode: Int, repeatCount: Int, device: Int = 0) {
        if (repeatCount == 0) keys[keyCode] = device
    }

    fun clear() = keys.clear()
    fun removeDevice(device: Int) { keys.entries.removeAll { it.value == device } }
}

class RemoteInputConnection(view: View, private val kb: KeyboardController) : BaseInputConnection(view, true) {
    private fun clear() {
        editable?.let {
            removeComposingSpans(it)
            it.clear()
        }
        kb.composing = ""
    }

    override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
        val s = text?.toString() ?: ""
        clear()
        kb.text(s)
        return true
    }

    override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
        super.setComposingText(text, newCursorPosition)
        kb.composing = text?.toString() ?: ""
        return true
    }

    override fun finishComposingText(): Boolean {
        val pending = editable?.toString() ?: ""
        clear()
        super.finishComposingText()
        if (pending.isNotEmpty()) kb.text(pending)
        return true
    }

    override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
        if (kb.composing.isNotEmpty()) return super.deleteSurroundingText(beforeLength, afterLength)
        repeat(beforeLength.coerceAtMost(64)) { kb.press("Backspace") }
        repeat(afterLength.coerceAtMost(64)) { kb.press("Delete") }
        return true
    }

    override fun sendKeyEvent(event: KeyEvent): Boolean {
        if (event.keyCode == KeyEvent.KEYCODE_DEL || event.keyCode == KeyEvent.KEYCODE_ENTER || event.keyCode == KeyEvent.KEYCODE_FORWARD_DEL) {
            if (event.action == KeyEvent.ACTION_DOWN) kb.press(if (event.keyCode == KeyEvent.KEYCODE_DEL) "Backspace" else if (event.keyCode == KeyEvent.KEYCODE_ENTER) "Enter" else "Delete")
            return true
        }
        return kb.key(event) || super.sendKeyEvent(event)
    }

    override fun performEditorAction(actionCode: Int): Boolean {
        kb.press("Enter")
        return true
    }

    companion object {
        fun configure(outAttrs: EditorInfo) {
            outAttrs.inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NONE
            outAttrs.initialSelStart = 0
            outAttrs.initialSelEnd = 0
        }
    }
}
