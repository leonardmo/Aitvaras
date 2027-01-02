package app.aitvaras.android.session

import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.aitvaras.android.device.AppPackage
import app.aitvaras.android.device.SharedFiles
import java.io.File
import uniffi.aitvaras_viewmodels.FileRow
import uniffi.aitvaras_viewmodels.FileState
import uniffi.aitvaras_viewmodels.FilesListener
import uniffi.aitvaras_viewmodels.FilesPatch

/** The files of one device (D51): what waits to go out, then what arrived. */
class DeviceFiles(private val deliver: (() -> Unit) -> Unit, private val arriving: (Boolean) -> Unit = {}) : FilesListener {
    var rows by mutableStateOf<List<FileRow>>(emptyList())
        private set

    override fun onPatches(patches: List<FilesPatch>) = deliver {
        for (patch in patches) if (patch is FilesPatch.Reset) {
            rows = patch.files
            arriving(patch.arriving)
        }
    }
}

/** Not there yet, as opposed to one that arrived here. */
val FileRow.goesOut get() = state == FileState.WAITING || state == FileState.STUCK

/** A file on a device's page; [here] when this phone holds it. */
data class PlacedFile(val row: FileRow, val here: Boolean) {
    companion object {
        /** The page of [device] shows its own files and, first, what waits here for it. Null is this phone's page. */
        fun on(device: String?, mine: List<FileRow>, theirs: List<FileRow>): List<PlacedFile> =
            if (device == null) mine.map { PlacedFile(it, here = true) }
            else mine.filter { it.device == device && it.goesOut }.map { PlacedFile(it, here = true) } + theirs.map { PlacedFile(it, here = false) }
    }
}

/** An app package the user opened, until they answer. [app] is null for one that Android can't read. */
class PackageQuestion(val file: File, val name: String, val from: String, val app: AppPackage?)

/** Opens files that came from another device, and sends some (devices-and-sign-in.md, "Files between devices"). */
class FileActions(private val session: Session, private val files: SharedFiles) {
    /** Android doesn't install it by itself: first this, then its own question. */
    var question by mutableStateOf<PackageQuestion?>(null)
        private set

    /** What came of sending the last one, in the core's words, and the device it went to. */
    private var last by mutableStateOf<Pair<String, String>?>(null)

    fun said(to: PairedDevice): String? = last?.takeIf { it.first == to.id }?.second

    var sending by mutableStateOf(false)
        private set

    fun open(row: FileRow) = session.act { show(session.core.openReceivedFile(row.device, row.id), row.name, row.line) }

    /** From a pressed notification. One that is gone by then leads to this phone's page. */
    fun open(device: String, id: String) = session.act {
        try {
            val path = session.core.openReceivedFile(device, id)
            val row = session.ownFiles.rows.firstOrNull { it.id == id && it.device == device }
            show(path, row?.name ?: File(path).name, row?.line.orEmpty())
        } catch (error: Exception) {
            session.showThisPhone()
            throw error
        }
    }

    /** The copy is what the user is told about and what goes on, so nothing can be exchanged in between. */
    suspend fun show(path: String, name: String, from: String, type: String = files.type(name)) {
        val copy = files.forApps(path, name)
        // One of unknown kind is shown to every app, the installer too, and its name may hide what it is.
        val app = if (type == SharedFiles.APP || type == SharedFiles.UNKNOWN) files.app(copy) else null
        if (type == SharedFiles.APP || app != null) question = PackageQuestion(copy, name, from, app)
        else if (!files.view(copy, type)) session.lastError = "No app on this phone opens “$name”. You can save it or share it."
    }

    /** Android asks the user next, in its own window. */
    fun install() {
        val asked = question ?: return
        if (asked.app == null || !files.mayInstall) return
        question = null
        if (!files.view(asked.file, SharedFiles.APP)) session.lastError = "Android doesn't install apps from files on this phone."
    }

    fun dismiss() {
        question = null
    }

    fun share(row: FileRow) = session.act { files.share(files.forApps(session.core.openReceivedFile(row.device, row.id), row.name), files.type(row.name)) }

    fun save(row: FileRow, to: Uri) = session.act { files.save(session.core.openReceivedFile(row.device, row.id), to) }

    fun send(uri: Uri, to: PairedDevice) = sending(to) { files.withCopy(uri, files.name(uri), SharedFiles.MAX_SENT_BYTES, asItIs = true) { session.core.sendFile(to.id, it.path).line } }

    /** A file that is on this phone already, such as the copy of a project's. */
    fun send(to: PairedDevice, path: suspend () -> String) = sending(to) { session.core.sendFile(to.id, path()).line }

    private fun sending(to: PairedDevice, work: suspend () -> String) {
        if (sending) return
        sending = true
        last = null
        session.act {
            try {
                last = to.id to work()
            } finally {
                sending = false
            }
        }
    }

    fun retry(file: PlacedFile, device: PairedDevice?) = session.act {
        if (file.here) session.core.retryFile(file.row.id) else device?.core?.retryFile(file.row.id)
    }

    fun delete(file: PlacedFile, device: PairedDevice?) = session.act {
        if (file.here) session.core.deleteFile(file.row.device, file.row.id) else device?.core?.deleteFile(file.row.device, file.row.id)
    }
}
