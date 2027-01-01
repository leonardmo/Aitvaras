package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.aitvaras_viewmodels.ServerChoiceView

enum class ServerAnswer(val title: String) { Not("Not"), Look("Only look"), Change("Look and change") }

/** What the user chose on a card for servers (D42). Nothing wider than what the agent asked for is chosen by itself. */
class ServerAnswers {
    private val chosen = mutableStateMapOf<String, ServerAnswer>()

    /** "Always in this project". */
    var always by mutableStateOf(false)

    operator fun get(ask: ServerChoiceView) = chosen[ask.server] ?: if (ask.change) ServerAnswer.Change else ServerAnswer.Look

    operator fun set(ask: ServerChoiceView, answer: ServerAnswer) { chosen[ask.server] = answer }

    fun named(asks: List<ServerChoiceView>, answer: ServerAnswer) = asks.filter { this[it] == answer }.map { it.server }

    fun any(asks: List<ServerChoiceView>) = asks.any { this[it] != ServerAnswer.Not }
}
