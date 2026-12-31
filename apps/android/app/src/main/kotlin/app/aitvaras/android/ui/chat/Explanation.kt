package app.aitvaras.android.ui.chat

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import app.aitvaras.android.session.Explain
import app.aitvaras.android.session.Explained
import app.aitvaras.android.session.Explaining
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.Motion
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T

/** The words of a card's head (design/turns.json, "explains"), as the Mac's `HeadWords`. */
data class HeadWords(
    /** The largest text; null while the explanation is on its way. */
    val headline: String?,
    /** Whose words the headline is. */
    val note: String? = null,
    /** The agent's own reason, apart from the headline. */
    val said: String? = null,
    /** What Aitvaras knows stands above the headline, which isn't its own. */
    val titled: Boolean = false,
    /** It failed: Explain tries again. */
    val retries: Boolean = false,
) {
    companion object {
        const val BY_MODEL = "Explained by a small model, which can be wrong"

        /** Under the agent's reason: nobody has checked it (D19). */
        const val BY_AGENT = "In the agent's words, not checked"
        const val FAILED = "Couldn't explain this command"
        const val OFF = "Explanations are off for this agent"
    }
}

/** [state] is null where nothing explains this request. */
fun RequestContent.head(state: Explained?, all: Boolean = false): HeadWords {
    val explained = if (command == null) null else state
    val said = shown(all).second
    val apart = said?.let { "The agent says, not checked: “$it”" }
    val without = if (said != null) HeadWords("“$said”", HeadWords.BY_AGENT, titled = true) else HeadWords(title)
    return when (explained) {
        Explained.None, Explained.Running -> HeadWords(null, said = apart, titled = true)
        is Explained.Done -> HeadWords(RequestContent.visible(explained.text), HeadWords.BY_MODEL, apart, titled = true)
        is Explained.Failed -> without.copy(retries = true)
        Explained.Off, null -> without
    }
}

/** The headline, or two quiet bars where an explanation will stand. */
@Composable
internal fun Headline(words: HeadWords) = AnimatedContent(
    words.headline, transitionSpec = { fadeIn(Motion.fade()) togetherWith fadeOut(Motion.quickFade()) using SizeTransform { _, _ -> Motion.fade() } }, label = "headline",
) { text ->
    if (text != null) Text(text, color = T.Color.Text.primary(), style = TypeRole.Title3.style(T.FontWeight.semibold)) else Bars()
}

@Composable
private fun Bars() {
    // One way takes a quarter of a needs-you row's slow breath. Without animations it stays at its end: whole.
    val way = T.Duration.needsYouBreath / 4
    val breath by rememberInfiniteTransition("explaining").animateFloat(
        T.Count.placeholderFaint, 1f, infiniteRepeatable(tween(way, easing = T.Easing.inOut), RepeatMode.Reverse), "bars",
    )
    Column(
        Modifier.fillMaxWidth().padding(vertical = T.Space.xs).graphicsLayer { alpha = breath }
            .clearAndSetSemantics { contentDescription = "Explaining this command" },
        verticalArrangement = Arrangement.spacedBy(T.Space.s),
    ) {
        for (width in listOf(1f, 0.6f)) Box(Modifier.fillMaxWidth(width).height(T.Space.md).background(T.Color.Fill.secondary(), RoundedCornerShape(T.Radius.sm)))
    }
}

/** Explain and what comes of it, in a command's opened row. Nothing runs before it is pressed. */
@Composable
internal fun ExplainBlock(explaining: Explaining, explain: Explain) = Column {
    @Composable
    fun note(text: String) = Text(text, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    when (val state = explaining.state) {
        Explained.None -> LineButton("Explain") { explain(explaining) }
        Explained.Running -> note("Explaining…")
        Explained.Off -> note(HeadWords.OFF)
        is Explained.Done -> {
            Text(RequestContent.visible(state.text), color = T.Color.Text.primary(), style = TypeRole.Body.style())
            note(HeadWords.BY_MODEL)
        }
        is Explained.Failed -> {
            note(state.why)
            LineButton("Explain") { explain(explaining) }
        }
    }
}
