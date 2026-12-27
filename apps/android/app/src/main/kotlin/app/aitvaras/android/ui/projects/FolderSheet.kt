package app.aitvaras.android.ui.projects

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SheetGroupTitle
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.Tag
import app.aitvaras.android.ui.TextRow
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.FolderListing

/** A folder on [device]: tap goes into one, Use takes the one that is open. Null is the default folder. */
@Composable
fun FolderSheet(device: PairedDevice, project: String, start: String?, close: () -> Unit, choose: (String?) -> Unit) =
    Sheet("Folder on ${device.row.name}", close) {
        AskText("Where $project works on ${device.row.name}.", Modifier.padding(start = 10.dp, end = 10.dp, bottom = T.Space.md))
        FolderBrowser(device, start) {
            close()
            choose(it)
        }
    }

/** The folders of a device, inside a sheet. [isGit] hears before [choose] whether the folder is a repository. */
@Composable
fun FolderBrowser(device: PairedDevice, start: String?, isGit: (Boolean) -> Unit = {}, choose: (String?) -> Unit) {
    var path by remember { mutableStateOf(start) }
    var hidden by remember { mutableStateOf(false) }
    var listing by remember { mutableStateOf<FolderListing?>(null) }
    var problem by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(path, hidden) {
        try {
            listing = device.core.listFolder(path, hidden)
            problem = null
        } catch (error: kotlinx.coroutines.CancellationException) {
            throw error
        } catch (error: Exception) {
            // The folder is gone or can't be read: start from home instead.
            if (listing == null && path != null) path = null else problem = error.words()
        }
    }
    val open = listing
    problem?.let { AskText(it, Modifier.padding(horizontal = 10.dp)) }
    if (open == null) return
    SheetGroupTitle(open.path, first = true)
    Group {
        open.parent?.let { up -> ListRow("Up", symbol = R.drawable.sym_arrow_upward, onClick = { path = up }) }
        for (folder in open.folders) ListRow(folder.name, symbol = R.drawable.sym_folder, onClick = { path = folder.path }) {
            if (folder.isGit) Tag("git", R.drawable.sym_fork_right)
            Next()
        }
        if (open.folders.isEmpty()) TextRow("No folders here")
        if (open.truncated) TextRow("Only the first folders are shown.")
        SwitchRow("Show hidden folders", "", hidden) { hidden = it }
    }
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        AitvarasButton("Use “${open.path.substringAfterLast('/').ifEmpty { "/" }}”", Modifier.fillMaxWidth(), ButtonKind.Primary) {
            isGit(open.isGit)
            choose(open.path)
        }
        AitvarasButton("Use Default", Modifier.fillMaxWidth()) { choose(null) }
    }
}
