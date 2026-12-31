package app.aitvaras.android.ui.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.R
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatServer

/** Above the text field while the chat may work on the user's servers: one quiet line each, with End (composer.md, "Servers"). */
@Composable
internal fun ServerLines(servers: List<ChatServer>, end: (String) -> Unit) = Column(
    Modifier.fillMaxWidth().padding(start = T.Space.lg, end = T.Space.sm, top = T.Space.sm),
) {
    for (server in servers) Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
        Symbol(R.drawable.sym_dns, tint = T.Color.Text.secondary(), size = T.Icon.frameSm)
        Text(serverWords(server), Modifier.weight(1f), color = T.Color.Text.secondary(), maxLines = 1, overflow = TextOverflow.MiddleEllipsis, style = TypeRole.Footnote.style())
        LineButton("End", Modifier.semantics { contentDescription = "End the work on ${server.name}" }) { end(server.name) }
    }
}

internal fun serverWords(server: ChatServer) = "${RequestContent.visible(server.name)}: ${if (server.changes) "look and change" else "only look"}"
