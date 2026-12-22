package app.aitvaras.android.ui.pairing

import android.content.ClipData
import android.content.ClipDescription
import android.graphics.Bitmap
import android.os.Build
import android.os.PersistableBundle
import android.view.WindowManager
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import app.aitvaras.android.device.UserCheckResult
import app.aitvaras.android.device.confirmUser
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.GroupTitle
import app.aitvaras.android.ui.ScreenTitle
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import com.google.zxing.qrcode.decoder.ErrorCorrectionLevel
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.PairingOffer

/** Settings > Add device: scan or paste another device's link, or show one from this phone. Paired, it goes [back] to the devices. */
@Composable
fun AddDevicePage(session: Session, back: () -> Unit) {
    val form = rememberPairForm(session, paired = back)
    val page = remember { OpenPage() }
    // The code goes with the page, and the next one needs the user's check again.
    DisposableEffect(session) {
        page.isOpen = true
        onDispose {
            page.isOpen = false
            if (session.pairingOffer != null) session.hidePairingCode()
        }
    }
    Scanning(form) {
        Column(Modifier.fillMaxSize().imePadding().verticalScroll(rememberScrollState())) {
            ScreenTitle("Add device", back = back)
            GroupTitle("Pair a device or server")
            Column(Modifier.padding(horizontal = T.Space.lg), Arrangement.spacedBy(T.Space.md)) {
                Note("Scan the code the other device shows, or paste its link. On a server, “aitvarasd pair” prints both.")
                if (form.androidWillAsk) Note("Android will ask about nearby devices. Aitvaras only connects to the ones you pair.")
                session.devicesProblem?.let { Note(it) }
                PairButtons(session, form)
            }
            GroupTitle("Or show a code on this phone")
            Column(Modifier.padding(horizontal = T.Space.lg).padding(bottom = T.Space.xl), Arrangement.spacedBy(T.Space.md)) {
                when (val offer = session.pairingOffer) {
                    null -> ShowCode(session, page)
                    else -> Offer(session, offer)
                }
            }
        }
    }
}

private class OpenPage {
    var isOpen = true
}

@Composable
private fun ShowCode(session: Session, page: OpenPage) {
    val activity = LocalActivity.current as? FragmentActivity
    Note("It works once, for 10 minutes.")
    AitvarasButton("Show Code…", Modifier.fillMaxWidth(), enabled = activity != null && session.devicesProblem == null) {
        session.act {
            when (val check = activity!!.confirmUser("Show a code that adds a device")) {
                UserCheckResult.Confirmed -> {
                    session.showPairingCode()
                    if (!page.isOpen) session.hidePairingCode()
                }
                UserCheckResult.Cancelled -> {}
                is UserCheckResult.Failed -> session.lastError = check.why
            }
        }
    }
}

@Composable
private fun ColumnScope.Offer(session: Session, offer: PairingOffer) {
    val clipboard = LocalClipboard.current
    val window = LocalActivity.current?.window
    // Not in screenshots, nor in the picture the list of recent apps shows.
    DisposableEffect(window) {
        window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        onDispose { window?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE) }
    }
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(offer) {
        while (true) {
            now = System.currentTimeMillis()
            delay(1000 - now % 1000)
        }
    }
    val code = remember(offer.link) { PairingCode.picture(offer.link).asImageBitmap() }
    Note("Scan the code with the new device, or copy the link. It works once.")
    Image(
        code, "Pairing code",
        // Dark on light with its margin, also in the dark theme: scanners need it.
        Modifier.align(Alignment.CenterHorizontally).widthIn(max = 280.dp).fillMaxWidth().aspectRatio(1f)
            .clip(RoundedCornerShape(T.Radius.sm)).background(Color.White),
        contentScale = ContentScale.Fit, filterQuality = FilterQuality.None,
    )
    Text(
        PairingCode.left(offer.expiresMs.toLong(), now), Modifier.align(Alignment.CenterHorizontally),
        color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
    )
    Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(T.Space.sm)) {
        AitvarasButton("Stop", Modifier.weight(1f), ButtonKind.Plain) { session.hidePairingCode() }
        AitvarasButton("Copy Link", Modifier.weight(1f)) { session.act { clipboard.setClipEntry(ClipEntry(PairingCode.secret(offer.link))) } }
    }
}

@Composable
private fun Note(text: String) = Text(text, color = T.Color.Text.secondary(), style = TypeRole.Body.style())

object PairingCode {
    /** One pixel per module, with the light margin a scanner needs. */
    fun picture(link: String): Bitmap {
        val code = QRCodeWriter().encode(link, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.ERROR_CORRECTION to ErrorCorrectionLevel.M))
        val pixels = IntArray(code.width * code.height) {
            if (code[it % code.width, it / code.width]) android.graphics.Color.BLACK else android.graphics.Color.WHITE
        }
        return Bitmap.createBitmap(pixels, code.width, code.height, Bitmap.Config.ARGB_8888)
    }

    /** Marked as a secret, so Android doesn't show it in its clipboard preview. */
    fun secret(link: String): ClipData = ClipData.newPlainText("Pairing link", link).apply {
        val key = if (Build.VERSION.SDK_INT >= 33) ClipDescription.EXTRA_IS_SENSITIVE else "android.content.extra.IS_SENSITIVE"
        description.extras = PersistableBundle().apply { putBoolean(key, true) }
    }

    /** "9:42 left". */
    fun left(expiresMs: Long, now: Long): String {
        val seconds = ((expiresMs - now + 999) / 1000).coerceAtLeast(0)
        return "%d:%02d left".format(seconds / 60, seconds % 60)
    }
}
