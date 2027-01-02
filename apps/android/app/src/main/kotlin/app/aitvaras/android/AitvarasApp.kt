package app.aitvaras.android

import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.provider.Settings
import android.os.PowerManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import app.aitvaras.android.device.AndroidInstaller
import app.aitvaras.android.device.Crashes
import app.aitvaras.android.device.KeystoreBox
import app.aitvaras.android.device.KeystoreKeyStore
import app.aitvaras.android.device.PhoneMicrophone
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.Reopen
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.device.SpeechEngine
import app.aitvaras.android.device.StayConnected
import app.aitvaras.android.device.UpdateSource
import app.aitvaras.android.session.SavedPlace
import app.aitvaras.android.session.ContextSizes
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.SettingValues
import app.aitvaras.android.session.Start
import app.aitvaras.android.session.UpdateParts
import app.aitvaras.android.session.contained
import app.aitvaras.android.ui.MotionScale
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.launch

/** Owns the one core of this process; activities come and go. */
class AitvarasApp : Application() {
    val main = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate + contained { session?.lastError = it })

    /** Set from outside only by tests. */
    var session by mutableStateOf<Session?>(null)
        internal set

    /** What the screen in front still has to tell the session, which opens after it. */
    internal var whenOpened: ((Session) -> Unit)? = null

    internal fun show(opened: Session) {
        session = opened
        whenOpened?.invoke(opened)
    }

    /** Opens the core, and knows why it didn't. */
    val start = Start(
        main,
        {
            Session.open(File(state, "aitvaras.sqlite"), PhoneNotifier(this), SharedFiles(this), PhoneMicrophone(this), SpeechEngine.of(applicationInfo.nativeLibraryDir), ContextSizes(getSharedPreferences("contextSizes", MODE_PRIVATE)), main, version = BuildConfig.VERSION_NAME, updateParts = updateParts())
        },
        ::opened,
    )

    private fun updateParts(): UpdateParts {
        val kept = getSharedPreferences("updates", MODE_PRIVATE)
        return UpdateParts(
            UpdateSource.of(this), AndroidInstaller(this), File(cacheDir, "updates"),
            lastLook = { kept.getLong("looked", 0) }, looked = { kept.edit().putLong("looked", it).apply() },
        )
    }

    private val crashes by lazy { Crashes(this) }

    /** The app crashed, and the user hasn't read so yet. */
    var crashed by mutableStateOf(false)
        private set

    fun readCrash() {
        crashed = false
        crashes.told()
    }

    /**
     * Settings > Appearance. The core keeps it; the copy here only gives the
     * first frame the right look before the core is open.
     */
    val look: Look
        get() {
            val setting = session?.settings?.rows?.firstOrNull { it.id == "appearance.mode" } ?: return Look.of(remembered.getString(LOOK, null))
            return Look.of(SettingValues.string(setting.valueJson))
        }
    /** How long animations take; one for the process, because it listens to Android's setting. */
    val motion by lazy { MotionScale(this) { session?.settings?.rows.orEmpty() } }
    private val remembered by lazy { getSharedPreferences("look", MODE_PRIVATE) }

    override fun onCreate() {
        super.onCreate()
        if (Reopen.isThisProcess()) return
        crashed = crashes.untold
        crashes.reopenAfterCrash { ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED) }
        start.begin()
    }

    private fun opened(opened: Session) {
        show(opened)
        main.launch { rememberLook() }
        main.launch { stayConnected(opened) }
        main.launch { snapshotFlow { opened.settings.hasLoaded }.filter { it }.collect { opened.updates.lookDaily() } }
        followStateWithoutScreen()
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                opened.inFront = true
                resting?.cancel()
                opened.rest(false)
                opened.updates.lookDaily()
                main.launch { connectAfterProblem(opened) }
            }

            override fun onStop(owner: LifecycleOwner) {
                opened.inFront = false
                opened.drafts.flush()
                // Not at once: picking a photo also leaves the app for a moment.
                resting = main.launch {
                    if (getSystemService(PowerManager::class.java).isInteractive) delay(LEFT_MS)
                    opened.rest(true)
                }
            }
        })
        // The phone sleeps now, and that wait would sleep with it.
        val dark = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                opened.userLeft()
                if (!opened.inFront) opened.rest(true)
            }
        }
        registerReceiver(dark, IntentFilter(Intent.ACTION_SCREEN_OFF))
        saved?.let(opened::restore)
        wanted?.let { (device, chat) -> opened.openWhenKnown(device, chat) }
        if (wantsActivity) opened.openActivity()
        wantedFile?.let { (device, id) -> opened.fileActions.open(device, id) }
        main.launch { connect(opened) }
    }

    // No backup copy ever leaves the phone, also from a tool that ignores the manifest.
    private val state by lazy { File(noBackupFilesDir, "state") }

    /** The Keystore may only have been busy, as after a restart. */
    private suspend fun connectAfterProblem(session: Session) {
        if (session.devicesProblem != null) connect(session)
    }

    /** Asks the devices for news now, for the service that keeps the app connected. */
    suspend fun lookForNews() {
        val session = session ?: return
        connectAfterProblem(session)
        session.look()
    }

    internal suspend fun connect(session: Session) {
        val keys = try {
            KeystoreKeyStore(File(state, "keys"), KeystoreBox("aitvaras-device"))
        } catch (error: Exception) {
            return session.cantConnect(error)
        }
        session.connect(
            keys = keys,
            peers = File(state, "peers.json"),
            name = systemName(Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)),
            version = BuildConfig.VERSION_NAME,
        )
        // Started without a screen, as after a restart of the phone.
        if (!session.inFront) session.rest(true)
    }

    /**
     * Compose tells what follows its state of a change only once it drew something. After a restart of the phone nothing did
     * yet, and the number on the icon has to be right all the same.
     */
    private fun followStateWithoutScreen() {
        val changed = Channel<Unit>(Channel.CONFLATED)
        // Not Main.immediate: that would run within the write.
        main.launch(Dispatchers.Main) { for (change in changed) Snapshot.sendApplyNotifications() }
        Snapshot.registerGlobalWriteObserver { changed.trySend(Unit) }
    }

    private var resting: Job? = null

    private suspend fun stayConnected(session: Session) =
        snapshotFlow { session.staysConnected }.filterNotNull().distinctUntilChanged().collect { StayConnected.set(this, it) }

    private suspend fun rememberLook() = snapshotFlow { if (session?.settings?.hasLoaded == true) look else null }.filterNotNull().distinctUntilChanged()
        .collect { remembered.edit().putString(LOOK, it.name.lowercase()).apply() }

    /** From a tapped notification, also before the core is open. */
    fun open(device: String, chat: String) {
        val session = session
        if (session == null) wanted = device to chat else session.openWhenKnown(device, chat)
    }

    fun openActivity() {
        val session = session
        if (session == null) wantsActivity = true else session.openActivity()
    }

    private var wanted: Pair<String, String>? = null
    private var wantsActivity = false

    /** The same for a file that arrived. */
    fun openFile(device: String, id: String) {
        val session = session
        if (session == null) wantedFile = device to id else session.fileActions.open(device, id)
    }

    private var wantedFile: Pair<String, String>? = null

    /** Only for a new process: else the session still has it all. */
    fun restore(place: SavedPlace) {
        if (session == null) saved = place
    }

    private var saved: SavedPlace? = null

    private companion object {
        const val LOOK = "mode"
        const val LEFT_MS = 10_000L
    }
}

enum class Look {
    System, Light, Dark;

    companion object {
        /** A value from a newer version follows the system. */
        fun of(value: String?) = entries.firstOrNull { it.name.lowercase() == value } ?: System
    }
}

/** What the user calls this phone: the name in Android's settings, else its maker and model. */
internal fun systemName(chosen: String?, maker: String = Build.MANUFACTURER, model: String = Build.MODEL): String = when {
    !chosen.isNullOrBlank() -> chosen.trim()
    model.startsWith(maker, ignoreCase = true) -> model
    else -> "${maker.replaceFirstChar { it.uppercase() }} $model"
}
