package app.aitvaras.android.session

import uniffi.aitvaras_ffi.WindowScreenSubscription
import uniffi.aitvaras_viewmodels.ActivityListener
import uniffi.aitvaras_viewmodels.ActivityPatch
import uniffi.aitvaras_viewmodels.ActivityRow
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ExplainTarget

/** The activity log of another device, while the Activity page shows it (pages.md, "Activity"). Each device keeps its own (D8). */
class DeviceLog(val device: PairedDevice, deliver: (() -> Unit) -> Unit) {
    private var subscription: WindowScreenSubscription? = null
    val log = ActivityLog { subscription?.setWindow(it) }

    /** Each command's explanation, kept while its entry scrolls away and back. */
    private val explained = mutableMapOf<ULong, Explaining>()
    fun explaining(seq: ULong) = explained.getOrPut(seq) { Explaining() }

    init {
        subscription = device.core.subscribeActivity(ActivityLog.tail, object : ActivityListener {
            override fun onPatches(patches: List<ActivityPatch>) = deliver { log.apply(patches) }
        })
    }

    suspend fun close() {
        subscription?.end()
        subscription = null
    }
}

/** It runs chats, so it has a log of what they did. A phone only ever uses others, and never sends a page of its own. */
val PairedDevice.hasLog get() = details != null || row.hasScreen == false

/** Its version is from before its log, build caches and allowed commands could be reached from here. */
val PairedDevice.needsUpdateForUpkeep get() = details?.showsActivity == false

/** Its log, build caches and allowed commands can be reached now. */
val PairedDevice.takesUpkeep get() = takesChats && details?.showsActivity == true

/** Its page has "Clear entries older than", also while it is away. */
val PairedDevice.logCanBeCleared get() = details?.let { it.mayUse && it.showsActivity } == true

/** Why its log can't be shown now; null while it can, and until the device told. */
val PairedDevice.logNote: String?
    get() = when {
        !takesChats -> awayWords.let { if (it.endsWith("…")) it else "$it." }
        needsUpdateForUpkeep -> "${row.name} needs an update to show its log here."
        else -> null
    }

/** Where a command for chats on Pi can be allowed for [project]: the devices in reach that have a folder for it. General always has one. */
fun Session.devicesForCommands(project: String): List<PairedDevice> =
    devices.filter { device -> device.takesUpkeep && device.project(project)?.let { it.isGeneral || it.folder != null } == true }

/** What explains an entry of [device]'s log. Its tool says whose command it was, except for Aitvaras's own tools. */
fun Session.explain(device: PairedDevice, entry: ActivityRow): Explain? {
    if (!entry.command) return null
    val agents = listOf(ChatAgent.CLAUDE_CODE, ChatAgent.CODEX, ChatAgent.PI)
    val own = agents.firstOrNull { entry.tool.startsWith("${it.id}.") }
    val on = if (own != null) Explainers.isOn(settings.rows, own) else agents.any { Explainers.isOn(settings.rows, it) }
    if (!on) return null
    return { into -> into.start({ act(work = it) }) { device.core.explain(ExplainTarget.Activity(entry.seq)) } }
}
