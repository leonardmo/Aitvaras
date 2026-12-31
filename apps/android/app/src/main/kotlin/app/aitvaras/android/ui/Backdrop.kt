package app.aitvaras.android.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import app.aitvaras.android.session.SettingValues
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.SettingRow

/** The gradient behind the app's back layer. Each device has its own. */
enum class Backdrop(val id: String) {
    Dusk("dusk"), Ember("ember"), Sea("sea"), Moss("moss"), Graphite("graphite");

    @Composable
    @ReadOnlyComposable
    fun colors(): List<Pair<Float, Color>> = when (this) {
        Dusk -> T.Backdrop.dusk()
        Ember -> T.Backdrop.ember()
        Sea -> T.Backdrop.sea()
        Moss -> T.Backdrop.moss()
        Graphite -> T.Backdrop.graphite()
    }

    companion object {
        const val SETTING = "appearance.backdrop"

        /** The backdrop made of two colors of the user's own. */
        const val OWN = "custom"
        private const val CUSTOM = "appearance.backdropColors"

        fun of(settings: List<SettingRow>): Backdrop? {
            val id = settings.firstOrNull { it.id == SETTING }?.let { SettingValues.string(it.valueJson) } ?: return Dusk
            return entries.firstOrNull { it.id == id }
        }

        /** The two colors of a custom backdrop, when they can be read. */
        fun custom(settings: List<SettingRow>): List<Pair<Float, Color>>? {
            val hex = settings.firstOrNull { it.id == CUSTOM }?.let { SettingValues.strings(it.valueJson) }.orEmpty()
            val colors = hex.mapNotNull { it.toLongOrNull(16)?.takeIf { value -> it.length == 6 && value >= 0 } }.map { Color(0xFF000000 or it) }
            return if (colors.size == 2) listOf(0f to colors[0], 1f to colors[1]) else null
        }
    }
}

/** The back layer's picture: the backdrop under `surface.sidebarTint`, as strong in color as the Mac's sidebar. */
@Composable
fun BackdropPicture(settings: List<SettingRow>, modifier: Modifier = Modifier) {
    val stops = Backdrop.of(settings)?.colors() ?: Backdrop.custom(settings) ?: Backdrop.Dusk.colors()
    val base = T.Color.Surface.content()
    val tint = T.Color.Surface.sidebarTint()
    val opacity = T.Color.backdropOpacity()
    val first by animateColorAsState(BackdropMix.color(stops.first().second, opacity, tint, base), Motion.fade())
    val last by animateColorAsState(BackdropMix.color(stops.last().second, opacity, tint, base), Motion.fade())
    Box(modifier.fillMaxSize().background(listOf(0f to first, 1f to last).angled(165f)))
}

/** The layers mixed ahead, so the phone draws one opaque gradient instead of three layers and a filter. */
internal object BackdropMix {
    fun color(gradient: Color, opacity: Float, tint: Color, base: Color): Color {
        val mixed = tint.compositeOver(gradient.copy(alpha = opacity))
        return saturated(mixed, T.Material.Saturation.sidebar).compositeOver(base)
    }

    /** The same matrix as CSS `saturate()`. */
    private fun saturated(color: Color, by: Float): Color {
        val gray = 0.213f * color.red + 0.715f * color.green + 0.072f * color.blue
        fun channel(value: Float) = (gray + (value - gray) * by).coerceIn(0f, 1f)
        return Color(channel(color.red), channel(color.green), channel(color.blue), color.alpha)
    }
}
