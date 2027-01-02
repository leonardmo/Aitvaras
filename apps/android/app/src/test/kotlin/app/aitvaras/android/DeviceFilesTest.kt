package app.aitvaras.android

import android.Manifest
import android.app.NotificationManager
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInfo
import android.webkit.MimeTypeMap
import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.AppPackage
import app.aitvaras.android.device.FileNotice
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.PackageQuestion
import app.aitvaras.android.session.PlacedFile
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.settings.InstallDialog
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.aitvaras_ffi.NotificationRequest
import uniffi.aitvaras_viewmodels.FileRow
import uniffi.aitvaras_viewmodels.FileState

/** Files between devices (D51) on the phone: what shows, what a press opens, and that no app installs without the user. */
@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w412dp-h1000dp-xhdpi")
class DeviceFilesTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val app get() = compose.activity.application
    private val files by lazy { SharedFiles(app) }
    private val session by lazy {
        Session(SilentCore(), PhoneNotifier(app), files, CoroutineScope(Dispatchers.Unconfined), foldedStatus = { _, _ -> null }, cardDesk = { NoCards }, version = "1.0.0")
    }

    private fun row(id: String, device: String, state: FileState) = FileRow(id, device, id, "", null, 0uL, state)

    @Test
    fun aPageShowsItsDevicesFilesAndWhatWaitsForIt() {
        val mine = listOf(row("out", "server", FileState.STUCK), row("other", "mac", FileState.WAITING), row("in", "server", FileState.NEW))
        val theirs = listOf(row("there", "phone", FileState.OPENED))
        assertEquals(listOf("out", "other", "in"), PlacedFile.on(null, mine, theirs).map { it.row.id })
        assertEquals(listOf("out" to true, "there" to false), PlacedFile.on("server", mine, theirs).map { it.row.id to it.here })
    }

    @Test
    fun theNotificationLeadsToItsFileAndHidesItsNameOnALockedPhone() {
        shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        PhoneNotifier(app).post(NotificationRequest("file-ab12-0b5e-2f3c", "“Report.pdf” from Server", "Garden", false, null, false))
        val shown = shadowOf(app.getSystemService(NotificationManager::class.java)).allNotifications.single()
        assertEquals("files", shown.channelId)
        assertEquals("A file arrived", shown.publicVersion.extras.getString(android.app.Notification.EXTRA_TITLE))
        val intent = shadowOf(shown.contentIntent).savedIntent
        assertEquals("ab12" to "0b5e-2f3c", intent.getStringExtra(PhoneNotifier.DEVICE) to intent.getStringExtra(PhoneNotifier.FILE))
        for (other in listOf("device-waiting-a", "file-", "file-ab12", "chat-file-x")) assertNull(FileNotice.of(other))
    }

    @Test
    fun aFileOpensAsACopyInAnotherApp() = runBlocking {
        val kept = File(app.filesDir, "Report.pdf").apply { writeText("pdf") }
        session.fileActions.show(kept.path, "Report.pdf", "From Server")
        val opened = shadowOf(app).nextStartedActivity
        assertEquals(Intent.ACTION_VIEW, opened.action)
        assertEquals("application/pdf", files.type("Report.pdf"))
        assertTrue(opened.data.toString().startsWith("content://"))
        assertEquals(Intent.FLAG_GRANT_READ_URI_PERMISSION, opened.flags and (Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION))
        assertNull(session.fileActions.question)
        // One of no known kind may go to any app.
        session.fileActions.show(kept.path, "Makefile", "From Server")
        assertEquals("*/*", shadowOf(app).nextStartedActivity.type)

        // Attack: an app package whose name doesn't say so, which Android's installer would take.
        val unknown = "application/octet-stream"
        for ((name, type) in listOf("Garden" to unknown, "garden.apk." to unknown, "garden.build" to unknown, "Report.pdf" to "*/*", "a.zip" to "application/*")) {
            session.fileActions.show(app.packageResourcePath, name, "From Server", type)
            assertNull(name, shadowOf(app).nextStartedActivity)
            assertEquals(name, app.packageName, session.fileActions.question?.app?.id)
            session.fileActions.dismiss()
        }
    }

    /** Attack: a device sends an app package. Nothing starts before the user's click, nor without Android's permission. */
    @Test
    fun anAppPackageWaitsForTheUser() = runBlocking {
        val kept = File(app.filesDir, "garden.apk").apply { writeText("package") }
        // As a phone knows it; the simulated one knows no types.
        shadowOf(MimeTypeMap.getSingleton()).addExtensionMimeTypeMapping("apk", "application/vnd.android.package-archive")
        session.fileActions.show(kept.path, "garden.apk", "From Server")
        assertNull("nothing may start by itself", shadowOf(app).nextStartedActivity)
        assertNotNull(session.fileActions.question)
        // Not a package Android can read: there is nothing to install.
        assertNull(session.fileActions.question?.app)
        session.fileActions.install()
        assertNull(shadowOf(app).nextStartedActivity)

        val question = session.fileActions.question!!
        // Its maker chose the name, so nothing hidden in it reaches the dialog.
        val info = PackageInfo().apply {
            packageName = "app.example.garden"
            versionName = "1.4"
            applicationInfo = ApplicationInfo().apply {
                packageName = "app.example.garden"
                nonLocalizedLabel = "Gar\u202eden\nplanner"
            }
        }
        val read = files.named(info, question.file)
        assertEquals(AppPackage("Garden planner", "1.4", "app.example.garden"), read)
    }

    @Test
    fun theDialogSaysWhatItIsAndAsksForThePermissionFirst() {
        var steps = listOf<String>()
        var allowed by mutableStateOf(false)
        val question = PackageQuestion(File("garden.apk"), "garden.apk", "From Home server, chat “Garden” · 2.1 MB", AppPackage("Garden", "1.4", "app.example.garden"))
        compose.setContent { AitvarasTheme { InstallDialog(question, allowed, {}, { steps += "settings" }, { steps += "install" }) } }
        compose.onNodeWithText("Install “Garden”?").assertIsDisplayed()
        compose.onNodeWithText("Version 1.4, app.example.garden.").assertIsDisplayed()
        compose.onNodeWithText("Install…").assertDoesNotExist()
        compose.onNodeWithText("Open Settings").performClick()
        allowed = true
        compose.onNodeWithText("Install…").performClick()
        assertEquals(listOf("settings", "install"), steps)
    }

    @Test
    fun aFileThatIsNoAppHasNothingToInstall() {
        compose.setContent { AitvarasTheme { InstallDialog(PackageQuestion(File("x.apk"), "x.apk", "From Server", null), true, {}, {}, {}) } }
        compose.onNodeWithText("This file isn't an app that Android can read.").assertIsDisplayed()
        compose.onNodeWithText("Install…").assertDoesNotExist()
    }

    @Test
    fun aPictureIsSentAsItIs() = runBlocking {
        assertFalse(SharedFiles.safeName("../../x").contains('/'))
        assertEquals("application/octet-stream", files.type("data.zzzz"))
        assertEquals(SharedFiles.APP, files.type("Garden.APK"))
    }
}
