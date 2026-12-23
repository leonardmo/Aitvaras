package app.aitvaras.android

import app.aitvaras.android.session.ChatFinder
import app.aitvaras.android.session.SearchIn
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.aitvaras_viewmodels.ChatMatches
import uniffi.aitvaras_viewmodels.ChatSearch

@OptIn(ExperimentalCoroutinesApi::class)
class ChatFinderTest {
    private val asked = mutableListOf<ChatSearch>()
    private val jumps = mutableListOf<ULong>()

    private fun answer(request: ChatSearch): List<ChatMatches> {
        asked += request
        return listOf(ChatMatches("c", 3uL, listOf(2uL, 5uL, 9uL), request.selected?.let { "around $it" }.orEmpty()))
    }

    @Test
    fun typingSearchesOnceForTheLastText() = runTest {
        val finder = ChatFinder(null, this) { answer(it) }
        for (text in listOf("t", "te", "tea")) finder.ask(text)
        advanceUntilIdle()
        assertEquals(1, asked.count { it.chatId == null })
        assertEquals(setOf("tea"), asked.map { it.query }.toSet())
        assertEquals(setOf("c"), finder.hits.keys)
    }

    @Test
    fun aSearchOverAllChatsShowsTheTextAroundEachFirstMatch() = runTest {
        val finder = ChatFinder(null, this) { answer(it) }
        finder.ask("tea")
        advanceUntilIdle()
        assertEquals(listOf(null to null, "c" to 2uL), asked.map { it.chatId to it.selected })
        assertEquals("around 2", finder.hits["c"]?.preview)
        assertEquals(listOf(2uL, 5uL, 9uL), finder.hits["c"]?.rows)
    }

    @Test
    fun stepsThroughTheMatchesAndAround() = runTest {
        val finder = ChatFinder("c", this, jumps::add) { answer(it) }
        finder.ask("tea")
        advanceUntilIdle()
        assertEquals("3 matches", finder.position)
        finder.step(back = true)
        finder.step(back = false)
        advanceUntilIdle()
        assertEquals(listOf(9uL, 2uL), jumps)
        assertEquals("1 of 3", finder.position)
        assertEquals("around 2", finder.excerpt)
    }

    @Test
    fun aResultFromTheSearchOverAllChatsOpensAtItsMatch() = runTest {
        val finder = ChatFinder("c", this, jumps::add) { answer(it) }
        finder.ask("tea", SearchIn(thinking = true), first = 5uL)
        advanceUntilIdle()
        assertEquals(listOf(5uL), jumps)
        assertEquals("2 of 3", finder.position)
        assertEquals(true, asked.single().thinking)
    }

    @Test
    fun anEmptyFieldFindsNothingAndAFailureSaysSo() = runTest {
        val finder = ChatFinder(null, this) { error("broken") }
        finder.ask("tea")
        advanceUntilIdle()
        assertEquals(emptyMap<String, ChatMatches>(), finder.hits)
        assertFalse(finder.searching)
        assertEquals(false, finder.problem.isNullOrEmpty())
        finder.ask(" ")
        advanceUntilIdle()
        assertNull(finder.problem)
    }
}
