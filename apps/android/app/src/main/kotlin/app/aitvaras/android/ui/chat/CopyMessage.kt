package app.aitvaras.android.ui.chat

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.text.contextmenu.builder.item
import androidx.compose.foundation.text.contextmenu.modifier.appendTextContextMenuComponents
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import uniffi.aitvaras_viewmodels.ImageSource
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.MdSpan
import uniffi.aitvaras_viewmodels.SpanKind

/** Text that can be selected. The menu of a long press also has "Copy message" for all of it (android.md, "Chat"). */
@Composable
fun MessageText(plain: () -> String, content: @Composable () -> Unit) {
    val context = LocalContext.current
    fun copy() = context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Message", plain()))
    Box(
        Modifier
            .appendTextContextMenuComponents {
                separator()
                item(CopyMessage, "Copy message") {
                    copy()
                    close()
                }
            }
            // TalkBack can't select text by holding it.
            .semantics {
                customActions = listOf(CustomAccessibilityAction("Copy message") {
                    copy()
                    true
                })
            },
    ) { SelectionContainer { content() } }
}

internal object CopyMessage

/** As the Mac copies it (chat.md, "Selecting text"): paragraphs a blank line apart, cells by tabs, formulas as LaTeX, without buttons and labels. */
internal fun List<MdBlock>.plainText(): String {
    val text = StringBuilder()
    for ((index, block) in withIndex()) {
        val plain = block.kind.plainText()
        if (plain.isEmpty()) continue
        val marker = block.marker?.let { marker -> (if (marker.checked == null) marker.label else if (marker.checked == true) "☑" else "☐") + " " }.orEmpty()
        val list = block.depth > 0u && (getOrNull(index - 1)?.depth ?: 0u) > 0u
        if (text.isNotEmpty()) text.append(if (list) "\n" else "\n\n")
        text.append("  ".repeat((block.depth.toInt() - 1).coerceAtLeast(0))).append(marker).append(plain)
    }
    return text.toString()
}

private fun MdBlockKind.plainText(): String = when (this) {
    is MdBlockKind.Paragraph -> spans.words()
    is MdBlockKind.Heading -> spans.words()
    is MdBlockKind.Code -> code.removeSuffix("\n")
    is MdBlockKind.Math -> "$$" + tex + "$$"
    is MdBlockKind.Table -> (listOf(header) + rows).joinToString("\n") { row -> row.joinToString("\t") { it.words() } }
    is MdBlockKind.Image -> alt.ifEmpty { (source as? ImageSource.Remote)?.url.orEmpty() }
    is MdBlockKind.Rule -> ""
}

private fun List<MdSpan>.words() = joinToString("") { if (it.kind == SpanKind.MATH) "$" + it.text + "$" else it.text }
