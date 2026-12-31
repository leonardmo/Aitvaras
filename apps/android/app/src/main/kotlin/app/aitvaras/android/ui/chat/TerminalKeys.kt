package app.aitvaras.android.ui.chat

import android.content.Context
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.aitvaras_viewmodels.TerminalInput
import uniffi.aitvaras_viewmodels.TerminalKey

/** Where typed keys go: Ctrl of the key row holds for the next one. [paste] gets what no key types: text with line ends. */
class TerminalKeys(private val paste: (String) -> Unit, private val send: (TerminalInput) -> Unit) {
    var control by mutableStateOf(false)

    fun key(key: TerminalKey) {
        control = false
        send(TerminalInput.Key(key))
    }

    /** What the keyboard typed, or put in from its own clipboard. Only a line end of its own is the Enter key. */
    fun text(text: String) {
        val held = control
        control = false
        when {
            text.isEmpty() -> {}
            text == "\n" -> send(TerminalInput.Key(TerminalKey.ENTER))
            text.any { it == '\n' || it == '\r' } -> paste(text)
            held && text.length == 1 -> send(TerminalInput.Control(text))
            else -> send(TerminalInput.Text(text))
        }
    }

    /** A key of a real keyboard, or one the screen's keyboard sends as such. False: not for the command. */
    fun pressed(event: KeyEvent): Boolean {
        val named = when (event.keyCode) {
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> TerminalKey.ENTER
            KeyEvent.KEYCODE_TAB -> if (event.isShiftPressed) TerminalKey.BACK_TAB else TerminalKey.TAB
            KeyEvent.KEYCODE_DEL -> TerminalKey.BACKSPACE
            KeyEvent.KEYCODE_FORWARD_DEL -> TerminalKey.DELETE
            KeyEvent.KEYCODE_ESCAPE -> TerminalKey.ESCAPE
            KeyEvent.KEYCODE_DPAD_UP -> TerminalKey.UP
            KeyEvent.KEYCODE_DPAD_DOWN -> TerminalKey.DOWN
            KeyEvent.KEYCODE_DPAD_LEFT -> TerminalKey.LEFT
            KeyEvent.KEYCODE_DPAD_RIGHT -> TerminalKey.RIGHT
            KeyEvent.KEYCODE_MOVE_HOME -> TerminalKey.HOME
            KeyEvent.KEYCODE_MOVE_END -> TerminalKey.END
            KeyEvent.KEYCODE_PAGE_UP -> TerminalKey.PAGE_UP
            KeyEvent.KEYCODE_PAGE_DOWN -> TerminalKey.PAGE_DOWN
            else -> null
        }
        if (named != null) {
            key(named)
            return true
        }
        val control = event.isCtrlPressed
        val character = event.getUnicodeChar(event.metaState and (KeyEvent.META_CTRL_MASK or KeyEvent.META_META_MASK).inv())
        // Accents that wait for their letter have no character of their own.
        if (character <= 0 || event.isMetaPressed) return false
        val text = String(Character.toChars(character))
        if (control) send(TerminalInput.Control(text)) else text(text)
        return true
    }
}

/**
 * Takes the keys for a command. It has no text of its own, so the keyboard has
 * nothing to complete, correct or remember: what is typed may be a password.
 */
internal class TerminalKeyView(context: Context) : View(context) {
    var keys: TerminalKeys? = null
    var focusChanged: (Boolean) -> Unit = {}

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        defaultFocusHighlightEnabled = false
        importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO
        importantForContentCapture = IMPORTANT_FOR_CONTENT_CAPTURE_NO
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    fun showKeyboard() {
        requestFocus()
        context.getSystemService(InputMethodManager::class.java).showSoftInput(this, 0)
    }

    fun hideKeyboard() {
        context.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(windowToken, 0)
    }

    override fun onCheckIsTextEditor() = keys != null

    override fun onCreateInputConnection(info: EditorInfo): InputConnection? {
        if (keys == null) return null
        info.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        info.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        return Typed()
    }

    override fun onKeyDown(code: Int, event: KeyEvent) = keys?.pressed(event) == true || super.onKeyDown(code, event)

    override fun onFocusChanged(gained: Boolean, direction: Int, from: android.graphics.Rect?) {
        super.onFocusChanged(gained, direction, from)
        focusChanged(gained)
    }

    private inner class Typed : BaseInputConnection(this@TerminalKeyView, false) {
        /** Not finished yet, such as a syllable of Korean. It is sent as a whole. */
        private var composing = ""

        override fun commitText(text: CharSequence, position: Int): Boolean {
            composing = ""
            keys?.text(text.toString())
            return true
        }

        override fun setComposingText(text: CharSequence, position: Int): Boolean {
            composing = text.toString()
            return true
        }

        override fun finishComposingText(): Boolean {
            val text = composing
            composing = ""
            if (text.isNotEmpty()) keys?.text(text)
            return true
        }

        override fun deleteSurroundingText(before: Int, after: Int): Boolean {
            repeat(before.coerceAtMost(MOST_DELETED)) { keys?.key(TerminalKey.BACKSPACE) }
            return true
        }

        override fun deleteSurroundingTextInCodePoints(before: Int, after: Int) = deleteSurroundingText(before, after)
        override fun getTextBeforeCursor(length: Int, flags: Int): CharSequence = ""
        override fun getTextAfterCursor(length: Int, flags: Int): CharSequence = ""

        override fun performEditorAction(action: Int): Boolean {
            keys?.key(TerminalKey.ENTER)
            return true
        }

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            if (event.action == KeyEvent.ACTION_DOWN) keys?.pressed(event)
            return true
        }
    }
}

private const val MOST_DELETED = 100
