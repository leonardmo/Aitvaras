package app.aitvaras.android.ui

import android.text.format.DateUtils
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import app.aitvaras.android.R
import app.aitvaras.tokens.AitvarasTokens as T

/** The title of one of the four places, with what belongs to its right. */
@Composable
fun ScreenTitle(text: String, detail: String? = null, back: (() -> Unit)? = null, trailing: @Composable () -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = T.Layout.rowHeightTouch).padding(start = if (back == null) T.Space.lg else T.Space.xs, end = T.Space.sm),
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
    ) {
        if (back != null) IconAction(R.drawable.sym_arrow_back, "Back", onClick = back)
        Column(Modifier.weight(1f)) {
            Text(text, Modifier.semantics { heading() }, color = T.Color.Text.primary(), style = TypeRole.Title2.style(T.FontWeight.semibold))
            if (detail != null) Text(detail, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
        trailing()
    }
}

@Composable
fun GroupTitle(text: String) = Text(
    text, Modifier.padding(start = T.Space.lg, end = T.Space.lg, top = T.Space.lg, bottom = T.Space.xs).semantics { heading() },
    color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(T.FontWeight.semibold),
)

/** What a screen says when it has nothing to show. */
@Composable
fun EmptyState(title: String, text: String = "") = Column(
    Modifier.fillMaxWidth().padding(T.Space.s4xl), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(T.Space.xs),
) {
    Text(title, color = T.Color.Text.primary(), style = TypeRole.Title3.style(T.FontWeight.semibold), textAlign = TextAlign.Center)
    if (text.isNotEmpty()) Text(text, color = T.Color.Text.secondary(), style = TypeRole.Body.style(), textAlign = TextAlign.Center)
}

/** A row of a list: what it is, one quiet line below, and its control. */
@Composable
fun ListRow(
    label: String, hint: String = "", modifier: Modifier = Modifier, @DrawableRes symbol: Int? = null, onClick: (() -> Unit)? = null,
    trailing: @Composable () -> Unit = {},
) = Row(
    modifier.fillMaxWidth().then(if (onClick == null) Modifier else Modifier.clickable(role = Role.Button, onClick = onClick))
        .heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = T.Space.lg, vertical = T.Space.sm),
    horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
) {
    if (symbol != null) Symbol(symbol)
    Column(Modifier.weight(1f)) {
        Text(label, color = T.Color.Text.primary(), style = TypeRole.Body.style())
        if (hint.isNotEmpty()) Text(hint, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    }
    trailing()
}

/** A row that is one switch; the whole row turns it. */
@Composable
fun SwitchRow(label: String, hint: String, on: Boolean, enabled: Boolean = true, change: (Boolean) -> Unit) =
    ListRow(label, hint, Modifier.toggleable(value = on, enabled = enabled, role = Role.Switch, onValueChange = change)) {
        Switch(
            on, null, enabled = enabled,
            colors = SwitchDefaults.colors(
                checkedTrackColor = T.Palette.Dusk.deep, checkedThumbColor = T.Color.Text.onAccent(),
                uncheckedTrackColor = T.Color.Fill.secondary(), uncheckedBorderColor = T.Color.Line.border(),
            ),
        )
    }

/** A bottom sheet with a title: what a popover or menu is on the Mac. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Sheet(title: String, close: () -> Unit, content: @Composable () -> Unit) {
    // Open to its full height at once, and above the keyboard: a form in it stays in view.
    ModalBottomSheet(close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), containerColor = T.Color.Surface.card()) {
        Column(Modifier.imePadding().verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = T.Space.lg)) {
            Text(
                title, Modifier.padding(horizontal = T.Space.lg).padding(bottom = T.Space.sm).semantics { heading() }, color = T.Color.Text.primary(),
                style = TypeRole.Title3.style(T.FontWeight.semibold),
            )
            content()
        }
    }
}

class Option<Value>(val value: Value, val title: String, val hint: String = "", @param:DrawableRes val symbol: Int? = null, val risky: Boolean = false)

/** One choice of a list. The chosen one has a fill and a check mark. */
@Composable
fun <Value> OptionList(options: List<Option<Value>>, chosen: Value, pick: (Value) -> Unit) = Column(Modifier.padding(horizontal = T.Space.lg)) {
    for (option in options) {
        val ink = if (option.risky) T.Color.Risk.text() else T.Color.Text.primary()
        val on = option.value == chosen
        Row(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.sm)).background(if (on) T.Color.Surface.selection() else T.Color.Surface.card())
                .clickable(role = Role.RadioButton) { pick(option.value) }
                .heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = T.Space.md, vertical = T.Space.sm),
            horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
        ) {
            if (option.symbol != null) Symbol(option.symbol, tint = ink)
            Column(Modifier.weight(1f)) {
                Text(option.title, color = ink, style = TypeRole.Body.style(T.FontWeight.medium))
                if (option.hint.isNotEmpty()) Text(option.hint, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
            if (on) Symbol(R.drawable.sym_check, label = "Chosen")
        }
    }
}

@Composable
fun SearchField(text: String, hint: String, change: (String) -> Unit) {
    val focus = LocalFocusManager.current
    OutlinedTextField(
        text, change, Modifier.fillMaxWidth().padding(horizontal = T.Space.lg), singleLine = true, textStyle = TypeRole.Body.style(),
        placeholder = { Text(hint, style = TypeRole.Body.style()) }, shape = RoundedCornerShape(T.Radius.full),
        leadingIcon = { Symbol(R.drawable.sym_search, tint = T.Color.Text.secondary()) },
        trailingIcon = if (text.isEmpty()) null else ({ IconAction(R.drawable.sym_close, "Clear search") { change("") } }),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions { focus.clearFocus() },
    )
}

@Composable
fun Tag(text: String, @DrawableRes symbol: Int? = null) = Row(
    Modifier.clip(RoundedCornerShape(T.Radius.full)).background(T.Color.Fill.secondary()).padding(horizontal = T.Space.sm, vertical = T.Space.xxs),
    horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically,
) {
    if (symbol != null) Symbol(symbol, tint = T.Color.Text.secondary(), size = T.Icon.badge)
    Text(text, color = T.Color.Text.secondary(), style = TypeRole.Caption.style())
}

/** "Now", "5 min. ago", "Yesterday", "Dec 3". */
fun age(ms: ULong, now: Long = System.currentTimeMillis()): String =
    if (now - ms.toLong() < DateUtils.MINUTE_IN_MILLIS) "Now"
    else DateUtils.getRelativeTimeSpanString(ms.toLong(), now, DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_RELATIVE).toString()

/**
 * The field for [text], which someone else keeps. A text it didn't type itself
 * (a draft, a name to change) gets the cursor at its end, not at its start.
 */
@Composable
fun rememberField(text: String): MutableState<TextFieldValue> {
    val field = remember { mutableStateOf(TextFieldValue(text, TextRange(text.length))) }
    if (field.value.text != text) field.value = TextFieldValue(text, TextRange(text.length))
    return field
}

/** One text to type, with the cursor at its end. [save] gets it trimmed; an unchanged one isn't saved. */
@Composable
fun TextDialog(
    title: String, value: String, limit: Int, hint: String = "", lines: Int = 1, action: String = "Save", needsText: Boolean = false,
    close: () -> Unit, save: (String) -> Unit,
) {
    var field by remember { mutableStateOf(TextFieldValue(value, TextRange(value.length))) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(title, style = TypeRole.Title3.style(T.FontWeight.semibold)) },
        text = {
            OutlinedTextField(
                field, { field = if (it.text.length <= limit) it else TextFieldValue(it.text.take(limit), TextRange(limit)) }, Modifier.fillMaxWidth().focusRequester(focus),
                singleLine = lines == 1, minLines = lines, maxLines = if (lines == 1) 1 else 12, placeholder = { Text(hint) },
            )
        },
        confirmButton = {
            AitvarasButton(action, kind = ButtonKind.Primary, enabled = !needsText || field.text.isNotBlank()) {
                close()
                val text = field.text.trim()
                if (text != value) save(text)
            }
        },
        dismissButton = { AitvarasButton("Cancel", kind = ButtonKind.Plain, onClick = close) },
    )
}
