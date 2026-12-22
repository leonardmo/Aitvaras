package app.aitvaras.android.ui

import android.graphics.Bitmap
import android.graphics.Color as AndroidColor
import androidx.compose.ui.graphics.ImageShader
import androidx.compose.ui.graphics.ShaderBrush
import androidx.compose.ui.graphics.TileMode
import androidx.compose.ui.graphics.asImageBitmap
import java.util.Random
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.StartOffset
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.keyframes
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.unit.Dp
import app.aitvaras.tokens.AitvarasTokens as T
import java.time.Duration

/** Runs from 0 to 1 over and over. Read it only while drawing. */
@Composable
fun loopPhase(millis: Int): State<Float> =
    rememberInfiniteTransition("loop").animateFloat(0f, 1f, infiniteRepeatable(tween(millis, easing = LinearEasing)), "phase")

/** The gradient that flows through whatever runs. */
@Composable
fun Modifier.runningFlow(millis: Int = T.Duration.runningCycle, alpha: Float = 1f): Modifier {
    val stops = T.Gradient.runningLoop().let { loop -> remember(loop, alpha) { loop.smooth().map { (at, color) -> at to color.copy(alpha = alpha) } } }
    val phase = loopPhase(millis)
    return drawWithCache {
        val flow = flow(stops, 3f)
        onDrawBehind { flow(phase.value) }
    }
}

/** Up and down again, eased both ways, from 0 to 1. */
@Composable
private fun breath(): State<Float> = rememberInfiniteTransition("breath").animateFloat(
    0f, 0f,
    infiniteRepeatable(
        keyframes {
            durationMillis = T.Duration.needsYouBreath
            0f at 0 using T.Easing.inOut
            1f at durationMillis / 2 using T.Easing.inOut
            0f at durationMillis
        },
        RepeatMode.Restart, StartOffset(T.Duration.needsYouPulse * T.Count.needsYouPulses.toInt()),
    ),
    "breath",
)

/** A fine noise over a wide, faint gradient, which would show its steps without it. */
private val grain by lazy {
    val side = 128
    val random = Random(1)
    // Half gray in linear light, give or take a little.
    val pixels = IntArray(side * side) { (188 + (random.nextGaussian() * 22).toInt()).coerceIn(0, 255).let { gray -> AndroidColor.argb(15, gray, gray, gray) } }
    ShaderBrush(ImageShader(Bitmap.createBitmap(pixels, side, side, Bitmap.Config.ARGB_8888).asImageBitmap(), TileMode.Repeated, TileMode.Repeated))
}

/** The slow drift and breathing of something that waits for the user (shell-and-sidebar.md, "Chat row"). */
@Composable
private fun Modifier.glow(base: Color, end: Color, radius: Dp): Modifier {
    val drift = loopPhase(T.Duration.needsYouBreath * 2)
    val breath = breath()
    return drawWithCache {
        val outline = Path().apply { addRoundRect(RoundRect(0f, 0f, size.width, size.height, CornerRadius(radius.toPx()))) }
        val flow = flow(listOf(0f to base, 0.5f to end, 1f to base).smooth(), 2f, 100f)
        val clear = base.copy(alpha = 0f)
        val sweep = listOf(0f to clear, 0.45f to base, 0.55f to base, 1f to clear).angled(100f)
        onDrawBehind {
            clipPath(outline) {
                flow(drift.value)
                drawRect(grain)
                drawRect(sweep, alpha = breath.value * 0.9f)
                drawRect(grain, alpha = breath.value * 0.9f)
            }
        }
    }
}

/** A row that needs the user: three strong flashes when it starts to, then the quiet glow. */
@Composable
fun Modifier.needsYouRow(radius: Dp): Modifier {
    var flashed by rememberSaveable { mutableStateOf(false) }
    val flash = remember { Animatable(0f) }
    LaunchedEffect(Unit) {
        if (flashed) return@LaunchedEffect
        flashed = true
        repeat(T.Count.needsYouPulses.toInt()) {
            flash.animateTo(0.7f, tween(T.Duration.needsYouPulse / 2, easing = T.Easing.inOut))
            flash.animateTo(0f, tween(T.Duration.needsYouPulse / 2, easing = T.Easing.inOut))
        }
    }
    val strong = T.Gradient.needsYou().angled(100f)
    return glow(T.Color.State.needsYouRow(), T.Color.State.needsYouRowEnd(), radius).drawBehind {
        val corner = CornerRadius(radius.toPx())
        if (flash.value > 0) drawRoundRect(strong, cornerRadius = corner, alpha = flash.value)
    }
}

/** A card that waits: quieter than the row, in red when it is risky. */
@Composable
fun Modifier.needsYouCard(risky: Boolean, radius: Dp): Modifier =
    if (risky) glow(T.Color.State.riskCard(), T.Color.State.riskCardEnd(), radius) else glow(T.Color.State.needsYouCard(), T.Color.State.needsYouCardEnd(), radius)
