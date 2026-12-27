package app.aitvaras.android.ui.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.session.PlacedSubchat
import app.aitvaras.android.session.SubchatStrip
import app.aitvaras.android.session.clock
import app.aitvaras.android.ui.ChatGlyph
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chats.FoldButton
import app.aitvaras.android.ui.dot
import app.aitvaras.android.ui.drawable
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T

/** The open chat's subchats above the field (composer.md, "Subchats above the composer"; android.md, "Chat"). */
@Composable
internal fun Subchats(
    subchats: List<PlacedSubchat>, open: Boolean, toggle: () -> Unit, show: (PlacedSubchat) -> Unit, dismiss: (PlacedSubchat) -> Unit, stopAll: () -> Unit,
) {
    var all by remember { mutableStateOf(false) }
    val strip = SubchatStrip(subchats, all)
    Column(Modifier.fillMaxWidth().padding(start = T.Space.lg, end = T.Space.xs, top = T.Space.xs)) {
        Row(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.smTouch)).clickable(onClickLabel = if (open) "Fold the subchats" else "Show the subchats", onClick = toggle),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(strip.title, Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(T.FontWeight.medium))
            if (open && strip.canStop) LineButton("Stop all", onClick = stopAll)
            FoldButton(!open, null, "Subchats", T.Color.Text.secondary(), toggle)
        }
        // However many there are, the field stays in reach.
        val most = with(LocalDensity.current) { (LocalWindowInfo.current.containerSize.height * 0.3f).toDp() }
        if (open) Column(Modifier.heightIn(max = most).verticalScroll(rememberScrollState())) {
            for (subchat in strip.shown) key(subchat.id) { SubchatLine(subchat, { show(subchat) }) { dismiss(subchat) } }
            strip.more?.let { LineButton(it) { all = true } }
        }
    }
}

@Composable
private fun SubchatLine(subchat: PlacedSubchat, show: () -> Unit, dismiss: () -> Unit) {
    val chat = subchat.row.chat
    val since = subchat.since
    // Large text needs the room; nothing is cut then.
    val lines = if (LocalDensity.current.fontScale > 1.3f) 3 else 1
    Row(verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f).clip(RoundedCornerShape(T.Radius.lg)).clickable(onClickLabel = "Open the subchat", role = Role.Button, onClick = show).heightIn(min = T.Layout.rowHeightTouch)
                .padding(end = T.Space.sm).alpha(if (subchat.away == null) 1f else 0.5f),
            horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
        ) {
            ChatGlyph(AitvarasGlyph.of(chat.glyph).drawable, chat.dot)
            Column(Modifier.weight(1f)) {
                Text(chat.title, color = T.Color.Text.primary(), maxLines = lines, overflow = TextOverflow.Ellipsis, style = TypeRole.Row.style(T.FontWeight.medium))
                if (subchat.step.isNotEmpty()) Text(subchat.step, color = T.Color.Text.secondary(), maxLines = lines, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
            }
            if (since != null) Text(clock(secondsNow(true) - since), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style().steady())
        }
        if (subchat.canDismiss) IconAction(R.drawable.sym_close, "Take ${chat.title} off this list", tint = T.Color.Text.secondary(), size = T.Icon.frameSm, onClick = dismiss)
    }
}
