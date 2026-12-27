package app.aitvaras.android

import android.content.Context
import android.content.ContextWrapper
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.SOMETHING_WENT_WRONG
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.Start
import app.aitvaras.android.session.StartProblem
import app.aitvaras.android.session.contained
import app.aitvaras.android.session.place
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.Root
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLog
import uniffi.aitvaras_ffi.AitvarasCore
import uniffi.aitvaras_ffi.InternalException
import uniffi.aitvaras_ffi.NoHandle
import uniffi.aitvaras_viewmodels.OpenException

/** A failed start and an error in the background never end the app (android.md, "When something goes wrong"). */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class StartTest {
    @get:Rule
    val compose = createComposeRule()

    private val broken = OpenException.Failed("Aitvaras can't read its data. Nothing was changed.\n\nfile is not a database")

    @Test
    fun aFailureSaysWhatHappenedAndWhy() {
        assertEquals(StartProblem("Aitvaras couldn't start", "Aitvaras can't read its data. Nothing was changed.", "file is not a database"), StartProblem.of(broken))
        assertNull(StartProblem.of(OpenException.NoBackup("Free up some space.")).detail)
        assertEquals("a\n\nb", StartProblem.of(OpenException.UpdateFailed("Restored.\n\na\n\nb", "/backups")).detail)
        assertFalse("only an update helps", StartProblem.of(OpenException.NewerData("Update.")).canTryAgain)
        assertTrue(StartProblem.of(OpenException.AlreadyRunning("Quit it first")).canTryAgain)
    }

    @Test
    fun aMissingLibraryIsSaidInWords() {
        val problem = StartProblem.of(UnsatisfiedLinkError("dlopen failed"))
        assertEquals("dlopen failed", problem.detail)
        assertFalse("it fails the same way until the app is installed again", problem.canTryAgain)
        assertFalse("dlopen" in problem.text)
        assertEquals("another version", StartProblem.of(ExceptionInInitializerError(IllegalStateException("another version"))).detail)
    }

    /** The screen would stay empty without the reason, and nothing would try again. */
    @Test
    fun aKeystoreThatCantBeOpenedIsSaidAndTriedAgain() {
        val context = RuntimeEnvironment.getApplication()
        val core = SilentCore()
        val session = Session(core, PhoneNotifier(context), SharedFiles(context), CoroutineScope(Dispatchers.Unconfined))
        // The JVM has no Android Keystore.
        runBlocking { attachedApp().connect(session) }
        assertTrue(session.devicesProblem != null)
        runBlocking { session.connect(NoKeys, File("peers"), "Phone", "0") }
        assertNull(session.devicesProblem)
    }

    /** Else the next try finds the data in use. */
    @Test
    fun screensThatCantStartCloseTheCore() = runBlocking {
        var closed = 0
        val core = object : AitvarasCore(NoHandle) {
            override suspend fun shutdown() {
                closed++
            }
        }
        val failed = runCatching { Session.over(core) { error("on purpose") } }
        assertEquals("on purpose", failed.exceptionOrNull()?.message)
        assertEquals(1, closed)
    }

    @Test
    fun aProcessThatIsBrokenStillEnds() {
        val told = mutableListOf<String>()
        val handler = contained { told += it }
        assertTrue(runCatching { handler.handleException(handler, OutOfMemoryError()) }.exceptionOrNull() is OutOfMemoryError)
        assertEquals(emptyList<String>(), told)
    }

    @Test
    fun aFailedStartIsTriedAgainUntilItWorks() {
        val clock = TestScope(StandardTestDispatcher())
        val answers = ArrayDeque(listOf<Throwable?>(broken, IOException("disk"), UnsatisfiedLinkError("no library"), null))
        var opened = 0
        val start = Start(clock, { answers.removeFirst()?.let { throw it } ?: "core" }) { opened++ }
        start.begin()
        clock.runCurrent()
        for (left in listOf(3, 2, 1)) {
            assertTrue(start.problem != null)
            assertEquals(left, answers.size)
            start.tryAgain()
            start.tryAgain()
            assertTrue(start.triesAgain)
            assertNull(start.problem)
            clock.advanceTimeBy(400)
            assertEquals("a new try shows", left, answers.size)
            clock.advanceTimeBy(200)
            assertFalse(start.triesAgain)
        }
        assertNull(start.problem)
        assertEquals(1, opened)
    }

    /** What the core or the app was working on may stand in the text of an error. */
    @Test
    fun anErrorInTheBackgroundEndsNothingAndQuotesNothing() {
        val told = mutableListOf<String>()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + contained { told += it })
        scope.launch { error("dear diary") }
        var ran = false
        scope.launch { ran = true }
        assertTrue(ran)
        assertEquals(listOf(SOMETHING_WENT_WRONG), told)
        val logged = ShadowLog.getLogsForTag("Aitvaras").joinToString { "${it.msg} ${it.throwable}" }
        assertTrue(logged, "StartTest.kt" in logged && "diary" !in logged)
        assertFalse("diary" in IllegalStateException("dear diary").place())
        for (error in listOf(InternalException("dear diary"), uniffi.aitvaras_viewmodels.InternalException("dear diary"), IllegalStateException("dear diary"))) {
            assertEquals(SOMETHING_WENT_WRONG, error.words())
        }
    }

    @Test
    fun theScreenGoesFromTheProblemToTheAppAndTheCrashNote() {
        val context = RuntimeEnvironment.getApplication()
        val second = CompletableDeferred<Unit>()
        var tries = 0
        var session: Session? = null
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val start = Start(scope, {
            if (tries++ == 0) throw broken
            second.await()
            Session(SilentCore(), PhoneNotifier(context), SharedFiles(context), scope)
        }) { session = it }
        start.begin()
        var read = 0
        val shown = androidx.compose.runtime.mutableIntStateOf(0)
        compose.setContent { AitvarasTheme(dark = false) { shown.intValue.let { Root(session, start, crashed = read == 0) { read++; shown.intValue++ } } } }
        compose.onNodeWithText("file is not a database").assertIsDisplayed()
        compose.onNodeWithText("Aitvaras closed unexpectedly").assertDoesNotExist()
        compose.onNodeWithText("Try Again").performClick()
        compose.mainClock.autoAdvance = false
        compose.mainClock.advanceTimeByFrame()
        compose.onNodeWithText("Opening Aitvaras…").assertIsDisplayed()
        second.complete(Unit)
        org.robolectric.Shadows.shadowOf(context.mainLooper).idleFor(java.time.Duration.ofSeconds(1))
        shown.intValue++
        compose.mainClock.advanceTimeBy(1_000)
        compose.onNodeWithText("Aitvaras closed unexpectedly").assertIsDisplayed()
        compose.onNodeWithText("OK").performClick()
        compose.mainClock.advanceTimeBy(1_000)
        compose.onNodeWithText("Aitvaras closed unexpectedly").assertDoesNotExist()
        assertEquals(1, read)
    }
}

/** The app itself, over the one of the test and not started. */
internal fun attachedApp() = AitvarasApp().also {
    ContextWrapper::class.java.getDeclaredMethod("attachBaseContext", Context::class.java).apply { isAccessible = true }.invoke(it, RuntimeEnvironment.getApplication())
}
