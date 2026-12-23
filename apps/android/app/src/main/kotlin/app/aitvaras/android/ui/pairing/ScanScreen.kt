package app.aitvaras.android.ui.pairing

import androidx.compose.ui.graphics.drawscope.rotate
import android.provider.Settings
import android.util.Size
import androidx.activity.compose.BackHandler
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.lifecycle.awaitInstance
import androidx.camera.view.PreviewView
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.LocalLifecycleOwner
import app.aitvaras.android.R
import app.aitvaras.android.ui.Dock
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.systemTop
import app.aitvaras.tokens.AitvarasTokens as T
import java.util.concurrent.Executors
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.launch

/** The camera, until it sees a pairing link. Pictures are read in memory and dropped. */
@Composable
fun ScanScreen(back: () -> Unit, found: (String) -> Unit) {
    BackHandler(onBack = back)
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val view = remember { PreviewView(context) }
    val scope = rememberCoroutineScope()
    val report by rememberUpdatedState(found)
    var problem by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(owner) {
        val worker = Executors.newSingleThreadExecutor()
        var camera: ProcessCameraProvider? = null
        try {
            camera = ProcessCameraProvider.awaitInstance(context)
            val preview = Preview.Builder().build().apply { surfaceProvider = view.surfaceProvider }
            // A pairing link makes a dense code: CameraX's usual 640 x 480 is too coarse for it.
            val fine = ResolutionStrategy(Size(1280, 960), ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER)
            val reader = ImageAnalysis.Builder().setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                .setResolutionSelector(ResolutionSelector.Builder().setResolutionStrategy(fine).build()).build()
            var done = false
            reader.setAnalyzer(worker) { image ->
                image.use {
                    val plane = it.planes[0]
                    val light = ByteArray(plane.buffer.remaining()).also(plane.buffer::get)
                    val link = CodeReader.link(light, plane.rowStride, it.width, it.height) ?: return@use
                    scope.launch {
                        if (!done) {
                            done = true
                            report(link)
                        }
                    }
                }
            }
            camera.bindToLifecycle(owner, CameraSelector.DEFAULT_BACK_CAMERA, preview, reader)
            awaitCancellation()
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            problem = "The camera doesn't work right now. Go back and paste the link instead."
        } finally {
            camera?.unbindAll()
            worker.shutdown()
        }
    }

    val white = T.Palette.Neutral.n0
    Box(Modifier.fillMaxSize().background(T.Palette.Neutral.n950)) {
        AndroidView({ view }, Modifier.fillMaxSize())
        Column(Modifier.fillMaxSize().safeDrawingPadding(), Arrangement.spacedBy(28.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
            Canvas(Modifier.size(240.dp)) { corners(white) }
            Text(
                problem ?: "On your Mac: Settings, Add device",
                Modifier.padding(horizontal = T.Space.xl).background(T.Palette.Neutral.n950.copy(alpha = 0.45f), RoundedCornerShape(T.Radius.lg + 4.dp))
                    .background(white.copy(alpha = 0.14f), RoundedCornerShape(T.Radius.lg + 4.dp)).padding(horizontal = 18.dp, vertical = 10.dp),
                color = white, style = TypeRole.Body.style(), textAlign = TextAlign.Center,
            )
        }
        Box(
            Modifier.padding(start = Dock.edge - 2.dp, top = systemTop + T.Space.xs).size(T.Control.touch).clip(CircleShape).clickable(role = Role.Button, onClick = back),
            contentAlignment = Alignment.Center,
        ) { Box(Modifier.size(44.dp).background(white.copy(alpha = 0.16f), CircleShape), contentAlignment = Alignment.Center) { Symbol(R.drawable.sym_close, label = "Close", tint = white) } }
    }
}

/** The four corners the code goes between. */
private fun DrawScope.corners(color: Color) {
    val line = 4.dp.toPx()
    val radius = 28.dp.toPx()
    val arm = 58.dp.toPx()
    val inset = line / 2
    val corner = Path().apply {
        moveTo(inset, arm)
        lineTo(inset, inset + radius)
        arcTo(Rect(inset, inset, inset + 2 * radius, inset + 2 * radius), 180f, 90f, false)
        lineTo(arm, inset)
    }
    for (turn in 0..3) rotate(turn * 90f) { drawPath(corner, color, style = Stroke(line, cap = StrokeCap.Round)) }
}
