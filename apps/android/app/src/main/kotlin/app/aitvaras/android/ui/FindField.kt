package app.aitvaras.android.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.device.ask
import app.aitvaras.android.session.ChatFinder
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.ui.chat.hint
import app.aitvaras.tokens.AitvarasTokens as T

/** The dock as a search field, over all chats or in one. The text around a match shows here, as it can be inside a folded panel. */
@Composable
fun FindField(finder: ChatFinder, chat: OpenChat?, close: () -> Unit) = Column(Modifier.fillMaxWidth()) {
    if (chat != null && finder.active) Row(Modifier.padding(start = T.Space.xl, end = 6.dp, top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(
                finder.problem ?: if (finder.searching && finder.rows.isEmpty()) "Searching…" else finder.position, color = T.Color.Text.primary(),
                style = TypeRole.Footnote.style(T.FontWeight.medium),
            )
            if (finder.excerpt.isNotEmpty()) Text(
                finder.excerpt, color = T.Color.Text.secondary(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style(),
            )
        }
        if (finder.rows.isNotEmpty()) {
            IconAction(R.drawable.sym_expand_less, "Previous match") { finder.step(back = true) }
            IconAction(R.drawable.sym_expand_more, "Next match") { finder.step(back = false) }
        }
    }
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    // A hit from the search over all chats comes with its text: then the match is what counts, not the keyboard.
    LaunchedEffect(finder) { if (finder.query.isEmpty()) focus.requestFocus() }
    Row(Modifier.heightIn(min = Dock.height).padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        IconAction(R.drawable.sym_close, "Close", onClick = close)
        val hint = if (chat == null) "Search chats" else "Find in chat"
        var field by rememberField(finder.query)
        BasicTextField(
            field,
            typing {
                field = it
                finder.ask(it.text)
            },
            Modifier.weight(1f).focusRequester(focus).semantics { contentDescription = hint }, singleLine = true,
            textStyle = TypeRole.Row.style().copy(color = T.Color.Text.primary()), cursorBrush = SolidColor(T.Color.Line.focus()),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions { focusManager.clearFocus() },
            decorationBox = { inner ->
                Box(Modifier.heightIn(min = T.Control.touch), contentAlignment = Alignment.CenterStart) {
                    if (field.text.isEmpty()) Text(hint, color = T.Color.Text.secondary(), style = TypeRole.Row.style())
                    inner()
                }
            },
        )
        SearchOptions(finder)
    }
}

/** What to look through, behind one button. */
@Composable
private fun SearchOptions(finder: ChatFinder) {
    var open by remember { mutableStateOf(false) }
    IconAction(R.drawable.sym_tune, "Search in", tint = T.Color.Text.secondary()) { open = true }
    if (open) Sheet("Search in", { open = false }) {
        val options = finder.options
        Group {
            SwitchRow("Tool output", "", options.toolOutput) { finder.ask(finder.query, options.copy(toolOutput = it)) }
            SwitchRow("Thinking", "", options.thinking) { finder.ask(finder.query, options.copy(thinking = it)) }
            SwitchRow("Attachment names", "", options.attachmentNames) { finder.ask(finder.query, options.copy(attachmentNames = it)) }
        }
    }
}
