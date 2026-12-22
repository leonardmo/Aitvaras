package app.aitvaras.android

import app.aitvaras.android.session.CardInputs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.aitvaras_viewmodels.QuestionOptionView
import uniffi.aitvaras_viewmodels.QuestionView

class CardInputsTest {
    private fun question(multiple: Boolean = false, options: List<String> = listOf("A", "B"), freeText: Boolean = true) =
        QuestionView("q", "Which?", options.map { QuestionOptionView(it, "") }, multiple, freeText)

    @Test
    fun oneAnswerIsEitherAnOptionOrTheUsersOwnWords() {
        val inputs = CardInputs()
        val question = question()
        assertFalse(inputs.isComplete(listOf(question)))
        inputs.pick("A", question)
        inputs.pick("B", question)
        assertEquals(listOf("B"), inputs.values(question))
        inputs.type(" mine ", question)
        assertEquals(listOf("mine"), inputs.values(question))
        inputs.pick("A", question)
        assertEquals(listOf("A"), inputs.values(question))
    }

    @Test
    fun severalAnswersKeepTheOptionsOrder() {
        val inputs = CardInputs()
        val question = question(multiple = true)
        inputs.pick("B", question)
        inputs.pick("A", question)
        inputs.type("more", question)
        assertEquals(listOf("A", "B", "more"), inputs.values(question))
        inputs.pick("A", question)
        assertEquals(listOf("B", "more"), inputs.values(question))
    }

    @Test
    fun blankWordsAreNoAnswerAndAPlainNoticeNeedsNone() {
        val inputs = CardInputs()
        inputs.type("   ", question())
        assertFalse(inputs.isComplete(listOf(question())))
        assertTrue(inputs.isComplete(listOf(question(options = emptyList(), freeText = false))))
    }
}
