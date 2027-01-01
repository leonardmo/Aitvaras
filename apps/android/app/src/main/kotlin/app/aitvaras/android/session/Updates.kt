package app.aitvaras.android.session

import android.content.Intent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.aitvaras.android.device.Installer
import app.aitvaras.android.device.UpdateSource
import java.io.File
import kotlinx.coroutines.CancellationException
import uniffi.aitvaras_ffi.AppUpdateListener
import uniffi.aitvaras_viewmodels.PackageInstaller

/** What updating needs from this phone. */
class UpdateParts(
    /** Null in a debug build, which never updates itself. */
    val source: UpdateSource?, val installer: Installer,
    /** Where the download lies until Android has it. */
    val folder: File,
    /** When this phone last looked, kept over restarts. */
    val lastLook: () -> Long, val looked: (Long) -> Unit, val now: () -> Long = System::currentTimeMillis,
)

/**
 * This phone's updates (D32; android.md, "Updates"). The core reads the signed release, asks the user through the policy,
 * downloads and checks; this shows it and passes what Android's installer says. Used on the main thread only.
 */
class Updates(private val session: Session, val running: String, private val parts: UpdateParts?) {
    /** As on the Mac, without what only its updater does on its own. */
    sealed interface State {
        data class Unsupported(val why: String) : State
        data object Pinned : State
        data object Idle : State
        data object Checking : State
        data object UpToDate : State
        data class Available(val version: String) : State
        data class Installing(val version: String) : State
        data class CheckFailed(val why: String) : State
        data class Failed(val why: String, val version: String) : State
    }

    data class Card(val id: String, val summary: String)

    private var found by mutableStateOf<State>(if (parts?.source == null) State.Unsupported("A debug build doesn't update itself.") else State.Idle)

    val state: State get() = if (pinned && found !is State.Unsupported && found !is State.Installing) State.Pinned else found

    var card by mutableStateOf<Card?>(null)
        private set
    var asking by mutableStateOf(false)
        private set
    var feedback by mutableStateOf<String?>(null)
        private set

    /** Android's own question, until the app in front shows it. */
    var question by mutableStateOf<Intent?>(null)
        private set

    private fun on(setting: String) = session.settings.rows.firstOrNull { it.id == setting }?.let { SettingValues.bool(it.valueJson) }

    /** Until the settings are there, nothing is checked. */
    private val pinned get() = on(KEEP) ?: false

    /** Once a day, if the user left that on. Says nothing when it fails: nobody asked. */
    fun lookDaily() {
        val parts = parts ?: return
        if (parts.source == null || on(KEEP) != false || on(CHECK) != true || busy) return
        // A clock that was set back must not stop it for good.
        if (parts.now() - parts.lastLook() in 0 until DAY_MS) return
        look(quiet = true)
    }

    fun check() {
        if (!pinned && !busy) look(quiet = false)
    }

    private val busy get() = asking || found is State.Checking || found is State.Installing

    private fun look(quiet: Boolean) {
        val parts = parts ?: return
        val source = parts.source ?: return
        val before = found
        feedback = null
        found = State.Checking
        session.act {
            found = try {
                val version = session.core.checkAndroidRelease(running, source.key, source.testFeed)
                parts.looked(parts.now())
                version?.let(State::Available) ?: State.UpToDate
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                if (quiet) before else State.CheckFailed(error.words())
            }
        }
    }

    /** The user hasn't allowed yet that Aitvaras hands packages to Android. */
    var needsPermission by mutableStateOf(false)
        private set

    fun allow() = parts?.installer?.askToBeAllowed()

    /** The version whose question Android shows or showed, until Android has answered. */
    private var shown: String? = null

    /** The app is in front again: after Android's settings, or after its question. */
    fun returned() {
        if (parts?.installer?.isAllowed == true) needsPermission = false
        // Android tells nobody when the question was only left, with Home for example. So the button is back, and a late
        // answer still counts. After a yes this process ends instead.
        val version = shown ?: return
        if (found is State.Installing) found = State.Available(version)
    }

    fun isCurrent(session: Int) = parts?.installer?.isCurrent(session) == true

    private val offered get() = when (val state = state) {
        is State.Available -> state.version
        is State.Failed -> state.version
        else -> null
    }

    /** The Update button: a card first, through the policy. */
    fun request() {
        val parts = parts ?: return
        val source = parts.source ?: return
        val version = offered ?: return
        if (asking) return
        // Before the download, not after it: Android ends the app when the user allows this.
        needsPermission = !parts.installer.isAllowed
        if (needsPermission) return
        asking = true
        shown = null
        feedback = null
        session.act {
            try {
                val handed = session.core.updateAndroidApp(
                    "Aitvaras", running, version, source.key, source.testFeed, parts.folder.path, Handover(parts.installer) { pinned },
                    object : AppUpdateListener {
                        override fun confirm(cardId: String, summary: String) = session.onMain { if (asking) card = Card(cardId, summary) }
                    },
                )
                if (!handed) {
                    found = State.Available(version)
                    feedback = "Not updated."
                }
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                found = State.Failed(error.words(), version)
                offerNewer(version, source)
            } finally {
                asking = false
                card = null
            }
        }
    }

    /** Another release may have come since the check. Then the old one can't be had any more, and trying again wouldn't help. */
    private suspend fun offerNewer(version: String, source: UpdateSource) {
        val newest = try {
            session.core.checkAndroidRelease(running, source.key, source.testFeed)
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            null
        }
        if (newest != null && newest != version) found = State.Available(newest)
    }

    fun answer(update: Boolean) {
        val asked = card ?: return
        val version = offered ?: return
        card = null
        if (update) found = State.Installing(version)
        session.act {
            try {
                if (update) session.core.approve(asked.id, false) else session.core.deny(asked.id, null)
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                found = State.Failed(error.words(), version)
            }
        }
    }

    /** Called on a thread of the core, with a package whose checksum was signed. */
    private class Handover(private val installer: Installer, private val pinned: () -> Boolean) : PackageInstaller {
        override fun install(path: String, version: String): String? = try {
            if (pinned()) "this phone keeps its version." else installer.install(path, version)
        } catch (_: Exception) {
            // Its text may name files of this phone.
            "Android didn't take it."
        }
    }

    fun androidAsks(question: Intent) {
        this.question = question
    }

    /** The app in front shows it now. */
    fun takeQuestion(): Intent? = question?.also {
        question = null
        shown = (found as? State.Installing)?.version
    }

    /** [why] is null when the user said no to Android. */
    fun androidRefused(why: String?) {
        question = null
        val version = (found as? State.Installing)?.version ?: shown ?: return
        shown = null
        if (why == null) {
            found = State.Available(version)
            feedback = "Not updated."
        } else found = State.Failed(why, version)
    }

    companion object {
        const val CHECK = "device.updates.check"
        const val KEEP = "device.updates.keepVersion"
        private const val DAY_MS = 24 * 60 * 60_000L
    }
}
