package app.aitvaras.android

import app.aitvaras.android.session.MemoryWords
import app.aitvaras.android.session.SettingValues
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.aitvaras_viewmodels.MemoryActorView
import uniffi.aitvaras_viewmodels.MemoryChangeKind
import uniffi.aitvaras_viewmodels.MemoryChangeRow
import uniffi.aitvaras_viewmodels.MemoryField

// org.json is Android's own, so these run on Robolectric.
@RunWith(RobolectricTestRunner::class)
class WordsTest {
    @Test
    fun settingValuesSurviveTheTripThroughJson() {
        for (text in listOf("", "Ask", "a \"quoted\" one\\", "Žaltys 🐉")) assertEquals(text, SettingValues.string(SettingValues.quoted(text)))
        assertEquals(true, SettingValues.bool("true"))
    }

    @Test
    fun aValueOfAnotherKindOrGarbageIsNothing() {
        assertNull(SettingValues.bool("\"true\""))
        assertNull(SettingValues.string("5"))
        assertNull(SettingValues.string(""))
        assertNull(SettingValues.string("{\"a\":"))
    }

    @Test
    fun aMemoryChangeSaysWhatWasThereBefore() {
        val change = MemoryChangeRow(
            "c", "m", MemoryChangeKind.CHANGED, "Trip", MemoryActorView.Agent("codex", "chat", null), 0uL, listOf(MemoryField.TEXT), "It starts on May 2", true,
        )
        assertEquals("Changed: “Trip” (was “It starts on May 2”)", MemoryWords.change(change))
        assertEquals("Codex in a chat on another device", MemoryWords.by(change.by))
        assertEquals("Moved to trash: Erased", MemoryWords.change(change.copy(kind = MemoryChangeKind.TRASHED, title = null, textBefore = null)))
    }
}
