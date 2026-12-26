package app.aitvaras.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import app.aitvaras.android.session.StartProblem
import app.aitvaras.android.ui.pairing.HeroButton
import app.aitvaras.android.ui.pairing.HeroPage
import app.aitvaras.android.ui.pairing.HeroText
import app.aitvaras.android.ui.pairing.HeroTitle
import app.aitvaras.android.ui.pairing.Mark
import app.aitvaras.tokens.AitvarasTokens as T

/** Why the app didn't start, and the way on (android.md, "When something goes wrong"). */
@Composable
fun StartProblemPage(problem: StartProblem, tryAgain: () -> Unit) = HeroPage({
    Mark(96, gray = true)
    HeroTitle(problem.title)
    HeroText(problem.text)
    problem.detail?.let { detail ->
        SelectionContainer(Modifier.clip(RoundedCornerShape(T.Radius.smTouch)).background(T.Color.Surface.code()).padding(horizontal = T.Space.md, vertical = T.Space.sm)) {
            Text(detail, color = T.Color.Text.primary(), style = TypeRole.Footnote.style().copy(fontFamily = FontFamily.Monospace))
        }
    }
}) { if (problem.canTryAgain) HeroButton("Try Again", ButtonKind.Primary, onClick = tryAgain) }

@Composable
fun OpeningPage() = HeroPage({
    Mark(96)
    HeroTitle("Opening Aitvaras…")
    Box(Modifier.fillMaxWidth(0.6f).height(T.Space.xs).clip(CircleShape).background(T.Color.Fill.pressed()).runningFlow())
}) {}

/** After a crash. Next to OK is a place for sending a report. */
@Composable
fun CrashNote(read: () -> Unit) = Ask("Aitvaras closed unexpectedly", read, null, { AitvarasButton("OK", kind = ButtonKind.Plain, onClick = read) }) {
    AskText("Your chats and drafts are still here.")
}
