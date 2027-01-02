package app.aitvaras.android.ui

import android.app.ActivityManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.ColorMatrix
import android.graphics.ColorMatrixColorFilter
import android.graphics.RenderEffect
import android.graphics.Shader
import android.os.Build
import android.os.PowerManager
import androidx.annotation.RequiresApi
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.TileMode
import androidx.compose.ui.graphics.asComposeRenderEffect
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.layer.GraphicsLayer
import androidx.compose.ui.graphics.layer.drawLayer
import androidx.compose.ui.graphics.rememberGraphicsLayer
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import app.aitvaras.tokens.AitvarasTokens as T
import kotlin.math.ceil

/** Whether glass blurs what is behind it. Without, it is `surface.card` in the same shape (android.md, "Shape"). */
val LocalBlur = staticCompositionLocalOf { false }

/** Off while the phone saves battery, and on phones too weak or too old for it. */
@Composable
fun blurAllowed(): Boolean {
    val context = LocalContext.current
    val power = remember(context) { context.getSystemService(PowerManager::class.java) }
    var saving by remember { mutableStateOf(power.isPowerSaveMode) }
    DisposableEffect(context) {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                saving = power.isPowerSaveMode
            }
        }
        // The system's own broadcast; no other app can send it.
        context.registerReceiver(receiver, IntentFilter(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED), notExported)
        saving = power.isPowerSaveMode
        onDispose { context.unregisterReceiver(receiver) }
    }
    // Android 12 doesn't redraw the blurred copy when the original changes.
    val able = remember(context) { Build.VERSION.SDK_INT > Build.VERSION_CODES.S && !context.getSystemService(ActivityManager::class.java).isLowRamDevice }
    return able && !saving
}

internal val notExported
    get() = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) Context.RECEIVER_NOT_EXPORTED else 0

/** What lies behind a piece of glass, kept as a picture the glass can blur. */
@Stable
class BlurSource(internal val layer: GraphicsLayer) {
    internal var coordinates: LayoutCoordinates? = null
}

@Composable
fun rememberBlurSource(): BlurSource {
    val layer = rememberGraphicsLayer()
    return remember(layer) { BlurSource(layer) }
}

/** Everything drawn in here can be seen through the glass of [source]. The glass itself must be outside. */
fun Modifier.blurSource(source: BlurSource): Modifier = onGloballyPositioned { source.coordinates = it }.drawWithContent {
    val behind = this
    source.layer.record { behind.drawContent() }
    drawLayer(source.layer)
}

/** A piece of glass over [source]. */
@Composable
fun Modifier.glass(source: BlurSource?, radius: Dp, style: SurfaceStyle = Surfaces.floating()): Modifier {
    if (source == null || !LocalBlur.current || Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return surface(style.copy(fill = T.Color.Surface.card()), radius)
    val blurred = rememberGraphicsLayer()
    val sigma = with(LocalDensity.current) { T.Material.Glass.blur.toPx() }
    val effect = remember(sigma) { glassEffect(sigma).asComposeRenderEffect() }
    var at by remember { mutableStateOf(Offset.Zero) }
    return onGloballyPositioned { here -> source.coordinates?.takeIf { it.isAttached && here.isAttached }?.let { at = it.localPositionOf(here) } }
        .drawWithCache {
            // Around the glass, so its edge takes in what is just outside it.
            val margin = ceil(sigma)
            surface(style, radius) {
                blurred.renderEffect = effect
                blurred.record(size = IntSize(ceil(size.width + 2 * margin).toInt(), ceil(size.height + 2 * margin).toInt())) {
                    translate(margin - at.x, margin - at.y) { drawLayer(source.layer) }
                }
                translate(-margin, -margin) { drawLayer(blurred) }
            }
        }
}

@RequiresApi(Build.VERSION_CODES.S)
private fun glassEffect(sigma: Float): RenderEffect {
    val radius = (sigma - 0.5f) / 0.57735f
    val vivid = RenderEffect.createColorFilterEffect(ColorMatrixColorFilter(ColorMatrix().apply { setSaturation(T.Material.Saturation.glass) }))
    return RenderEffect.createChainEffect(vivid, RenderEffect.createBlurEffect(radius, radius, Shader.TileMode.CLAMP))
}
