package app.aitvaras.android.ui

import android.graphics.BlurMaskFilter
import androidx.compose.foundation.IndicationNodeFactory
import androidx.compose.foundation.border
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.CacheDrawScope
import androidx.compose.ui.draw.DrawResult
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.ClipOp
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.LinearGradientShader
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathOperation
import androidx.compose.ui.graphics.Shader
import androidx.compose.ui.graphics.ShaderBrush
import androidx.compose.ui.graphics.TileMode
import androidx.compose.ui.graphics.drawscope.ContentDrawScope
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.nativePaint
import androidx.compose.ui.node.DelegatableNode
import androidx.compose.ui.node.DrawModifierNode
import androidx.compose.ui.node.invalidateDraw
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import app.aitvaras.tokens.AitvarasTokens as T
import app.aitvaras.tokens.ShadowStyle
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.sin
import kotlinx.coroutines.launch

/** A gradient at an angle as the design's web catalog has it: 0 points up, 90 to the right. */
@Immutable
data class AngledGradient(private val stops: List<Pair<Float, Color>>, private val degrees: Float) : ShaderBrush() {
    override fun createShader(size: Size): Shader {
        val angle = degrees * PI.toFloat() / 180
        val (x, y) = sin(angle) to -cos(angle)
        val half = (abs(size.width * x) + abs(size.height * y)) / 2
        val center = Offset(size.width / 2, size.height / 2)
        return LinearGradientShader(center - Offset(x, y) * half, center + Offset(x, y) * half, stops.map { it.second }, stops.map { it.first })
    }
}

fun List<Pair<Float, Color>>.angled(degrees: Float): Brush = AngledGradient(this, degrees)

fun List<Pair<Float, Color>>.horizontal(): Brush = angled(90f)

fun List<Pair<Float, Color>>.diagonal(): Brush = angled(135f)

/** The same gradient through Oklab, so blue to orange doesn't turn gray in between. */
fun List<Pair<Float, Color>>.smooth(steps: Int = 6): List<Pair<Float, Color>> = zipWithNext().flatMap { (from, to) ->
    (0 until steps).map { step ->
        val at = step / steps.toFloat()
        from.first + (to.first - from.first) * at to lerp(from.second, to.second, at)
    }
} + last()

/**
 * A repeating gradient that flows to the right without a seam. [phase] runs
 * from 0 to 1 per loop and is read only while drawing; [period] is the
 * loop's width in widths of the box.
 */
internal fun CacheDrawScope.flow(stops: List<Pair<Float, Color>>, period: Float, degrees: Float = 90f): DrawScope.(phase: Float) -> Unit {
    val loop = size.width * period
    val angle = degrees * PI.toFloat() / 180
    // Across a slanted gradient, one loop along x is shorter than along its own direction.
    val along = Offset(sin(angle), -cos(angle)) * (loop * sin(angle))
    val brush = Brush.linearGradient(*stops.toTypedArray(), start = Offset.Zero, end = along, tileMode = TileMode.Repeated)
    return { phase ->
        val moved = loop * phase
        translate(left = moved) { drawRect(brush, Offset(-moved, 0f), size) }
    }
}

/** What a raised surface is made of: a fill, a gloss that fades down, a lit top edge, a hairline and a shadow. */
@Immutable
data class SurfaceStyle(
    val fill: Color, val gloss: Color, val edge: Color, val hairline: Color, val shade: Color = Color.Transparent, val shadow: ShadowStyle? = null,
    /** Where the gloss has faded away, as a share of the height. */
    val glossEnd: Float = 0.55f,
)

object Surfaces {
    /** Glass that lies on the backdrop: groups, tiles, plain buttons. Nothing moves behind it, so it needs no blur. */
    @Composable
    fun group() = SurfaceStyle(T.Color.Surface.glass(), T.Color.Surface.gloss(), T.Color.Surface.glassEdge(), T.Color.Line.separator(), shadow = T.Shadow.card)

    @Composable
    fun card() = group().copy(fill = T.Color.Surface.card())

    /** The dock and the composer. */
    @Composable
    fun floating() = group().copy(shade = T.Color.Surface.glassShade(), shadow = T.Shadow.floating)

    /** The round buttons over a transcript or a page. */
    @Composable
    fun round() = group().copy(hairline = T.Color.Line.border())

    @Composable
    fun sheet() = card().copy(shadow = T.Shadow.popover, glossEnd = 0.3f)
}

/** Draws a raised surface behind the content (design/catalog, `.glass` and `.card`). */
fun Modifier.surface(style: SurfaceStyle, radius: Dp): Modifier = drawWithCache { surface(style, radius) {} }

/** [behind] draws under the tint, inside the outline. */
internal fun CacheDrawScope.surface(style: SurfaceStyle, radius: Dp, behind: DrawScope.() -> Unit): DrawResult {
    val corner = CornerRadius(radius.toPx().coerceAtMost(size.minDimension / 2))
    val outline = Path().apply { addRoundRect(RoundRect(0f, 0f, size.width, size.height, corner)) }
    val line = 1.dp.toPx()
    fun rim(shift: Float) = Path().apply {
        val moved = Path().apply { addRoundRect(RoundRect(0f, shift, size.width, size.height + shift, corner)) }
        op(outline, moved, PathOperation.Difference)
    }
    val lit = rim(line)
    val shaded = rim(-line)
    val gloss = Brush.verticalGradient(0f to style.gloss, style.glossEnd to style.gloss.copy(alpha = 0f))
    val hair = 0.5.dp.toPx().coerceAtLeast(1f)
    val shadow = style.shadow?.let { shadow(it, corner) }
    return onDrawBehind {
        if (shadow != null) clipPath(outline, ClipOp.Difference) { shadow() }
        clipPath(outline) {
            behind()
            drawRect(style.fill)
            drawRect(gloss)
        }
        drawPath(lit, style.edge)
        if (style.shade != Color.Transparent) drawPath(shaded, style.shade)
        drawRoundRect(style.hairline, Offset(hair / 2, hair / 2), Size(size.width - hair, size.height - hair), corner, Stroke(hair))
    }
}

private fun CacheDrawScope.shadow(style: ShadowStyle, corner: CornerRadius): DrawScope.() -> Unit {
    val paint = Paint().apply { color = style.color }
    // A CSS blur of n has a sigma of n / 2; Skia turns a mask radius into 0.577 of it.
    val radius = (style.blur.toPx() / 2 - 0.5f) / 0.57735f
    if (radius > 0) paint.nativePaint.maskFilter = BlurMaskFilter(radius, BlurMaskFilter.Blur.NORMAL)
    val (x, y) = style.x.toPx() to style.y.toPx()
    return { drawIntoCanvas { it.drawRoundRect(x, y, size.width + x, size.height + y, corner.x, corner.y, paint) } }
}

/** A shadow around a rounded box that paints its own background. */
fun Modifier.softShadow(style: ShadowStyle, radius: Dp, strength: () -> Float = { 1f }): Modifier = drawWithCache {
    val corner = CornerRadius(radius.toPx().coerceAtMost(size.minDimension / 2))
    val outline = Path().apply { addRoundRect(RoundRect(0f, 0f, size.width, size.height, corner)) }
    val shades = (1..SHADOW_STEPS).map { step -> shadow(style.copy(color = style.color.copy(alpha = style.color.alpha * step / SHADOW_STEPS)), corner) }
    onDrawBehind {
        val step = (strength() * SHADOW_STEPS).toInt().coerceIn(0, SHADOW_STEPS)
        if (step > 0) clipPath(outline, ClipOp.Difference) { shades[step - 1]() }
    }
}

private const val SHADOW_STEPS = 12

/** What a press looks like everywhere: a fill over the pressed shape, no ripple. */
data class PressFill(private val color: Color) : IndicationNodeFactory {
    override fun create(interactionSource: InteractionSource): DelegatableNode = PressNode(interactionSource, color)
}

private class PressNode(private val interactions: InteractionSource, private val color: Color) : Modifier.Node(), DrawModifierNode {
    private var pressed = 0

    override fun onAttach() {
        coroutineScope.launch {
            interactions.interactions.collect {
                val before = pressed
                when (it) {
                    is PressInteraction.Press -> pressed++
                    is PressInteraction.Release, is PressInteraction.Cancel -> pressed--
                }
                if (before != pressed) invalidateDraw()
            }
        }
    }

    override fun ContentDrawScope.draw() {
        if (pressed > 0) drawRect(color)
        drawContent()
    }
}
