package app.aitvaras.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import app.aitvaras.android.R
import app.aitvaras.tokens.AitvarasTokens as T

/** An error that belongs to no chat, in words for the user. */
class ErrorNote(val text: String, val dismiss: () -> Unit)

/** Sheets and dialogs are windows of their own over the app, so each shows it too. */
val LocalErrorNote = compositionLocalOf<ErrorNote?> { null }

/** The error bar (launch-and-notices.md, "Errors"): it blocks nothing and stays until it is dismissed. */
@Composable
fun ErrorBar(modifier: Modifier = Modifier, source: BlurSource? = null) {
    val note = LocalErrorNote.current ?: return
    Row(
        modifier.glass(source, T.Radius.lgTouch).pointerInput(Unit) {}.padding(start = T.Space.lg, end = T.Space.xs).semantics { liveRegion = LiveRegionMode.Polite },
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
    ) {
        Symbol(R.drawable.sym_error, tint = T.Color.State.failed(), size = T.Icon.frameMd)
        Text(
            note.text, Modifier.weight(1f, fill = false).heightIn(max = LONGEST).verticalScroll(rememberScrollState()).padding(vertical = T.Space.md),
            color = T.Color.Text.primary(), style = TypeRole.Body.style(),
        )
        AitvarasButton("Dismiss", kind = ButtonKind.Plain, onClick = note.dismiss)
    }
}

/** A long one scrolls, so Dismiss stays on the screen at any text size. */
private val LONGEST = T.Space.s4xl * 5
