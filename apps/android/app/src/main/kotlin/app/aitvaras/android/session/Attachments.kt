package app.aitvaras.android.session

import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.aitvaras.android.device.SharedFiles
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.aitvaras_viewmodels.AttachmentView

/** A file on its way into the composer (design/components/attachments.md). */
class StagedFile(val name: String) {
    var ready by mutableStateOf<AttachmentView?>(null)
    var refused by mutableStateOf<String?>(null)
    var removed = false

    /** The message it belongs to now; it may move while it is still being added. */
    internal var home: Attachments? = null
}

/** What the core does with files for a message. */
interface FileStage {
    suspend fun stage(path: String): AttachmentView
    suspend fun discard(id: String)
}

/** The files of one chat's next message. */
class Attachments(private val stage: FileStage, private val files: SharedFiles, private val main: CoroutineScope) {
    val items = mutableStateListOf<StagedFile>()

    /** One more or less is ready to be sent. */
    var changed: () -> Unit = {}
    val adding get() = items.any { it.ready == null && it.refused == null }
    val ready: List<AttachmentView> get() = items.mapNotNull { it.ready }

    fun add(uris: List<Uri>) {
        for (uri in uris) {
            val name = runCatching { files.name(uri) }.getOrDefault("File")
            add(name) { use -> files.withCopy(uri, name) { use(it.path) } }
        }
    }

    internal fun add(name: String, withPath: suspend (suspend (String) -> AttachmentView) -> AttachmentView) {
        val item = StagedFile(name).also { it.home = this }
        items += item
        main.launch {
            try {
                val view = withPath { stage.stage(it) }
                // Removed while it was still being added.
                if (item.removed) stage.discard(view.id) else {
                    item.ready = view
                    // Wherever it belongs by now.
                    item.home?.changed?.invoke()
                }
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                item.refused = error.words()
            }
        }
    }

    fun remove(item: StagedFile) {
        item.removed = true
        items.remove(item)
        changed()
        val id = item.ready?.id ?: return
        main.launch { runCatching { stage.discard(id) } }
    }

    /** Those kept with a draft; they are ready to be sent. */
    fun restore(views: List<AttachmentView>) {
        items += views.map { view -> StagedFile(view.name).also { it.ready = view; it.home = this } }
        changed()
    }

    /** The files of [other], also those still being added, belong here now. */
    fun takeFrom(other: Attachments) {
        items.addAll(0, other.items.toList())
        other.items.clear()
        for (item in items) item.home = this
        changed()
        other.changed()
    }

    /** They went with a message. Refused ones go too: they were never part of it. */
    fun sent(ids: Set<String>) {
        items.removeAll { it.refused != null || it.ready?.id in ids }
        changed()
    }
}
