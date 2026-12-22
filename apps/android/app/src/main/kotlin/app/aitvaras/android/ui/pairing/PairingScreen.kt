package app.aitvaras.android.ui.pairing

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import app.aitvaras.android.R
import app.aitvaras.android.device.ask
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.GroupState

@Composable
fun PairingScreen(session: Session) {
    val form = rememberPairForm(session)
    Scanning(form) { Welcome(session, form) }
}

@Composable
private fun Welcome(session: Session, form: PairForm) {
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().imePadding().verticalScroll(rememberScrollState()).padding(T.Space.xl),
        verticalArrangement = Arrangement.spacedBy(T.Space.lg, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Symbol(R.drawable.dragon_head, tint = T.Palette.Ember.orange, size = T.Control.touch * 2)
        when (val state = session.group.state) {
            is GroupState.Waiting -> Waiting(session, state)
            else -> Unpaired(session, state as? GroupState.Removed, form)
        }
    }
}

@Composable
private fun Unpaired(session: Session, removed: GroupState.Removed?, form: PairForm) {
    Title("Pair with your Mac or server")
    Body(
        when {
            removed != null -> "${removed.by ?: "Another device"} removed this phone. Pair it again to use Aitvaras here."
            else -> "Open Add device in Aitvaras on your Mac, or run “aitvarasd pair” on your server. Scan the code it shows, or paste its link."
        },
    )
    if (form.androidWillAsk) Body("Android will ask about nearby devices. Aitvaras only connects to the ones you pair.")
    session.devicesProblem?.let { Body(it) }
    PairButtons(session, form)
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
