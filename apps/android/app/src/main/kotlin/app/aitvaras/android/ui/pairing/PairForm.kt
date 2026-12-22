package app.aitvaras.android.ui.pairing

import android.Manifest
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.fragment.app.FragmentActivity
import app.aitvaras.android.device.UserCheckResult
import app.aitvaras.android.device.ask
import app.aitvaras.android.device.askForLocalNetwork
import app.aitvaras.android.device.confirmUser
import app.aitvaras.android.device.localNetworkAllowed
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.tokens.AitvarasTokens as T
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

    val ready get() = !busy && activity != null && session.devicesProblem == null

    /** Android's own question talks about nearby devices and their position. */
    val androidWillAsk get() = activity?.localNetworkAllowed() == false

    fun scan() = session.act {
        if (activity!!.ask(Manifest.permission.CAMERA)) scanning = true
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
        when (val check = activity!!.confirmUser("Pair this phone with another device")) {
            UserCheckResult.Confirmed -> {}
            UserCheckResult.Cancelled -> return false
            is UserCheckResult.Failed -> {
                session.lastError = check.why
                return false
            }
        }
        // Pairing goes on without it: a device reached another way needs no permission.
        val allowed = activity.askForLocalNetwork()
        try {
            session.core.pair(link)
        } catch (error: CoreException) {
            if (allowed) throw error
            session.lastError = "Android doesn't let Aitvaras reach devices on your network. " +
                "Try again and allow it, or allow Nearby devices for Aitvaras in Android's settings."
            return false
        }
        return true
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
    if (!form.scanning) return content()
    ScanScreen({ form.scanning = false }) { link ->
        form.scanning = false
        form.pair(link)
    }
}

/** Scan Code, or paste and Pair. */
@Composable
fun PairButtons(session: Session, form: PairForm) = Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(T.Space.md)) {
    val clipboard = LocalClipboard.current
    if (form.typing) {
        OutlinedTextField(
            form.link, { form.link = it }, Modifier.fillMaxWidth(), enabled = !form.busy, label = { Text("Pairing link") }, singleLine = true,
            // A link isn't prose: no corrections, and the keyboard learns nothing from it.
            keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
        )
        AitvarasButton(
            if (form.busy) "Pairing…" else "Pair", Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = form.ready && form.link.isNotBlank(),
        ) { form.pair(form.link) }
        AitvarasButton("Scan Code", Modifier.fillMaxWidth(), enabled = form.ready) {
            form.typing = false
            form.scan()
        }
    } else {
        AitvarasButton(if (form.busy) "Pairing…" else "Scan Code", Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = form.ready) { form.scan() }
        AitvarasButton("Paste Link", Modifier.fillMaxWidth(), enabled = form.ready) {
            form.typing = true
            session.act {
                val copied = clipboard.getClipEntry()?.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()
                if (copied?.startsWith(CodeReader.PREFIX) == true) form.link = copied
            }
        }
    }
}
