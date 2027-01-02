package app.aitvaras.android.session

import android.os.SystemClock
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.semantics.selected
import app.aitvaras.android.device.Microphone
import app.aitvaras.android.device.NoMicrophone
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.ui.chats.ChatOnDevice
import app.aitvaras.android.ui.chats.DeviceChats
import app.aitvaras.android.ui.chats.Reach
import app.aitvaras.android.ui.chats.byUse
import app.aitvaras.android.ui.chats.mergedChats
import app.aitvaras.android.ui.group
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_ffi.CardDesk
import uniffi.aitvaras_ffi.CardDeskInterface
import uniffi.aitvaras_ffi.CoreOptions
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_ffi.ScreenSubscription
import uniffi.aitvaras_ffi.WindowScreenSubscription
import uniffi.aitvaras_ffi.foldedStatus
import uniffi.aitvaras_ffi.projectStatus
import uniffi.aitvaras_viewmodels.AccessAsk
import uniffi.aitvaras_viewmodels.AccessRow
import uniffi.aitvaras_viewmodels.ActivityListener
import uniffi.aitvaras_viewmodels.ActivityPatch
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ApprovalsListener
import uniffi.aitvaras_viewmodels.ApprovalsPatch
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.ChatSignal
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsListener
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.CoreException
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.DeviceKeyStore
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceListener
import uniffi.aitvaras_viewmodels.DevicePatch
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesListener
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.DictationListener
import uniffi.aitvaras_viewmodels.DictationView
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.GrantRow
import uniffi.aitvaras_viewmodels.GroupListener
import uniffi.aitvaras_viewmodels.GroupPatch
import uniffi.aitvaras_viewmodels.GroupState
import uniffi.aitvaras_viewmodels.GroupView
import uniffi.aitvaras_viewmodels.HandoverChoice
import uniffi.aitvaras_viewmodels.KeyStoreException
import uniffi.aitvaras_viewmodels.McpServerInput
import uniffi.aitvaras_viewmodels.McpServerKind
import uniffi.aitvaras_viewmodels.McpServerRow
import uniffi.aitvaras_viewmodels.McpServersListener
import uniffi.aitvaras_viewmodels.McpServersPatch
import uniffi.aitvaras_viewmodels.MirroredChat
import uniffi.aitvaras_viewmodels.MirrorsListener
import uniffi.aitvaras_viewmodels.MirrorsPatch
import uniffi.aitvaras_viewmodels.NextStart
import uniffi.aitvaras_viewmodels.OpenException
import uniffi.aitvaras_viewmodels.PairingOffer
import uniffi.aitvaras_viewmodels.PermissionsListener
import uniffi.aitvaras_viewmodels.PermissionsPatch
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectStorage
import uniffi.aitvaras_viewmodels.ProjectStatus
import uniffi.aitvaras_viewmodels.ProjectsListener
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.QueuedMessage
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingsListener
import uniffi.aitvaras_viewmodels.SettingsPatch
import uniffi.aitvaras_viewmodels.SubchatSignal
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TurnAction
import uniffi.aitvaras_viewmodels.WaitingDevice
import uniffi.aitvaras_viewmodels.UndeliveredListener
import uniffi.aitvaras_viewmodels.UndeliveredRow
import uniffi.aitvaras_viewmodels.WorkerChoice
import uniffi.aitvaras_viewmodels.nextStart

/** The four places of the navigation bar (android.md, "Shape"). */
enum class Place { Chats, Memory, Activity, Settings }

/**
 * The open core and the screens the app shows. Used on the main thread only;
 * the core calls its listeners on its own threads, and [main] runs in order,
 * so batches arrive in order.
 */
class Session(
    val core: AitvarasCore, private val notifier: PhoneNotifier, val files: SharedFiles, private val main: CoroutineScope,
    cardDesk: () -> CardDeskInterface = ::CardDesk, microphone: Microphone = NoMicrophone,
    /** What a folded parent shows instead of its own status. The core decides, so every app shows the same. */
    val foldedStatus: (ChatSignal, List<SubchatSignal>) -> ProjectStatus? = ::foldedStatus,
    /** What a folded project shows at its icon, as above. */
    val projectStatus: (List<ChatSignal>) -> ProjectStatus? = ::projectStatus,
    /** What starts a chat by itself next, as above. */
    val nextStart: (TranscriptLive, List<ChatSummary>) -> NextStart? = ::nextStart,
    /** What the models' contexts hold, for the picker. */
    val contextSizes: ContextSizes = ContextSizes(),
    /** This copy's version, and what it updates itself with. */
    version: String = "", updateParts: UpdateParts? = null,
) {
    /** Cards of other chats over the open one. */
    val waiting = Waiting(main, cardDesk)
    private val held = HeldNews(main, core::timeToNotify, notifier::stayAwake)

    val projects = KeyedList<ProjectRow>()

    var group by mutableStateOf(GroupView(GroupState.Alone, emptyList(), false))
        private set

    /** The paired devices, in the core's order. */
    var devices by mutableStateOf<List<PairedDevice>>(emptyList())
        private set
    var devicesLoaded by mutableStateOf(false)
        private set

    /** Why this phone can't reach other devices, when it can't. */
    var devicesProblem by mutableStateOf<String?>(null)
        private set

    /** The last action that failed, in words for the user. */
    var lastError by mutableStateOf<String?>(null)

    var place by mutableStateOf(Place.Chats)
        private set
    var chat by mutableStateOf<OpenChat?>(null)
        private set

    fun show(place: Place) {
        wanted = null
        closeChat()
        endSearch()
        projectActions.close()
        settingsPage = null
        this.place = place
    }

    /** Opens a chat on [device], or without one the copy kept here. */
    fun open(device: PairedDevice?, id: String) {
        // The user went elsewhere: a pressed notification that waits must not take them away later.
        wanted = null
        if (chat?.id == id && chat?.device === device) return
        closeChat()
        try {
            chat = OpenChat(id, device, this, main)
        } catch (error: Exception) {
            lastError = error.words()
        }
    }

    fun open(row: ChatOnDevice) {
        open(if (row.copy) null else devices.firstOrNull { it.id == row.device } ?: return, row.chat.id)
    }

    /** Messages that aren't sent yet. */
    val drafts = Drafts(core, files, main) { lastError = it.words() }

    val dictation = Dictation(core, microphone, drafts, main, ::userSpeaks) { lastError = it.words() }

    private val cardInputs = mutableMapOf<Pair<String, String>, CardInputs>()

    /** What the user put into a card of [chat], by the card, or by the request that asked where it has none. */
    fun cardInputs(chat: String, request: String): CardInputs = cardInputs.getOrPut(chat to request) { CardInputs() }

    private val panelMemories = mutableMapOf<String, PanelMemory>()

    /** How the running turn of [chat] shows its panel, also while the chat is closed. */
    fun panelMemory(chat: String): PanelMemory = panelMemories.getOrPut(chat) { PanelMemory() }

    /** The first warning on local models, until the user has read it on this phone. The core remembers that. */
    var showsLocalModelWarning by mutableStateOf(false)
        private set

    fun readLocalModelWarning() {
        showsLocalModelWarning = false
        act { core.localModelWarningRead() }
    }

    /** Chats with a message on its way, also while they are closed: reopened, they don't send it again. */
    val sending = mutableStateMapOf<String, Unit>()
    var startingChat by mutableStateOf(false)

    /** Answers "Catch-up over budget". Cancel puts the waiting message back into the editor; its files stay on the device (#356). */
    fun answerHandover(device: PairedDevice, chat: String, live: TranscriptLive, choice: HandoverChoice) {
        val waiting = waitingMessage(live)
        act {
            device.core.turnAction(chat, TurnAction.Handover(choice))
            if (choice != HandoverChoice.CANCEL || waiting == null) return@act
            if (waiting.text.isNotEmpty()) drafts[DraftPlace.Chat(chat)].prepend(waiting.text)
            filesStayed(waiting.files, device.row.name)?.let { lastError = it }
        }
    }

    /** After Android ended the app: the chat that was open, and what the new one was written for. The texts are in the core. */
    fun restore(saved: SavedPlace) {
        saved.newPick?.let {
            drafts[it.place].pick = it
            newPlace = it.place
        }
        openWhenKnown(saved.device ?: return, saved.chat ?: return)
    }

    /** Other devices' chats kept on this phone, read-only. */
    val copies = KeyedList<MirroredChat>()

    fun copy(chat: String): MirroredChat? = copies.rows.firstOrNull { it.chat.id == chat }

    /** The commands of the device that has a chat, also for a copy of it. */
    fun commandsOf(device: String): Commands? = devices.firstOrNull { it.id == device }?.commands

    val OpenChat.commands: Commands? get() = device?.commands ?: copy(id)?.let { commandsOf(it.owner) }

    /** The terminal of the open chat, while one shows. A copy starts none, but keeps what its device ran when it went away. */
    val terminal: Triple<Commands, String, CommandPanel>?
        get() {
            val chat = chat ?: return null
            val commands = chat.commands ?: return null
            return commands.panels[chat.id]?.let { Triple(commands, chat.id, it) }
        }

    /** The Changes page that was opened last. */
    private var lastChanges by mutableStateOf<Changes?>(null)
    private var showsChanges by mutableStateOf(false)

    /** The Changes page of the open chat, while it shows. */
    val changes: Changes? get() = lastChanges?.takeIf { showsChanges && it.chat == chat?.id }

    /** Git projects' chats have changes. A copy has none. */
    fun hasChanges(chat: OpenChat) =
        chat.device != null && projects.rows.firstOrNull { it.id == chat.summary?.projectId }?.storage == ProjectStorage.Git

    /** The same chat's page goes on where it was. */
    fun openChanges(chat: OpenChat) {
        val device = chat.device ?: return
        if (lastChanges?.let { it.chat == chat.id && it.device === device } != true) lastChanges = Changes(chat.id, device, this)
        showsChanges = true
    }

    fun closeChanges() {
        showsChanges = false
    }

    /** Every chat this phone can show, newest first. */
    val allChats: List<ChatOnDevice>
        get() = mergedChats(devices.map { DeviceChats(it.id, it.row.name, it.chats.rows, it.reach, it.awayWords) }, copies.rows)

    /** The search over all chats, while it is open. It stays under a chat opened from it. */
    var search by mutableStateOf<ChatFinder?>(null)
        private set

    fun startSearch() {
        search = ChatFinder(null, main) { core.searchChats(it) }
    }

    fun endSearch() {
        search = null
    }

    /**
     * Keeps the open chat readable: the copy while its device is away, the
     * chat itself once the device is back. A phone's connection drops for a
     * moment all the time, so it waits before it goes to the copy.
     */
    private fun followChat() {
        val open = chat ?: return
        // A device that took its permission back counts as one that is away (#464).
        val live = devices.firstOrNull { it.isCurrent && it.chat(open.id) != null }
        if (open.device == null) {
            if (live != null) reopen(live)
        } else if (!open.device.isCurrent) main.launch {
            delay(AWAY_MS)
            if (chat === open && !open.device.isCurrent && copy(open.id) != null) reopen(null)
        }
    }

    /** The same chat from elsewhere; an open search in it goes on. */
    private fun reopen(device: PairedDevice?) {
        val before = chat ?: return
        open(device, before.id)
        if (before.finds) chat?.find(before.finder.query, before.finder.options, before.finder.selected)
    }

    fun closeChat() {
        val closing = chat ?: return
        chat = null
        closeChanges()
        drafts.flush()
        main.launch { closing.close() }
    }

    val settings = KeyedList<SettingRow>()

    /** The "Always allow" grants, on every device. */
    val grants = KeyedList<GrantRow>()

    /** The MCP servers, the same on every device. */
    val servers = KeyedList<McpServerRow>()
    val projectActions = ProjectActions(this, main)
    val activityClearing = ActivityClearing(this)
    val updates = Updates(this, version, updateParts)

    /** From a device that runs a newer version: to the button that ends it. */
    fun updateThisPhone(page: String) {
        show(Place.Settings)
        settingsPage = page
        updates.check()
    }

    /** A chat the user is about to move to another device. */
    var moving by mutableStateOf<MoveRequest?>(null)

    fun moveTargets(from: PairedDevice): List<PairedDevice> = devices.filter { it !== from && it.takesChats }

    /** Opens the moved chat on its new device as soon as its row is there. */
    fun follow(move: MoveRequest) = main.launch {
        repeat(100) {
            if (move.to.chat(move.chat.id) != null) {
                if (chat?.id == move.chat.id) open(move.to, move.chat.id)
                return@launch
            }
            delay(100)
        }
    }

    val memories = Memories(core, main)
    private var activitySubscription: WindowScreenSubscription? = null
    val activity = ActivityLog { activitySubscription?.setWindow(it) }

    /** The log of another device, while the Activity page shows it. */
    var deviceLog by mutableStateOf<DeviceLog?>(null)
        private set

    /** Shows the log of [device], or with null only this phone's. */
    fun showLog(device: PairedDevice?) {
        val old = deviceLog
        if (old?.device === device) return
        deviceLog = device?.let { DeviceLog(it, ::deliver) }
        if (old != null) main.launch { old.close() }
    }

    /** What waits for the user on any device, with the device that asks. */
    /** Messages that can't reach their chat any more (pages.md, "Activity"). */
    var undelivered by mutableStateOf<List<UndeliveredRow>>(emptyList())
        private set

    fun deleteUndelivered(id: String) = act { core.deleteUndelivered(id) }

    val approvals: List<WaitingCard> get() = devices.flatMap { device -> device.waitingCards.map { WaitingCard(device, it) } }

    /** The link this phone shows to add a device. A one-time secret, so only in memory. */
    var pairingOffer by mutableStateOf<PairingOffer?>(null)
        private set

    /** Call it after the user's check. */
    suspend fun showPairingCode() {
        pairingOffer = core.openPairing()
    }

    fun hidePairingCode() {
        pairingOffer = null
        core.closePairing()
    }

    /** Devices this phone can let in. */
    val devicesToLetIn: List<WaitingDevice> get() = group.waiting.filter { it.canApprove }

    /** Devices that ask to use another one (D35), where that one says this phone can answer. */
    val accessAsks: List<AccessRequest>
        get() = devices.filter { it.isOnline }.flatMap { device -> device.asks.map { (row, askedMs) -> AccessRequest(device, row, askedMs) } }

    /** The page of Settings that is open; none shows the list. */
    private var openSettingsPage by mutableStateOf<String?>(null)
    var settingsPage: String?
        get() = openSettingsPage
        set(page) = openSettings(page)

    /** The setting a search led to, on the page that is open. */
    var markedSetting by mutableStateOf<String?>(null)
        private set

    fun openSettings(page: String?, marked: String? = null) {
        openSettingsPage = page
        markedSetting = marked
    }

    /** Opens a device's page, where its access switch is. */
    fun showDevice(device: PairedDevice) {
        leaveNewChat()
        show(Place.Settings)
        settingsPage = device.id
    }

    /** Opens the device's page and adds an agent there, whose row then has the sign-in. */
    fun addAgent(device: PairedDevice) {
        showDevice(device)
        openSettings(device.id, ADD_AGENT)
    }

    /** The new chat being written, while its screen is open. */
    var newChat by mutableStateOf<NewChat?>(null)
        private set

    /** Where the last new chat was written. */
    internal var newPlace: DraftPlace.NewChat? = null

    /** What the text of the new chat was written for. */
    val newPick get() = newPlace?.takeIf(drafts::waits)?.let { drafts[it].pick }

    /** Without a [project] it goes on with what is written already, or starts on the project used last. */
    fun startNewChat(project: String? = null) {
        wanted = null
        val rows = byUse(projects.rows, allChats)
        val row = rows.firstOrNull { it.id == project } ?: rows.firstOrNull { it.newChatPlace == newPlace && drafts.waits(it.newChatPlace) }
            ?: rows.firstOrNull { drafts.waits(it.newChatPlace) } ?: rows.firstOrNull() ?: return
        newChat = drafts[row.newChatPlace].chat?.takeIf { it.goesOn }?.also { it.readDefaults() } ?: NewChat(this, row)
        newPlace = row.newChatPlace
    }

    fun leaveNewChat() {
        newChat = null
        drafts.flush()
    }

    /** The user's answer in the dialog: the chat's device deletes it, with its copies everywhere. Whoever looked at it gets a new chat in its project. */
    fun delete(device: PairedDevice, chat: ChatSummary, stop: Boolean) = act {
        device.core.deleteChat(chat.id, stop)
        if (this.chat?.id == chat.id) {
            closeChat()
            startNewChat(chat.projectId)
        }
    }

    /** Writes a new subchat of [chat], which is on [device]. Back leads to [chat] when it was open. */
    fun startNewSubchat(device: PairedDevice, chat: ChatSummary) {
        val project = projects.rows.firstOrNull { it.id == chat.projectId } ?: device.project(chat.projectId) ?: return
        val from = this.chat?.takeIf { it.id == chat.id }
        closeChat()
        newChat = drafts[DraftPlace.NewSubchat(chat.id)].chat?.takeIf { it.goesOn && it.device === device } ?: NewChat(this, project, NewChat.Parent(device, chat))
        newChat?.backTo = from?.id
    }

    /** The user goes back from the start page. */
    fun backFromNewChat() {
        val left = newChat
        leaveNewChat()
        left?.backTo?.let { open(left.device, it) }
    }

    /** Stops [chat] and all of its subchats, and says which devices it couldn't reach. */
    fun stopAll(device: PairedDevice, chat: String) = act {
        notStopped(device.core.stopAll(chat))?.let { lastError = it }
    }

    /** Whether [chat] may start without the user (composer.md, "Starts by itself"). Off is what Stop does to a chat that runs no turn. */
    fun setStartsByItself(device: PairedDevice, chat: String, on: Boolean) = act {
        if (on) device.core.turnAction(chat, TurnAction.Resume) else device.core.stopChat(chat)
    }

    /** The device a subchat may start on, by the id on its card. [here] is the parent's. */
    fun startsOn(here: PairedDevice, id: String): PairedDevice? = devices.firstOrNull { it.id == id } ?: here.takeIf { id == "local" }

    /** Opens a chat known only by its id. */
    fun openChat(id: String) {
        val row = allChats.firstOrNull { it.chat.id == id }
        if (row == null) lastError = "That chat isn't on this phone, and its device can't be reached." else open(row)
    }

    /** Adds a hosted MCP server, on in one project or in all. The devices that run chats connect to it. */
    suspend fun addServer(name: String, address: String, project: String?) {
        val server = core.addMcpServer(McpServerInput(name, McpServerKind.HTTP, address, emptyList(), emptyList(), runsLocallyOnly = false, allProjects = project == null))
        if (project != null) core.setMcpServerOn(server, project, true)
    }

    fun set(setting: SettingRow, json: String) = act { core.setSetting(setting.id, null, json) }

    private val subscriptions = mutableListOf<ScreenSubscription>()

    /** This phone's files from and for the other devices. */
    val ownFiles = DeviceFiles({ work -> deliver { work() } }, notifier::fileArrives)
    val fileActions = FileActions(this, files)

    fun showThisPhone() {
        leaveNewChat()
        show(Place.Settings)
        settingsPage = PHONE_PAGE
    }

    init {
        subscriptions += core.subscribeFiles(ownFiles)
        subscriptions += core.subscribeSettings(null, object : SettingsListener {
            override fun onPatches(patches: List<SettingsPatch>) = deliver { settings.apply(patches.map { it.edit() }) }
        })
        subscriptions += core.subscribePermissions(object : PermissionsListener {
            override fun onPatches(patches: List<PermissionsPatch>) = deliver { grants.apply(patches.map { it.edit() }) }
        })
        subscriptions += core.subscribeMcpServers(object : McpServersListener {
            override fun onPatches(patches: List<McpServersPatch>) = deliver { servers.apply(patches.map { it.edit() }) }
        })
        activitySubscription = core.subscribeActivity(ActivityLog.tail, object : ActivityListener {
            override fun onPatches(patches: List<ActivityPatch>) = deliver { activity.apply(patches) }
        })
        subscriptions += core.subscribeProjects(object : ProjectsListener {
            override fun onPatches(patches: List<ProjectsPatch>) = deliver { projects.apply(patches.map { it.edit() }) }
        })
        subscriptions += core.subscribeUndelivered(object : UndeliveredListener {
            override fun onUndelivered(messages: List<UndeliveredRow>) = deliver { undelivered = messages }
        })
        subscriptions += core.subscribeMirrors(object : MirrorsListener {
            override fun onPatches(patches: List<MirrorsPatch>) = deliver {
                copies.apply(patches.map { it.edit() })
                followChat()
            }
        })
        subscriptions += core.subscribeDictation(object : DictationListener {
            override fun onDictation(view: DictationView) = deliver { dictation.apply(view) }
        })
        act(quiet = true) { showsLocalModelWarning = core.localModelWarningUnread() }
    }

    /** Whether the app is on screen. Nothing is news about the chat the user looks at. */
    var inFront = false

    private fun tell(device: PairedDevice, change: ChatNews) {
        followChat()
        for (chat in change.settled) {
            held.settle(device.id, chat)
            notifier.withdraw(device.id, chat)
        }
        // Whoever opens the app sees how things stand.
        if (!notifies || (change.standing && inFront)) return
        for (chat in change.news) if (!looksAt(chat.id)) held.post(device.id, chat.id) {
            // Much can have changed while it waited.
            if (notifies && device in devices && !looksAt(chat.id)) notifier.post(device.id, device.row.name, chat, quietIfShown = change.standing)
        }
    }

    private val notifies get() = settings.rows.firstOrNull { it.id == "device.notifications" }?.let { SettingValues.bool(it.valueJson) } ?: true

    private fun looksAt(chat: String) = inFront && this.chat?.id == chat

    private var toldHere = 0L

    /** The user did something in the app, which is in front (D41). The core counts a minute, so every few seconds is enough. */
    fun userIsHere(now: Long = SystemClock.elapsedRealtime()) {
        if (toldHere != 0L && now - toldHere in 0 until HERE_EVERY_MS) return
        toldHere = now
        left = false
        core.userIsHere()
    }

    fun userIsHereNow() = userIsHere()

    private var left = false

    /** Into this phone. Not once they left: the microphone hears a little more until the app is off the screen. */
    private fun userSpeaks() {
        if (!left) userIsHere()
    }

    /** Another app is in front, or the screen is dark. */
    fun userLeft() {
        toldHere = 0L
        left = true
        core.userLeft()
    }

    /** A chat to open once its device has been read from the core (a tapped notification). */
    private var wanted: Pair<String, String>? = null

    /** Whether the list of paired devices has been read. */
    private var knowsDevices by mutableStateOf(false)

    /**
     * Whether to stay connected in the background: with a device to hear from, unless the user switched it off. Null
     * until that is known, also while the device key can't be read: that may pass, and must not switch it off for good.
     */
    val staysConnected: Boolean?
        get() = when {
            !settings.hasLoaded -> null
            settings.rows.firstOrNull { it.id == STAY_CONNECTED }?.let { SettingValues.bool(it.valueJson) } == false -> false
            devicesProblem != null || !knowsDevices -> null
            else -> devices.isNotEmpty()
        }

    /** The app is off the screen: its devices send only what can become a notification. */
    fun rest(resting: Boolean) = core.setResting(resting)

    /** Asks the devices for news now. */
    suspend fun look() {
        try {
            core.lookForDevices()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // Nothing to tell: the devices show as offline.
        }
    }

    fun openActivity() {
        leaveNewChat()
        show(Place.Activity)
    }

    fun openWhenKnown(device: String, chat: String) {
        wanted = device to chat
        openWanted()
    }

    private fun openWanted() {
        val (device, chat) = wanted ?: return
        open(devices.firstOrNull { it.id == device } ?: return, chat)
        wanted = null
        leaveNewChat()
        held.settle(device, chat)
        notifier.withdraw(device, chat)
    }

    private fun deliver(work: () -> Unit) {
        main.launch { work() }
    }

    /** Connecting, or connected. */
    private var connects = false

    /** Said where the devices would be; the app tries again when the user comes back to it. */
    fun cantConnect(error: Exception) {
        devicesProblem = error.words()
    }

    /** Reads the device key and connects to the paired devices. After a failure it can be called again. */
    suspend fun connect(keys: DeviceKeyStore, peers: File, name: String, version: String) {
        if (connects) return
        connects = true
        try {
            core.connectDevices(keys, peers.path, name, version)
        } catch (error: Exception) {
            cantConnect(error)
            connects = false
            return
        }
        devicesProblem = null
        followsWaiting = main.launch {
            launch { snapshotFlow { waitingSource }.collect { waiting.update(it) } }
            snapshotFlow { number }.collect(notifier::number)
        }
        subscriptions += core.subscribeGroup(object : GroupListener {
            override fun onPatches(patches: List<GroupPatch>) = deliver {
                val before = group.waiting
                for (patch in patches) if (patch is GroupPatch.Reset) group = patch.group
                // Answered, here or on another device.
                for (device in before) if (group.waiting.none { it.id == device.id }) notifier.withdrawWaiting(device.id)
                if (!group.pairingOpen) pairingOffer = null
            }
        })
        subscriptions += core.subscribeDevices(object : DevicesListener {
            override fun onPatches(patches: List<DevicesPatch>) = deliver {
                for (patch in patches) if (patch is DevicesPatch.Reset) show(patch.devices)
            }
        })
    }

    private fun show(rows: List<DeviceRow>) {
        knowsDevices = true
        val known = devices.associateBy { it.row.id }
        val gone = known.keys - rows.map { it.id }.toSet()
        devices = rows.mapNotNull { row ->
            known[row.id]?.also { it.row = row }
                ?: runCatching { PairedDevice(core.device(row.id), row, main, { before, now ->
                    if (before == null) notifier.withdrawEndedAsks(row.id, now) else for (asker in before - now) notifier.withdrawAsk(row.id, asker)
                }, { lastError = it.words() }, ::tell) }
                    .onFailure { lastError = (it as? Exception)?.words() }
                    .getOrNull()
        }
        devicesLoaded = true
        newChat?.findDevice()
        openWanted()
        if (chat?.device?.row?.id in gone) closeChat()
        if (deviceLog?.device?.id in gone) showLog(null)
        chat?.followSubchats()
        waiting.chats.follow(devices)
        followChat()
        for (id in gone) {
            for ((asker, _) in known.getValue(id).asks) notifier.withdrawAsk(id, asker.device)
            main.launch { known.getValue(id).close() }
        }
    }

    /** The user chose these for a chat of [project]: its next new chat starts with them. */
    suspend fun remember(project: String, agent: ChatAgent? = null, model: String? = null, effort: String? = null, mode: ChatMode? = null, account: String? = null) {
        // The mode of a chat on a local model isn't for the project's other chats; the device that runs it keeps it.
        for ((setting, value) in Choices.values(agent, model, effort, mode.takeUnless { agent == ChatAgent.PI }, account)) core.rememberChatChoice(project, setting, value)
    }

    /** What the user picked for a chat that runs. What a subchat runs on is for its own task, as on the Mac. */
    suspend fun remember(row: ChatSummary, agent: ChatAgent? = null, model: String? = null, effort: String? = null, account: String? = null) {
        if (row.parent == null) remember(row.projectId, agent, model, effort, account = account)
    }

    /** Full access without a limit is for one chat: the next new one starts in the mode chosen before. */
    suspend fun forgetFullAccess(project: String) = core.rememberChatChoice(project, "chats.mode", "")

    /** Runs an action and says so when it fails. A [quiet] one is nothing the user asked for, so nobody waits for an answer. */
    /** For what the core says on a thread of its own. */
    fun onMain(work: () -> Unit) {
        main.launch { work() }
    }

    fun act(quiet: Boolean = false, work: suspend () -> Unit) {
        main.launch {
            try {
                work()
            } catch (error: kotlinx.coroutines.CancellationException) {
                throw error
            } catch (error: Exception) {
                if (!quiet) lastError = error.words()
            }
        }
    }

    private var followsWaiting: Job? = null

    /** On the icon. It is a notification on a phone, so it goes with them. */
    private val number get() = if (notifies) waiting.view.number.toInt() else 0

    fun showNumber() = notifier.number(number)

    suspend fun close() {
        followsWaiting?.cancel()
        chat?.close()
        waiting.chats.close()
        dictation.close()
        drafts.close()
        memories.close()
        activitySubscription?.end()
        deviceLog?.close()
        for (device in devices) device.close()
        for (subscription in subscriptions) subscription.end()
        core.shutdown()
    }

    companion object {
        /** Settings > This phone. */
        const val PHONE_PAGE = "phone"

        private const val AWAY_MS = 4_000L
        private const val HERE_EVERY_MS = 5_000L
        /** Not a setting: the page opens with "Add an agent" on it. */
        const val ADD_AGENT = "agent.add"
        const val STAY_CONNECTED = "device.stayConnected"

        /** "Couldn't reach Home server and Laptop. Subchats there may still run." */
        fun notStopped(devices: List<String>): String? = when (devices.size) {
            0 -> null
            1 -> devices[0]
            2 -> "${devices[0]} and ${devices[1]}"
            else -> devices.dropLast(1).joinToString(", ") + ", and ${devices.last()}"
        }?.let { "Couldn't reach $it. Subchats there may still run." }

        /** The message the card is about. */
        fun waitingMessage(live: TranscriptLive): QueuedMessage? =
            live.handover?.card?.queued?.let { id -> live.queue.firstOrNull { it.id == id } }

        /** The editor got a message back from [device], but not its files. */
        fun filesStayed(files: UInt, device: String): String? = when (files) {
            0u -> null
            1u -> "The message's file stayed on $device. Add it again to send it."
            else -> "The message's $files files stayed on $device. Add them again to send them."
        }

        /** What was typed since stays, below. */
        fun putBack(text: String, draft: String) = if (text.isEmpty() || draft.isEmpty()) text + draft else "$text\n$draft"

        /** Opens the core. It blocks while the database migrates, so it runs off the main thread. */
        suspend fun open(
            database: File, notifier: PhoneNotifier, files: SharedFiles, microphone: Microphone, speechEngine: File?, contextSizes: ContextSizes, main: CoroutineScope,
            version: String, updateParts: UpdateParts,
        ): Session {
            val core = withContext(Dispatchers.IO) {
                database.parentFile?.mkdirs()
                files.clear()
                // No agents on the phone until the Android spike (#110).
                AitvarasCore.open(CoreOptions(database.path, null, agentsEnabled = false, speechEngine = speechEngine?.path), notifier)
            }
            return over(core) { Session(core, notifier, files, main, microphone = microphone, contextSizes = contextSizes, version = version, updateParts = updateParts) }.also { it.drafts.begin() }
        }

        /** Whatever fails once the core is open closes it: else the next try finds the data in use. */
        internal suspend fun over(core: AitvarasCore, screens: () -> Session): Session =
            try {
                screens()
            } catch (error: Exception) {
                withContext(NonCancellable) { runCatching { core.shutdown() } }
                throw error
            }
    }
}

/** What a restart by Android must not lose, next to the drafts. */
data class SavedPlace(val device: String?, val chat: String?, val newPick: SavedPick? = null)

/** An approval card and the device it waits on. */
data class WaitingCard(val device: PairedDevice, val card: ApprovalCardView)

/** A chat about to move from one device to another. */
class MoveRequest(val chat: ChatSummary, val from: PairedDevice, val to: PairedDevice)

/** [row] asked to use [device] at [askedMs]; an answer counts only for that request. */
data class AccessRequest(val device: PairedDevice, val row: AccessRow, val askedMs: ULong)

/** A paired device and the screens it serves over the mesh. */
class PairedDevice(
    val core: RemoteCore, row: DeviceRow, private val main: CoroutineScope,
    /** Who asked before, null for the device's first page, and who asks now. */
    private val asksChanged: (Set<String>?, Set<String>) -> Unit = { _, _ -> }, private val report: (Exception) -> Unit = {},
    private val tell: (PairedDevice, ChatNews) -> Unit,
) {
    private var shownRow by mutableStateOf(row)
    var row: DeviceRow
        get() = shownRow
        set(new) {
            shownRow = new
            commands.follow(new.name, reach)
        }
    val id get() = row.id

    /** What the user runs there from its chats (D43). */
    val commands = Commands(core, main, row.name) { report(it) }

    /** The pictures of its chats that are on this phone. */
    val pictures = Pictures(main)
    val chats = KeyedList<ChatSummary>()
    val approvals = KeyedList<ApprovalCardView>()
    val settings = KeyedList<SettingRow>()
    val projects = KeyedList<ProjectRow>()
    var details by mutableStateOf<DeviceDetails?>(null)
        private set

    fun chat(id: String): ChatSummary? = chats.rows.firstOrNull { it.id == id }

    /**
     * What the CLI of a chat's [account] lists there, never another account's; [account] is null for the agent's main
     * one. The agent's list where the device named no accounts.
     */
    fun models(agent: ChatAgent?, account: String?): List<ChatModel> {
        val all = details?.accounts.orEmpty()
        if (agent == null) return emptyList()
        if (all.isEmpty()) return runCatching { core.agentModels(agent) }.getOrDefault(emptyList())
        return all.firstOrNull { it.id == (account ?: agent.id) }?.models.orEmpty()
    }

    /** The project as that device has it, with its folder there. */
    fun project(id: String): ProjectRow? = projects.rows.firstOrNull { it.id == id }

    private var signIns: SignIns? = null
    fun signIns(session: Session) = signIns ?: SignIns(session, this).also { signIns = it }

    val isOnline get() = row.link == DeviceLink.ONLINE

    /** Nothing there can run a chat: no agent is set up, and no local model may run. Not said before the device told. */
    val needsAgent get() = takesChats && details?.let { it.accounts.isEmpty() && !(LocalModels.only(it) && LocalModels.mayRun(it.modelServers)) } == true

    /** Who asks to use it and can be answered here, with when they asked. */
    val asks: List<Pair<AccessRow, ULong>>
        get() = details?.access.orEmpty().mapNotNull { row -> (row.ask as? AccessAsk.Waits)?.takeIf { row.canAllow }?.let { row to it.askedMs } }

    /** It says that this phone may not use it (D35). Its page can say so a moment before its row does. */
    val isBlocked get() = (row.mayUse ?: details?.mayUse) == false

    /** This phone may run chats there now. */
    val takesChats get() = isOnline && !isBlocked

    val reach get() = Reach.of(row.link, row.mayUse ?: details?.mayUse)

    /** Why this phone sees nothing new of it, while it doesn't. */
    val awayWords: String get() = awayWords(row.name)

    /** A copy knows its device's [name] also before the device has told it. */
    fun awayWords(name: String) = when {
        row.link == DeviceLink.CONNECTING -> "Connecting to $name…"
        row.link == DeviceLink.UPDATE_NEEDED -> if (row.newer) "This phone needs an update to sync with $name" else "$name needs an update"
        row.link == DeviceLink.ONLINE -> "$name doesn't allow this phone"
        else -> "$name is offline"
    }

    /** Its chats and cards here are what it shows now, not what it sent last. */
    val isCurrent get() = reach == Reach.CURRENT

    /** Its waiting cards, as far as this phone may see them. */
    val waitingCards: List<ApprovalCardView> get() = Reach.waiting(approvals.rows, row.mayUse ?: details?.mayUse)

    /** What waits there and what arrived there, if this phone may use it. */
    val files = DeviceFiles({ work -> main.launch { work() } })

    private val subscriptions = listOf(
        core.subscribeFiles(files),
        core.subscribeDevice(object : DeviceListener {
            override fun onPatches(patches: List<DevicePatch>) {
                main.launch {
                    val before = details?.let { asks.map { it.first.device }.toSet() }
                    for (patch in patches) if (patch is DevicePatch.Reset) details = patch.details
                    commands.follow(row.name, reach)
                    // Answered, here or on another device, or it ended.
                    val now = asks.map { it.first.device }.toSet()
                    if (details != null && before != now) asksChanged(before, now)
                }
            }
        }),
        core.subscribeSettings(object : SettingsListener {
            override fun onPatches(patches: List<SettingsPatch>) {
                main.launch { settings.apply(patches.map { it.edit() }) }
            }
        }),
        core.subscribeChats(object : ChatsListener {
            override fun onPatches(patches: List<ChatsPatch>) {
                main.launch {
                    val known = chats.hasLoaded
                    val before = chats.rows
                    chats.apply(patches.map { it.edit() })
                    tell(this@PairedDevice, if (known) ChatNews.between(before, chats.rows) else ChatNews.standing(chats.rows))
                }
            }
        }),
        core.subscribeProjects(object : ProjectsListener {
            override fun onPatches(patches: List<ProjectsPatch>) {
                main.launch { projects.apply(patches.map { it.edit() }) }
            }
        }),
        core.subscribeApprovals(object : ApprovalsListener {
            override fun onPatches(patches: List<ApprovalsPatch>) {
                main.launch { approvals.apply(patches.map { it.edit() }) }
            }
        }),
    )

    init {
        commands.follow(row.name, reach)
    }

    suspend fun close() {
        commands.close()
        for (subscription in subscriptions) subscription.end()
    }
}

/** The core's errors carry a sentence written for the user. */
fun Throwable.words(): String = when (this) {
    is CoreException.NotFound -> text
    is CoreException.AlreadyDecided -> text
    is CoreException.Invalid -> text
    is CoreException.Storage -> text
    is CoreException.Unreachable -> text
    is CoreException.NotAllowed -> text
    is CoreException.GitStateChanged -> text
    is OpenException.AlreadyRunning -> text
    is OpenException.NewerData -> text
    is OpenException.NoBackup -> text
    is OpenException.UpdateFailed -> text
    is OpenException.Failed -> text
    is KeyStoreException.Unavailable -> text
    // A panic of the core or a mistake of the app: its text may quote what it was working on.
    is uniffi.aitvaras_ffi.InternalException, is uniffi.aitvaras_viewmodels.InternalException, is RuntimeException -> SOMETHING_WENT_WRONG
    else -> "That didn't work (${message ?: javaClass.simpleName})."
}
