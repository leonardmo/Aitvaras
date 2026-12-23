package app.aitvaras.android

import android.net.Uri
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Attachments
import app.aitvaras.android.session.FileStage
import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.aitvaras_viewmodels.AttachmentKind
import uniffi.aitvaras_viewmodels.AttachmentView

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class AttachmentsTest {
    private val context = RuntimeEnvironment.getApplication()
    private val files = SharedFiles(context)
    private val discarded = mutableListOf<String>()
    private val stage = object : FileStage {
        override suspend fun stage(path: String) = if ("bad" in path) throw IOException("Can't be read") else view(File(path).name)
        override suspend fun discard(id: String) {
            discarded += id
        }
    }

    private fun view(id: String) = AttachmentView(id, id, AttachmentKind.FILE, "text/plain", 1uL, null, null, null, null, null)

    @Test
    fun aNameFromAnotherAppCannotLeaveItsFolder() {
        assertEquals("passwd", SharedFiles.safeName("../../etc/passwd"))
        assertEquals("x.txt", SharedFiles.safeName("C:\\temp\\x.txt"))
        for (nothing in listOf(null, "", "..", ".", "a/..", "\n")) assertEquals("File", SharedFiles.safeName(nothing))
        assertEquals(120, SharedFiles.safeName("a".repeat(500) + ".txt").length)
        assertTrue(SharedFiles.safeName("a".repeat(500) + ".txt").endsWith(".txt"))
    }

    @Test
    fun aCopyIsGoneAfterItsUseAndTooLargeOnesAreRefused() = runBlocking {
        val uri = Uri.parse("content://other.app/notes.txt")
        val content = shadowOf(context.contentResolver)
        content.registerInputStream(uri, ByteArrayInputStream("hello".toByteArray()))
        lateinit var copy: File
        val text = files.withCopy(uri, "notes.txt") {
            copy = it
            it.readText()
        }
        assertEquals("hello", text)
        assertFalse(copy.exists())
        content.registerInputStream(uri, ByteArrayInputStream(ByteArray(20)))
        assertThrows(IOException::class.java) { runBlocking { files.withCopy(uri, "notes.txt", limit = 10) { } } }
        assertEquals(emptyList<File>(), File(context.cacheDir, "incoming").walk().filter { it.isFile }.toList())
    }

    @Test
    fun aRefusedFileStaysWithItsReasonAndIsNotSent() = runTest {
        val attachments = Attachments(stage, files, this)
        attachments.add("good") { it("/good") }
        attachments.add("bad") { it("/bad") }
        assertTrue(attachments.adding)
        advanceUntilIdle()
        assertFalse(attachments.adding)
        assertEquals(listOf("good"), attachments.ready.map { it.id })
        assertEquals(true, attachments.items[1].refused?.contains("Can't be read"))
        attachments.sent(setOf("good"))
        assertEquals(0, attachments.items.size)
    }

    @Test
    fun aFileRemovedWhileItIsAddedIsDiscarded() = runTest {
        val attachments = Attachments(stage, files, this)
        val gate = CompletableDeferred<Unit>()
        attachments.add("slow") {
            gate.await()
            it("/slow")
        }
        attachments.remove(attachments.items.single())
        gate.complete(Unit)
        advanceUntilIdle()
        assertEquals(listOf("slow"), discarded)
        assertEquals(0, attachments.items.size)
    }
}
