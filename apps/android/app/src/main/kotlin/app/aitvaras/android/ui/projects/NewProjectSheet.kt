package app.aitvaras.android.ui.projects

import app.aitvaras.android.ui.settings.symbol
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.aitvaras.android.session.ProjectDraft
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.Segments
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SheetGroupTitle
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.chat.SheetLine
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T

/** A name and a folder on one device; everything else has a default and can change later on the project's page. */
@Composable
fun NewProjectSheet(session: Session, draft: ProjectDraft) {
    val close = { session.projectActions.draft = null }
    val devices = session.devices.filter { it.takesChats }
    val device = devices.firstOrNull { it.id == draft.device }
    var choosing by remember { mutableStateOf(false) }
    Sheet("New project", close, title = if (choosing) "Folder on ${device?.row?.name}" else "New project") {
        if (choosing && device != null) {
            FolderBrowser(device, draft.path) {
                draft.path = it
                choosing = false
            }
            return@Sheet
        }
        var name by rememberField(draft.name)
        val focus = remember { FocusRequester() }
        LaunchedEffect(Unit) { if (draft.name.isEmpty()) focus.requestFocus() }
        WellField(name, "Name", Modifier.focusRequester(focus)) {
            name = if (it.text.length <= 200) it else name
            draft.name = name.text
        }
        if (devices.isEmpty()) {
            Note("No device can take chats right now. A project needs a folder on one of them.")
        } else {
            SheetGroupTitle("Folder on")
            val options = devices.map { Option(it.id, it.row.name, symbol = it.row.symbol) }
            val pick = { id: String ->
                if (id != draft.device) {
                    draft.device = id
                    draft.path = null
                }
            }
            if (options.size <= 3) Segments(options, draft.device ?: "", pick = pick) else OptionList(options, draft.device ?: "", pick)
            SheetLine {
                Text(
                    draft.path ?: "~/Aitvaras/Projects/${draft.name.trim()}", Modifier.weight(1f), color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.MiddleEllipsis,
                    style = TypeRole.Body.style(),
                )
                AitvarasButton("Choose…") { choosing = true }
            }
        }
        AitvarasButton(
            if (draft.creating) "Creating…" else "Create", Modifier.fillMaxWidth().padding(top = 14.dp), ButtonKind.Primary,
            enabled = draft.name.isNotBlank() && device != null && !draft.creating,
        ) { session.projectActions.create(draft) }
    }
}

@Composable
private fun Note(text: String) = AskText(text, Modifier.padding(start = 10.dp, end = 10.dp, top = T.Space.md))
