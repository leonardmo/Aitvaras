package app.aitvaras.android.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.Backdrop
import app.aitvaras.android.ui.MotionScale
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ProjectStorage
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.SettingsSearchHit

/** Settings' search: the core finds, this says where a hit is on a phone (settings-and-empty-states.md, "Search finds every setting"). */
internal object SettingsSearch {
    class Hit(val title: String, val place: String, val open: () -> Unit)

    const val ACTIVITY = "device.activity.clear"
    const val COLORS = "appearance.backdropColors"
    const val SETUP = "project.setup.command"

    /** Hits the phone has: what only a Mac or a server does is left out, as on the pages. */
    fun hits(session: Session, query: String): List<Hit> = session.core.searchSettings(query).filter { shows(session, it) }.map { hit ->
        val phone = hit.page == SettingsPage.DEVICE || hit.page == SettingsPage.APPEARANCE
        val group = hit.place.substringAfter(" › ", "")
        val place = when {
            hit.settingId in backdrop -> "Settings"
            hit.settingId == SETUP -> "${builds(session)?.name} › $group"
            hit.runsAgents -> "${runner(session)?.row?.name} › $group"
            phone -> listOf("This phone", group).filter { it.isNotEmpty() }.joinToString(" › ")
            else -> hit.place
        }
        val title = when {
            hit.settingId == MotionScale.SETTING -> "Always play animations"
            hit.settingId == Backdrop.SETTING -> "Backdrop"
            hit.page == SettingsPage.DEVICE && hit.settingId == null && group.isEmpty() -> "This phone"
            else -> hit.title
        }
        Hit(title, place) { open(session, hit) }
    }

    private val backdrop = setOf(Backdrop.SETTING, COLORS)

    /** Only a project with a repository has builds, so never General. */
    private fun builds(session: Session) = session.projects.rows.firstOrNull { it.storage == ProjectStorage.Git }

    /** Agents don't run on the phone: what belongs to them is on the page of the first device this phone may use. */
    private fun runner(session: Session) = session.devices.firstOrNull { it.takesChats }

    private fun shows(session: Session, hit: SettingsSearchHit): Boolean {
        val id = hit.settingId ?: return when {
            hit.runsAgents -> runner(session) != null
            // The one group without a setting of the core that the phone has itself, once it knows its speech model.
            " › " in hit.place -> session.dictation.view?.model != null
            else -> true
        }
        return when {
            id == SETUP -> builds(session) != null
            hit.page == SettingsPage.PROJECT || hit.page == SettingsPage.DICTATION || id == ACTIVITY || id == Backdrop.SETTING -> true
            // They only show once the backdrop is made of them, as on the Mac.
            id == COLORS -> Backdrop.of(session.settings.rows) == null
            else -> session.settings.rows.firstOrNull { it.id == id }?.isForPhone() == true
        }
    }

    private fun open(session: Session, hit: SettingsSearchHit) {
        if (hit.runsAgents) return runner(session)?.let(session::showDevice) ?: Unit
        when (hit.page) {
            // Each project has its own; General's page shows them all.
            SettingsPage.PROJECT -> (if (hit.settingId == SETUP) builds(session) else session.projects.rows.firstOrNull { it.isGeneral })?.let { session.projectActions.open(it.id) }
            SettingsPage.MEMORY -> session.show(Place.Memory)
            SettingsPage.CHATS -> session.openSettings(CHATS, hit.settingId)
            SettingsPage.DICTATION -> session.openSettings(DICTATION, hit.settingId)
            SettingsPage.MCP_SERVERS -> session.openSettings(SERVERS)
            SettingsPage.PERMISSIONS -> session.openSettings(PERMISSIONS)
            SettingsPage.ADD_DEVICE -> session.openSettings(ADD_DEVICE)
            SettingsPage.DEVICE, SettingsPage.APPEARANCE -> session.openSettings(if (hit.settingId in backdrop) null else PHONE, hit.settingId)
        }
    }
}

/** The setting a search led to: in view, on `surface.selection`, until its page closes. */
@Composable
internal fun Marked(marked: Boolean, content: @Composable () -> Unit) {
    if (!marked) return content()
    val requester = remember { BringIntoViewRequester() }
    LaunchedEffect(Unit) { requester.bringIntoView() }
    Box(Modifier.fillMaxWidth().bringIntoViewRequester(requester).background(T.Color.Surface.selection())) { content() }
}
