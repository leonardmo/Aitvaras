package app.aitvaras.android.ui.chat

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.ActivityEntry
import uniffi.aitvaras_viewmodels.ActivityKind
import uniffi.aitvaras_viewmodels.ActivityStep
import uniffi.aitvaras_viewmodels.ActivityStepState
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase

/** "0:07", "12:30", "1:02:05". */
fun clock(ms: Long): String {
    val seconds = (ms / 1000).coerceAtLeast(0)
    val hours = seconds / 3600
    return if (hours > 0) "%d:%02d:%02d".format(hours, seconds / 60 % 60, seconds % 60) else "%d:%02d".format(seconds / 60, seconds % 60)
}

/** The time now, renewed each second while something counts. */
@Composable
fun secondsNow(counts: Boolean): Long {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(counts) {
        while (counts) {
            now = System.currentTimeMillis()
            delay(1_000)
        }
    }
    return now
}

/** How long a turn worked, without the time it waited for the user. */
fun TurnActivity.workedMs(now: Long): Long? =
    startedMs?.let { started -> ((stoppedMs?.toLong() ?: now) - started.toLong() - waitedMs.toLong()).coerceAtLeast(0) }

/** What the agent does in one turn (activity-panel.md): a pill that opens in place. */
@Composable
fun TurnPanel(activity: TurnActivity, modifier: Modifier = Modifier) {
    var open by rememberSaveable { mutableStateOf(false) }
    val runs = activity.phase == TurnPhase.WORKING
    val now = secondsNow(runs && activity.stoppedMs == null)
    val opens = activity.steps.isNotEmpty() || activity.entries.isNotEmpty()
    Column(modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.lg)).background(T.Color.Surface.card()).animateContentSize()) {
        Row(
            Modifier.fillMaxWidth()
                .then(if (opens) Modifier.clickable(onClickLabel = if (open) "Show less" else "Show the activity", role = Role.Button) { open = !open } else Modifier)
                .heightIn(min = T.Control.touch).padding(horizontal = T.Space.lg, vertical = T.Space.sm),
            horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
        ) {
            StateDot(
                when (activity.phase) {
                    TurnPhase.WORKING -> ChatState.RUNNING
                    TurnPhase.WAITING -> ChatState.NEEDS_YOU
                    TurnPhase.FINISHED -> ChatState.FINISHED
                    TurnPhase.STOPPED -> ChatState.STOPPED
                    TurnPhase.FAILED -> ChatState.FAILED
                },
            )
            Text(
                headline(activity), Modifier.weight(1f), color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Footnote.style(T.FontWeight.medium),
            )
            activity.workedMs(now)?.let { Text(clock(it), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style().copy(fontFeatureSettings = "tnum")) }
            if (opens) Symbol(if (open) R.drawable.sym_expand_less else R.drawable.sym_expand_more, tint = T.Color.Text.secondary(), size = T.Icon.frameMd)
        }
        if (open) {
            HorizontalDivider(color = T.Color.Line.separator())
            Column(Modifier.padding(T.Space.lg), verticalArrangement = Arrangement.spacedBy(T.Space.s)) {
                for (step in activity.steps) Step(step)
                for (entry in activity.entries) Entry(entry)
                val hidden = activity.calls.toInt() - activity.entries.count { it.kind != ActivityKind.NARRATION }
                val files = if (activity.files > 0u) ", ${count(activity.files.toInt(), "file")} changed" else ""
                val earlier = if (hidden > 0) " ($hidden earlier not shown)" else ""
                Text(count(activity.calls.toInt(), "tool call") + earlier + files, color = T.Color.Text.secondary(), style = TypeRole.Caption.style())
            }
        }
    }
}

fun count(number: Int, what: String) = if (number == 1) "1 $what" else "$number ${what}s"

private fun headline(activity: TurnActivity): String = when (activity.phase) {
    TurnPhase.WAITING -> "Waiting for you"
    TurnPhase.WORKING -> activity.narration ?: activity.thinking?.trim()?.lines()?.lastOrNull { it.isNotBlank() } ?: "Working"
    TurnPhase.FINISHED -> count(activity.calls.toInt(), "tool call")
    TurnPhase.STOPPED -> "Stopped"
    TurnPhase.FAILED -> "Failed"
}

@Composable
private fun Step(step: ActivityStep) {
    Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        when (step.state) {
            ActivityStepState.DONE -> Symbol(R.drawable.sym_check_circle, label = "Done", tint = T.Color.State.finished(), size = T.Icon.frameMd)
            ActivityStepState.ACTIVE -> Symbol(R.drawable.sym_schedule, label = "In progress", tint = T.Color.State.running(), size = T.Icon.frameMd)
            ActivityStepState.PENDING -> Symbol(R.drawable.sym_stop, label = "To do", tint = T.Color.Text.tertiary(), size = T.Icon.frameMd)
        }
        Text(
            step.text, color = if (step.state == ActivityStepState.PENDING) T.Color.Text.secondary() else T.Color.Text.primary(),
            style = TypeRole.Footnote.style(if (step.state == ActivityStepState.ACTIVE) T.FontWeight.semibold else T.FontWeight.regular),
        )
    }
}

@Composable
private fun Entry(entry: ActivityEntry) {
    if (entry.kind == ActivityKind.NARRATION) {
        Text(entry.text, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        return
    }
    Column {
        ToolLine(entry.name, entry.text, entry.state ?: ToolRowState.SUCCEEDED)
        if (entry.detail.isNotEmpty()) CodeBlock(entry.detail, color = T.Color.Text.secondary())
    }
}
