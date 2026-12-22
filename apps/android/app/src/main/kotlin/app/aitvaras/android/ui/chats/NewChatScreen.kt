package app.aitvaras.android.ui.chats

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import app.aitvaras.android.R
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.ScreenTitle
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.LineButton
import app.aitvaras.android.ui.chat.SettingsPill
import app.aitvaras.android.ui.chat.chatText
import app.aitvaras.android.ui.chat.runSettings
import app.aitvaras.android.ui.projects.FolderSheet
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T

/** A chat being written: its project, the first message, and the same settings as a running chat. */
@Composable
fun NewChatScreen(session: Session, chat: NewChat) {
    BackHandler { session.leaveNewChat() }
    val focus = remember { FocusRequester() }
    var choosing by remember { mutableStateOf(false) }
    var picking by remember { mutableStateOf<PairedDevice?>(null) }
    LaunchedEffect(chat) { focus.requestFocus() }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
        ScreenTitle("New chat", back = { session.leaveNewChat() })
        ListRow("Project", chat.project.name, symbol = R.drawable.sym_folder, onClick = { choosing = true }) {
            Symbol(R.drawable.sym_expand_more, tint = T.Color.Text.tertiary())
        }
        HorizontalDivider(color = T.Color.Line.separator())
        var field by rememberField(chat.draft)
        BasicTextField(
            field,
            {
                field = it
                if (it.text != chat.draft) chat.draft = it.text
            },
            Modifier.weight(1f).fillMaxWidth().padding(T.Space.lg).focusRequester(focus).semantics { contentDescription = "First message" },
            textStyle = chatText().copy(color = T.Color.Text.primary()), cursorBrush = SolidColor(T.Color.Text.link()),
            decorationBox = { inner ->
                Box {
                    if (chat.draft.isEmpty()) Text("What should the agent do?", color = T.Color.Text.tertiary(), style = chatText())
                    inner()
                }
            },
        )
        val device = chat.device
        val problem = when {
            device == null -> "Pair a Mac or a server first. Agents don't run on the phone yet."
            !device.isOnline -> "${device.row.name} can't be reached now."
            device.isBlocked -> "${device.row.name} doesn't let this phone run chats yet."
            !chat.hasFolder(device) -> "${device.row.name} has no folder for ${chat.project.name} yet."
            else -> null
        }
        if (problem != null) Row(Modifier.padding(start = T.Space.lg, end = T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
            Text(problem, Modifier.weight(1f), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            if (device != null && device.takesChats) LineButton("Choose Folder…") { picking = device }
            else if (device != null && device.isOnline) LineButton("Allow…") { session.showDevice(device) }
        }
        Row(Modifier.padding(T.Space.lg), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            SettingsPill(runSettings(session, chat))
            Spacer(Modifier.weight(1f))
            AitvarasButton(if (chat.starting) "Starting…" else "Start", kind = ButtonKind.Primary, enabled = problem == null && chat.draft.isNotBlank() && !chat.starting) { chat.start() }
        }
    }
    picking?.let { device -> FolderSheet(device, chat.project.name, null, { picking = null }) { session.projectActions.setFolder(device, chat.project.id, it) } }
    if (choosing) Sheet("Project", { choosing = false }) {
        OptionList(session.projects.rows.map { Option(it.id, it.name) }, chat.project.id) { id ->
            choosing = false
            session.projects.rows.firstOrNull { it.id == id }?.let(chat::choose)
        }
    }
}
