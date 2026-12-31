package app.aitvaras.android.ui.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.border
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.ServerAnswer
import app.aitvaras.android.session.ServerAnswers
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ServerAskView

/** The answers of a card about the user's servers (transcript-and-cards.md, "Approval"); null for one command there, which has the usual ones. */
fun serverButtons(
    server: ServerAskView?, answers: ServerAnswers, deny: () -> Unit, approve: () -> Unit, allow: (List<String>, List<String>, Boolean) -> Unit,
): List<CardButton>? {
    if (server == null) return null
    server.confirm?.let { confirm ->
        // A changed identity leads to no.
        val no = CardButton(confirm.no, if (confirm.warns) ButtonKind.Primary else ButtonKind.Secondary, needsReady = false, deny)
        val yes = CardButton(confirm.yes, if (confirm.warns) ButtonKind.Secondary else ButtonKind.Primary, action = approve)
        return if (confirm.warns) listOf(yes, no) else listOf(no, yes)
    }
    val no = CardButton("Don't allow", ButtonKind.Secondary, needsReady = false, deny)
    val only = server.asks.singleOrNull()
        ?: return if (server.asks.isEmpty()) null else listOf(
            no,
            CardButton("Allow", ButtonKind.Primary) {
                allow(answers.named(server.asks, ServerAnswer.Look), answers.named(server.asks, ServerAnswer.Change), answers.always)
            },
        )
    // The main one is what the agent asked for, never more.
    fun kind(asked: Boolean) = if (asked) ButtonKind.Primary else ButtonKind.Secondary
    val look = CardButton(ServerAnswer.Look.title, kind(!only.change), needsReady = false) { allow(listOf(only.server), emptyList(), answers.always) }
    val change = CardButton(ServerAnswer.Change.title, kind(only.change), needsReady = false) { allow(emptyList(), listOf(only.server), answers.always) }
    return if (only.change) listOf(no, look, change) else listOf(no, change, look)
}

/** Under the card's words: each of several servers with its answer, and "Always in this project". */
@Composable
internal fun ServerChoices(server: ServerAskView, answers: ServerAnswers) {
    var choosing by remember { mutableStateOf<String?>(null) }
    if (server.asks.size > 1) for (ask in server.asks) {
        WellRow(RequestContent.visible(ask.server), "${answers[ask].title} · ${RequestContent.visible(ask.place)}") { choosing = ask.server }
    }
    if (server.canAlways) Row(
        Modifier.fillMaxWidth().toggleable(answers.always, role = Role.Checkbox) { answers.always = it }.heightIn(min = T.Control.touch),
        horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
    ) {
        val line = if (answers.always) T.Color.Line.focus() else T.Color.Text.secondary()
        Box(Modifier.size(T.Icon.frameSm).border(1.5.dp, line, RoundedCornerShape(T.Space.xs)), contentAlignment = Alignment.Center) {
            if (answers.always) Symbol(R.drawable.sym_check, tint = line, size = 13.dp)
        }
        Text(ALWAYS, color = T.Color.Text.primary(), style = TypeRole.Body.style())
    }
    val ask = server.asks.firstOrNull { it.server == choosing } ?: return
    Sheet(RequestContent.visible(ask.server), { choosing = null }) {
        OptionList(ServerAnswer.entries.map { Option(it, it.title) }, answers[ask]) {
            answers[ask] = it
            choosing = null
        }
    }
}

private const val ALWAYS = "Always in this project"
