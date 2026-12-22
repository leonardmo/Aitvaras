package app.aitvaras.android.ui.chat

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.diagonal
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.QuestionOptionView
import uniffi.aitvaras_viewmodels.QuestionView

enum class CardTone { NeedsYou, Risk, Quiet }

/** [needsReady]: only once the card is filled in. A no never is. */
class CardButton(val title: String, val kind: ButtonKind, val needsReady: Boolean = true, val action: () -> Unit)

/**
 * A card that asks for something (transcript-and-cards.md, "Cards"): a tile
 * and a headline, the thing itself, then the answer. One answer per card;
 * the buttons come back when nothing came of it (the device was unreachable).
 */
@OptIn(ExperimentalLayoutApi::class)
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
    body: (@Composable () -> Unit)? = null,
) {
    LaunchedEffect(inputs.sent) {
        if (inputs.sent) {
            delay(8_000)
            inputs.sent = false
        }
    }
    val shape = RoundedCornerShape(T.Radius.lg)
    val waits = tone != CardTone.Quiet
    val wash = when (tone) {
        CardTone.NeedsYou -> T.Color.State.needsYouCard()
        CardTone.Risk -> T.Color.State.riskCard()
        CardTone.Quiet -> Color.Transparent
    }
    Column(
        modifier.fillMaxWidth().clip(shape).background(T.Color.Surface.card()).background(wash).border(0.5.dp, T.Color.Line.separator(), shape)
            .semantics { contentDescription = if (waits) "Needs you: $title" else title },
    ) {
        Row(
            Modifier.padding(horizontal = T.Space.lg, vertical = T.Space.md),
            horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
        ) {
            val tile = when (tone) {
                CardTone.NeedsYou -> T.Gradient.needsYou().diagonal()
                CardTone.Risk -> T.Gradient.risk().diagonal()
                CardTone.Quiet -> SolidColor(T.Color.Fill.secondary())
            }
            Box(Modifier.size(T.Space.s4xl).clip(RoundedCornerShape(T.Radius.sm)).background(tile), contentAlignment = Alignment.Center) {
                Symbol(symbol, tint = if (waits) T.Palette.Neutral.ink else T.Color.Text.primary())
            }
            Column(Modifier.weight(1f)) {
                Text(title, Modifier.semantics { heading() }, color = T.Color.Text.primary(), style = TypeRole.Title3.style(T.FontWeight.semibold))
                if (!subtitle.isNullOrEmpty()) Text(subtitle, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            }
        }
        if (body != null) Box(Modifier.fillMaxWidth().padding(horizontal = T.Space.lg).padding(bottom = T.Space.md)) { body() }
        if (buttons.isNotEmpty()) {
            HorizontalDivider(color = T.Color.Line.separator())
            FlowRow(
                Modifier.fillMaxWidth().padding(horizontal = T.Space.lg, vertical = T.Space.sm),
                horizontalArrangement = Arrangement.spacedBy(T.Space.sm, Alignment.End), verticalArrangement = Arrangement.spacedBy(T.Space.sm),
            ) {
                for (button in buttons) {
                    AitvarasButton(button.title, kind = button.kind, enabled = (ready || !button.needsReady) && !inputs.sent) {
                        // Set before the action, so a second tap in the same frame does nothing.
                        if (!inputs.sent) {
                            inputs.sent = true
                            button.action()
                        }
                    }
                }
            }
        }
    }
}

/** The exact request: the command in a terminal, the rest in a well, what makes it risky at the edges. */
@Composable
fun RequestBody(request: RequestContent) {
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.sm))) {
        request.stopped?.let { RiskLine(R.drawable.sym_visibility, "The reviewer stopped this: $it", "The reviewer stopped this: $it") }
        val terminal = request.command != null
        val well = if (terminal) T.Color.Surface.terminal() else T.Color.Surface.cardWell()
        if (terminal || request.detail != null) {
            // It wraps instead of scrolling: nothing the user decides about may sit off-screen.
            SelectionContainer {
                Column(Modifier.fillMaxWidth().background(well).padding(T.Space.md), verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
                    request.command?.let { command ->
                        Text(
                            buildAnnotatedString {
                                withStyle(SpanStyle(color = T.Palette.Dusk.light)) { append("$ ") }
                                withStyle(SpanStyle(color = Color.White, fontWeight = T.FontWeight.semibold)) { append(command) }
                            },
                            style = monoText(),
                        )
                    }
                    request.detail?.let { Text(it, color = if (terminal) T.Color.Text.terminal() else T.Color.Text.primary(), style = monoText()) }
                }
            }
        }
        if (request.warnings.isNotEmpty()) {
            val text = request.warnings.joinToString(", ")
            RiskLine(R.drawable.sym_gpp_maybe, text, "Careful: $text")
        }
    }
}

@Composable
fun RiskLine(@DrawableRes symbol: Int, text: String, spoken: String) {
    Row(
        Modifier.fillMaxWidth().background(T.Color.Risk.fill()).padding(horizontal = T.Space.md, vertical = T.Space.sm)
            .semantics(mergeDescendants = true) { contentDescription = spoken },
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        Symbol(symbol, tint = T.Color.Risk.text(), size = T.Icon.frameMd)
        Text(text, color = T.Color.Risk.text(), style = TypeRole.Footnote.style(T.FontWeight.medium))
    }
}

/** One question: a well per option, and one to type in. */
@Composable
fun QuestionBody(question: QuestionView, showsPrompt: Boolean, inputs: CardInputs) {
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.s)) {
        if (showsPrompt) Text(question.prompt, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold))
        for (option in question.options) Option(option, question, inputs)
        if (question.freeText) {
            val typed = inputs.typed(question)
            Row(Modifier.well(typed.isNotEmpty()), horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically) {
                Symbol(R.drawable.sym_edit, tint = T.Color.Text.secondary(), size = T.Icon.frameMd)
                BasicTextField(
                    // As high as the well, so a tap anywhere in it starts typing.
                    typed, { inputs.type(it, question) }, Modifier.weight(1f).heightIn(min = T.Control.touch).semantics { contentDescription = "Your own answer" },
                    textStyle = TypeRole.Body.style().copy(color = T.Color.Text.primary()), cursorBrush = SolidColor(T.Color.Text.link()),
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
        val line = if (on) T.Color.Line.focus() else T.Color.Text.secondary()
        val shape = if (question.multiple) RoundedCornerShape(T.Space.xs) else CircleShape
        Box(Modifier.size(T.Icon.frameMd).border(if (on && !question.multiple) 6.dp else 1.5.dp, line, shape), contentAlignment = Alignment.Center) {
            if (on && question.multiple) Symbol(R.drawable.sym_check, tint = line, size = T.Icon.frameSm)
        }
        Column {
            Text(option.label, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.medium))
            if (option.description.isNotEmpty()) Text(option.description, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
    }
}

@Composable
private fun Modifier.well(on: Boolean): Modifier {
    val shape = RoundedCornerShape(T.Radius.sm)
    return fillMaxWidth().clip(shape).background(if (on) T.Color.Surface.selection() else T.Color.Surface.cardWell())
        .then(if (on) Modifier.border(1.5.dp, T.Color.Line.focus(), shape) else Modifier)
        .heightIn(min = T.Control.touch).padding(horizontal = T.Space.md, vertical = T.Space.s)
}
