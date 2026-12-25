package app.aitvaras.android.ui

import androidx.compose.animation.core.FiniteAnimationSpec
import androidx.compose.animation.core.tween
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.border
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MotionScheme
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.sp
import app.aitvaras.tokens.AitvarasTokens as T
import app.aitvaras.tokens.LocalDarkAppearance
import java.time.Duration

/** The type roles, in sp so they follow the system's font size. */
enum class TypeRole(private val size: Dp, private val line: Int) {
    Caption(T.TextTouch.caption, 16),
    Footnote(T.TextTouch.footnote, 18),
    Body(T.TextTouch.body, 20),

    /** The first line of a row, and what is typed. */
    Row(T.Chat.sizeTouch, 21),
    Title3(T.TextTouch.title3, 22),
    Title2(T.TextTouch.title2, 26),
    Title1(T.TextTouch.title1, 32),
    ;

    fun style(weight: FontWeight = T.FontWeight.regular) = TextStyle(
        fontSize = size.value.sp,
        lineHeight = line.sp,
        fontWeight = weight,
    )
}

/** Sets the appearance and maps the tokens to what Material's own parts read. */
@Composable
fun AitvarasTheme(dark: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    CompositionLocalProvider(LocalDarkAppearance provides dark, LocalBlur provides blurAllowed()) {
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
            motionScheme = Snappy,
        ) {
            CompositionLocalProvider(LocalIndication provides PressFill(T.Color.Fill.pressed()), content = content)
        }
    }
}

/** Material's own sheets and dialogs move like the rest of the app (choreography.json, `phone.sheet`). */
private object Snappy : MotionScheme {
    override fun <T> defaultSpatialSpec(): FiniteAnimationSpec<T> = Motion.snappy()
    override fun <T> fastSpatialSpec(): FiniteAnimationSpec<T> = Motion.snappy()
    override fun <T> slowSpatialSpec(): FiniteAnimationSpec<T> = Motion.snappy()
    override fun <T> defaultEffectsSpec(): FiniteAnimationSpec<T> = Motion.fade()
    override fun <T> fastEffectsSpec(): FiniteAnimationSpec<T> = Motion.fade()
    override fun <T> slowEffectsSpec(): FiniteAnimationSpec<T> = Motion.fade()
}

/** The plain moves every screen shares. One the choreography names takes its track from `AitvarasMotion`. */
object Motion {
    /** Whatever travels or changes its size. */
    fun <V> snappy(): FiniteAnimationSpec<V> = T.Spring.snappy.spec()

    /** Whatever only fades. */
    fun <V> fade(): FiniteAnimationSpec<V> = tween(T.Duration.standard, easing = T.Easing.standard)

    /** Content that leaves at once, and content that comes in its place. */
    fun <V> quickFade(): FiniteAnimationSpec<V> = tween(T.Duration.fast, easing = T.Easing.out)
}
