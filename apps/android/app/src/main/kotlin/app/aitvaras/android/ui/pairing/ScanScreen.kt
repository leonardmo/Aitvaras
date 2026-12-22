package app.aitvaras.android.ui.pairing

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
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.LocalLifecycleOwner
import app.aitvaras.android.R
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.TypeRole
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

    Box(Modifier.fillMaxSize().background(T.Palette.Neutral.n950)) {
        AndroidView({ view }, Modifier.fillMaxSize())
        Box(Modifier.fillMaxSize().safeDrawingPadding().padding(T.Space.lg)) {
            Box(Modifier.clip(RoundedCornerShape(T.Radius.full)).background(T.Color.Surface.card())) { IconAction(R.drawable.sym_arrow_back, "Back", onClick = back) }
            Text(
                problem ?: "Point the camera at the code on your Mac or in your server's terminal.",
                Modifier.align(Alignment.BottomCenter).clip(RoundedCornerShape(T.Radius.lg)).background(T.Color.Surface.card()).padding(T.Space.lg),
                color = T.Color.Text.primary(), style = TypeRole.Body.style(),
            )
        }
    }
}
