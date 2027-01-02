package app.aitvaras.android

import app.aitvaras.android.device.Microphone
import app.aitvaras.android.device.MicrophoneException
import app.aitvaras.android.device.MicrophoneProblem
import java.util.Collections
import kotlinx.coroutines.CompletableDeferred
import uniffi.aitvaras_viewmodels.ToolMarkKind
import uniffi.aitvaras_ffi.ActivityClearListener
import uniffi.aitvaras_ffi.AppUpdateListener
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_ffi.CardDeskInterface
import uniffi.aitvaras_ffi.MemoryScreenSubscription
import uniffi.aitvaras_ffi.NoHandle
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_ffi.ScreenSubscription
import uniffi.aitvaras_ffi.WindowScreenSubscription
import uniffi.aitvaras_viewmodels.ActivityHit
import uniffi.aitvaras_viewmodels.ActivityListener
import uniffi.aitvaras_viewmodels.ActivitySearch
import uniffi.aitvaras_viewmodels.AgentCopy
import uniffi.aitvaras_viewmodels.ApprovalsListener
import uniffi.aitvaras_viewmodels.AttachmentKind
import uniffi.aitvaras_viewmodels.AttachmentView
import uniffi.aitvaras_viewmodels.ChangesView
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatDraft
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.ChatsListener
import uniffi.aitvaras_viewmodels.CommandStart
import uniffi.aitvaras_viewmodels.CommandStop
import uniffi.aitvaras_viewmodels.CommandsListener
import uniffi.aitvaras_viewmodels.RunCommand
import uniffi.aitvaras_viewmodels.TerminalInput
import uniffi.aitvaras_viewmodels.TerminalListener
import uniffi.aitvaras_viewmodels.DeviceKeyStore
import uniffi.aitvaras_viewmodels.DeviceListener
import uniffi.aitvaras_viewmodels.DevicesListener
import uniffi.aitvaras_viewmodels.DictationListener
import uniffi.aitvaras_viewmodels.FilesListener
import uniffi.aitvaras_viewmodels.DraftPick
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.ExplainTarget
import uniffi.aitvaras_viewmodels.GroupListener
import uniffi.aitvaras_viewmodels.LoginRequest
import uniffi.aitvaras_viewmodels.McpServerInput
import uniffi.aitvaras_viewmodels.McpServersListener
import uniffi.aitvaras_viewmodels.MemoryFilter
import uniffi.aitvaras_viewmodels.MemoryListener
import uniffi.aitvaras_viewmodels.MirrorsListener
import uniffi.aitvaras_viewmodels.NewChatDefaultsView
import uniffi.aitvaras_viewmodels.NewProject
import uniffi.aitvaras_viewmodels.OutdatedAgent
import uniffi.aitvaras_viewmodels.PackageInstaller
import uniffi.aitvaras_viewmodels.PermissionsListener
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsListener
import uniffi.aitvaras_viewmodels.PullRequestDraft
import uniffi.aitvaras_viewmodels.SendTiming
import uniffi.aitvaras_viewmodels.SettingsListener
import uniffi.aitvaras_viewmodels.SettingsSearchHit
import uniffi.aitvaras_viewmodels.SignInCli
import uniffi.aitvaras_viewmodels.SubchatsListener
import uniffi.aitvaras_viewmodels.TranscriptListener
import uniffi.aitvaras_viewmodels.UpdateTo
import uniffi.aitvaras_viewmodels.WaitingPlace
import uniffi.aitvaras_viewmodels.WaitingView
import uniffi.aitvaras_viewmodels.WindowRequest

/** Ends quietly: without a core, the real one throws into whichever test runs next. */
internal class SilentSubscription : ScreenSubscription(NoHandle) {
    override suspend fun end() = Unit
}

internal class SilentWindow : WindowScreenSubscription(NoHandle) {
    var ended = false
    override suspend fun end() { ended = true }
    override fun setWindow(window: WindowRequest) = Unit
}

/** A device that sends only what the test tells it to. */
internal class SilentRemote : RemoteCore(NoHandle) {
    /** New keys for MCP servers this device got; it refuses them until it takes them. */
    val keys = mutableListOf<List<String>>()
    var takesKeys = false
    override suspend fun replaceMcpSecret(serverId: String, setting: String, value: String) {
        if (!takesKeys) throw IllegalStateException("x")
        keys += listOf(serverId, setting, value)
    }

    override suspend fun addMcpKey(serverId: String, value: String) {
        if (!takesKeys) throw IllegalStateException("x")
        keys += listOf(serverId, value)
    }

    var chats: ChatsListener? = null
    var details: DeviceListener? = null
    var projects: ProjectsListener? = null

    /** What each chat was started with; it starts once the test says so. */
    val started = mutableListOf<Started>()
    var starts = CompletableDeferred<String>()

    data class Started(val agent: ChatAgent, val model: String?, val account: String?, val mode: ChatMode?)

    override suspend fun startChatWith(
        projectId: String, agent: ChatAgent, text: String, mode: ChatMode?, model: String?, effort: String?, account: String?, worktree: Boolean, attachments: List<String>,
    ): String {
        started += Started(agent, model, account, mode)
        return starts.await()
    }
    /** Whom each subchat was started for, with the same rest. */
    val parents = mutableListOf<String>()
    override suspend fun startSubchat(
        parentId: String, projectId: String, agent: ChatAgent, text: String, mode: ChatMode?, worktree: Boolean, attachments: List<String>, model: String?, effort: String?, account: String?,
    ): String {
        parents += parentId
        started += Started(agent, model, account, mode)
        return starts.await()
    }

    /** The card for a chat whose CLI is outdated there, and which versions were put away. */
    var outdated: OutdatedAgent? = null
    val hidden = mutableListOf<String>()
    override suspend fun outdatedAgent(agent: ChatAgent) = outdated?.takeIf { it.stays || it.version !in hidden }
    override suspend fun hideOutdatedAgent(agent: ChatAgent, version: String) { hidden += version }

    /** The servers a project's `.mcp.json` lists there, and each answer to the offer. */
    var listed = emptyList<String>()
    var listedProblem: Exception? = null
    val offerAnswers = mutableListOf<Boolean>()
    override suspend fun listedServers(chat: String) = listed
    override suspend fun answerListedServers(chat: String, review: Boolean) {
        listedProblem?.let { throw it }
        offerAnswers += review
        listed = emptyList()
    }

    /** Each chat deleted there, with whether it is stopped first. */
    val deleted = mutableListOf<Pair<String, Boolean>>()
    override suspend fun deleteChat(chatId: String, stop: Boolean) { deleted += chatId to stop }

    /** The devices "Stop all" doesn't reach. */
    var unreached = emptyList<String>()
    override suspend fun stopAll(chatId: String) = unreached

    /** Each open chat asks for its subchats. */
    val subchats = mutableMapOf<String, SubchatsListener>()
    override fun subscribeSubchats(parentId: String, listener: SubchatsListener) = SilentSubscription().also { subchats[parentId] = listener }
    /** Every chat there that waits for the user. */
    var waiting: SubchatsListener? = null
    override fun subscribeWaiting(listener: SubchatsListener) = SilentSubscription().also { waiting = listener }

    /** Each message sent, with its chat; sending takes this long. */
    val messages = mutableListOf<Pair<String, String>>()
    var sends = CompletableDeferred(Unit)
    override suspend fun sendMessageWith(chatId: String, text: String, attachments: List<String>, timing: SendTiming) {
        messages += chatId to text
        sends.await()
    }

    override suspend fun sendMessage(chatId: String, text: String) { messages += chatId to text }

    /** What the Changes page is told, and what it did there. An action waits for [gitDone]. */
    var changes: ChangesView? = null
    var gitProblem: Exception? = null
    val git = mutableListOf<String>()
    val gitDone = CompletableDeferred<String>()
    override suspend fun chatChanges(chatId: String): ChangesView {
        gitProblem?.let { throw it }
        return changes!!
    }
    override suspend fun chatDiff(chatId: String, path: String) = "--- a/$path\n+++ b/$path\n@@ -3,2 +3,2 @@\n keep\n-old $path\n+new $path\n"
    override suspend fun commitChanges(chatId: String, message: String, paths: List<String>): String {
        git += "commit $message $paths"
        return gitDone.await()
    }
    override suspend fun discardChanges(chatId: String, paths: List<String>) {
        git += "discard $paths"
        gitDone.await()
    }
    override suspend fun pushChatBranch(chatId: String): String {
        git += "push"
        return gitDone.await()
    }
    override suspend fun pullRequestPreview(chatId: String) = PullRequestDraft("Fix login", "It was broken.", "main", "fix-login", true)
    override suspend fun openPullRequest(chatId: String, request: PullRequestDraft): String {
        git += "request ${request.title} into ${request.base}"
        return gitDone.await()
    }
    var recreateFails: Exception? = null
    override suspend fun recreateWorktree(chatId: String) {
        git += "recreate"
        recreateFails?.let { throw it }
    }
    override suspend fun acceptGitState(chatId: String) { git += "accept" }

    /** Each card the user said no to. */
    val denied = mutableListOf<String>()
    var denyFails: Exception? = null
    override suspend fun deny(cardId: String, reason: String?) {
        denyFails?.let { throw it }
        denied += cardId
    }

    /** Each card the user said yes to, and the clearing asked for, as [SilentCore] has it. */
    val approved = mutableListOf<String>()
    var approveFails: Exception? = null
    override suspend fun approve(cardId: String, forProject: Boolean) {
        approveFails?.let { throw it }
        approved += cardId
    }
    var clearingDays: UInt? = null
    lateinit var clearer: ActivityClearListener
    var cleared = CompletableDeferred<ULong?>()
    override suspend fun clearActivity(days: UInt, listener: ActivityClearListener): ULong? {
        clearingDays = days
        clearer = listener
        return cleared.await()
    }
    val transcripts = mutableMapOf<String, TranscriptListener>()
    override fun subscribeTranscript(chatId: String, window: WindowRequest, listener: TranscriptListener) = SilentWindow().also { transcripts[chatId] = listener }
    var approvals: ApprovalsListener? = null
    override fun subscribeApprovals(listener: ApprovalsListener) = SilentSubscription().also { approvals = listener }

    /** What each agent's CLI there listed. */
    var models = emptyMap<ChatAgent, List<ChatModel>>()
    override fun agentModels(agent: ChatAgent) = models[agent].orEmpty()

    /** Each update asked for, and how often the page looked for new versions. */
    val updates = mutableListOf<Pair<ChatAgent, UpdateTo>>()
    var looks = 0
    override suspend fun updateAgent(agent: ChatAgent, to: UpdateTo) = "card".also { updates += agent to to }
    override suspend fun agentCopies(look: Boolean): List<AgentCopy> = emptyList<AgentCopy>().also { if (look) looks++ }
    /** Sign-ins asked for, codes brought back and sign-ins cancelled, unless [loginProblem] says why not. */
    val logins = mutableListOf<Pair<SignInCli, String?>>()
    val codes = mutableListOf<String>()
    val cancelled = mutableListOf<String>()
    val agents = mutableListOf<String>()
    var loginProblem: Exception? = null
    var loginWait: CompletableDeferred<Unit>? = null
    override suspend fun startLogin(cli: SignInCli, account: String?): LoginRequest {
        logins += cli to account
        loginWait?.await()
        loginProblem?.let { throw it }
        return LoginRequest("new", "card")
    }
    override suspend fun pasteLoginCode(login: String, code: String) {
        loginProblem?.let { throw it }
        codes += code
    }
    override suspend fun cancelLogin(login: String) {
        loginProblem?.let { throw it }
        cancelled += login
    }
    override suspend fun addAgent(agent: ChatAgent, name: String) {
        agents += name
    }
    override fun subscribeChats(listener: ChatsListener) = SilentSubscription().also { chats = listener }
    override fun subscribeFiles(listener: FilesListener) = SilentSubscription()
    override fun subscribeDevice(listener: DeviceListener) = SilentSubscription().also { details = listener }
    override fun subscribeProjects(listener: ProjectsListener) = SilentSubscription().also { projects = listener }
    override fun subscribeSettings(listener: SettingsListener) = SilentSubscription()

    /** Its log, as the last page that asked gets it, and each window asked for. */
    var log: ActivityListener? = null
    val logWindows = mutableListOf<SilentWindow>()
    override fun subscribeActivity(window: WindowRequest, listener: ActivityListener) = SilentWindow().also {
        log = listener
        logWindows += it
    }

    /** What was searched for in its log. */
    val searched = mutableListOf<String>()
    override suspend fun searchActivity(query: String, limit: UInt): ActivitySearch {
        searched += query
        return ActivitySearch(1uL, listOf(ActivityHit(3uL, "Found there", 0uL)), listOf(query))
    }
    val explained = mutableListOf<ExplainTarget>()
    override suspend fun explain(target: ExplainTarget): String? = "It lists files.".also { explained += target }

    /** What each build cache takes there, each command allowed, and why neither can be changed. */
    val caches = mutableMapOf<String, ULong>()
    val allowed = mutableListOf<Pair<String, String>>()
    var upkeepProblem: Exception? = null
    override suspend fun projectCacheSize(projectId: String): ULong = caches[projectId] ?: 0uL
    override suspend fun clearProjectCaches(projectId: String) {
        upkeepProblem?.let { throw it }
        caches -= projectId
    }
    override suspend fun allowCommand(projectId: String, command: String) {
        upkeepProblem?.let { throw it }
        allowed += projectId to command
    }

    /** The commands there: each click, and what the device answers. */
    val clicks = mutableListOf<RunCommand>()
    var answer: (RunCommand) -> CommandStart = { CommandStart.Runs("r1") }
    var commands: CommandsListener? = null
    var terminal: TerminalListener? = null
    val typed = mutableListOf<TerminalInput>()
    val sizes = mutableListOf<Pair<Int, Int>>()
    val stopped = mutableListOf<String>()
    var stop = CommandStop.ASKED
    val forgotten = mutableListOf<String>()
    val outputs = mutableListOf<String>()
    override suspend fun runCommand(click: RunCommand) = answer(click).also { clicks += click }
    override fun subscribeCommands(listener: CommandsListener) = SilentSubscription().also { commands = listener }
    override fun subscribeCommandOutput(runId: String, listener: TerminalListener) = SilentSubscription().also { terminal = listener }
    val typedInto = mutableListOf<String>()
    override fun typeIntoCommand(runId: String, input: TerminalInput) { typed += input; typedInto += runId }
    override fun resizeCommand(runId: String, columns: UShort, rows: UShort) { sizes += columns.toInt() to rows.toInt() }
    override suspend fun stopCommand(runId: String) = stop.also { stopped += runId }
    override fun forgetCommand(runId: String) { forgotten += runId }
    var outputWaits: CompletableDeferred<Unit>? = null
    override suspend fun sendCommandOutput(runId: String) {
        outputs += runId
        outputWaits?.await()
    }
}

/** A core with nothing in it, whose devices the test names. */
internal class SilentCore : AitvarasCore(NoHandle) {
    lateinit var devices: DevicesListener
    lateinit var settings: SettingsListener
    lateinit var projects: ProjectsListener
    lateinit var dictation: DictationListener
    val remote = SilentRemote()

    /** Devices with a fake of their own. */
    val remotes = mutableMapOf<String, SilentRemote>()
    var defaults = NewChatDefaultsView("claude", null, "", "", ChatMode.ASK)
    val remembered = mutableListOf<Pair<String, String>>()

    override fun deviceId(): String? = "this-phone"

    /** Settings found, whatever is typed; and what was set. */
    var found = emptyList<SettingsSearchHit>()
    override fun searchSettings(query: String) = if (query == "nothing") emptyList() else found
    val changed = mutableListOf<Pair<String, String?>>()
    override suspend fun setSetting(settingId: String, projectId: String?, valueJson: String?) {
        changed += settingId to valueJson
    }

    /** MCP servers added here, and each switched on or off in a project. */
    val servers = mutableListOf<McpServerInput>()
    val switched = mutableListOf<Triple<String, String, Boolean>>()
    var serverProblem: Exception? = null
    override suspend fun addMcpServer(input: McpServerInput): String {
        serverProblem?.let { throw it }
        servers += input
        return input.name
    }
    val marked = mutableListOf<List<Any>>()
    override suspend fun setMcpToolMark(serverId: String, tool: String, mark: ToolMarkKind, definition: String) {
        marked += listOf(serverId, tool, mark, definition)
    }
    val readdressed = mutableListOf<Pair<String, String>>()
    override suspend fun setMcpServerAddress(serverId: String, address: String): String {
        serverProblem?.let { throw it }
        readdressed += serverId to address
        return "new"
    }
    val removed = mutableListOf<String>()
    override suspend fun deleteMcpServer(serverId: String) {
        removed += serverId
    }
    override suspend fun setMcpServerOn(serverId: String, projectId: String, on: Boolean) {
        switched += Triple(serverId, projectId, on)
    }

    /** The clearing asked for: its days, whom to ask, and what comes of it. */
    var clearingDays: UInt? = null
    lateinit var clearer: ActivityClearListener
    var cleared = CompletableDeferred<ULong?>()
    override suspend fun clearActivity(days: UInt, listener: ActivityClearListener): ULong? {
        clearingDays = days
        clearer = listener
        return cleared.await()
    }

    /** The release there is, and the update asked for: its version, whom to ask, and who installs it. */
    var release: () -> String? = { null }
    var looks = 0
    override suspend fun checkAndroidRelease(running: String, key: String, testFeed: String?): String? {
        looks += 1
        return release()
    }
    var updating: String? = null
    lateinit var updateCard: AppUpdateListener
    lateinit var packageInstaller: PackageInstaller
    var updated = CompletableDeferred<Boolean>()
    override suspend fun updateAndroidApp(
        app: String, running: String, offered: String, key: String, testFeed: String?, folder: String, installer: PackageInstaller, listener: AppUpdateListener,
    ): Boolean {
        updating = offered
        packageInstaller = installer
        updateCard = listener
        return updated.await()
    }

    /** Each card answered here, and how. */
    val answers = mutableListOf<Pair<String, Boolean>>()
    override suspend fun approve(cardId: String, forProject: Boolean) {
        answers += cardId to true
    }
    override suspend fun deny(cardId: String, reason: String?) {
        answers += cardId to false
    }

    var projectProblem: Exception? = null
    var projectWait: CompletableDeferred<Unit>? = null
    var created = 0
    override suspend fun createProjectWith(project: NewProject): ProjectRow {
        projectWait?.await()
        projectProblem?.let { throw it }
        created++
        return ProjectRow(project.name, project.name, false, null, null, null, null, null)
    }

    /** Each project put in the place of another. */
    val moved = mutableListOf<Pair<String, String>>()
    override suspend fun moveProject(projectId: String, target: String) {
        moved += projectId to target
    }

    /** The defaults take this long. */
    var defaultsWait: CompletableDeferred<Unit>? = null
    override suspend fun newChatDefaults(projectId: String) = defaults.also { defaultsWait?.await() }
    override suspend fun rememberChatChoice(projectId: String, settingId: String, value: String) {
        remembered += settingId to value
    }

    /** What the core keeps of messages not sent yet. */
    val drafts = mutableMapOf<DraftPlace, ChatDraft>()
    var draftsProblem: Exception? = null

    /** A save takes this long. */
    var draftsWait: CompletableDeferred<Unit>? = null
    override suspend fun drafts() = draftsProblem?.let { throw it } ?: drafts.values.toList()
    override suspend fun saveDraft(place: DraftPlace, text: String, attachments: List<String>, pick: DraftPick?) {
        draftsWait?.await()
        draftsProblem?.let { throw it }
        val files = attachments.map { AttachmentView(it, it, AttachmentKind.FILE, "", 1uL, null, null, null, null, null) }
        if (text.isBlank() && files.isEmpty()) drafts -= place else drafts[place] = ChatDraft(place, text, files, pick)
    }
    /** What dictation asked for. `append` comes from the microphone's thread. */
    val dictated: MutableList<String> = Collections.synchronizedList(mutableListOf())
    var appendProblem: Exception? = null

    /** False once the longest recording is reached. */
    var goesOn = true

    /** These take this long. */
    var beginWait: CompletableDeferred<Unit>? = null
    var discardWait: CompletableDeferred<Unit>? = null
    override suspend fun beginDictation(place: DraftPlace): String {
        dictated += "begin"
        beginWait?.await()
        return "r1"
    }
    override fun appendDictation(id: String, sound: ByteArray): Boolean {
        appendProblem?.let { throw it }
        dictated += "append ${sound.size}"
        return goesOn
    }
    override suspend fun finishDictation(id: String, send: Boolean) { dictated += "finish $id $send" }
    override suspend fun interruptDictation(id: String) { dictated += "interrupt $id" }
    override suspend fun retryDictation(id: String) { dictated += "retry $id" }
    override suspend fun discardDictation(id: String) {
        discardWait?.await()
        dictated += "discard $id"
    }
    override suspend fun downloadSpeechModel() { dictated += "download" }
    override suspend fun pauseSpeechModel() { dictated += "pause" }
    override suspend fun removeSpeechModel() { dictated += "remove" }

    /** What the user did here, as the core heard it: "here" or "left". */
    val presence = mutableListOf<String>()
    override fun userIsHere() { presence += "here" }
    override fun userLeft() { presence += "left" }

    /** Each device a notification waits for, until the test says it is time. */
    val asked = mutableListOf<String>()
    var time: CompletableDeferred<Boolean> = CompletableDeferred(true)
    override suspend fun timeToNotify(owner: String?): Boolean {
        asked += owner.orEmpty()
        return time.await()
    }
    var problem: Exception? = null
    override suspend fun connectDevices(keys: DeviceKeyStore, peersPath: String, deviceName: String, appVersion: String) = problem?.let { throw it } ?: ""
    override fun device(device: String): RemoteCore = remotes[device] ?: remote
    override fun subscribeActivity(window: WindowRequest, listener: ActivityListener) = WindowScreenSubscription(NoHandle)
    override fun subscribeDevices(listener: DevicesListener) = SilentSubscription().also { devices = listener }
    override fun subscribeDictation(listener: DictationListener) = SilentSubscription().also { dictation = listener }
    override fun subscribeGroup(listener: GroupListener) = SilentSubscription()
    lateinit var mcpServers: McpServersListener
    override fun subscribeMcpServers(listener: McpServersListener) = SilentSubscription().also { mcpServers = listener }
    override fun subscribeMemories(filter: MemoryFilter, listener: MemoryListener) = MemoryScreenSubscription(NoHandle)
    var mirrors: MirrorsListener? = null
    override fun subscribeFiles(listener: FilesListener) = SilentSubscription()
    override fun subscribeMirrors(listener: MirrorsListener) = SilentSubscription().also { mirrors = listener }
    override fun subscribeMirrorTranscript(chatId: String, window: WindowRequest, listener: TranscriptListener) = SilentWindow()
    override fun subscribePermissions(listener: PermissionsListener) = SilentSubscription()
    override fun subscribeProjects(listener: ProjectsListener) = SilentSubscription().also { projects = listener }
    override fun subscribeSettings(projectId: String?, listener: SettingsListener) = SilentSubscription().also { settings = listener }
}

internal object NoKeys : DeviceKeyStore {
    override fun load(name: String): ByteArray? = null
    override fun store(name: String, value: ByteArray) = Unit
}

/** The core's desk with nothing on it. The real one needs the core's library. */
internal object NoCards : CardDeskInterface {
    private val nothing = WaitingView(null, 0u, null)
    override fun update(places: List<WaitingPlace>, openChat: String?, devices: UInt) = nothing
    override fun view() = nothing
    override fun open() = nothing
    override fun putAway() = nothing
    override fun next() = nothing
    override fun answer(turn: ULong) = false
}

/** Never records: the test says what it hears. */
internal class FakeMicrophone : Microphone {
    /** It can't start, for this reason. */
    var problem: MicrophoneProblem? = null
    var stopWait: CompletableDeferred<Unit>? = null
    var listens = false
        private set
    var starts = 0
        private set
    private var sound: ((ByteArray, List<Float>) -> Unit)? = null
    private var ended: ((MicrophoneProblem) -> Unit)? = null

    override suspend fun start(sound: (ByteArray, List<Float>) -> Unit, ended: (MicrophoneProblem) -> Unit) {
        problem?.let { throw MicrophoneException(it) }
        check(!listens) { "started twice" }
        listens = true
        starts++
        this.sound = sound
        this.ended = ended
    }

    override suspend fun stop() {
        stopWait?.await()
        listens = false
    }

    fun say(bytes: Int = 2, vararg loud: Float) = sound!!(ByteArray(bytes), loud.toList())
    fun end(problem: MicrophoneProblem) = ended!!(problem)
}
