package app.aitvaras.android.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import app.aitvaras.android.R
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatMode

val ChatMode.title: String
    get() = when (this) {
        ChatMode.ASK -> "Ask"
        ChatMode.AUTO -> "Auto"
        ChatMode.FULL_ACCESS -> "Full access"
    }

val ChatMode.symbol: Int
    get() = when (this) {
        ChatMode.ASK -> R.drawable.sym_shield
        ChatMode.AUTO -> R.drawable.sym_verified
        ChatMode.FULL_ACCESS -> R.drawable.sym_gpp_maybe
    }

/** The composer's one settings control: it shows the mode and opens the sheet. */
@Composable
fun SettingsPill(session: Session, chat: OpenChat) {
    val summary = chat.summary ?: return
    var open by remember { mutableStateOf(false) }
    val risky = summary.mode == ChatMode.FULL_ACCESS
    Row(
        Modifier.clip(RoundedCornerShape(T.Radius.full)).background(if (risky) T.Color.Risk.fill() else T.Color.Fill.secondary())
            .clickable(onClickLabel = "Change the chat's settings", role = Role.Button) { open = true }
            .heightIn(min = T.Control.touch).padding(horizontal = T.Space.md),
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
    ) {
        val ink = if (risky) T.Color.Risk.text() else T.Color.Text.primary()
        Symbol(summary.mode.symbol, tint = ink, size = T.Icon.frameMd)
        Text(summary.mode.title, color = ink, style = TypeRole.Footnote.style(T.FontWeight.medium))
    }
    if (open) ModeSheet(session, chat, summary.mode) { open = false }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ModeSheet(session: Session, chat: OpenChat, chosen: ChatMode, close: () -> Unit) {
    ModalBottomSheet(close, containerColor = T.Color.Surface.card()) {
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(horizontal = T.Space.lg).padding(bottom = T.Space.lg)) {
            Text(
                "Permissions", Modifier.padding(bottom = T.Space.sm).semantics { heading() }, color = T.Color.Text.primary(),
                style = TypeRole.Title3.style(T.FontWeight.semibold),
            )
            for (mode in ChatMode.entries) {
                val ink = if (mode == ChatMode.FULL_ACCESS) T.Color.Risk.text() else T.Color.Text.primary()
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.sm))
                        .background(if (mode == chosen) T.Color.Surface.selection() else T.Color.Surface.card())
                        .clickable(role = Role.RadioButton) {
                            close()
                            if (mode != chosen) session.act { chat.device.core.setChatMode(chat.id, mode) }
                        }.heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = T.Space.md, vertical = T.Space.sm),
                    horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
                ) {
                    Symbol(mode.symbol, tint = ink)
                    Text(mode.title, Modifier.weight(1f), color = ink, style = TypeRole.Body.style(T.FontWeight.medium))
                    if (mode == chosen) Symbol(R.drawable.sym_check, label = "Chosen")
                }
            }
        }
    }
}
