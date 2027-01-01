package app.aitvaras.android

import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.content.pm.Signature
import android.content.pm.SigningInfo
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.AndroidInstaller
import app.aitvaras.android.device.InstallAnswer
import app.aitvaras.android.device.Installer
import app.aitvaras.android.device.PackageFacts
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.device.UpdateSource
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.UpdateParts
import app.aitvaras.android.session.Updates
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.settings.UpdateGroup
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadow.api.Shadow
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingScope
import uniffi.aitvaras_viewmodels.SettingSensitivity
import uniffi.aitvaras_viewmodels.SettingsPage
import uniffi.aitvaras_viewmodels.SettingsPatch

/** This phone's updates (D32): what it shows, what it asks, and what it never installs. */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class UpdatesTest {
    @get:Rule
    val compose = createComposeRule()

    private class Phone : Installer {
        override var isAllowed = true
        var asked = 0
        val given = mutableListOf<Pair<String, String>>()
        var refuses: () -> String? = { null }
        override fun askToBeAllowed() {
            asked += 1
        }
        override fun install(path: String, approved: String): String? {
            given += path to approved
            return refuses()
        }
        override fun isCurrent(session: Int) = session == 7
    }

    private val app = RuntimeEnvironment.getApplication()
    private val core = SilentCore()
    private val phone = Phone()
    private var now = 1_000_000_000_000L
    private var looked = 0L

    private fun session(source: UpdateSource? = UpdateSource("key", null)) = Session(
        core, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards },
        version = "1.0.0", updateParts = UpdateParts(source, phone, File("updates"), { looked }, { looked = it }, { now }),
    )

    private fun set(check: Boolean = true, keep: Boolean = false) = core.settings.onPatches(listOf(SettingsPatch.Reset(
        listOf(Updates.CHECK to check, Updates.KEEP to keep).map { (id, on) ->
            SettingRow(id, id, "", SettingsPage.DEVICE, "Updates", SettingScope.THIS_DEVICE, SettingSensitivity.NORMAL, SettingControl.Toggle, "$on", true)
        },
    )))

    private fun show(updates: Updates) = compose.setContent { AitvarasTheme(dark = false) { Column { UpdateGroup(updates) } } }

    @Test
    fun theButtonAsksFirstAndHandsOverWhatWasApproved() {
        val updates = session().updates
        set()
        show(updates)
        core.release = { "1.1.0" }
        compose.onNodeWithText("Check for Updates").performClick()
        compose.onNodeWithText("Version 1.1.0 is available.").assertExists()
        compose.onNodeWithText("Update to 1.1.0…").performClick()
        compose.waitForIdle()
        assertEquals("1.1.0", core.updating)
        compose.onNodeWithText("Update to 1.1.0…").assertIsNotEnabled()
        core.updateCard.confirm("card", "Update Aitvaras from 1.0.0 to 1.1.0.")
        compose.onNodeWithText("Update Aitvaras from 1.0.0 to 1.1.0.").assertExists()
        assertEquals(emptyList<Any>(), core.answers)
        compose.onNodeWithText("Update").performClick()
        compose.waitForIdle()
        assertEquals(listOf("card" to true), core.answers)
        compose.onNodeWithText("Installing 1.1.0. Android asks once more and closes the app.").assertExists()
        assertNull(core.packageInstaller.install("/a", "1.1.0"))
        assertEquals(listOf("/a" to "1.1.0"), phone.given)
        core.updated.complete(true)

        // Android's own question waits for the app in front, and is shown once.
        val question = Intent("question")
        updates.androidAsks(question)
        assertEquals(question, updates.takeQuestion())
        assertNull(updates.takeQuestion())
        // No, and then a problem. Either way the button is back.
        updates.androidRefused(null)
        compose.onNodeWithText("Not updated.").assertExists()
        compose.onNodeWithText("Update to 1.1.0…").assertExists()
    }

    private fun handedOver() = session().updates.also {
        set()
        core.release = { "1.1.0" }
        it.check()
        it.request()
        core.updateCard.confirm("card", "Update?")
        it.answer(true)
        core.updated.complete(true)
    }

    private fun says(status: Int, session: Int = 7) = Intent()
        .putExtra(PackageInstaller.EXTRA_STATUS, status).putExtra(PackageInstaller.EXTRA_SESSION_ID, session).putExtra(Intent.EXTRA_INTENT, Intent("question"))

    @Test
    fun aReleaseThatCameMeanwhileIsOfferedInstead() {
        val updates = session().updates
        set()
        core.release = { "1.1.0" }
        updates.check()
        core.updated.completeExceptionally(IllegalStateException("1.1.0 is no longer the newest version"))
        core.release = { "1.2.0" }
        updates.request()
        assertEquals(Updates.State.Available("1.2.0"), updates.state)
        assertEquals(false, updates.asking)
    }

    /** Home, and back with the icon: Android closes its question and says nothing. */
    @Test
    fun aQuestionThatWasOnlyLeftBringsTheButtonBack() {
        val updates = handedOver()
        updates.returned()
        assertEquals("not before it was shown", Updates.State.Installing("1.1.0"), updates.state)
        InstallAnswer.tell(updates, says(PackageInstaller.STATUS_PENDING_USER_ACTION))
        assertEquals("question", updates.takeQuestion()?.action)
        updates.returned()
        assertEquals(Updates.State.Available("1.1.0"), updates.state)
        // The answer may come after the app is in front again.
        InstallAnswer.tell(updates, says(PackageInstaller.STATUS_FAILURE_STORAGE))
        assertEquals(Updates.State.Failed("there isn't enough space on this phone.", "1.1.0"), updates.state)
        updates.returned()
        assertTrue(updates.state is Updates.State.Failed)
    }

    /** Trying again throws the earlier package away, and Android says so for that one. */
    @Test
    fun anEarlierPackageDoesNotAnswerForThisOne() {
        val updates = handedOver()
        InstallAnswer.tell(updates, says(PackageInstaller.STATUS_FAILURE_ABORTED, session = 6))
        InstallAnswer.tell(updates, says(PackageInstaller.STATUS_PENDING_USER_ACTION, session = 6))
        assertNull(updates.question)
        assertEquals(Updates.State.Installing("1.1.0"), updates.state)
        InstallAnswer.tell(updates, says(PackageInstaller.STATUS_FAILURE_INVALID))
        assertEquals(Updates.State.Failed("Android couldn't read it.", "1.1.0"), updates.state)
    }

    /** The real handover, with files whose certificates Android reads only when asked the old way too, as the first Android 13 does. */
    @Test
    @Suppress("DEPRECATION")
    fun onlyAPackageOfThisCertificateReachesAndroid() {
        fun signed(by: String) = Shadow.newInstanceOf(SigningInfo::class.java).also { shadowOf(it).setSignatures(arrayOf(Signature(by.toByteArray()))) }
        shadowOf(app.packageManager).getInternalMutablePackageInfo(app.packageName).apply {
            signingInfo = signed("us")
            longVersionCode = 1
        }
        var signer = "stranger"
        val installer = AndroidInstaller(app) { _, flags ->
            PackageInfo().apply {
                packageName = app.packageName
                versionName = "1.1.0"
                longVersionCode = 2
                if (flags.value and PackageManager.GET_SIGNATURES.toLong() != 0L) signingInfo = signed(signer)
            }
        }
        val file = File.createTempFile("update", ".apk").apply { writeText("package") }
        assertEquals("the downloaded app is signed with another certificate than this one.", installer.install(file.path, "1.1.0"))
        assertEquals(0, app.packageManager.packageInstaller.mySessions.size)
        signer = "us"
        assertEquals("the downloaded app is another version than the one you approved.", installer.install(file.path, "1.2.0"))
        assertNull(installer.install(file.path, "1.1.0"))
        val session = app.packageManager.packageInstaller.mySessions.single().sessionId
        assertTrue(installer.isCurrent(session))
        assertEquals(false, installer.isCurrent(session + 1))
        file.delete()
    }

    @Test
    fun aNoAndEveryProblemInstallNothing() {
        val updates = session().updates
        set()
        core.release = { "1.1.0" }
        updates.check()
        updates.request()
        core.updateCard.confirm("card", "Update?")
        updates.answer(false)
        core.updated.complete(false)
        assertEquals(listOf("card" to false), core.answers)
        assertEquals(Updates.State.Available("1.1.0"), updates.state)

        core.updated = CompletableDeferred<Boolean>().also { it.completeExceptionally(IllegalStateException("x")) }
        updates.request()
        assertTrue(updates.state is Updates.State.Failed)
        assertEquals(false, updates.asking)
        // A card that comes too late asks nothing.
        core.updateCard.confirm("late", "Update?")
        assertNull(updates.card)

        core.release = { throw IllegalStateException("offline") }
        updates.check()
        assertTrue(updates.state is Updates.State.CheckFailed)
        assertEquals(emptyList<Any>(), phone.given)
    }

    /** An installer that throws says so without the error's text, which may name files. */
    @Test
    fun aPhoneThatIsKeptAtItsVersionTakesNothing() {
        val updates = session().updates
        set()
        core.release = { "1.1.0" }
        updates.check()
        updates.request()
        phone.refuses = { throw IllegalStateException("/data/secret") }
        assertEquals("Android didn't take it.", core.packageInstaller.install("/a", "1.1.0"))
        phone.given.clear()
        set(keep = true)
        assertEquals("this phone keeps its version.", core.packageInstaller.install("/a", "1.1.0"))
        assertEquals(emptyList<Any>(), phone.given)
        assertEquals(Updates.State.Pinned, updates.state)
        val before = core.looks
        updates.check()
        updates.lookDaily()
        assertEquals(before, core.looks)
    }

    @Test
    fun aDebugBuildNeverUpdatesItself() {
        val updates = session(source = null).updates
        set()
        show(updates)
        compose.onNodeWithText("A debug build doesn't update itself.").assertExists()
        compose.onNodeWithText("Check for Updates").assertDoesNotExist()
        updates.check()
        updates.lookDaily()
        updates.request()
        assertEquals(0, core.looks)
        assertNull(core.updating)
        // This test runs in a debug build: its manifest has no key.
        assertNull(UpdateSource.of(app))
    }

    @Test
    fun androidHasToAllowItBeforeAnythingIsDownloaded() {
        phone.isAllowed = false
        val updates = session().updates
        set()
        core.release = { "1.1.0" }
        show(updates)
        updates.check()
        compose.onNodeWithText("Update to 1.1.0…").performClick()
        compose.onNodeWithText("Allow updates first").assertExists()
        assertNull(core.updating)
        compose.onNodeWithText("Open settings").performClick()
        compose.waitForIdle()
        assertEquals(1, phone.asked)
        phone.isAllowed = true
        updates.returned()
        compose.onNodeWithText("Allow updates first").assertDoesNotExist()
        compose.onNodeWithText("Update to 1.1.0…").performClick()
        compose.waitForIdle()
        assertEquals("1.1.0", core.updating)
    }

    @Test
    fun itLooksOnceADayOnItsOwnAndOnlyIfTheUserLeftThatOn() {
        val updates = session().updates
        updates.lookDaily()
        assertEquals("before the settings are there", 0, core.looks)
        set(check = false)
        updates.lookDaily()
        assertEquals(0, core.looks)
        set()
        core.release = { throw IllegalStateException("offline") }
        updates.lookDaily()
        assertEquals("nobody asked, so nothing is said", Updates.State.Idle, updates.state)
        core.release = { null }
        updates.lookDaily()
        updates.lookDaily()
        assertEquals("the one that failed, and one", 2, core.looks)
        now += 25 * 60 * 60_000L
        updates.lookDaily()
        assertEquals(3, core.looks)
        now -= 90L * 24 * 60 * 60_000L
        updates.lookDaily()
        assertEquals("a clock that was set back", 4, core.looks)
    }

    /** The app's own look at the package: Android checks most of it again, but says less. */
    @Test
    fun onlyTheSameAppFromTheSameSignerAndNewerReplacesThisOne() {
        val own = PackageFacts("app", "1.0.0", 100, setOf("a"))
        val good = PackageFacts("app", "1.1.0", 110, setOf("a"))
        assertNull(own.refuses(good, "1.1.0"))
        for ((why, bad) in listOf(
            "another signature" to good.copy(signers = setOf("b")),
            "one signer more" to good.copy(signers = setOf("a", "b")),
            "no signature" to good.copy(signers = emptySet()),
            "another app" to good.copy(name = "app.debug"),
            "another version than approved" to good.copy(version = "1.2.0"),
            "an older package under a newer name" to good.copy(code = 90),
            "the same package" to good.copy(code = 100),
            "no package" to null,
        )) assertNotNull(why, own.refuses(bad, "1.1.0"))
        assertNotNull("a copy without a signature trusts nobody", own.copy(signers = emptySet()).refuses(good.copy(signers = emptySet()), "1.1.0"))
    }

    @Test
    fun onlyTheUsersNoIsWithoutAReason() {
        assertNull(InstallAnswer.words(PackageInstaller.STATUS_FAILURE_ABORTED))
        for (status in listOf(PackageInstaller.STATUS_FAILURE, PackageInstaller.STATUS_FAILURE_CONFLICT, PackageInstaller.STATUS_FAILURE_INVALID, 99)) assertNotNull(InstallAnswer.words(status))
    }
}
