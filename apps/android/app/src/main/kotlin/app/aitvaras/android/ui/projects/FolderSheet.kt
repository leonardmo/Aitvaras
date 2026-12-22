package app.aitvaras.android.ui.projects

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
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
import app.aitvaras.android.R
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.Tag
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.FolderListing

/** A folder on [device]: tap goes into one, Use takes the one that is open. Null is the default folder. */
@Composable
fun FolderSheet(device: PairedDevice, project: String, start: String?, close: () -> Unit, choose: (String?) -> Unit) {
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
    Sheet("Folder for $project on ${device.row.name}", close) {
        val open = listing
        Column {
            problem?.let { Text(it, Modifier.padding(horizontal = T.Space.lg), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style()) }
            if (open != null) {
                Text(open.path, Modifier.padding(horizontal = T.Space.lg), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
                Row(Modifier.fillMaxWidth().padding(T.Space.lg), horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
                    AitvarasButton("Use “${open.path.substringAfterLast('/').ifEmpty { "/" }}”", Modifier.weight(1f, fill = false), ButtonKind.Primary) {
                        close()
                        choose(open.path)
                    }
                    AitvarasButton("Use Default") {
                        close()
                        choose(null)
                    }
                }
                open.parent?.let { up -> ListRow("Up", symbol = R.drawable.sym_arrow_upward, onClick = { path = up }) }
                for (folder in open.folders) ListRow(folder.name, symbol = R.drawable.sym_folder, onClick = { path = folder.path }) {
                    if (folder.isGit) Tag("git", R.drawable.sym_fork_right)
                    Symbol(R.drawable.sym_chevron_right, tint = T.Color.Text.tertiary())
                }
                if (open.folders.isEmpty()) ListRow("No folders here")
                if (open.truncated) ListRow("Only the first folders are shown.")
            }
            SwitchRow("Show hidden folders", "", hidden) { hidden = it }
        }
    }
}
