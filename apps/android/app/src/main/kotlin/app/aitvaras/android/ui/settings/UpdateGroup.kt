package app.aitvaras.android.ui.settings

import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.lifecycle.compose.LifecycleResumeEffect
import app.aitvaras.android.session.Updates
import app.aitvaras.android.session.Updates.State
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.tokens.AitvarasTokens as T

/** This phone's version and its Update button, as on the Mac's page (android.md, "Updates"). */
@Composable
internal fun UpdateGroup(updates: Updates) {
    LifecycleResumeEffect(updates) {
        updates.returned()
        onPauseOrDispose {}
    }
    Group(title = "Version") {
        ListRow("Aitvaras ${updates.running}", words(updates.state)) { Control(updates) }
        if (updates.needsPermission) ListRow("Allow updates first", "Android asks once whether Aitvaras may install apps. Allow it, then press Update again.") {
            LineButton("Open settings") { updates.allow() }
        }
        updates.feedback?.let { ListRow(it) }
    }
    updates.card?.let { card ->
        Ask(
            "Update this phone?", { updates.answer(false) },
            confirm = { AitvarasButton("Update", kind = ButtonKind.Primary) { updates.answer(true) } },
        ) { AskText(card.summary) }
    }
}

@Composable
private fun Control(updates: Updates) = when (val state = updates.state) {
    is State.Available -> AitvarasButton("Update to ${state.version}…", small = true, enabled = !updates.asking) { updates.request() }
    is State.Failed -> AitvarasButton("Update to ${state.version}…", small = true, enabled = !updates.asking) { updates.request() }
    State.Idle, State.UpToDate, is State.CheckFailed -> AitvarasButton("Check for Updates", small = true) { updates.check() }
    State.Checking, is State.Installing ->
        CircularProgressIndicator(Modifier.size(T.Space.xl), T.Color.Text.secondary(), strokeWidth = T.Space.xxs)
    is State.Unsupported, State.Pinned -> {}
}

private fun words(state: State): String = when (state) {
    is State.Unsupported -> state.why
    State.Pinned -> "Kept at this version. Turn off \"Keep this version\" to update."
    State.Idle -> ""
    State.Checking -> "Checking…"
    State.UpToDate -> "Up to date."
    is State.Available -> "Version ${state.version} is available."
    is State.Installing -> "Installing ${state.version}. Android asks once more and closes the app."
    is State.CheckFailed -> "Couldn't look for updates: ${state.why}"
    is State.Failed -> "The update didn't install: ${state.why}"
}
