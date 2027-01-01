package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.aitvaras_viewmodels.QuestionAnswer
import uniffi.aitvaras_viewmodels.QuestionView
import uniffi.aitvaras_viewmodels.ToolMarkKind

/** What the user put into a card, kept while its row scrolls away and back. */
class CardInputs(explained: Explained = Explained.None) {
    /** What its command does, once asked. */
    val explaining = Explaining(explained)

    private val picks = mutableStateMapOf<String, Set<String>>()
    private val typed = mutableStateMapOf<String, String>()

    /** What a server's tools may do, where the user changed it. */
    val marks = mutableStateMapOf<String, ToolMarkKind>()

    /** What a card for servers lets the chat do. */
    val servers = ServerAnswers()

    /** The user answered; the device hasn't said so yet. The buttons rest until then. */
    var sent by mutableStateOf(false)

    /** A long command and its reason show whole. */
    var showsAll by mutableStateOf(false)

    fun isPicked(option: String, question: QuestionView) = option in picks[question.id].orEmpty()

    fun typed(question: QuestionView) = typed[question.id].orEmpty()

    fun pick(option: String, question: QuestionView) {
        val chosen = picks[question.id].orEmpty()
        if (question.multiple) {
            picks[question.id] = if (option in chosen) chosen - option else chosen + option
        } else {
            picks[question.id] = setOf(option)
            // One answer: an option replaces what was typed.
            typed.remove(question.id)
        }
    }

    fun type(text: String, question: QuestionView) {
        typed[question.id] = text
        if (!question.multiple && text.isNotEmpty()) picks.remove(question.id)
    }

    /** The chosen options in the question's order, then the user's own words. */
    fun values(question: QuestionView): List<String> {
        val chosen = question.options.map { it.label }.filter { isPicked(it, question) }
        val own = typed(question).trim()
        return if (own.isEmpty()) chosen else chosen + own
    }

    fun answers(questions: List<QuestionView>) = questions.map { QuestionAnswer(it.id, values(it)) }

    fun isComplete(questions: List<QuestionView>) = questions.all { question ->
        // Nothing to choose or type: only to acknowledge.
        (question.options.isEmpty() && !question.freeText) || values(question).isNotEmpty()
    }
}
