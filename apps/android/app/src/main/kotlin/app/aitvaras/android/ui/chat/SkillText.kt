package app.aitvaras.android.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import app.aitvaras.android.R
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ProposalSkillLine
import uniffi.aitvaras_viewmodels.ProposalSkillView
import uniffi.aitvaras_viewmodels.SkillLineChange

/**
 * The whole text of a skill an agent asks to add or change, never cut and never rendered
 * (transcript-and-cards.md, the Skill row). [named]: among other changes, where the card's title doesn't name it.
 */
@Composable
internal fun SkillText(skill: ProposalSkillView, warning: String?, named: Boolean) = Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
    if (named) Text("Skill “${skill.name}”", color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold))
    Text(skill.file, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    SelectionContainer(Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.smTouch)).background(T.Color.Surface.cardWell()).padding(vertical = T.Space.sm)) {
        Column { for (line in skill.lines) SkillTextLine(line) }
    }
    Text("New chats in this project use it.", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    warning?.let { Box(Modifier.clip(RoundedCornerShape(T.Radius.smTouch))) { RiskLine(R.drawable.sym_gpp_maybe, it, "Careful: $it") } }
}

@Composable
private fun SkillTextLine(line: ProposalSkillLine) {
    // The sign carries the meaning, so color is never the only cue.
    val (sign, ground, spoken) = when (line.change) {
        SkillLineChange.ADDED -> Triple("+", T.Color.State.finishedTint(), "Added: ${line.text}")
        SkillLineChange.REMOVED -> Triple("−", T.Color.Risk.fill(), "Removed: ${line.text}")
        SkillLineChange.SAME -> Triple("", Color.Transparent, line.text)
    }
    Row(Modifier.fillMaxWidth().background(ground).padding(horizontal = T.Space.md).clearAndSetSemantics { contentDescription = spoken }) {
        Text(sign, Modifier.widthIn(min = T.Space.lg), color = T.Color.Text.primary(), style = monoText())
        Text(line.text, color = T.Color.Text.primary(), style = monoText())
    }
}
