package app.aitvaras.android.ui

import androidx.annotation.DrawableRes
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.ui.chat.hint
import app.aitvaras.android.ui.chat.title
import app.aitvaras.tokens.AitvarasTokens as T
import app.aitvaras.tokens.LocalDarkAppearance

private val SHEET_RADIUS = T.Radius.sheetTouch
private val WELL_RADIUS = T.Radius.smTouch
/** Text in a sheet starts where its title does. */
val SHEET_TEXT = 10.dp

/** What a popover or a menu is on the Mac: a sheet that floats near the bottom edge (android.md, "Sheets and dialogs"). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Sheet(name: String, close: () -> Unit, title: String? = name, content: @Composable () -> Unit) {
    // Open to its full height at once, and above the keyboard: a form in it stays in view.
    ModalBottomSheet(
        close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), shape = RectangleShape, containerColor = Color.Transparent,
        contentColor = T.Color.Text.primary(), tonalElevation = 0.dp, scrimColor = T.Palette.Neutral.n950.copy(alpha = if (LocalDarkAppearance.current) 0.55f else 0.34f),
        dragHandle = null, contentWindowInsets = { WindowInsets(0) },
    ) {
        Box(Modifier.touching().imePadding().padding(start = T.Space.sm, end = T.Space.sm, bottom = maxOf(T.Space.sm, systemBottom - T.Space.s2xl)).semantics { paneTitle = name }) {
            Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            ErrorBar(Modifier.fillMaxWidth())
            SheetCard { Column(Modifier.heightIn(max = 720.dp).verticalScroll(rememberScrollState()).padding(start = 14.dp, end = 14.dp, top = 22.dp, bottom = T.Space.s3xl)) {
                if (title != null) Text(
                    title, Modifier.padding(start = SHEET_TEXT, end = SHEET_TEXT, top = T.Space.s, bottom = 14.dp).semantics { heading() }, color = T.Color.Text.primary(),
                    style = TypeRole.Title2.style(T.FontWeight.bold),
                )
                content()
            } }
            }
        }
    }
}

/** The sheet without its window; pictures and tests show it alone. */
@Composable
internal fun SheetCard(content: @Composable () -> Unit) = Box(Modifier.fillMaxWidth().surface(Surfaces.sheet(), SHEET_RADIUS).clip(RoundedCornerShape(SHEET_RADIUS))) {
    content()
    Box(Modifier.align(Alignment.TopCenter).padding(top = T.Space.sm).size(36.dp, 4.dp).background(T.Color.Line.border(), CircleShape))
}

/** The title of one part of a sheet. */
@Composable
fun SheetGroupTitle(text: String, first: Boolean = false) = GroupTitle(text, Modifier.padding(top = if (first) T.Space.xs else 18.dp))

/** An entry of a menu. One that isn't [enabled] is greyed, with [hint] saying when it will be: a phone has no tooltip. [on]: it is a switch, with a check mark while it is on. */
@Composable
fun MenuRow(text: String, @DrawableRes symbol: Int, danger: Boolean = false, enabled: Boolean = true, hint: String? = null, on: Boolean? = null, onClick: () -> Unit) {
    val ink = if (!enabled) T.Color.Text.tertiary() else if (danger) T.Color.Accent.destructive() else T.Color.Text.primary()
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg)).clickable(enabled, role = if (on == null) Role.Button else Role.Checkbox, onClick = onClick)
            .then(if (on == null) Modifier else Modifier.semantics { toggleableState = ToggleableState(on) }).heightIn(min = 52.dp).padding(horizontal = 14.dp),
        horizontalArrangement = Arrangement.spacedBy(T.Space.lg), verticalAlignment = Alignment.CenterVertically,
    ) {
        Symbol(symbol, tint = ink)
        Column(Modifier.weight(1f)) {
            Text(text, color = ink, style = TypeRole.Row.style())
            if (hint != null) Text(hint, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
        if (on == true) Symbol(R.drawable.sym_check, tint = ink)
    }
}

class Option<Value>(val value: Value, val title: String, val hint: String = "", @param:DrawableRes val symbol: Int? = null, val risky: Boolean = false, val enabled: Boolean = true, val end: (@Composable () -> Unit)? = null)

/** One choice of a list. The chosen one has a fill, a ring and a check mark. */
@Composable
fun <Value> OptionList(options: List<Option<Value>>, chosen: Value, pick: (Value) -> Unit) =
    Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for (option in options) OptionTile(option.title, option.hint, option.value == chosen, Modifier.fillMaxWidth(), option.symbol, option.risky, enabled = option.enabled, end = option.end) { pick(option.value) }
    }

@Composable
fun OptionTile(
    title: String, hint: String, on: Boolean, modifier: Modifier = Modifier, @DrawableRes symbol: Int? = null, risky: Boolean = false, compact: Boolean = false,
    enabled: Boolean = true, end: (@Composable () -> Unit)? = null, pick: () -> Unit,
) {
    val red = risky && on
    val ink = if (red) T.Color.Risk.text() else T.Color.Text.primary()
    val shape = RoundedCornerShape(WELL_RADIUS)
    val ground = if (red) T.Color.Risk.fill() else if (on) T.Color.Surface.selection() else T.Color.Surface.cardWell()
    Row(
        modifier.clip(shape).background(ground).then(if (on && !red) Modifier.border(1.5.dp, T.Color.Line.focus(), shape) else Modifier)
            .selectable(on, enabled, Role.RadioButton, onClick = pick).alpha(if (enabled) 1f else 0.45f).heightIn(min = if (compact) 60.dp else T.Layout.rowHeightTouch).padding(horizontal = 14.dp, vertical = T.Space.sm),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
    ) {
        if (symbol != null) Box(Modifier.width(T.Space.s2xl), contentAlignment = Alignment.Center) { Symbol(symbol, tint = ink, size = 19.dp) }
        Column(Modifier.weight(1f)) {
            Text(title, color = ink, style = TypeRole.Body.style(T.FontWeight.semibold))
            if (hint.isNotEmpty()) Text(hint, color = if (red) ink else T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
        end?.invoke()
        if (on && !compact) Symbol(R.drawable.sym_check, label = "Chosen", tint = ink, size = 18.dp)
    }
}

/** Two to four short choices side by side. The thumb slides to the chosen one. */
@Composable
fun <Value> Segments(options: List<Option<Value>>, chosen: Value, modifier: Modifier = Modifier, small: Boolean = false, pick: (Value) -> Unit) {
    val at = options.indexOfFirst { it.value == chosen }
    BoxWithConstraints(modifier.fillMaxWidth().background(T.Color.Surface.cardWell(), RoundedCornerShape(T.Radius.lg)).selectableGroup().heightIn(min = T.Control.touch)) {
        val cell = (maxWidth - 8.dp) / options.size.coerceAtLeast(1)
        val left by animateDpAsState(4.dp + cell * at.coerceAtLeast(0), Motion.snappy(), label = "thumb")
        if (at >= 0) Box(Modifier.matchParentSize()) {
            Box(
                Modifier.offset(left).padding(vertical = 4.dp).width(cell).fillMaxHeight().softShadow(T.Shadow.card, 12.dp)
                    .background(if (LocalDarkAppearance.current) T.Color.Fill.pressed() else T.Color.Surface.content(), RoundedCornerShape(12.dp))
                    .border(0.5.dp, T.Color.Line.separator(), RoundedCornerShape(12.dp)),
            )
        }
        Row(Modifier.padding(horizontal = 4.dp)) {
            for (option in options) {
                val on = option.value == chosen
                val ink = if (on) T.Color.Text.primary() else T.Color.Text.secondary()
                Row(
                    Modifier.weight(1f).clip(RoundedCornerShape(12.dp)).selectable(on, role = Role.RadioButton) { pick(option.value) }.heightIn(min = T.Control.touch)
                        .padding(horizontal = T.Space.xs),
                    horizontalArrangement = Arrangement.spacedBy(7.dp, Alignment.CenterHorizontally), verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (option.symbol != null) Symbol(option.symbol, tint = ink, size = T.Icon.frameSm)
                    Text(
                        option.title, color = ink, textAlign = TextAlign.Center,
                        style = (if (small) TypeRole.Footnote else TypeRole.Body).style(if (on) T.FontWeight.semibold else T.FontWeight.regular),
                    )
                }
            }
        }
    }
}

@Composable
fun Tag(text: String, @DrawableRes symbol: Int? = null) = Row(
    Modifier.background(T.Color.Fill.secondary(), CircleShape).heightIn(min = T.Control.heightSm).padding(horizontal = 7.dp),
    horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically,
) {
    if (symbol != null) Symbol(symbol, size = T.Space.md)
    Text(text, color = T.Color.Text.primary(), style = TypeRole.Caption.style())
}

/** Typing goes to the keyboard's own window, so the activity doesn't hear of it. */
internal val LocalUserIsHere = staticCompositionLocalOf { {} }

/** A sheet and a dialog are windows of their own, too: a touch in one counts as input (D41). */
@Composable
internal fun Modifier.touching(): Modifier {
    val here by rememberUpdatedState(LocalUserIsHere.current)
    return pointerInput(Unit) { awaitPointerEventScope { while (true) { awaitPointerEvent(PointerEventPass.Initial); here() } } }
}

/** What a field does with typed text. Every field passes it through here, so typing counts as input (D41). */
@Composable
internal fun <T> typing(change: (T) -> Unit): (T) -> Unit {
    val here = LocalUserIsHere.current
    return {
        here()
        change(it)
    }
}

/**
 * The field for [text], which someone else keeps. A text it didn't type itself
 * (a draft, a name to change) gets the cursor at its end, not at its start.
 */
@Composable
fun rememberField(text: String, cursor: () -> Int? = { null }): MutableState<TextFieldValue> {
    val field = remember { mutableStateOf(TextFieldValue(text, TextRange(text.length))) }
    if (field.value.text != text) field.value = TextFieldValue(text, TextRange((cursor() ?: text.length).coerceIn(0, text.length)))
    return field
}

/** A well that is a field: never a box inside a box. */
@Composable
fun WellField(
    field: TextFieldValue, hint: String, modifier: Modifier = Modifier, lines: Int = 1, maxLines: Int = lines, @DrawableRes symbol: Int? = null,
    keyboard: KeyboardOptions = KeyboardOptions.Default, actions: KeyboardActions = KeyboardActions.Default, mono: Boolean = false,
    change: (TextFieldValue) -> Unit,
) = BasicTextField(
    field, typing(change), modifier.keepsSwipes().fillMaxWidth().semantics { contentDescription = hint }, singleLine = maxLines == 1, minLines = lines, maxLines = maxLines,
    textStyle = TypeRole.Row.style().copy(color = T.Color.Text.primary(), fontFamily = if (mono) FontFamily.Monospace else null),
    cursorBrush = SolidColor(T.Color.Line.focus()), keyboardOptions = keyboard, keyboardActions = actions,
    decorationBox = { inner ->
        Row(
            Modifier.background(T.Color.Surface.cardWell(), RoundedCornerShape(WELL_RADIUS)).heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = 14.dp, vertical = T.Space.md),
            horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
        ) {
            if (symbol != null) Symbol(symbol, tint = T.Color.Text.secondary(), size = 18.dp)
            Box(Modifier.weight(1f)) {
                if (field.text.isEmpty()) Text(hint, color = T.Color.Text.secondary(), style = TypeRole.Row.style())
                inner()
            }
        }
    },
)

/** One text to type, with the cursor at its end. [save] gets it trimmed; an unchanged one isn't saved. */
@Composable
fun TextDialog(
    title: String, value: String, limit: Int, hint: String = "", lines: Int = 1, action: String = "Save", needsText: Boolean = false,
    close: () -> Unit, save: (String) -> Unit,
) {
    var field by remember { mutableStateOf(TextFieldValue(value, TextRange(value.length))) }
    // It may change meanwhile, as when the agent names a chat: the old one unchanged doesn't undo that.
    val opened = remember { value }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val done = done@{
        if (needsText && field.text.isBlank()) return@done
        close()
        val text = field.text.trim()
        if (text != opened) save(text)
    }
    Ask(
        title, close,
        confirm = { AitvarasButton(action, kind = ButtonKind.Primary, enabled = !needsText || field.text.isNotBlank(), onClick = done) },
    ) {
        val oneLine = lines == 1
        WellField(
            field, hint.ifEmpty { title }, Modifier.focusRequester(focus), lines, if (oneLine) 1 else 12,
            keyboard = if (oneLine) KeyboardOptions(imeAction = ImeAction.Done) else KeyboardOptions.Default, actions = if (oneLine) KeyboardActions { done() } else KeyboardActions.Default,
        ) {
            field = if (it.text.length <= limit) it else TextFieldValue(it.text.take(limit), TextRange(limit))
        }
    }
}

/** A question with named buttons, for what can't be undone or needs one answer. */
@Composable
fun Ask(title: String?, close: () -> Unit, dismiss: String? = "Cancel", confirm: @Composable () -> Unit, content: @Composable () -> Unit) = AlertDialog(
    onDismissRequest = close, modifier = Modifier.touching(), containerColor = T.Color.Surface.card(), shape = RoundedCornerShape(T.Radius.dialogTouch), tonalElevation = 0.dp,
    title = title?.let { { Text(it, color = T.Color.Text.primary(), style = TypeRole.Title3.style(T.FontWeight.semibold)) } },
    text = {
        Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            ErrorBar(Modifier.fillMaxWidth())
            content()
        }
    },
    confirmButton = confirm, dismissButton = dismiss?.let { { AitvarasButton(it, kind = ButtonKind.Plain, onClick = close) } },
)

/** The words of a question. */
@Composable
fun AskText(text: String, modifier: Modifier = Modifier) = Text(text, modifier, color = T.Color.Text.secondary(), style = TypeRole.Body.style())
