package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ChangedFileRow
import uniffi.aitvaras_viewmodels.ChangesView
import uniffi.aitvaras_viewmodels.FileChangeKind
import uniffi.aitvaras_viewmodels.PullRequestDraft

/**
 * What the Changes page of one chat shows and does
 * (changes-and-worktrees.md). Git runs on the chat's device; this keeps the
 * file that is open, the message being written and the step. The session
 * holds it, because a chat is opened anew when its device comes back.
 */
class Changes(val chat: String, val device: PairedDevice, private val session: Session) {
    /** What the bar shows instead of the commit message and its buttons. */
    sealed interface Step {
        data object Idle : Step
        data object AsksDiscard : Step
        data class Request(val draft: PullRequestDraft) : Step

        /** An action waits for its card. */
        data class Waits(val text: String) : Step
        data object Works : Step
    }

    var view by mutableStateOf<ChangesView?>(null)
        private set

    /** The file whose diff covers the list. */
    var file by mutableStateOf<ChangedFileRow?>(null)
        private set

    /** Null until it came. */
    var diff by mutableStateOf<List<DiffRow>?>(null)
        private set
    var message by mutableStateOf("")
    var step by mutableStateOf<Step>(Step.Idle)

    /** What the last action did, or why it failed. */
    var notice by mutableStateOf<String?>(null)
        private set
    var failed by mutableStateOf(false)
        private set

    /** The notice is about reading the changes, not about an action. */
    private var readingFailed = false

    /** The address of the pull request the last action opened. */
    var opened by mutableStateOf<String?>(null)
        private set

    /** The cards that waited before the action; its own is the next one of this chat. */
    private var before = emptySet<String>()
    val card: ApprovalCardView? get() = if (step is Step.Waits) device.waitingCards.firstOrNull { it.chat == chat && it.id !in before } else null

    /** Why there is nothing to show: its device is away, or too old. */
    val unavailable get() = notice.takeIf { view == null && failed }
    val files get() = view?.files.orEmpty()
    val more get() = view?.moreFiles?.toInt() ?: 0
    val conflicts get() = files.any { it.change == FileChangeKind.CONFLICTED }

    /** Committed work that isn't on the remote yet. */
    val unpushed get() = view?.let { it.branch != null && (it.ahead > 0u || it.upstream == null) } == true

    /** A chat's own branch on GitHub or GitLab can become a pull request. */
    val offersRequest get() = view?.let { it.forge != null && it.inWorktree && it.branch != null } == true

    /** The bar shows only when there is something to do or say. */
    val hasBar get() = unavailable == null && (step != Step.Idle || notice != null || files.isNotEmpty() || unpushed || offersRequest)

    fun refresh() = session.act(quiet = true) { load() }

    private suspend fun load() = tried(reading = true) {
        val now = device.core.chatChanges(chat)
        // A device that was away is back.
        if (readingFailed) say(null)
        view = now
        file?.let { open -> now.files.firstOrNull { it.path == open.path }.let { if (it == null) closeFile() else showDiff(it) } }
    }

    fun open(row: ChangedFileRow) {
        diff = null
        file = row
        session.act(quiet = true) { tried(reading = true) { showDiff(row) } }
    }

    private suspend fun showDiff(row: ChangedFileRow) {
        val text = device.core.chatDiff(chat, row.path)
        // Another one may be open by now.
        if (file?.path == row.path) diff = DiffRow.parse(text)
    }

    fun closeFile() {
        file = null
        diff = null
    }

    fun commit() {
        val message = message.trim()
        if (message.isEmpty() || conflicts) return
        act(Step.Works) {
            val commit = device.core.commitChanges(chat, message, emptyList())
            this.message = ""
            "Committed ${commit.take(7)}."
        }
    }

    fun discard() {
        val paths = files.map { it.path }
        // None would mean all, also those that came since.
        if (paths.isEmpty()) {
            step = Step.Idle
            return
        }
        act(Step.Waits("Discard waits for your answer…")) {
            device.core.discardChanges(chat, paths)
            "Discarded ${count(paths.size)}."
        }
    }

    fun push() = act(Step.Waits("Push waits for your answer…")) {
        val pushed = device.core.pushChatBranch(chat)
        if (pushed.isEmpty()) "Pushed." else "Pushed $pushed."
    }

    /** Fills the form from what the device suggests. */
    fun prepareRequest() = session.act(quiet = true) { tried { step = Step.Request(device.core.pullRequestPreview(chat)) } }

    fun openRequest(draft: PullRequestDraft) = act(Step.Waits("The pull request waits for your answer…")) {
        // Another device's words: only a web address is opened.
        opened = device.core.openPullRequest(chat, draft).takeIf { it.startsWith("https://", true) || it.startsWith("http://", true) }
        "Opened the pull request."
    }

    fun acceptGitState() = act(Step.Works) {
        device.core.acceptGitState(chat)
        null
    }

    fun recreateWorktree() = act(Step.Works) {
        device.core.recreateWorktree(chat)
        "Recreated the worktree from its branch."
    }

    private fun act(during: Step, work: suspend () -> String?) {
        before = device.waitingCards.map { it.id }.toSet()
        step = during
        say(null)
        opened = null
        session.act(quiet = true) {
            tried { say(work()) }
            step = Step.Idle
            load()
        }
    }

    private fun say(text: String?) {
        notice = text
        failed = false
        readingFailed = false
    }

    /** Problems stand on the page, where they belong, and not in the app's error bar. */
    private suspend fun tried(reading: Boolean = false, work: suspend () -> Unit) {
        try {
            work()
        } catch (stopped: CancellationException) {
            throw stopped
        } catch (error: Exception) {
            // What went wrong with an action stays: it may still be done there.
            if (reading && failed && !readingFailed) return
            readingFailed = reading
            notice = error.words()
            failed = true
        }
    }

    companion object {
        fun count(files: Int) = if (files == 1) "1 file" else "$files files"

        fun letter(change: FileChangeKind) = when (change) {
            FileChangeKind.MODIFIED -> "M"
            FileChangeKind.ADDED -> "A"
            FileChangeKind.UNTRACKED -> "N"
            FileChangeKind.DELETED -> "D"
            FileChangeKind.RENAMED -> "R"
            FileChangeKind.TYPE_CHANGED -> "T"
            FileChangeKind.CONFLICTED -> "!"
        }

        fun name(change: FileChangeKind) = when (change) {
            FileChangeKind.MODIFIED -> "Modified"
            FileChangeKind.ADDED -> "Added"
            FileChangeKind.UNTRACKED -> "New"
            FileChangeKind.DELETED -> "Deleted"
            FileChangeKind.RENAMED -> "Renamed"
            FileChangeKind.TYPE_CHANGED -> "Type changed"
            FileChangeKind.CONFLICTED -> "Conflict"
        }
    }
}

/** One line of a unified diff, with its number in the old and the new file. */
data class DiffRow(val kind: Kind, val old: Int?, val new: Int?, val text: String) {
    enum class Kind { Context, Added, Removed, Hunk }

    /** It carries the meaning, so color is never the only cue. */
    val sign get() = when (kind) {
        Kind.Added -> "+"
        Kind.Removed -> "−"
        Kind.Context, Kind.Hunk -> ""
    }

    companion object {
        private val START = Regex("""^@@ -(\d+)\S* \+(\d+)""")

        /** The rows of git's unified format, without the files' headers. Each hunk starts with its `@@` line. */
        fun parse(diff: String): List<DiffRow> = buildList {
            var old = 0
            var new = 0
            var inHunk = false
            for (line in diff.split("\n")) {
                if (line.startsWith("@@")) {
                    val numbers = START.find(line)?.groupValues
                    old = numbers?.get(1)?.toIntOrNull() ?: 1
                    new = numbers?.get(2)?.toIntOrNull() ?: 1
                    inHunk = true
                    add(DiffRow(Kind.Hunk, null, null, line))
                } else if (inHunk) when {
                    line.startsWith("+") -> add(DiffRow(Kind.Added, null, new++, line.drop(1)))
                    line.startsWith("-") -> add(DiffRow(Kind.Removed, old++, null, line.drop(1)))
                    line.startsWith(" ") -> add(DiffRow(Kind.Context, old++, new++, line.drop(1)))
                    // The device cut a long diff here and says so.
                    line.startsWith("…") -> add(DiffRow(Kind.Hunk, null, null, line))
                    // The next file's header.
                    line.startsWith("diff ") -> inHunk = false
                }
            }
        }
    }
}
