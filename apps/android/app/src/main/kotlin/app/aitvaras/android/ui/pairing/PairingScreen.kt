package app.aitvaras.android.ui.pairing

import androidx.compose.ui.graphics.drawscope.rotate
import androidx.annotation.DrawableRes
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.aitvaras.android.R
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.Backdrop
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.GlassButton
import app.aitvaras.android.ui.Surfaces
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.Tile
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.diagonal
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.group
import app.aitvaras.android.ui.loopPhase
import app.aitvaras.android.ui.smooth
import app.aitvaras.android.ui.surface
import app.aitvaras.tokens.AitvarasTokens as T
import java.time.Duration
import uniffi.aitvaras_viewmodels.GroupState

@Composable
fun PairingScreen(session: Session) {
    val form = rememberPairForm(session)
    Scanning(form) {
        when (val state = session.group.state) {
            is GroupState.Waiting -> Waiting(session, state)
            else -> Unpaired(session, state as? GroupState.Removed, form)
        }
    }
}

/** The first start: the dragon and one decision. */
@Composable
private fun Unpaired(session: Session, removed: GroupState.Removed?, form: PairForm) = HeroPage({
    Mark(132)
    Text(
        "Aitvaras", Modifier.padding(top = T.Space.sm).semantics { heading() }, color = T.Color.Text.primary(),
        style = TypeRole.Title1.style(T.FontWeight.bold).copy(fontSize = 34.sp, lineHeight = 40.sp),
    )
    HeroText(
        if (removed != null) "${removed.by ?: "Another device"} removed this phone. Pair it again to use Aitvaras here."
        else "Your agents run on your Mac or server. Pair this phone to follow them, answer them and start new work.",
    )
    session.devicesProblem?.let { HeroText(it) }
}) { PairButtons(session, form) }

/** The dragon in the ember gradient of the app's mark. */
@Composable
internal fun Mark(size: Int, gray: Boolean = false) {
    if (gray) return Symbol(R.drawable.dragon_mark, tint = T.Color.Text.tertiary(), size = size.dp)
    val ember = T.Gradient.ember().diagonal()
    Symbol(
        R.drawable.dragon_mark,
        Modifier.graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen).drawWithContent {
            drawContent()
            drawRect(ember, blendMode = BlendMode.SrcIn)
        },
        tint = Color.Black, size = size.dp,
    )
}

@Composable
private fun Waiting(session: Session, state: GroupState.Waiting) {
    var asking by remember { mutableStateOf(false) }
    HeroPage({
        Ring(R.drawable.sym_devices, turns = true)
        HeroTitle(if (state.on.isEmpty()) "Say yes on another of your devices" else "Say yes on ${state.on.joinToString(" or ")}")
        HeroText("Check that it shows the same code.")
        Code(state.code)
    }) { HeroButton("Stop Waiting", ButtonKind.Secondary) { asking = true } }
    if (asking) Ask(
        "Stop waiting?", { asking = false }, "Keep Waiting",
        {
            AitvarasButton("Stop Waiting", kind = ButtonKind.DestructiveConfirm) {
                asking = false
                session.act { session.core.stopWaiting() }
            }
        },
    ) { AskText("This phone forgets the devices it paired with. You can pair it again.") }
}

/** The code, a box for each character. */
@Composable
private fun Code(code: String) = FlowRow(
    Modifier.padding(top = T.Space.lg).clearAndSetSemantics { contentDescription = "Code ${code.toList().joinToString(" ")}" },
    horizontalArrangement = Arrangement.spacedBy(T.Space.sm, Alignment.CenterHorizontally), verticalArrangement = Arrangement.spacedBy(T.Space.sm),
) {
    // More characters than four share the width.
    val width = if (code.count { it.isLetterOrDigit() } > 5) 40.dp else 52.dp
    for (one in code) if (one.isLetterOrDigit()) Box(Modifier.size(width, 64.dp).surface(Surfaces.group(), T.Radius.lg), contentAlignment = Alignment.Center) {
        val size = with(LocalDensity.current) { 30.dp.toSp() }
        Text("$one", color = T.Color.Text.primary(), style = TypeRole.Title1.style(T.FontWeight.bold).copy(fontSize = size, fontFeatureSettings = "tnum"))
    } else Spacer(Modifier.width(T.Space.xs))
}

// ---------- the pages of a first start

/** One thing in the middle and what to do about it at the bottom, on the backdrop. */
@Composable
internal fun HeroPage(hero: @Composable ColumnScope.() -> Unit, buttons: @Composable ColumnScope.() -> Unit) = BoxWithConstraints(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
    val high = maxHeight
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).heightIn(min = high).padding(start = T.Space.xl + 4.dp, end = T.Space.xl + 4.dp, top = T.Space.lg, bottom = T.Space.lg)) {
        // The room around it is what is left; with none left the page scrolls.
        Spacer(Modifier.weight(1f))
        Column(Modifier.fillMaxWidth().padding(vertical = T.Space.xl), Arrangement.spacedBy(T.Space.md), Alignment.CenterHorizontally, hero)
        Spacer(Modifier.weight(1f))
        Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(6.dp), content = buttons)
    }
}

@Composable
internal fun HeroTitle(text: String) = Text(
    text, Modifier.semantics { heading() }, color = T.Color.Text.primary(), style = TypeRole.Title2.style(T.FontWeight.bold), textAlign = TextAlign.Center,
)

@Composable
internal fun HeroText(text: String) = Text(
    text, Modifier.widthIn(max = 300.dp), color = T.Color.Text.secondary(), style = TypeRole.Row.style().copy(lineHeight = 23.sp, lineBreak = LineBreak.Heading), textAlign = TextAlign.Center,
)

@Composable
internal fun HeroButton(text: String, kind: ButtonKind, enabled: Boolean = true, @DrawableRes symbol: Int? = null, onClick: () -> Unit) {
    // Link text is too weak on the bare backdrop, so it lies on glass.
    if (kind == ButtonKind.Plain) GlassButton(text, kind = kind, enabled = enabled, height = 56.dp, radius = 28.dp, onClick = onClick)
    else AitvarasButton(text, Modifier.fillMaxWidth(), kind, enabled, symbol = symbol, height = 56.dp, radius = 28.dp, onClick = onClick)
}

/** A raised tile in a ring, which turns while something is awaited. */
@Composable
internal fun Ring(@DrawableRes symbol: Int, turns: Boolean = false, icon: Dp = 34.dp) = Box(Modifier.padding(bottom = 10.dp).size(132.dp), contentAlignment = Alignment.Center) {
    val stroke = 5.dp
    if (turns) {
        val stops = T.Gradient.runningLoop().smooth()
        val phase = loopPhase(T.Duration.runningCycle)
        Canvas(Modifier.fillMaxSize().padding(T.Space.sm)) {
            val brush = Brush.sweepGradient(*stops.toTypedArray())
            rotate(phase.value * 360) { drawCircle(brush, (size.minDimension - stroke.toPx()) / 2, style = Stroke(stroke.toPx())) }
        }
    } else Box(Modifier.fillMaxSize().padding(T.Space.sm).border(stroke, T.Color.Fill.pressed(), CircleShape))
    Tile(symbol, size = 88.dp, icon = icon, raised = true)
}
