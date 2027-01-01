package app.aitvaras.android

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.unit.dp
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.DockState
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.settings.ColorSliders
import app.aitvaras.android.ui.settings.HexColor
import app.aitvaras.android.ui.settings.SettingsScreen
import app.aitvaras.android.ui.settings.SettingsSearch
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.DevicesPatch
import uniffi.aitvaras_viewmodels.DictationView
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectStorage
import uniffi.aitvaras_viewmodels.ProjectsPatch
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingScope
import uniffi.aitvaras_viewmodels.SettingSensitivity
import uniffi.aitvaras_viewmodels.SettingsGroup
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.SettingsPatch
import uniffi.aitvaras_viewmodels.SettingsSearchHit
import uniffi.aitvaras_viewmodels.SpeechModel
import uniffi.aitvaras_viewmodels.SpeechModelState

/** Finding a setting on the phone, and the backdrop of the user's own colors (#534). */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h700dp-xhdpi")
class SettingsSearchTest {
    @get:Rule
    val compose = createComposeRule()

    private val app = RuntimeEnvironment.getApplication()
    private val phone = SilentCore()
    private val session = Session(phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards })

    private fun row(id: String, name: String, page: SettingsPage, group: String, control: SettingControl = SettingControl.Toggle, value: String = "true") =
        SettingRow(id, name, "", page, group, SettingScope.THIS_DEVICE, SettingSensitivity.NORMAL, control, value, true)

    private fun hit(id: String?, title: String, page: SettingsPage, place: String) = SettingsSearchHit(id, title, page, SettingsGroup.DEVICES, place)

    private fun settings(backdrop: String = "sea") = phone.settings.onPatches(listOf(SettingsPatch.Reset(
        (1..20).map { row("chats.s$it", "Setting $it", SettingsPage.CHATS, "Group $it") } + listOf(
            row("device.updates.check", "Check for updates", SettingsPage.DEVICE, "Updates"),
            row("appearance.backdrop", "Backdrop", SettingsPage.APPEARANCE, "Appearance", SettingControl.Choice(listOf("sea", "custom")), "\"$backdrop\""),
            row("appearance.backdropColors", "Custom colors", SettingsPage.APPEARANCE, "Appearance", SettingControl.ColorPair, "[\"8296FF\",\"C49EFF\"]"),
        ),
    )))

    private fun screen() = compose.setContent {
        AitvarasTheme(dark = false) { CompositionLocalProvider(LocalDock provides DockState()) { SettingsScreen(session, session.settingsPage) } }
    }

    @Test
    fun aHitOpensItsPageAtTheSetting() {
        settings()
        phone.found = listOf(hit("chats.s18", "Setting 18", SettingsPage.CHATS, "Chats › Group 18"))
        screen()
        compose.onNodeWithContentDescription("Search settings").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("nothing")
        compose.onNodeWithText("No settings match.").assertExists()
        compose.onNode(hasSetTextAction()).performTextReplacement("eighteen")
        compose.onNodeWithText("Chats › Group 18").performClick()
        compose.waitForIdle()
        assertEquals("chats", session.settingsPage)
        compose.onNodeWithText("Setting 18").assertIsDisplayed()
        // Marked only as long as the page the search opened is there.
        session.settingsPage = null
        assertNull(session.markedSetting)
        // A new search starts without the last one's mark, so the same hit scrolls there again.
        session.openSettings(null, "appearance.backdrop")
        compose.waitForIdle()
        compose.onNodeWithContentDescription("Search settings").performClick()
        assertNull(session.markedSetting)
    }

    @Test
    fun aHitSaysWhereItIsOnThisPhone() {
        settings()
        phone.found = listOf(
            hit("device.updates.check", "Check for updates", SettingsPage.DEVICE, "This device › Updates"),
            hit("device.updates.automatic", "Update on its own", SettingsPage.DEVICE, "This device › Updates"),
            hit("device.network.port", "Port", SettingsPage.DEVICE, "This device › Network"),
            hit("device.activity.clear", "Clear entries older than", SettingsPage.DEVICE, "This device › Activity"),
            hit("appearance.backdrop", "Sidebar color", SettingsPage.APPEARANCE, "Appearance › Appearance"),
            hit("appearance.backdropColors", "Custom colors", SettingsPage.APPEARANCE, "Appearance › Appearance"),
            hit(null, "This device", SettingsPage.DEVICE, "This device"),
            hit(null, "Memory", SettingsPage.MEMORY, "Memory"),
        )
        val hits = SettingsSearch.hits(session, "x")
        assertEquals(
            listOf("Check for updates" to "This phone › Updates", "Clear entries older than" to "This phone › Activity", "Backdrop" to "Settings", "This phone" to "This phone", "Memory" to "Memory"),
            hits.map { it.title to it.place },
        )
        hits[1].open()
        assertEquals("phone" to "device.activity.clear", session.settingsPage to session.markedSetting)
        hits[2].open()
        assertEquals(null to "appearance.backdrop", session.settingsPage to session.markedSetting)
        hits[4].open()
        assertEquals(Place.Memory, session.place)
        settings("custom")
        assertEquals(1, SettingsSearch.hits(session, "x").count { it.title == "Custom colors" })
    }

    /** What the apps fill themselves: dictation is on the phone's own page, the rest on a device that runs agents. */
    @Test
    fun aGroupOpensWhereItIs() {
        phone.found = listOf(
            hit(null, "Model servers", SettingsPage.DEVICE, "This device › Model servers").copy(runsAgents = true),
            hit(null, "Dictation", SettingsPage.DEVICE, "This device › Dictation"),
        )
        shadowOf(app).grantPermissions("android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES")
        phone.remotes["server"] = SilentRemote()
        runBlocking { session.connect(NoKeys, java.io.File("peers"), "Phone", "0") }
        fun hits() = SettingsSearch.hits(session, "x")
        fun device(link: DeviceLink, mayUse: Boolean) =
            phone.devices.onPatches(listOf(DevicesPatch.Reset(listOf(DeviceRow("server", "Server", false, link, null, false, null, mayUse)))))
        assertEquals(emptyList<String>(), hits().map { it.title })
        device(DeviceLink.OFFLINE, true)
        assertEquals(emptyList<String>(), hits().map { it.title })
        device(DeviceLink.ONLINE, false)
        assertEquals(emptyList<String>(), hits().map { it.title })
        device(DeviceLink.ONLINE, true)
        phone.dictation.onDictation(DictationView(SpeechModel("Speech", 1uL, SpeechModelState.Ready), emptyList()))
        assertEquals(
            listOf("Model servers" to "Server › Model servers", "Dictation" to "This phone › Dictation"),
            hits().map { it.title to it.place },
        )
        hits()[1].open()
        assertEquals("phone", session.settingsPage)
        val found = hits()[0]
        found.open()
        assertEquals("server", session.settingsPage)
    }

    /** Only a project with a repository has a setup command, and then its page opens. */
    @Test
    fun theSetupCommandIsFoundWhereItIs() {
        phone.found = listOf(hit("project.setup.command", "Setup command", SettingsPage.PROJECT, "Project › Builds"))
        val general = ProjectRow("general", "General", true, null, null, null, null, null)
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(general))))
        assertEquals(0, SettingsSearch.hits(session, "setup").size)
        phone.projects.onPatches(listOf(ProjectsPatch.Reset(listOf(general, ProjectRow("site", "Site", false, null, null, null, null, null).copy(storage = ProjectStorage.Git)))))
        val hit = SettingsSearch.hits(session, "setup").single()
        assertEquals("Site › Builds", hit.place)
        hit.open()
        assertEquals("site", session.projectActions.page)
    }

    /** On the narrowest phone too, each color can be hit with a finger. */
    @Test
    @Config(qualifiers = "w320dp-h700dp-xhdpi")
    fun everyBackdropStaysWideEnoughToTap() {
        settings()
        session.openSettings(null, "appearance.backdrop")
        screen()
        compose.onNodeWithContentDescription("Custom").assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
    }

    @Test
    fun theCustomBackdropIsChosenAndColored() {
        settings()
        session.openSettings(null, "appearance.backdrop")
        screen()
        compose.onNodeWithText("From").assertDoesNotExist()
        compose.onNodeWithContentDescription("Custom").performClick()
        compose.waitForIdle()
        assertEquals("appearance.backdrop" to "\"custom\"", phone.changed.last())
        settings("custom")
        compose.onNodeWithText("From").assertExists()
        compose.onNodeWithText("To").assertExists()
    }

    @Test
    fun theSlidersKeepAColorInTheCoresForm() {
        var kept: Color? = null
        compose.setContent { AitvarasTheme(dark = false) { Column { ColorSliders(HexColor.of("FF0000")) { kept = it } } } }
        compose.onNodeWithContentDescription("Color").performSemanticsAction(SemanticsActions.SetProgress) { it(120f) }
        compose.waitForIdle()
        assertEquals("00FF00", HexColor.text(kept!!))
        for (hex in listOf("8296FF", "000000", "FFFFFF", "C49EFF")) assertEquals(hex, HexColor.text(HexColor.of(hex)))
    }
}
