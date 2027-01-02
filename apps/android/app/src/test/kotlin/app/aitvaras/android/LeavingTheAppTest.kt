package app.aitvaras.android

import android.os.Looper
import app.aitvaras.android.device.MicrophoneProblem
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.device.SharedFiles
import app.aitvaras.android.session.Dictation
import app.aitvaras.android.session.Session
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.AfterClass
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.BeforeClass
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import uniffi.aitvaras_viewmodels.DictationView
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.SpeechModel
import uniffi.aitvaras_viewmodels.SpeechModelState

/** What Android tells the app's real activity when the user leaves, while a recording runs (android.md, "Leaving the app"). */
@RunWith(RobolectricTestRunner::class)
@Config(application = AitvarasApp::class)
class LeavingTheAppTest {
    private val phone = SilentCore()
    private val microphone = FakeMicrophone()
    private val app = RuntimeEnvironment.getApplication() as AitvarasApp
    private val place = DraftPlace.NewChat(null)
    private lateinit var session: Session
    private lateinit var activity: ActivityController<MainActivity>

    private fun session() = Session(
        phone, PhoneNotifier(app), SharedFiles(app), CoroutineScope(Dispatchers.Main.immediate), foldedStatus = { _, _ -> null }, microphone = microphone,
    ).also { phone.dictation.onDictation(DictationView(SpeechModel("Parakeet v3", 1uL, SpeechModelState.Ready), emptyList())) }

    /** Not made visible, so nothing is drawn: only what the activity is told counts. */
    @Before
    fun recording() {
        session = session()
        app.session = session
        activity = Robolectric.buildActivity(MainActivity::class.java).create().start().resume().topActivityResumed(true)
        idle()
        session.dictation.press(session.drafts[place]) { true }
        idle()
        assertTrue(microphone.listens)
        assertEquals(listOf("here"), phone.presence)
    }

    /** The core opens slower than the screen, and the mic is pressed without a touch, as with TalkBack. */
    @Test
    fun speakingCountsAlsoWhenTheCoreOpenedLate() {
        session.dictation.discard(place)
        idle()
        app.session = null
        phone.presence.clear()
        val late = session()
        app.session = late
        late.dictation.press(late.drafts[place]) { true }
        idle()
        microphone.say()
        idle()
        assertEquals(listOf("here"), phone.presence)
    }

    /** After a cold start Android says that the app is in front before there is anyone to tell. */
    @Test
    fun aColdStartCountsOnceTheCoreIsOpen() {
        phone.presence.clear()
        app.session = null
        app.show(session())
        assertEquals(listOf("here"), phone.presence)
        // Opened while another app is in front: nobody is here.
        phone.presence.clear()
        activity.topActivityResumed(false)
        phone.presence.clear()
        app.session = null
        app.show(session())
        assertEquals(emptyList<String>(), phone.presence)
        activity.pause()
        app.session = null
        app.show(session())
        assertEquals(emptyList<String>(), phone.presence)
    }

    private fun idle(ms: Long = 50) = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    @Test
    fun offTheScreenTheRecordingEndsLikeTheMic() {
        activity.topActivityResumed(false).pause()
        idle()
        assertTrue("Android's own question and the notification shade don't end it", microphone.listens)
        activity.stop()
        idle()
        assertEquals(listOf("begin", "finish r1 false"), phone.dictated.filterNot { it.startsWith("append") })
    }

    /** Behind another app Android gives no sound, which isn't an app that took the microphone. */
    @Test
    fun soundThatStopsWhileTheUserLeavesIsNoInterruption() {
        activity.topActivityResumed(false).pause()
        microphone.end(MicrophoneProblem.Taken)
        idle()
        assertEquals(listOf("begin", "finish r1 false"), phone.dictated.filterNot { it.startsWith("append") })
        assertNull(session.dictation.note)
    }

    @Test
    fun aCallWhileTheAppIsInFrontIsOne() {
        microphone.end(MicrophoneProblem.Taken)
        idle()
        assertEquals("interrupt r1", phone.dictated.last())
    }

    /** The microphone hears a little more, until the app is off the screen. That isn't the user using this phone (D41). */
    @Test
    fun soundAfterTheUserLeftDoesntSayTheyAreHere() {
        activity.topActivityResumed(false)
        microphone.say()
        idle()
        assertTrue(session.dictation.field(place) is Dictation.Field.Recording)
        assertEquals(listOf("here", "left"), phone.presence)
        activity.topActivityResumed(true)
        assertEquals(listOf("here", "left", "here"), phone.presence)
    }

    /** The app starts before anything of a test runs, and brings its own handler for crashes. */
    companion object {
        private var crashing: Thread.UncaughtExceptionHandler? = null

        @BeforeClass
        @JvmStatic
        fun keep() {
            crashing = Thread.getDefaultUncaughtExceptionHandler()
        }

        @AfterClass
        @JvmStatic
        fun restore() = Thread.setDefaultUncaughtExceptionHandler(crashing)
    }
}
