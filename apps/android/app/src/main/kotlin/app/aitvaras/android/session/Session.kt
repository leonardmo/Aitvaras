package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_ffi.CoreOptions
import uniffi.aitvaras_ffi.NotificationSink
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_ffi.ScreenSubscription
import uniffi.aitvaras_ffi.WindowScreenSubscription
import uniffi.aitvaras_viewmodels.ActivityListener
import uniffi.aitvaras_viewmodels.ActivityPatch
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ApprovalsListener
import uniffi.aitvaras_viewmodels.ApprovalsPatch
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
import uniffi.aitvaras_viewmodels.GrantRow
import uniffi.aitvaras_viewmodels.GroupListener
import uniffi.aitvaras_viewmodels.GroupPatch
import uniffi.aitvaras_viewmodels.GroupState
import uniffi.aitvaras_viewmodels.GroupView
import uniffi.aitvaras_viewmodels.KeyStoreException
import uniffi.aitvaras_viewmodels.OpenException
import uniffi.aitvaras_viewmodels.PermissionsListener
import uniffi.aitvaras_viewmodels.PermissionsPatch
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsListener
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingsListener
import uniffi.aitvaras_viewmodels.SettingsPatch
import uniffi.aitvaras_viewmodels.WaitingDevice

/** The four places of the navigation bar (android.md, "Shape"). */
enum class Place { Chats, Memory, Activity, Settings }

/**
 * The open core and the screens the app shows. Used on the main thread only;
 * the core calls its listeners on its own threads, and [main] runs in order,
 * so batches arrive in order.
 */
class Session(val core: AitvarasCore, private val main: CoroutineScope) {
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
        closeChat()
        settingsPage = null
        this.place = place
    }

    fun open(device: PairedDevice, id: String) {
        if (chat?.id == id && chat?.device === device) return
        closeChat()
        try {
            chat = OpenChat(id, device, main)
        } catch (error: Exception) {
            lastError = error.words()
        }
    }

    fun closeChat() {
        val closing = chat ?: return
        chat = null
        main.launch { closing.close() }
    }

    val settings = KeyedList<SettingRow>()

    /** The "Always allow" grants, on every device. */
    val grants = KeyedList<GrantRow>()
    val memories = Memories(core, main)
    private var activitySubscription: WindowScreenSubscription? = null
    val activity = ActivityLog { activitySubscription?.setWindow(it) }

    /** What waits for the user on any device, with the device that asks. */
    val approvals: List<WaitingCard> get() = devices.flatMap { device -> device.approvals.rows.map { WaitingCard(device, it) } }

    /** Devices this phone can let in. */
    val devicesToLetIn: List<WaitingDevice> get() = group.waiting.filter { it.canApprove }

    /** The page of Settings that is open; none shows the list. */
    var settingsPage by mutableStateOf<String?>(null)

    /** Opens a device's page, where its access switch is. */
    fun showDevice(device: PairedDevice) {
        leaveNewChat()
        show(Place.Settings)
        settingsPage = device.id
    }

    /** The new chat being written, while its screen is open. */
    var newChat by mutableStateOf<NewChat?>(null)
        private set

    fun startNewChat(project: String? = null) {
        val row = projects.rows.firstOrNull { it.id == project } ?: projects.rows.firstOrNull { it.isGeneral } ?: projects.rows.firstOrNull() ?: return
        newChat = NewChat(this, row)
    }

    fun leaveNewChat() {
        newChat = null
    }

    fun set(setting: SettingRow, json: String) = act { core.setSetting(setting.id, null, json) }

    private val subscriptions = mutableListOf<ScreenSubscription>()

    init {
        subscriptions += core.subscribeSettings(null, object : SettingsListener {
            override fun onPatches(patches: List<SettingsPatch>) = deliver { settings.apply(patches.map { it.edit() }) }
        })
        subscriptions += core.subscribePermissions(object : PermissionsListener {
            override fun onPatches(patches: List<PermissionsPatch>) = deliver { grants.apply(patches.map { it.edit() }) }
        })
        activitySubscription = core.subscribeActivity(ActivityLog.tail, object : ActivityListener {
            override fun onPatches(patches: List<ActivityPatch>) = deliver { activity.apply(patches) }
        })
        subscriptions += core.subscribeProjects(object : ProjectsListener {
            override fun onPatches(patches: List<ProjectsPatch>) = deliver { projects.apply(patches.map { it.edit() }) }
        })
    }

    private fun deliver(work: () -> Unit) {
        main.launch { work() }
    }

    /** Reads the device key and connects to the paired devices. */
    suspend fun connect(keys: DeviceKeyStore, peers: File, name: String, version: String) {
        try {
            core.connectDevices(keys, peers.path, name, version)
        } catch (error: Exception) {
            devicesProblem = error.words()
            return
        }
        devicesProblem = null
        subscriptions += core.subscribeGroup(object : GroupListener {
            override fun onPatches(patches: List<GroupPatch>) = deliver {
                for (patch in patches) if (patch is GroupPatch.Reset) group = patch.group
            }
        })
        subscriptions += core.subscribeDevices(object : DevicesListener {
            override fun onPatches(patches: List<DevicesPatch>) = deliver {
                for (patch in patches) if (patch is DevicesPatch.Reset) show(patch.devices)
            }
        })
    }

    private fun show(rows: List<DeviceRow>) {
        val known = devices.associateBy { it.row.id }
        val gone = known.keys - rows.map { it.id }.toSet()
        devices = rows.mapNotNull { row ->
            known[row.id]?.also { it.row = row }
                ?: runCatching { PairedDevice(core.device(row.id), row, main) }
                    .onFailure { lastError = (it as? Exception)?.words() }
                    .getOrNull()
        }
        devicesLoaded = true
        if (chat?.device?.row?.id in gone) closeChat()
        for (id in gone) main.launch { known.getValue(id).close() }
    }

    /** Runs an action and says so when it fails. */
    fun act(work: suspend () -> Unit) {
        main.launch {
            try {
                work()
            } catch (error: kotlinx.coroutines.CancellationException) {
                throw error
            } catch (error: Exception) {
                lastError = error.words()
            }
        }
    }

    suspend fun close() {
        chat?.close()
        memories.close()
        activitySubscription?.end()
        for (device in devices) device.close()
        for (subscription in subscriptions) subscription.end()
        core.shutdown()
    }

    companion object {
        /** Opens the core. It blocks while the database migrates, so it runs off the main thread. */
        suspend fun open(database: File, notifications: NotificationSink, main: CoroutineScope): Session {
            val core = withContext(Dispatchers.IO) {
                database.parentFile?.mkdirs()
                // No agents on the phone until the Android spike (#110).
                AitvarasCore.open(CoreOptions(database.path, null, agentsEnabled = false), notifications)
            }
            return Session(core, main)
        }
    }
}

/** An approval card and the device it waits on. */
data class WaitingCard(val device: PairedDevice, val card: ApprovalCardView)

/** A paired device and the screens it serves over the mesh. */
class PairedDevice(val core: RemoteCore, row: DeviceRow, private val main: CoroutineScope) {
    var row by mutableStateOf(row)
    val id get() = row.id
    val chats = KeyedList<ChatSummary>()
    val approvals = KeyedList<ApprovalCardView>()
    val settings = KeyedList<SettingRow>()
    var details by mutableStateOf<DeviceDetails?>(null)
        private set

    val isOnline get() = row.link == DeviceLink.ONLINE

    /** It says that this phone may not use it (D35). Its page can say so a moment before its row does. */
    val isBlocked get() = (row.mayUse ?: details?.mayUse) == false

    /** This phone may run chats there now. */
    val takesChats get() = isOnline && !isBlocked

    private val subscriptions = listOf(
        core.subscribeDevice(object : DeviceListener {
            override fun onPatches(patches: List<DevicePatch>) {
                main.launch { for (patch in patches) if (patch is DevicePatch.Reset) details = patch.details }
            }
        }),
        core.subscribeSettings(object : SettingsListener {
            override fun onPatches(patches: List<SettingsPatch>) {
                main.launch { settings.apply(patches.map { it.edit() }) }
            }
        }),
        core.subscribeChats(object : ChatsListener {
            override fun onPatches(patches: List<ChatsPatch>) {
                main.launch { chats.apply(patches.map { it.edit() }) }
            }
        }),
        core.subscribeApprovals(object : ApprovalsListener {
            override fun onPatches(patches: List<ApprovalsPatch>) {
                main.launch { approvals.apply(patches.map { it.edit() }) }
            }
        }),
    )

    suspend fun close() {
        for (subscription in subscriptions) subscription.end()
    }
}

/** The core's errors carry a sentence written for the user. */
fun Exception.words(): String = when (this) {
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
    else -> "That didn't work (${message ?: javaClass.simpleName})."
}
