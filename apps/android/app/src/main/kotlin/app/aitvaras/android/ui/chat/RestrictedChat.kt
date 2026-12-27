package app.aitvaras.android.ui.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import app.aitvaras.android.R
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Chip
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary

/**
 * What the app says about a restricted chat (local-models.md, "Restricted
 * chats"): it contains something from a sensitive memory, so only local models
 * may read it until the user allows more. The same words as on the Mac.
 */
object RestrictedChat {
    const val LABEL = "Local models only"
    const val REASON = "This chat contains something from a sensitive memory, so only local models may read it."
    const val WARNING = "It contains something from a sensitive memory. Cloud models may then get its text. " +
        "If web access was off only because of this, it comes back. The next sensitive memory restricts the chat again."

    /** The core lifts the mark only between turns, and not while the chat moves. */
    fun canLift(chat: ChatSummary) = chat.restricted && chat.state !in setOf(ChatState.RUNNING, ChatState.NEEDS_YOU, ChatState.MOVING)
}

/** The header's sign. A tap asks whether cloud models may read the chat; without [lift] it is a copy, and its own device decides. */
@Composable
internal fun RestrictedChip(chat: ChatSummary, modifier: Modifier = Modifier, lift: (() -> Unit)?) {
    var asking by remember(chat.id) { mutableStateOf(false) }
    Chip(RestrictedChat.LABEL, modifier, R.drawable.sym_lock, height = HEADER_CHIP, onClick = lift?.let { { asking = true } })
    if (asking && lift != null) RestrictedQuestion(chat, { asking = false }, lift)
}

@Composable
internal fun RestrictedQuestion(chat: ChatSummary, close: () -> Unit, lift: () -> Unit) {
    // Another device allowed it meanwhile.
    LaunchedEffect(chat.restricted) { if (!chat.restricted) close() }
    if (!chat.restricted) return
    val can = RestrictedChat.canLift(chat)
    Ask(
        if (can) "Let cloud models read this chat?" else RestrictedChat.LABEL, close, dismiss = if (can) "Cancel" else null,
        confirm = {
            if (can) AitvarasButton("Allow Cloud Models", kind = ButtonKind.DestructiveConfirm) {
                close()
                lift()
            } else AitvarasButton("Close", onClick = close)
        },
    ) { AskText(if (can) RestrictedChat.WARNING else "${RestrictedChat.REASON} You can change this once the turn has ended.") }
}
