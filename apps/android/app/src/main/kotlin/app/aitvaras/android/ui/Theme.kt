package app.aitvaras.android.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.sp
import app.aitvaras.tokens.AitvarasTokens
import app.aitvaras.tokens.LocalDarkAppearance

typealias T = AitvarasTokens

/** The type roles, in sp so they follow the system's font size. */
enum class TypeRole(private val size: Dp) {
    Caption(T.TextTouch.caption),
    Footnote(T.TextTouch.footnote),
    Body(T.TextTouch.body),
    Title3(T.TextTouch.title3),
    Title2(T.TextTouch.title2),
    Title1(T.TextTouch.title1),
    ;

    fun style(weight: FontWeight = T.FontWeight.regular) = TextStyle(
        fontSize = size.value.sp,
        lineHeight = (size.value * T.ChatRatio.lineHeight).sp,
        fontWeight = weight,
    )
}

/** Sets the appearance and maps the tokens to what Material's own parts read. */
@Composable
fun AitvarasTheme(dark: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    CompositionLocalProvider(LocalDarkAppearance provides dark) {
        val base = if (dark) darkColorScheme() else lightColorScheme()
        val surface = T.Color.Surface.content()
        val card = T.Color.Surface.card()
        MaterialTheme(
            colorScheme = base.copy(
                primary = T.Color.Text.link(),
                onPrimary = T.Color.Text.onAccent(),
                background = surface,
                onBackground = T.Color.Text.primary(),
                surface = surface,
                onSurface = T.Color.Text.primary(),
                onSurfaceVariant = T.Color.Text.secondary(),
                surfaceContainer = card,
                surfaceContainerLow = card,
                surfaceContainerHigh = card,
                secondaryContainer = T.Color.Surface.selection(),
                onSecondaryContainer = T.Color.Text.primary(),
                outline = T.Color.Line.border(),
                outlineVariant = T.Color.Line.separator(),
                error = T.Color.Accent.destructive(),
            ),
            content = content,
        )
    }
}

fun List<Pair<Float, Color>>.horizontal(): Brush = Brush.horizontalGradient(*toTypedArray())

fun List<Pair<Float, Color>>.diagonal(): Brush = Brush.linearGradient(*toTypedArray())
