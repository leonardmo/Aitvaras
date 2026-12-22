package app.aitvaras.android.ui.pairing

import android.Manifest
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.fragment.app.FragmentActivity
import app.aitvaras.android.R
import app.aitvaras.android.device.UserCheckResult
import app.aitvaras.android.device.ask
import app.aitvaras.android.device.askForLocalNetwork
import app.aitvaras.android.device.confirmUser
import app.aitvaras.android.device.localNetworkAllowed
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.CoreException
import uniffi.aitvaras_viewmodels.GroupState

@Composable
fun PairingScreen(session: Session) {
    var scanned by remember { mutableStateOf<((String) -> Unit)?>(null) }
    scanned?.let { found ->
        ScanScreen({ scanned = null }) { link ->
            scanned = null
            found(link)
        }
        return
    }
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().imePadding().verticalScroll(rememberScrollState()).padding(T.Space.xl),
        verticalArrangement = Arrangement.spacedBy(T.Space.lg, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Symbol(R.drawable.dragon_head, tint = T.Palette.Ember.orange, size = T.Control.touch * 2)
        when (val state = session.group.state) {
            is GroupState.Waiting -> Waiting(session, state)
            else -> Unpaired(session, state as? GroupState.Removed) { scanned = it }
        }
    }
}

@Composable
private fun Unpaired(session: Session, removed: GroupState.Removed?, scan: ((String) -> Unit) -> Unit) {
    val activity = LocalActivity.current as? FragmentActivity
    val clipboard = LocalClipboard.current
    var link by remember { mutableStateOf("") }
    var typing by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    val ready = !busy && activity != null && session.devicesProblem == null
    Title("Pair with your Mac or server")
    Body(
        when {
            removed != null -> "${removed.by ?: "Another device"} removed this phone. Pair it again to use Aitvaras here."
            else -> "Open Add device in Aitvaras on your Mac, or run “aitvarasd pair” on your server. Scan the code it shows, or paste its link."
        },
    )
    // Android's own question talks about nearby devices and their position.
    if (activity?.localNetworkAllowed() == false) Body("Android will ask about nearby devices. Aitvaras only connects to the ones you pair.")
    session.devicesProblem?.let { Body(it) }

    fun pair(link: String) {
        busy = true
        session.act {
            try {
                pair(session, activity!!, link.trim())
            } finally {
                busy = false
            }
        }
    }
    if (typing) {
        OutlinedTextField(
            link, { link = it }, Modifier.fillMaxWidth(), enabled = !busy, label = { Text("Pairing link") }, singleLine = true,
            // A link isn't prose: no corrections, and the keyboard learns nothing from it.
            keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
        )
        AitvarasButton(if (busy) "Pairing…" else "Pair", Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = ready && link.isNotBlank()) { pair(link) }
        AitvarasButton("Scan Code", Modifier.fillMaxWidth(), enabled = ready) { typing = false }
    } else {
        AitvarasButton(if (busy) "Pairing…" else "Scan Code", Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = ready) {
            session.act {
                if (activity!!.ask(Manifest.permission.CAMERA)) scan(::pair)
                else session.lastError = "Android doesn't let Aitvaras use the camera. Paste the link instead, or allow the camera for Aitvaras in Android's settings."
            }
        }
        AitvarasButton("Paste Link", Modifier.fillMaxWidth(), enabled = ready) {
            typing = true
            session.act {
                val copied = clipboard.getClipEntry()?.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()
                if (copied?.startsWith(CodeReader.PREFIX) == true) link = copied
            }
        }
    }
}

private suspend fun pair(session: Session, activity: FragmentActivity, link: String) {
    when (val check = activity.confirmUser("Pair this phone")) {
        UserCheckResult.Confirmed -> {
            // Pairing goes on without it: a device reached another way needs no permission.
            val allowed = activity.askForLocalNetwork()
            try {
                session.core.pair(link)
            } catch (error: CoreException) {
                if (allowed) throw error
                session.lastError = "Android doesn't let Aitvaras reach devices on your network. " +
                    "Press Pair again and allow it, or allow Nearby devices for Aitvaras in Android's settings."
            }
        }
        UserCheckResult.Cancelled -> {}
        is UserCheckResult.Failed -> session.lastError = check.why
    }
}

@Composable
private fun Waiting(session: Session, state: GroupState.Waiting) {
    var asking by remember { mutableStateOf(false) }
    Title("Waiting for your OK")
    Body(if (state.on.isEmpty()) "Allow this phone on another of your devices." else "Allow this phone on ${state.on.joinToString(" or ")}.")
    Text(state.code, color = T.Color.Text.primary(), style = TypeRole.Title1.style(T.FontWeight.semibold))
    Body("The other device shows the same code.")
    AitvarasButton("Stop Waiting…") { asking = true }
    if (asking) {
        AlertDialog(
            onDismissRequest = { asking = false },
            title = { Text("Stop waiting?", style = TypeRole.Title2.style(T.FontWeight.semibold)) },
            text = { Text("This phone forgets the devices it paired with. You can pair it again.", style = TypeRole.Body.style()) },
            confirmButton = {
                AitvarasButton("Stop Waiting", kind = ButtonKind.DestructiveConfirm) {
                    asking = false
                    session.act { session.core.stopWaiting() }
                }
            },
            dismissButton = { AitvarasButton("Keep Waiting", kind = ButtonKind.Plain) { asking = false } },
        )
    }
}

@Composable
private fun Title(text: String) =
    Text(text, color = T.Color.Text.primary(), style = TypeRole.Title2.style(T.FontWeight.semibold), textAlign = TextAlign.Center)

@Composable
private fun Body(text: String) =
    Text(text, color = T.Color.Text.secondary(), style = TypeRole.Body.style(), textAlign = TextAlign.Center)
