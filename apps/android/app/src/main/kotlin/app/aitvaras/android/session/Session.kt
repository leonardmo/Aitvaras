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
import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ApprovalsListener
import uniffi.aitvaras_viewmodels.ApprovalsPatch
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsListener
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.DeviceKeyStore
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesListener
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.GroupListener
import uniffi.aitvaras_viewmodels.GroupPatch
import uniffi.aitvaras_viewmodels.GroupState
import uniffi.aitvaras_viewmodels.GroupView
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsListener
import uniffi.aitvaras_viewmodels.ProjectsPatch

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

    private val subscriptions = mutableListOf<ScreenSubscription>()

    init {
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
        for (device in devices) device.close()
        for (subscription in subscriptions) subscription.close()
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

/** A paired device and the screens it serves over the mesh. */
class PairedDevice(val core: RemoteCore, row: DeviceRow, private val main: CoroutineScope) {
    var row by mutableStateOf(row)
    val chats = KeyedList<ChatSummary>()
    val approvals = KeyedList<ApprovalCardView>()

    private val subscriptions = listOf(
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
        for (subscription in subscriptions) subscription.close()
    }
}

/** The core's errors carry a message written for the user. */
fun Exception.words(): String = message?.takeIf { it.isNotBlank() } ?: "That didn't work (${javaClass.simpleName})."
