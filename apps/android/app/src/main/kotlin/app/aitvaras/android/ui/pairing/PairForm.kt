package app.aitvaras.android.ui.pairing

import android.Manifest
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import app.aitvaras.android.R
import app.aitvaras.android.device.Trust
import app.aitvaras.android.device.ask
import app.aitvaras.android.device.askForLocalNetwork
import app.aitvaras.android.device.localNetworkAllowed
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.keyboard
import app.aitvaras.android.ui.rememberField
import uniffi.aitvaras_viewmodels.CoreException

/** Pairing with a device that shows a link. Kept by the screen, so it outlives the camera on top of it. */
@Stable
class PairForm(private val session: Session, private val activity: FragmentActivity?, private val paired: () -> Unit) {
    /** A one-time secret: it leaves the field once it was used. */
    var link by mutableStateOf("")
    var typing by mutableStateOf(false)
    var scanning by mutableStateOf(false)
    var busy by mutableStateOf(false)
        private set

    /** The link that waits for the user's word, on the page that says what comes next. */
    var asked by mutableStateOf<String?>(null)

    val ready get() = !busy && activity != null && session.devicesProblem == null

    /** Android's own question talks about nearby devices and their position. */
    val androidWillAsk get() = activity?.localNetworkAllowed() == false

    fun scan() = session.act {
        val activity = activity ?: return@act
        if (activity.ask(Manifest.permission.CAMERA)) scanning = true
        else session.lastError = "Android doesn't let Aitvaras use the camera. Paste the link instead, or allow the camera for Aitvaras in Android's settings."
    }

    fun pair(link: String) {
        if (!ready) return
        busy = true
        session.act {
            try {
                if (!pairNow(link.trim())) return@act
                this.link = ""
                paired()
            } finally {
                busy = false
            }
        }
    }

    /** Whether the link was used up. The user may close the check and try again. */
    private suspend fun pairNow(link: String): Boolean {
        val activity = activity ?: return false
        var used = true
        val confirmed = Trust(activity) { session.lastError = it }.pair {
            // Pairing goes on without it: a device reached another way needs no permission.
            val allowed = activity.askForLocalNetwork()
            try {
                session.core.pair(link)
            } catch (error: CoreException) {
                if (allowed) throw error
                session.lastError = "Android doesn't let Aitvaras reach devices on your network. " +
                    "Try again and allow it, or allow Nearby devices for Aitvaras in Android's settings."
                used = false
            }
        }
        return confirmed && used
    }
}

@Composable
fun rememberPairForm(session: Session, paired: () -> Unit = {}): PairForm {
    val activity = LocalActivity.current as? FragmentActivity
    return remember(session, activity) { PairForm(session, activity, paired) }
}

/** The camera while [form] scans, else [content]. */
@Composable
fun Scanning(form: PairForm, content: @Composable () -> Unit) {
    val asked = form.asked
    when {
        form.scanning -> ScanScreen({ form.scanning = false }) { link ->
            form.scanning = false
            form.asked = link
        }
        asked != null -> CheckPage(form, asked)
        else -> content()
    }
}

/** The user's own check, each time: said before Android asks for it. */
@Composable
private fun CheckPage(form: PairForm, link: String) {
    val back = { form.asked = null }
    BackHandler(onBack = back)
    HeroPage({
        Ring(R.drawable.sym_fingerprint, icon = 38.dp)
        HeroTitle("Pair this phone?")
        HeroText("Android asks for your fingerprint, face or PIN, so only you can pair this phone.")
        if (form.androidWillAsk) HeroText("Then it asks about nearby devices. Aitvaras only connects to the ones you pair.")
    }) {
        HeroButton("Continue", ButtonKind.Primary) {
            back()
            form.pair(link)
        }
        HeroButton("Cancel", ButtonKind.Plain, onClick = back)
    }
}

/** Scan Code, or paste and Pair. */
@Composable
fun PairButtons(session: Session, form: PairForm) {
    val clipboard = LocalClipboard.current
    if (form.typing) {
        var field by rememberField(form.link)
        WellField(
            field, "Pairing link", symbol = R.drawable.sym_link,
            // A link isn't prose: no corrections, and the keyboard learns nothing from it.
            keyboard = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
        ) {
            field = it
            form.link = it.text
        }
        HeroButton(if (form.busy) "Pairing…" else "Pair", ButtonKind.Primary, enabled = form.ready && form.link.isNotBlank()) { form.asked = form.link }
        HeroButton("Scan Code", ButtonKind.Plain, enabled = form.ready) {
            form.typing = false
            form.scan()
        }
    } else {
        HeroButton(if (form.busy) "Pairing…" else "Scan Code", ButtonKind.Primary, enabled = form.ready, symbol = R.drawable.sym_qr_code_2) { form.scan() }
        HeroButton("Paste Link", ButtonKind.Plain, enabled = form.ready) {
            form.typing = true
            session.act {
                val copied = clipboard.getClipEntry()?.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()
                if (copied?.startsWith(CodeReader.PREFIX) == true) form.link = copied
            }
        }
    }
}
