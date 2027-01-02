package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.ReviewState
import uniffi.aitvaras_viewmodels.ReviewView

/** What the review card offers, the same in every app (design/turns.json, "reviews"). */
class ReviewWords(val review: ReviewView) {
    enum class Action(val title: String) { Dismiss("Dismiss"), Open("Open"), Fix("Fix These"), Again("Review Again") }

    /** Nothing to fix: the tile is the finished one. */
    val finished get() = review.state == ReviewState.CLEAN

    val actions: List<Action>
        get() = when (review.state) {
            ReviewState.RUNNING -> listOf(Action.Open)
            ReviewState.FINDINGS, ReviewState.ANSWER -> listOf(Action.Dismiss, Action.Open, Action.Fix)
            ReviewState.CLEAN -> listOf(Action.Dismiss, Action.Open)
            ReviewState.FAILED, ReviewState.STOPPED -> listOf(Action.Dismiss, Action.Open, Action.Again)
        }.filter { it != Action.Open || review.chat != null }

    fun isOn(action: Action) = action != Action.Fix || review.canFix

    companion object {
        /** Above the findings: nobody checked them (D19). */
        const val UNCHECKED = "In the reviewer's words, not checked"
    }
}

/** The next messages the agent suggests that show: none while there is something in the message box (design/turns.json, "suggested"). */
fun shownSuggestions(suggestions: List<String>, text: String, attachments: Int, sending: Boolean = false): List<String> =
    if (text.isEmpty() && attachments == 0 && !sending) suggestions else emptyList()
