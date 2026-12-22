package app.aitvaras.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.chat.ChatScreen
import app.aitvaras.android.ui.chats.ChatsScreen
import app.aitvaras.android.ui.pairing.PairingScreen
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.GroupState

@Composable
fun Root(session: Session?, problem: String?) {
    Box(Modifier.fillMaxSize().background(T.Color.Surface.content())) {
        when {
            problem != null -> Text(
                problem,
                Modifier.align(Alignment.Center).padding(T.Space.xl),
                color = T.Color.Text.primary(),
                style = TypeRole.Body.style(),
                textAlign = TextAlign.Center,
            )
            session == null || (!session.devicesLoaded && session.devicesProblem == null) -> {}
            session.group.state == GroupState.Member -> session.chat?.let { ChatScreen(session, it) } ?: ChatsScreen(session)
            else -> PairingScreen(session)
        }
        session?.lastError?.let { error ->
            AlertDialog(
                onDismissRequest = { session.lastError = null },
                confirmButton = { AitvarasButton("OK", kind = ButtonKind.Plain) { session.lastError = null } },
                text = { Text(error, style = TypeRole.Body.style()) },
            )
        }
    }
}
