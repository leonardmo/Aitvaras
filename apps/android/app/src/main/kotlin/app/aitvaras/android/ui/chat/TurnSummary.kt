package app.aitvaras.android.ui.chat

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.session.BoxTint
import app.aitvaras.android.session.Fact
import app.aitvaras.android.session.TurnFacts
import app.aitvaras.android.session.TurnWords
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.DotState
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.softShadow
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.ActivityStepState
import uniffi.aitvaras_viewmodels.TurnActivity

/**
 * What a turn leaves behind (activity-panel.md, "The box"), below its answer: the agent's
 * own two or three sentences, and what Aitvaras knows from the calls.
 */
@Composable
internal fun TurnSummary(activity: TurnActivity, detailsOpen: Boolean, toggleDetails: () -> Unit, modifier: Modifier = Modifier, review: ReviewStart? = null) {
    val facts = remember(activity) { TurnFacts.of(activity) }
    val plain = activity.narration
    val tint = TurnFacts.tint(activity)
    val now = remember(activity) { System.currentTimeMillis() }
    val shape = RoundedCornerShape(T.Radius.lg)
    var told by remember(review?.blocked) { mutableStateOf(false) }
    Column(
        modifier.fillMaxWidth().softShadow(T.Shadow.card, T.Radius.lg).clip(shape).background(T.Color.Surface.card())
            .background(
                when (tint) {
                    BoxTint.GREEN -> T.Color.State.finishedTint()
                    BoxTint.AMBER -> T.Color.State.needsYouCard()
                    BoxTint.NEUTRAL -> T.Color.Surface.cardWell()
                },
            )
            .border(HAIRLINE, T.Color.Line.separator(), shape).semantics { contentDescription = if (tint == BoxTint.AMBER) "In short, something is open" else "In short" },
    ) {
        Row(
            Modifier.heightIn(min = T.Control.touch).padding(start = T.Space.md, end = T.Space.xs),
            horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
        ) {
            StateDot(if (tint == BoxTint.AMBER) DotState.NeedsYou else activity.phase.dot)
            // With large text the numbers go below the title.
            FlowRow(Modifier.weight(1f), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(TurnWords.title(activity, now), Modifier.padding(end = T.Space.sm), color = T.Color.Text.primary(), style = TypeRole.Footnote.style(T.FontWeight.semibold))
                Text(TurnFacts.meta(activity, now), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style().steady())
            }
            if (review != null) ReviewButton(review) { told = true }
            if (activity.hasDetails) DetailsButton(detailsOpen, toggleDetails)
        }
        review?.blocked?.takeIf { told }?.let {
            Text(
                it, Modifier.padding(start = T.Space.md, end = T.Space.md, bottom = T.Space.sm).semantics { liveRegion = LiveRegionMode.Polite },
                color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
            )
        }
        if (plain != null || facts.isNotEmpty()) Column(
            Modifier.padding(start = T.Space.md, end = T.Space.md, bottom = T.Space.md), verticalArrangement = Arrangement.spacedBy(T.Space.sm),
        ) {
            if (plain != null) MessageText({ plain }) { Text(saidText(activity.said, plain), color = T.Color.Text.primary(), style = TypeRole.Row.style()) }
            if (facts.isNotEmpty()) Column(verticalArrangement = Arrangement.spacedBy(T.Space.xs)) { for (fact in facts) FactLine(fact) }
        }
    }
}

/** A review with fresh eyes can start ([start]), or why not now. */
class ReviewStart(val blocked: String?, val start: () -> Unit)

/** Another agent looks at what the chat changed; the tap is the user's yes. While it can't start, a tap says why. */
@Composable
private fun ReviewButton(review: ReviewStart, tell: () -> Unit) {
    val blocked = review.blocked
    if (blocked == null) {
        var pressed by remember(review.start) { mutableStateOf(false) }
        AitvarasButton("Review", kind = ButtonKind.Plain, small = true, enabled = !pressed) {
            pressed = true
            review.start()
        }
        // It failed, or takes long: then it can be pressed again.
        LaunchedEffect(pressed) {
            if (pressed) {
                delay(8_000)
                pressed = false
            }
        }
    } else Box(
        Modifier.clearAndSetSemantics {
            contentDescription = "Review"
            stateDescription = blocked
            role = Role.Button
            onClick("Say why not") { tell(); true }
        },
    ) {
        AitvarasButton("Review", kind = ButtonKind.Plain, small = true, enabled = false) {}
        // On top, as a greyed button keeps the tap to itself.
        Box(Modifier.matchParentSize().clip(CircleShape).clickable(onClick = tell))
    }
}

/** Shows the turn's rows, and hides them again. */
@Composable
internal fun DetailsButton(open: Boolean, toggle: () -> Unit) = AitvarasButton(
    "Details", Modifier.semantics { stateDescription = if (open) "Shown" else "Hidden" }, if (open) ButtonKind.Secondary else ButtonKind.Plain, small = true, onClick = toggle,
)

@Composable
private fun FactLine(fact: Fact) = Row(Modifier.semantics(mergeDescendants = true) {}, horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
    val color = when (fact.kind) {
        Fact.Kind.PASSED -> T.Color.State.finished()
        Fact.Kind.FAILED -> T.Color.State.failed()
        Fact.Kind.ALERT -> T.Color.Risk.text()
        else -> T.Color.Text.secondary()
    }
    val symbol = symbolOf(fact.kind)
    if (symbol != null) Symbol(symbol, tint = color, size = T.Icon.frameSm)
    else StepMark(ActivityStepState.PENDING)
    val file = fact.kind == Fact.Kind.FILE
    Text(
        RequestContent.visible(fact.text), Modifier.weight(1f, fill = false),
        color = when (fact.kind) {
            Fact.Kind.ALERT -> color
            Fact.Kind.UNKNOWN, Fact.Kind.FILE, Fact.Kind.WARNED, Fact.Kind.MEMORY -> T.Color.Text.secondary()
            else -> T.Color.Text.primary()
        },
        // A path keeps its start and its name; the rest reads in full.
        maxLines = if (file) 1 else 3, overflow = if (file) TextOverflow.MiddleEllipsis else TextOverflow.Ellipsis, style = TypeRole.Footnote.style().steady(),
    )
    val (added, removed) = fact.added to fact.removed
    if (added != null && removed != null) {
        Text("+$added", Modifier.semantics { contentDescription = "$added lines added" }, color = T.Color.State.finished(), maxLines = 1, style = TypeRole.Footnote.style().steady())
        Text("−$removed", Modifier.semantics { contentDescription = "$removed lines removed" }, color = T.Color.State.failed(), maxLines = 1, style = TypeRole.Footnote.style().steady())
    }
}

@DrawableRes
private fun symbolOf(kind: Fact.Kind): Int? = when (kind) {
    Fact.Kind.FILES -> R.drawable.sym_edit
    Fact.Kind.FILE -> R.drawable.sym_description
    Fact.Kind.PASSED -> R.drawable.sym_check_circle
    Fact.Kind.FAILED -> R.drawable.sym_cancel
    Fact.Kind.UNKNOWN -> R.drawable.sym_help
    Fact.Kind.ALERT, Fact.Kind.WARNED -> R.drawable.sym_gpp_maybe
    // A ring, as a step still to do.
    Fact.Kind.OPEN -> null
    Fact.Kind.MEMORY -> R.drawable.sym_lightbulb
}
