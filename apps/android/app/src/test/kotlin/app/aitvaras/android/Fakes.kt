package app.aitvaras.android

import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_ffi.MemoryScreenSubscription
import uniffi.aitvaras_ffi.NoHandle
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_ffi.ScreenSubscription
import uniffi.aitvaras_ffi.WindowScreenSubscription
import uniffi.aitvaras_viewmodels.ActivityListener
import uniffi.aitvaras_viewmodels.ApprovalsListener
import uniffi.aitvaras_viewmodels.ChatsListener
import uniffi.aitvaras_viewmodels.DeviceKeyStore
import uniffi.aitvaras_viewmodels.DeviceListener
import uniffi.aitvaras_viewmodels.DevicesListener
import uniffi.aitvaras_viewmodels.GroupListener
import uniffi.aitvaras_viewmodels.McpServersListener
import uniffi.aitvaras_viewmodels.MemoryFilter
import uniffi.aitvaras_viewmodels.MemoryListener
import uniffi.aitvaras_viewmodels.MirrorsListener
import uniffi.aitvaras_viewmodels.PermissionsListener
import uniffi.aitvaras_viewmodels.ProjectsListener
import uniffi.aitvaras_viewmodels.SettingsListener
import uniffi.aitvaras_viewmodels.WindowRequest

/** A device that sends only what the test tells it to. */
internal class SilentRemote : RemoteCore(NoHandle) {
    var chats: ChatsListener? = null
    override fun subscribeApprovals(listener: ApprovalsListener) = ScreenSubscription(NoHandle)
    override fun subscribeChats(listener: ChatsListener) = ScreenSubscription(NoHandle).also { chats = listener }
    override fun subscribeDevice(listener: DeviceListener) = ScreenSubscription(NoHandle)
    override fun subscribeProjects(listener: ProjectsListener) = ScreenSubscription(NoHandle)
    override fun subscribeSettings(listener: SettingsListener) = ScreenSubscription(NoHandle)
}

/** A core with nothing in it, whose devices the test names. */
internal class SilentCore : AitvarasCore(NoHandle) {
    lateinit var devices: DevicesListener
    lateinit var settings: SettingsListener
    lateinit var projects: ProjectsListener
    val remote = SilentRemote()
    var problem: Exception? = null
    override suspend fun connectDevices(keys: DeviceKeyStore, peersPath: String, deviceName: String, appVersion: String) = problem?.let { throw it } ?: ""
    override fun device(device: String): RemoteCore = remote
    override fun subscribeActivity(window: WindowRequest, listener: ActivityListener) = WindowScreenSubscription(NoHandle)
    override fun subscribeDevices(listener: DevicesListener) = ScreenSubscription(NoHandle).also { devices = listener }
    override fun subscribeGroup(listener: GroupListener) = ScreenSubscription(NoHandle)
    override fun subscribeMcpServers(listener: McpServersListener) = ScreenSubscription(NoHandle)
    override fun subscribeMemories(filter: MemoryFilter, listener: MemoryListener) = MemoryScreenSubscription(NoHandle)
    override fun subscribeMirrors(listener: MirrorsListener) = ScreenSubscription(NoHandle)
    override fun subscribePermissions(listener: PermissionsListener) = ScreenSubscription(NoHandle)
    override fun subscribeProjects(listener: ProjectsListener) = ScreenSubscription(NoHandle).also { projects = listener }
    override fun subscribeSettings(projectId: String?, listener: SettingsListener) = ScreenSubscription(NoHandle).also { settings = listener }
}

internal object NoKeys : DeviceKeyStore {
    override fun load(name: String): ByteArray? = null
    override fun store(name: String, value: ByteArray) = Unit
}
