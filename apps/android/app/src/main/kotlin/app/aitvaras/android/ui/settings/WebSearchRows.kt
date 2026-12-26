package app.aitvaras.android.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import app.aitvaras.android.R
import app.aitvaras.android.session.LocalModels
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.GroupNote
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.OptionList
import app.aitvaras.android.ui.SHEET_TEXT
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.chat.SecretField
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.SearchServiceChoice
import uniffi.aitvaras_viewmodels.SearchServiceKind
import uniffi.aitvaras_viewmodels.WebSearchInput
import uniffi.aitvaras_viewmodels.WebSearchService
import uniffi.aitvaras_viewmodels.WebSearchView
import uniffi.aitvaras_viewmodels.searchServiceChoices

/** What a device's chats on local models search with (devices-and-sign-in.md, "Web search"). */
@Composable
fun WebSearch(session: Session, device: PairedDevice) {
    // An older device doesn't say anything about it.
    val view = device.details?.webSearch
    if (view == null || !LocalModels.runOn(device)) return
    var open by remember { mutableStateOf(false) }
    var settingUp by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf(false) }
    WebSearchRow(view) { if (view.service == null) settingUp = true else open = true }
    val service = view.service
    if (open && service != null) Sheet(service.name, { open = false }) {
        AskText(searchHint(view), Modifier.padding(start = SHEET_TEXT, end = SHEET_TEXT, bottom = T.Space.sm))
        MenuRow("Change…", R.drawable.sym_edit) {
            open = false
            settingUp = true
        }
        MenuRow("Remove…", R.drawable.sym_delete, danger = true) {
            open = false
            removing = true
        }
    }
    if (removing && service != null) Ask(
        "Remove ${service.name}?", { removing = false },
        confirm = {
            AitvarasButton("Remove", kind = ButtonKind.DestructiveConfirm) {
                removing = false
                session.act { device.core.removeWebSearch() }
            }
        },
    ) { AskText("Local models can't search the web then." + if (service.kind == SearchServiceKind.SEARXNG) "" else " Your key is deleted from the device.") }
    if (settingUp) SetUpSearch(session, device, service) { settingUp = false }
}

@Composable
internal fun WebSearchRow(view: WebSearchView, open: () -> Unit) = Group(title = "Web search") {
    ListRow(view.service?.name ?: "Set up web search", searchHint(view), symbol = R.drawable.sym_language, onClick = open) { Next() }
}

internal fun searchHint(view: WebSearchView): String {
    val service = view.service ?: return "Local models can't search the web without a service. Opening pages works."
    return service.problem ?: if (!view.webAccess) "Web access is off, so nothing is searched." else service.address ?: "With your key"
}

/** The service, and its address or key. The device tries it before it keeps it. */
@Composable
private fun SetUpSearch(session: Session, device: PairedDevice, service: WebSearchService?, close: () -> Unit) {
    val choices = remember { searchServiceChoices() }
    var kind by remember { mutableStateOf(service?.kind ?: SearchServiceKind.SEARXNG) }
    var address by rememberField(service?.address.orEmpty())
    var key by remember { mutableStateOf("") }
    var problem by remember { mutableStateOf<String?>(null) }
    var checking by remember { mutableStateOf(false) }
    Sheet("Set up web search for ${device.row.name}", close) {
        SetUpSearchBody(choices, kind, problem, checking, ready = (if (kind == SearchServiceKind.SEARXNG) address.text else key).isNotBlank(), pick = {
            kind = it
            key = ""
            problem = null
        }, field = { needsKey ->
            if (needsKey) SecretField("Key", key) { key = it }
            else WellField(address, "Address, such as http://127.0.0.1:8888", keyboard = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Uri)) { address = it }
        }) {
            checking = true
            session.act {
                try {
                    val own = kind == SearchServiceKind.SEARXNG
                    device.core.setWebSearch(WebSearchInput(kind, if (own) address.text.trim() else "", if (own) "" else key))
                    close()
                } catch (error: uniffi.aitvaras_viewmodels.CoreException) {
                    // What is wrong shows here, next to it.
                    problem = error.words()
                } finally {
                    checking = false
                }
            }
        }
    }
}

@Composable
internal fun SetUpSearchBody(
    choices: List<SearchServiceChoice>, kind: SearchServiceKind, problem: String?, checking: Boolean, ready: Boolean,
    pick: (SearchServiceKind) -> Unit, field: @Composable (needsKey: Boolean) -> Unit, save: () -> Unit,
) = Column(verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
    val choice = choices.first { it.kind == kind }
    OptionList(choices.map { Option(it.kind, it.name) }, kind) { if (!checking) pick(it) }
    field(choice.needsKey)
    if (problem != null) GroupNote(problem)
    GroupNote(choice.terms)
    AitvarasButton(if (checking) "Checking…" else "Save", Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = ready && !checking, onClick = save)
}
