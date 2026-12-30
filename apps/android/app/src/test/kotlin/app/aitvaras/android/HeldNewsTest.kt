package app.aitvaras.android

import app.aitvaras.android.session.HeldNews
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** A notification waits while the user is active on another device (D39), and is never lost over it. */
class HeldNewsTest {
    private val time = mutableMapOf<String, CompletableDeferred<Boolean>>()
    private val posted = mutableListOf<String>()
    private var awake = 0
    private val held = HeldNews(CoroutineScope(Dispatchers.Unconfined), { time.getOrPut(it) { CompletableDeferred() }.await() }) {
        awake += 1
        { awake -= 1 }
    }

    @Test
    fun itWaitsUntilTheCoreSaysSoAndKeepsThePhoneAwakeForIt() {
        held.post("mac", "a") { posted += "a" }
        assertEquals(emptyList<String>(), posted)
        assertEquals(1, awake)
        time.getValue("mac").complete(true)
        assertEquals(listOf("a"), posted)
        assertEquals(0, awake)
        // The next one asks anew.
        held.post("mac", "a") { posted += "a again" }
        assertEquals(listOf("a", "a again"), posted)
    }

    @Test
    fun whatWasAnsweredMeanwhileNeverShows() {
        held.post("mac", "a") { posted += "a" }
        held.post("mac", "b") { posted += "b" }
        held.settle("mac", "a")
        assertEquals("the answered one no longer keeps it awake", 1, awake)
        time.getValue("mac").complete(true)
        assertEquals(listOf("b"), posted)
    }

    @Test
    fun newerNewsOfAChatTakesItsPlaceWithoutWaitingLonger() {
        var asks = 0
        val answer = CompletableDeferred<Boolean>()
        val held = HeldNews(CoroutineScope(Dispatchers.Unconfined), { asks += 1; answer.await() }) { {} }
        held.post("mac", "a") { posted += "waits" }
        held.post("mac", "a") { posted += "failed" }
        answer.complete(true)
        assertEquals(1, asks)
        assertEquals(listOf("failed"), posted)
    }

    @Test
    fun aCoreThatFailsNeverSwallowsIt() {
        val held = HeldNews(CoroutineScope(Dispatchers.Unconfined), { error("gone") }) { {} }
        held.post("mac", "a") { posted += "a" }
        assertEquals(listOf("a"), posted)
    }

    @Test
    fun aCoreThatEndsPostsNothing() {
        held.post("mac", "a") { posted += "a" }
        time.getValue("mac").complete(false)
        assertTrue(posted.isEmpty())
        assertEquals(0, awake)
    }
}
