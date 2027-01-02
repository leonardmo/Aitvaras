package app.aitvaras.android.ui.chat

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import app.aitvaras.android.R
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.ReviewWords
import app.aitvaras.android.session.shownSuggestions
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Motion
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ReviewView

/** What stands at the end of a chat, below its last answer (transcript-and-cards.md, "Below the last answer", "The review card"). */
class BelowAnswer(
    val suggestions: List<String>, val review: ReviewView?,
    val text: () -> String = { "" }, val attachments: () -> Int = { 0 }, val sending: () -> Boolean = { false },
    val take: (String) -> Unit = {}, val act: (ReviewWords.Action) -> Unit = {},
) {
    val isEmpty get() = suggestions.isEmpty() && review == null
}

@Composable
internal fun BelowAnswerView(below: BelowAnswer) = Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
    if (below.suggestions.isNotEmpty()) {
        // A message went out while these stood here: the box is empty before the chat shows it.
        var spent by remember(below.suggestions) { mutableStateOf(false) }
        val sending = below.sending()
        LaunchedEffect(sending) { if (sending) spent = true }
        Suggestions(below.suggestions, !spent && shownSuggestions(below.suggestions, below.text(), below.attachments(), sending).isNotEmpty(), below.take)
    }
    below.review?.let { ReviewCard(it, below.act) }
}

/** Hidden they keep their room, so nothing moves when typing starts. */
@Composable
private fun Suggestions(suggestions: List<String>, shows: Boolean, take: (String) -> Unit) {
    val alpha by animateFloatAsState(if (shows) 1f else 0f, Motion.quickFade(), label = "suggestions")
    val shape = RoundedCornerShape(T.Radius.lgTouch)
    FlowRow(
        Modifier.fillMaxWidth().graphicsLayer { this.alpha = alpha }.then(if (shows) Modifier else Modifier.clearAndSetSemantics {}),
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        for (text in suggestions) Row(
            Modifier.clip(shape).background(T.Color.Surface.card()).border(HAIRLINE, T.Color.Line.separator(), shape)
                .clickable(enabled = shows, role = Role.Button) { take(text) }
                .clearAndSetSemantics {
                    contentDescription = "Suggested message: $text"
                    role = Role.Button
                    onClick("Puts it into the message box") { take(text); true }
                }
                .heightIn(min = T.Control.touch).padding(horizontal = T.Space.md, vertical = T.Space.xs),
            horizontalArrangement = Arrangement.spacedBy(T.Space.s), verticalAlignment = Alignment.CenterVertically,
        ) {
            Symbol(R.drawable.sym_vertical_align_bottom, tint = T.Color.Text.secondary(), size = T.Icon.frameSm)
            Text(text, Modifier.weight(1f, fill = false), color = T.Color.Text.primary(), style = TypeRole.Footnote.style())
        }
    }
}

/** The review of what the chat changed. Never amber: nothing waits for the user. */
@Composable
internal fun ReviewCard(review: ReviewView, act: (ReviewWords.Action) -> Unit) {
    val words = ReviewWords(review)
    AskCard(
        if (words.finished) R.drawable.sym_check else R.drawable.sym_checklist, review.headline, review.by, CardTone.Quiet,
        words.actions.map { action ->
            val kind = when (action) {
                ReviewWords.Action.Fix, ReviewWords.Action.Again -> ButtonKind.Primary
                else -> ButtonKind.Secondary
            }
            CardButton(action.title, kind, needsReady = action == ReviewWords.Action.Fix) { act(action) }
        },
        remember(review) { CardInputs() }, ready = words.isOn(ReviewWords.Action.Fix), finished = words.finished,
        body = if (review.groups.isEmpty() && review.answer.isEmpty() && review.reason == null) null else ({ Findings(review) }),
    )
}

@Composable
private fun Findings(review: ReviewView) = SelectionContainer {
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
        if (review.groups.isNotEmpty() || review.answer.isNotEmpty()) Text(ReviewWords.UNCHECKED, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        for (group in review.groups) Column(verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
            Text(group.title, Modifier.semantics { heading() }, color = T.Color.Text.primary(), style = TypeRole.Row.style(T.FontWeight.semibold))
            for (finding in group.findings) Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
                Text("•", Modifier.clearAndSetSemantics {}, color = T.Color.Text.secondary(), style = TypeRole.Row.style())
                Text(saidText(finding, ""), color = T.Color.Text.primary(), style = TypeRole.Row.style())
            }
        }
        if (review.answer.isNotEmpty()) Text(saidText(review.answer, ""), color = T.Color.Text.primary(), style = TypeRole.Row.style())
        review.reason?.let { Text(RequestContent.visible(it), color = T.Color.Text.secondary(), style = TypeRole.Row.style()) }
    }
}
