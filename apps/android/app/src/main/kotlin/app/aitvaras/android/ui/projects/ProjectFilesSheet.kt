package app.aitvaras.android.ui.projects

import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import app.aitvaras.android.R
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SheetGroupTitle
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TextRow
import app.aitvaras.android.ui.settings.SendToDevice
import app.aitvaras.tokens.AitvarasTokens as T
import java.text.DateFormat
import java.util.Date
import java.util.Locale
import uniffi.aitvaras_viewmodels.ProjectFile
import uniffi.aitvaras_viewmodels.ProjectFiles

object FileWords {
    /** Where a path inside a project's folder leads up to; null at the folder itself, where the way up ends. */
    fun above(path: String): String? = if (path.isEmpty()) null else path.substringBeforeLast('/', "")

    fun size(bytes: ULong): String {
        val units = listOf("bytes", "KB", "MB", "GB")
        var value = bytes.toDouble()
        var unit = 0
        while (value >= 1000 && unit < units.lastIndex) {
            value /= 1000
            unit += 1
        }
        return if (unit == 0) "${bytes} bytes" else String.format(Locale.ROOT, if (value < 10) "%.1f %s" else "%.0f %s", value, units[unit])
    }

    /** Size and date; a folder has neither. */
    fun detail(file: ProjectFile, date: (Date) -> String = { DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(it) }): String =
        if (file.isFolder) "" else "${size(file.bytes)}, ${date(Date(file.modifiedMs.toLong()))}"
}

/** A project's files on the device it lives on, to look at; a file opens as a copy in the phone's app for it (android.md, "Projects"). */
@Composable
fun ProjectFilesSheet(session: Session, device: PairedDevice, project: String, name: String, close: () -> Unit) = Sheet("Files on ${device.row.name}", close) {
    var path by remember { mutableStateOf("") }
    var hidden by remember { mutableStateOf(false) }
    var files by remember { mutableStateOf<ProjectFiles?>(null) }
    var problem by remember { mutableStateOf<String?>(null) }
    var opening by remember { mutableStateOf<String?>(null) }
    var sending by remember { mutableStateOf<ProjectFile?>(null) }
    var sentTo by remember { mutableStateOf<PairedDevice?>(null) }
    sending?.let { file ->
        // It comes here first: this phone is what sends it on.
        SendToDevice(session, { sending = null }) { to ->
            sentTo = to
            session.fileActions.send(to) { device.core.openProjectFile(project, file.path) }
        }
    }
    LaunchedEffect(path, hidden) {
        try {
            files = device.core.listProjectFiles(project, path, hidden)
            problem = null
        } catch (error: kotlinx.coroutines.CancellationException) {
            throw error
        } catch (error: Exception) {
            files = ProjectFiles(emptyList(), false)
            problem = error.words()
        }
    }
    SheetGroupTitle(if (path.isEmpty()) name else "$name/$path", first = true)
    Group {
        FileWords.above(path)?.let { up -> ListRow("Up", symbol = R.drawable.sym_arrow_upward, onClick = { path = up }) }
        val shown = files
        val words = problem
        when {
            words != null -> AskText(words, Modifier.padding(horizontal = T.Space.md, vertical = T.Space.lg))
            shown == null -> TextRow("Loading…")
            shown.entries.isEmpty() -> TextRow("No files here")
        }
        if (words == null) for (file in shown?.entries.orEmpty()) {
            if (file.isFolder) ListRow(file.name, symbol = R.drawable.sym_folder, onClick = { path = file.path }) { Next() }
            else ListRow(file.name, FileWords.detail(file), symbol = R.drawable.sym_description, onClick = {
                if (opening == null) {
                    opening = file.path
                    session.act {
                        try {
                            val copy = device.core.openProjectFile(project, file.path)
                            session.fileActions.show(copy, file.name, "From ${device.row.name}, project “$name”")
                        } finally {
                            opening = null
                        }
                    }
                }
            }, onLongClick = { sending = file }) {
                if (opening == file.path) CircularProgressIndicator(Modifier.size(T.Space.xl), T.Color.Text.secondary(), strokeWidth = T.Space.xxs)
            }
        }
        if (shown?.truncated == true) TextRow("Only the first files are shown.")
        sentTo?.let { session.fileActions.said(it) }?.let { TextRow(it) }
        SwitchRow("Show hidden files", "", hidden) { hidden = it }
    }
}
