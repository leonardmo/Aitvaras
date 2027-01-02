package app.aitvaras.android.ui.chat

import app.aitvaras.android.ui.DotState
import app.aitvaras.android.ui.ChatGlyph
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.Surfaces
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.angled
import app.aitvaras.android.ui.diagonal
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.keepsSwipes
import app.aitvaras.android.ui.needsYouCard
import app.aitvaras.android.ui.surface
import app.aitvaras.android.ui.typing
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.QuestionOptionView
import uniffi.aitvaras_viewmodels.QuestionView

/** "1 of 3" in the head of a card, where several wait in one chat. */
val LocalCardCount = compositionLocalOf<String?> { null }

/** Whose card it is, where a card shows outside its own chat (transcript-and-cards.md, "Subchats" and "From any chat"). */
class CardSource(
    @param:DrawableRes val glyph: Int, val title: String,
    /** Over another chat, where the panel says the name itself. */
    val overChat: Boolean = false,
    val open: () -> Unit,
)

/**
 * Whether a card's answer counts now: [takes] is asked right before it is sent. Set where a card can appear or change under the
 * finger; its buttons look disabled until it is [armed].
 */
class CardGate(val armed: Boolean = true, val takes: () -> Boolean = { true })

val LocalCardGate = compositionLocalOf { CardGate() }

val LocalCardSource = compositionLocalOf<CardSource?> { null }

/** "Needs you, from the subchat Check the migration: Run a command". */
internal fun cardLabel(title: String, waits: Boolean, source: CardSource?) =
    if (!waits) title else if (source == null) "Needs you: $title" else "Needs you, from the ${if (source.overChat) "chat" else "subchat"} ${source.title}: $title"

enum class CardTone { NeedsYou, Risk, Quiet }

/** [needsReady]: only once the card is filled in. A no never is. */
class CardButton(val title: String, val kind: ButtonKind, val needsReady: Boolean = true, val action: () -> Unit)

/**
 * A card that asks for something (transcript-and-cards.md, "Cards"): a tile
 * and a headline, the thing itself, then the answer. One answer per card;
 * the buttons come back when nothing came of it (the device was unreachable).
 */
@Composable
fun AskCard(
    @DrawableRes symbol: Int,
    title: String,
    subtitle: String?,
    tone: CardTone,
    buttons: List<CardButton>,
    inputs: CardInputs,
    modifier: Modifier = Modifier,
    ready: Boolean = true,
    /** Its head opens the chat it belongs to. */
    open: (() -> Unit)? = null,
    /** A command's words: what it does or why the agent runs it, each marked as whose it is (D19). */
    words: HeadWords? = null,
    /** The tile of something that went well. */
    finished: Boolean = false,
    body: (@Composable () -> Unit)? = null,
) {
    LaunchedEffect(inputs.sent) {
        if (inputs.sent) {
            delay(8_000)
            inputs.sent = false
        }
    }
    val waits = tone != CardTone.Quiet
    val source = LocalCardSource.current
    val shape = RoundedCornerShape(CARD)
    Column(
        modifier.fillMaxWidth().surface(Surfaces.card(), CARD).then(if (waits) Modifier.needsYouCard(tone == CardTone.Risk, CARD) else Modifier).clip(shape)
            .semantics { contentDescription = cardLabel(title, waits, source) },
    ) {
        Row(
            Modifier.fillMaxWidth().then(if (open == null) Modifier else Modifier.clickable(onClickLabel = "Open the chat", role = Role.Button, onClick = open))
                .padding(horizontal = T.Space.lg, vertical = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
        ) {
            CardTile(symbol, tone, finished)
            val count = LocalCardCount.current
            Column(Modifier.weight(1f)) {
                source?.takeUnless { it.overChat }?.let { SourceLink(it) }
                if (words?.titled == true) {
                    Text(
                        listOf(title, subtitle.orEmpty()).filter { it.isNotEmpty() }.joinToString(". "), Modifier.semantics { heading() },
                        color = if (tone == CardTone.Risk) T.Color.Risk.text() else T.Color.Text.secondary(), style = TypeRole.Footnote.style(T.FontWeight.medium),
                    )
                    Headline(words)
                    words.note?.let { Text(it, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) }
                    words.said?.let { Text(it, Modifier.padding(top = T.Space.s), color = T.Color.Text.secondary(), style = TypeRole.Body.style()) }
                } else Text(title, Modifier.semantics { heading() }, color = T.Color.Text.primary(), style = TypeRole.Title3.style(T.FontWeight.semibold))
                if (words?.titled != true && !subtitle.isNullOrEmpty()) Text(subtitle, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
            if (count != null) Text(count, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style().steady())
        }
        if (body != null) Box(Modifier.fillMaxWidth().padding(horizontal = T.Space.lg).padding(bottom = 14.dp)) { body() }
        if (buttons.isNotEmpty()) Answers(buttons, inputs, ready)
    }
}

private val CARD = T.Radius.lgTouch

/** The subchat's glyph and name; a press opens it. */
@Composable
private fun SourceLink(source: CardSource) = Row(
    Modifier.clip(RoundedCornerShape(T.Radius.smTouch)).clickable(onClickLabel = "Open the subchat", role = Role.Button, onClick = source.open).heightIn(min = T.Control.touch),
    horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically,
) {
    ChatGlyph(source.glyph, DotState.NeedsYou)
    Text(source.title, color = T.Color.Text.link(), style = TypeRole.Footnote.style(T.FontWeight.semibold))
}

@Composable
private fun CardTile(@DrawableRes symbol: Int, tone: CardTone, finished: Boolean) {
    val quiet = tone == CardTone.Quiet && !finished
    val shape = RoundedCornerShape(T.Radius.tileTouch)
    val gloss = T.Color.Surface.gloss()
    val ground = if (finished) Modifier.background(T.Gradient.finished().diagonal()) else when (tone) {
        CardTone.NeedsYou -> Modifier.background(T.Gradient.needsYou().diagonal())
        CardTone.Risk -> Modifier.background(T.Gradient.risk().diagonal())
        CardTone.Quiet -> Modifier.background(T.Color.Fill.secondary())
    }
    Box(
        Modifier.size(40.dp).clip(shape).then(ground).then(if (quiet) Modifier else Modifier.drawBehind { drawRect(gloss, size = size.copy(height = 1.dp.toPx())) }),
        contentAlignment = Alignment.Center,
    ) { Symbol(symbol, tint = if (quiet) T.Color.Text.primary() else T.Palette.Neutral.ink) }
}

/**
 * The answers share the width, the main one at the right; a plain one is a
 * quiet row below them. They stack when a label doesn't fit.
 */
@Composable
private fun Answers(buttons: List<CardButton>, inputs: CardInputs, ready: Boolean) {
    val (quiet, main) = buttons.partition { it.kind == ButtonKind.Plain }
    val large = LocalDensity.current.fontScale > 1.3f
    val gate = LocalCardGate.current

    @Composable
    fun Answer(button: CardButton, modifier: Modifier) =
        AitvarasButton(button.title, modifier.fillMaxWidth(), button.kind, (ready || !button.needsReady) && !inputs.sent && gate.armed, height = if (large) 60.dp else T.Control.touch) {
            // Set before the action, so a second tap in the same frame does nothing.
            if (!inputs.sent && gate.takes()) {
                inputs.sent = true
                button.action()
            }
        }
    val gap = T.Space.sm
    Column(Modifier.padding(start = 14.dp, end = 14.dp, top = 2.dp, bottom = if (quiet.isEmpty()) 14.dp else 6.dp), verticalArrangement = Arrangement.spacedBy(gap)) {
        Layout({ for (button in main) Answer(button, Modifier) }) { measurables, constraints ->
            if (measurables.isEmpty()) return@Layout layout(constraints.maxWidth, 0) {}
            val space = gap.roundToPx()
            val each = (constraints.maxWidth - space * (measurables.size - 1)) / measurables.size
            val stacks = measurables.any { it.maxIntrinsicWidth(Constraints.Infinity) > each }
            val width = if (stacks) constraints.maxWidth else each
            val high = measurables.maxOf { it.minIntrinsicHeight(width) }
            // Stacked, the main one is at the top.
            val placed = measurables.map { it.measure(Constraints(width, width, if (stacks) 0 else high)) }.let { if (stacks) it.reversed() else it }
            layout(constraints.maxWidth, if (stacks) placed.sumOf { it.height } + space * (placed.size - 1) else high) {
                var at = 0
                for (one in placed) {
                    if (stacks) one.placeRelative(0, at) else one.placeRelative(at, 0)
                    at += space + if (stacks) one.height else one.width
                }
            }
        }
        for (button in quiet) Answer(button, Modifier)
    }
}

/** The exact request: the command in a terminal, the rest in a well, what makes it risky at the edges. */
@Composable
fun RequestBody(
    request: RequestContent, showsAll: Boolean = false,
    /** Set after a failed explanation. */
    explainAgain: (() -> Unit)? = null, toggleAll: () -> Unit = {},
) {
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.smTouch))) {
        request.stopped?.let { RiskLine(R.drawable.sym_back_hand, "The reviewer stopped this: $it", "The reviewer stopped this: $it") }
        request.unreviewed?.let { NoteLine(R.drawable.sym_visibility, it) }
        val terminal = request.command != null
        val well = if (terminal) Modifier.background(terminalGround()) else Modifier.background(T.Color.Surface.cardWell())
        if (terminal || request.detail != null) {
            // It wraps instead of scrolling: nothing the user decides about may sit off-screen.
            SelectionContainer {
                Column(Modifier.fillMaxWidth().then(well).padding(horizontal = 14.dp, vertical = T.Space.md), verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
                    request.shown(showsAll).first?.let { line ->
                        Text(command(line), style = monoText(CODE))
                    }
                    request.detail?.let { Text(it, color = if (terminal) T.Color.Text.terminal() else T.Color.Text.primary(), style = monoText(CODE)) }
                }
            }
        }
        // Each one whole: what stands here is what is sent.
        request.texts.forEachIndexed { index, (label, text) ->
            SelectionContainer(Modifier.padding(top = if (index == 0) 0.dp else T.Space.sm)) {
                Column(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.smTouch)).background(T.Color.Surface.cardWell()).padding(horizontal = T.Space.md, vertical = T.Space.sm),
                    verticalArrangement = Arrangement.spacedBy(T.Space.xxs),
                ) {
                    if (label.isNotEmpty()) Text(label, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                    Text(text, color = T.Color.Text.primary(), style = TypeRole.Body.style())
                }
            }
        }
        request.more?.let { LineButton(if (showsAll) "Show less" else it, Modifier.fillMaxWidth().background(T.Color.Surface.cardWell()), toggleAll) }
        if (explainAgain != null) Row(
            Modifier.fillMaxWidth().background(T.Color.Surface.cardWell()).padding(start = T.Space.md), Arrangement.spacedBy(T.Space.sm), Alignment.CenterVertically,
        ) {
            Text(HeadWords.FAILED, Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            LineButton("Explain", onClick = explainAgain)
        }
        if (request.warnings.isNotEmpty()) {
            val text = request.warnings.joinToString(", ")
            RiskLine(R.drawable.sym_gpp_maybe, text, "Careful: $text")
        }
        request.alwaysCommand?.let {
            NoteLine(
                R.drawable.sym_checklist,
                buildAnnotatedString {
                    append("Always allow stores exactly this, for this project's folder:\n")
                    withStyle(SpanStyle(color = T.Color.Text.primary(), fontFamily = FontFamily.Monospace)) { append(it) }
                    append("\n${RequestContent.LIST_NOTE}")
                },
            )
        }
    }
}

/** What a terminal stands on: its dark gray, with a hint of indigo at its corner. */
@Composable
fun terminalGround(): Brush {
    val black = T.Color.Surface.terminal()
    return listOf(0f to lerp(black, T.Palette.Dusk.deepIndigo, 0.22f), 0.7f to black, 1f to black).angled(160f)
}

@Composable
fun command(line: String) = buildAnnotatedString {
    withStyle(SpanStyle(color = T.Palette.Dusk.light)) { append("$ ") }
    withStyle(SpanStyle(color = T.Color.Text.terminalCommand(), fontWeight = T.FontWeight.semibold)) { append(line) }
}

@Composable
private fun NoteLine(@DrawableRes symbol: Int, text: String) = NoteLine(symbol, AnnotatedString(text))

@Composable
private fun NoteLine(@DrawableRes symbol: Int, text: AnnotatedString) {
    Row(
        Modifier.fillMaxWidth().background(T.Color.Surface.cardWell()).padding(horizontal = T.Space.md, vertical = T.Space.sm)
            .semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        Symbol(symbol, Modifier.padding(top = 1.dp), tint = T.Color.Text.secondary(), size = T.Icon.frameSm)
        Text(text, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    }
}

/** What a call may do or did, under its line: the sign in the column of the call's own, and the words. No ground of its own. */
@Composable
fun RiskMark(@DrawableRes symbol: Int, text: String, spoken: String = text) {
    Row(
        Modifier.padding(bottom = T.Space.xs).semantics(mergeDescendants = true) { contentDescription = spoken },
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        Box(Modifier.width(T.Icon.frameMd), contentAlignment = Alignment.Center) { Symbol(symbol, tint = T.Color.Risk.text(), size = T.Icon.frameSm) }
        Text(text, color = T.Color.Risk.text(), style = TypeRole.Footnote.style(T.FontWeight.medium))
    }
}

/** What is risky about a request, on the edge of its body: whoever shows it alone rounds it. */
@Composable
fun RiskLine(@DrawableRes symbol: Int, text: String, spoken: String) {
    Row(
        Modifier.fillMaxWidth().background(T.Color.Risk.fill()).padding(horizontal = T.Space.md, vertical = T.Space.sm)
            .semantics(mergeDescendants = true) { contentDescription = spoken },
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        Symbol(symbol, Modifier.padding(top = 1.dp), tint = T.Color.Risk.text(), size = T.Icon.frameSm)
        Text(text, color = T.Color.Risk.text(), style = TypeRole.Footnote.style(T.FontWeight.medium))
    }
}

/** One question: a well per option, and one to type in. */
@Composable
fun QuestionBody(question: QuestionView, showsPrompt: Boolean, inputs: CardInputs) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (showsPrompt) Text(question.prompt, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold))
        for (option in question.options) Option(option, question, inputs)
        if (question.freeText) {
            val typed = inputs.typed(question)
            Row(Modifier.well(typed.isNotEmpty()), horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically) {
                Symbol(R.drawable.sym_edit, tint = T.Color.Text.secondary(), size = T.Icon.frameSm)
                BasicTextField(
                    // As high as the well, so a tap anywhere in it starts typing.
                    typed, typing { inputs.type(it, question) }, Modifier.weight(1f).keepsSwipes().heightIn(min = T.Control.touch).semantics { contentDescription = "Your own answer" },
                    textStyle = TypeRole.Body.style().copy(color = T.Color.Text.primary()), cursorBrush = SolidColor(T.Color.Line.focus()),
                    decorationBox = { field ->
                        Box(contentAlignment = Alignment.CenterStart) {
                            if (typed.isEmpty()) Text("Something else…", color = T.Color.Text.secondary(), style = TypeRole.Body.style())
                            field()
                        }
                    },
                )
            }
        }
    }
}

@Composable
private fun Option(option: QuestionOptionView, question: QuestionView, inputs: CardInputs) {
    val on = inputs.isPicked(option.label, question)
    Row(
        Modifier.selectable(on, role = if (question.multiple) Role.Checkbox else Role.RadioButton) { inputs.pick(option.label, question) }.well(on),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
    ) {
        ChoiceMark(on, question.multiple)
        Column {
            Text(option.label, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.medium))
            if (option.description.isNotEmpty()) Text(option.description, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
    }
}

/** Before a choice: a box with a check where several go, else a dot. */
@Composable
internal fun ChoiceMark(on: Boolean, box: Boolean) {
    val line = if (on) T.Color.Line.focus() else T.Color.Text.secondary()
    val shape = if (box) RoundedCornerShape(T.Space.xs) else CircleShape
    Box(Modifier.size(T.Icon.frameSm).border(if (on && !box) 5.dp else 1.5.dp, line, shape), contentAlignment = Alignment.Center) {
        if (on && box) Symbol(R.drawable.sym_check, tint = line, size = 13.dp)
    }
}

@Composable
private fun Modifier.well(on: Boolean): Modifier {
    val shape = RoundedCornerShape(T.Radius.smTouch)
    return fillMaxWidth().clip(shape).background(if (on) T.Color.Surface.selection() else T.Color.Surface.cardWell())
        .then(if (on) Modifier.border(1.5.dp, T.Color.Line.focus(), shape) else Modifier)
        .heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = 14.dp, vertical = T.Space.xs)
}
