package app.airhand.android.ui.terminal

import android.annotation.SuppressLint
import android.content.Context
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import app.airhand.android.controller.TerminalCommands
import app.airhand.android.controller.TerminalSession
import app.airhand.android.ui.session.KeyboardController.Sticky

/**
 * 远程终端的键盘：一次输入连接只指向创建它时的标签，切换后不能把组字提交到另一个 shell。
 */
class TerminalKeys(private val session: TerminalSession.Tab) {
    var ctrl by mutableStateOf(Sticky.OFF)
    var alt by mutableStateOf(Sticky.OFF)
    var editing by mutableStateOf(session.editing)
        private set
    var onPaste: ((String?) -> Unit)? = null
    var onCopy: (() -> Unit)? = null

    fun edit(on: Boolean) {
        session.editing = on
        editing = on
        resetInput()
    }

    fun resetInput() {
        composing = ""
        ctrl = Sticky.OFF
        alt = Sticky.OFF
    }

    var composing by mutableStateOf("")
        internal set

    fun toggleCtrl() {
        ctrl = next(ctrl)
    }

    fun toggleAlt() {
        alt = next(alt)
    }

    private fun next(s: Sticky) = when (s) {
        Sticky.OFF -> Sticky.ONCE
        Sticky.ONCE -> Sticky.LOCK
        Sticky.LOCK -> Sticky.OFF
    }

    private fun consumeOnce() {
        if (ctrl == Sticky.ONCE) ctrl = Sticky.OFF
        if (alt == Sticky.ONCE) alt = Sticky.OFF
    }

    fun key(name: String, shift: Boolean = false, ctrl: Boolean = false, alt: Boolean = false) {
        if (editing) return
        session.key(name, ctrl || this.ctrl != Sticky.OFF, alt || this.alt != Sticky.OFF, shift)
        consumeOnce()
    }

    fun text(s: String, ctrl: Boolean = false, alt: Boolean = false) {
        if (editing || s.isEmpty()) return
        session.text(s, ctrl || this.ctrl != Sticky.OFF, alt || this.alt != Sticky.OFF)
        consumeOnce()
    }

    /** 有的输入法通过 commitText 直接粘贴整段文字，不能绕开多行预览。 */
    fun commit(s: String) {
        if (editing || !session.acceptsInput) return
        if (s == "\n" || s == "\r") key("Enter")
        else if (TerminalCommands.needsReview(s) || s.length > TerminalSession.MAX_PASTE) onPaste?.invoke(s)
        else text(s)
    }

    fun hardKey(e: KeyEvent): Boolean {
        if (editing || !session.acceptsInput) return false
        if (e.isCtrlPressed && e.isShiftPressed && e.keyCode in listOf(KeyEvent.KEYCODE_C, KeyEvent.KEYCODE_V)) {
            if (e.action == KeyEvent.ACTION_DOWN && e.repeatCount == 0) {
                if (e.keyCode == KeyEvent.KEYCODE_C) onCopy?.invoke() else onPaste?.invoke(null)
            }
            return true
        }
        @Suppress("DEPRECATION")
        if (e.action == KeyEvent.ACTION_MULTIPLE && e.keyCode == KeyEvent.KEYCODE_UNKNOWN) {
            val s = e.characters ?: return false
            commit(s)
            return true
        }
        val name = NAMES[e.keyCode]
        if (e.action != KeyEvent.ACTION_DOWN) return e.action == KeyEvent.ACTION_UP && (name != null || printable(e) != 0)
        if (name != null) {
            key(name, shift = e.isShiftPressed, ctrl = e.isCtrlPressed, alt = e.isAltPressed)
            return true
        }
        val ch = printable(e)
        if (ch == 0) return false
        text(String(Character.toChars(ch)), ctrl = e.isCtrlPressed, alt = e.isAltPressed)
        return true
    }

    private fun printable(e: KeyEvent): Int {
        val meta = e.metaState and (KeyEvent.META_CTRL_MASK or KeyEvent.META_ALT_MASK or KeyEvent.META_META_MASK).inv()
        val c = e.getUnicodeChar(meta)
        return if (c == 0 || c and KeyCharacterMap.COMBINING_ACCENT != 0) 0 else c
    }

    companion object {
        private val NAMES: Map<Int, String> = buildMap {
            put(KeyEvent.KEYCODE_DPAD_UP, "ArrowUp")
            put(KeyEvent.KEYCODE_DPAD_DOWN, "ArrowDown")
            put(KeyEvent.KEYCODE_DPAD_LEFT, "ArrowLeft")
            put(KeyEvent.KEYCODE_DPAD_RIGHT, "ArrowRight")
            put(KeyEvent.KEYCODE_MOVE_HOME, "Home")
            put(KeyEvent.KEYCODE_MOVE_END, "End")
            put(KeyEvent.KEYCODE_PAGE_UP, "PageUp")
            put(KeyEvent.KEYCODE_PAGE_DOWN, "PageDown")
            put(KeyEvent.KEYCODE_INSERT, "Insert")
            put(KeyEvent.KEYCODE_FORWARD_DEL, "Delete")
            put(KeyEvent.KEYCODE_DEL, "Backspace")
            put(KeyEvent.KEYCODE_ENTER, "Enter")
            put(KeyEvent.KEYCODE_NUMPAD_ENTER, "Enter")
            put(KeyEvent.KEYCODE_TAB, "Tab")
            put(KeyEvent.KEYCODE_ESCAPE, "Escape")
            for (i in 0 until 12) put(KeyEvent.KEYCODE_F1 + i, "F${i + 1}")
        }
    }
}

@SuppressLint("ViewConstructor")
class TerminalInputView(context: Context, private val keys: TerminalKeys) : View(context) {
    private var wanted = false
    private var showPending = false

    init {
        isFocusable = true
        isFocusableInTouchMode = true
    }

    override fun onCheckIsTextEditor(): Boolean = wanted

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
        if (!wanted) return null
        outAttrs.inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NONE
        if (android.os.Build.VERSION.SDK_INT >= 26) {
            outAttrs.imeOptions = outAttrs.imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        }
        outAttrs.initialSelStart = 0
        outAttrs.initialSelEnd = 0
        return TerminalInputConnection(this, keys)
    }

    fun showKeyboard() {
        wanted = true
        requestFocus()
        if (hasWindowFocus()) doShow() else showPending = true
    }

    private fun doShow() {
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.restartInput(this)
        imm.showSoftInput(this, 0)
        (context as? android.app.Activity)?.window?.let {
            WindowCompat.getInsetsController(it, this).show(WindowInsetsCompat.Type.ime())
        }
    }

    fun hideKeyboard() {
        showPending = false
        wanted = false
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.hideSoftInputFromWindow(windowToken, 0)
        keys.composing = ""
    }

    /** 焦点交给 Compose 的本地编辑框，不关闭整个窗口的输入法。 */
    fun yieldKeyboard() {
        showPending = false
        wanted = false
        clearFocus()
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (hasWindowFocus && showPending && wanted) {
            showPending = false
            post { if (wanted) doShow() }
        }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean =
        keyCode !in LOCAL_KEYS && keys.hardKey(event) || super.onKeyDown(keyCode, event)

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean =
        keyCode !in LOCAL_KEYS && keys.hardKey(event) || super.onKeyUp(keyCode, event)

    companion object {
        val LOCAL_KEYS = setOf(
            KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.KEYCODE_VOLUME_MUTE,
            KeyEvent.KEYCODE_POWER, KeyEvent.KEYCODE_HOME, KeyEvent.KEYCODE_APP_SWITCH,
        )
    }
}

private class TerminalInputConnection(view: View, private val keys: TerminalKeys) : BaseInputConnection(view, true) {
    private fun clear() {
        editable?.let {
            removeComposingSpans(it)
            it.clear()
        }
        keys.composing = ""
    }

    override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
        val s = text?.toString() ?: ""
        clear()
        keys.commit(s)
        return true
    }

    override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
        super.setComposingText(text, newCursorPosition)
        keys.composing = text?.toString() ?: ""
        return true
    }

    override fun finishComposingText(): Boolean {
        val pending = editable?.toString() ?: ""
        clear()
        super.finishComposingText()
        if (pending.isNotEmpty()) keys.commit(pending)
        return true
    }

    override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
        if (keys.composing.isNotEmpty()) return super.deleteSurroundingText(beforeLength, afterLength)
        repeat(beforeLength.coerceAtMost(64)) { keys.key("Backspace") }
        repeat(afterLength.coerceAtMost(64)) { keys.key("Delete") }
        return true
    }

    override fun sendKeyEvent(event: KeyEvent): Boolean = keys.hardKey(event) || super.sendKeyEvent(event)

    override fun performEditorAction(actionCode: Int): Boolean {
        keys.key("Enter")
        return true
    }
}
