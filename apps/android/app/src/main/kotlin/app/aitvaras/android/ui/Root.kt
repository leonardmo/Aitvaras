package app.aitvaras.android.ui

import android.Manifest
import android.os.Build
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import app.aitvaras.android.R
import app.aitvaras.android.device.allowLocalNetworkOrOpenSettings
import app.aitvaras.android.device.ask
import app.aitvaras.android.device.localNetworkAllowed
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.activity.ActivityScreen
import app.aitvaras.android.ui.chat.ChatScreen
import app.aitvaras.android.ui.chats.ChatsScreen
import app.aitvaras.android.ui.chats.MoveSheet
import app.aitvaras.android.ui.chats.NewChatScreen
import app.aitvaras.android.ui.chats.SearchScreen
import app.aitvaras.android.ui.memory.MemoryScreen
import app.aitvaras.android.ui.pairing.PairingScreen
import app.aitvaras.android.ui.projects.ProjectScreen
import app.aitvaras.android.ui.settings.SettingsScreen
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.GroupState

@Composable
fun Root(session: Session?, problem: String?) {
    Box(Modifier.fillMaxSize().background(T.Color.Surface.content())) {
        when {
            problem != null -> Text(
                problem,
                Modifier.align(Alignment.Center).padding(T.Space.xl),
                color = T.Color.Text.primary(),
                style = TypeRole.Body.style(),
                textAlign = TextAlign.Center,
            )
            session == null || (!session.devicesLoaded && session.devicesProblem == null) -> {}
            session.group.state == GroupState.Member -> Member(session)
            else -> PairingScreen(session)
        }
        session?.lastError?.let { error ->
            AlertDialog(
                onDismissRequest = { session.lastError = null },
                confirmButton = { AitvarasButton("OK", kind = ButtonKind.Plain) { session.lastError = null } },
                text = { Text(error, style = TypeRole.Body.style()) },
            )
        }
    }
}

/** The chat, the one being written, or one of the four places with the navigation bar (android.md, "Shape"). */
@Composable
private fun Member(session: Session) {
    val activity = LocalActivity.current as? ComponentActivity
    // Asked for once there is something to notify about: after pairing. Android remembers the answer.
    LaunchedEffect(activity) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) activity?.ask(Manifest.permission.POST_NOTIFICATIONS)
    }
    session.moving?.let { MoveSheet(session, it) }
    session.chat?.let { return ChatScreen(session, it) }
    session.newChat?.let { return NewChatScreen(session, it) }
    session.projectActions.page?.let { return ProjectScreen(session, it) }
    session.search?.let { return SearchScreen(session, it) }
    BackHandler(session.place != Place.Chats) { session.show(Place.Chats) }
    Column(Modifier.fillMaxSize()) {
        Box(Modifier.weight(1f).windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))) {
            when (session.place) {
                Place.Chats -> ChatsScreen(session)
                Place.Memory -> MemoryScreen(session)
                Place.Activity -> ActivityScreen(session)
                Place.Settings -> SettingsScreen(session)
            }
        }
        Notice(session)
        PlacesBar(session.place, session.approvals.size, session::show)
    }
}

@Composable
private fun PlacesBar(current: Place, waiting: Int, show: (Place) -> Unit) = NavigationBar(containerColor = T.Color.Surface.card(), tonalElevation = 0.dp) {
    for (place in Place.entries) {
        NavigationBarItem(
            selected = place == current, onClick = { show(place) },
            icon = {
                BadgedBox({ if (place == Place.Activity && waiting > 0) CountBadge(waiting, Modifier.offset(T.Space.sm, -T.Space.xs)) }) { Symbol(place.symbol) }
            },
            label = { Text(place.name, style = TypeRole.Caption.style(T.FontWeight.medium)) },
            colors = NavigationBarItemDefaults.colors(
                indicatorColor = T.Color.Surface.selection(), selectedTextColor = T.Color.Text.primary(), unselectedTextColor = T.Color.Text.secondary(),
            ),
        )
    }
}

private val Place.symbol
    get() = when (this) {
        Place.Chats -> R.drawable.sym_chat_bubble
        Place.Memory -> R.drawable.sym_lightbulb
        Place.Activity -> R.drawable.sym_vital_signs
        Place.Settings -> R.drawable.sym_settings
    }

/** One line above the bar with one button: what the user should know before anything else. */
@Composable
private fun Notice(session: Session) {
    val activity = LocalActivity.current as? ComponentActivity ?: return
    var allowed by remember { mutableStateOf(activity.localNetworkAllowed()) }
    LifecycleResumeEffect(key1 = activity) {
        allowed = activity.localNetworkAllowed()
        onPauseOrDispose {}
    }
    val joining = session.devicesToLetIn.firstOrNull()
    val (text, button, action) = when {
        joining != null && session.place != Place.Settings ->
            Triple("${joining.name.ifEmpty { "A device" }} wants to join", "Review") { session.show(Place.Settings) }
        !allowed -> Triple("Android keeps Aitvaras from devices on your network.", "Allow") {
            session.act {
                activity.allowLocalNetworkOrOpenSettings()
                allowed = activity.localNetworkAllowed()
            }
        }
        else -> return
    }
    Row(
        Modifier.fillMaxWidth().background(T.Color.State.needsYouCard()).padding(start = T.Space.lg, end = T.Space.sm),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text, Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Footnote.style(T.FontWeight.medium))
        AitvarasButton(button, kind = ButtonKind.Plain, onClick = action)
    }
}
