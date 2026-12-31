package app.aitvaras.android.ui.chats

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.constrainHeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.offset
import app.aitvaras.android.R
import app.aitvaras.android.device.ask
import app.aitvaras.android.session.LocalModels
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Chip
import app.aitvaras.android.ui.Dock
import app.aitvaras.android.ui.GlassAction
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.SettingsSheet
import app.aitvaras.android.ui.chat.WaitingOver
import app.aitvaras.android.ui.chat.modelTitle
import app.aitvaras.android.ui.chat.runSettings
import app.aitvaras.android.ui.chat.symbol
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.pairing.Mark
import app.aitvaras.android.ui.projects.FolderSheet
import app.aitvaras.android.ui.settings.symbol
import app.aitvaras.android.ui.systemTop
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ProjectRow

/**
 * What the Aitvaras button opens (android.md, "Start page"): the projects a
 * new chat can go to, and its options. The field below also finds things.
 * Until the general chat exists (M1.1), Aitvaras isn't one of the places.
 */
@Composable
fun StartPage(session: Session, chat: NewChat) {
    val dock = LocalDock.current
    val startHead = with(LocalDensity.current) { (systemTop + T.Space.xs + T.Control.touch).roundToPx() }
    Column(
        Modifier.fillMaxSize().padding(top = systemTop + T.Space.xs).layout { measurable, constraints ->
            // Above the composer, wherever it is now.
            val low = dock.room + T.Space.md.roundToPx()
            val placeable = measurable.measure(constraints.offset(vertical = -low))
            layout(placeable.width, constraints.constrainHeight(placeable.height + low)) { placeable.place(0, 0) }
        },
    ) {
        GlassAction(R.drawable.sym_close, "Close", null, Modifier.padding(start = 10.dp), session::backFromNewChat)
        val hits = if (chat.parent == null) QuickHits.of(session, chat) else emptyList()
        BoxWithConstraints(Modifier.weight(1f)) {
            Column(Modifier.verticalScroll(rememberScrollState()).heightIn(min = maxHeight).padding(horizontal = Dock.edge)) {
                if (hits.isEmpty()) Options(session, chat) else {
                    Spacer(Modifier.weight(1f))
                    Hits(session, chat, hits)
                }
            }
        }
        if (chat.parent == null) Destinations(session, chat)
    }
    if (session.chat == null) WaitingOver(session) { startHead }
}

@Composable
private fun Hits(session: Session, chat: NewChat, hits: List<QuickHit>) = Group {
    for (hit in hits) ListRow(hit.title, hit.detail, symbol = hit.symbol, onClick = hit.open) { Next() }
    ListRow("Search messages for “${chat.draft.trim()}”", symbol = R.drawable.sym_search, onClick = {
        val words = chat.draft.trim()
        chat.draft = ""
        session.leaveNewChat()
        session.startSearch()
        session.search?.ask(words)
    }) { Next() }
}

@Composable
private fun ColumnScope.Options(session: Session, chat: NewChat) {
    var choosing by remember { mutableStateOf(false) }
    var picking by remember { mutableStateOf<PairedDevice?>(null) }
    val settings = runSettings(session, chat)
    val device = chat.device
    Column(
        Modifier.weight(1f).fillMaxWidth().padding(horizontal = T.Space.md, vertical = T.Space.lg), Arrangement.spacedBy(14.dp, Alignment.CenterVertically),
        Alignment.CenterHorizontally,
    ) {
        chat.parent?.let {
            Text("Subchat of ${it.chat.title}", color = T.Color.Text.secondary(), textAlign = TextAlign.Center, style = TypeRole.Body.style(T.FontWeight.medium))
        }
        Mark(64)
        Text(if (chat.parent == null) "What should happen in ${chat.project.name}?" else "What should the subchat do?", color = T.Color.Text.primary(), textAlign = TextAlign.Center, style = TypeRole.Title2.style(T.FontWeight.bold))
        chat.problem?.let { Text(it, color = T.Color.Text.secondary(), textAlign = TextAlign.Center, style = TypeRole.Body.style()) }
        if (device != null && chat.needsAgent) AitvarasButton("Add Agent…", small = true) { session.addAgent(device) }
        else if (device != null && device.takesChats && !chat.hasFolder(device)) AitvarasButton("Choose Folder…", small = true) { picking = device }
        else if (device != null && device.isOnline && device.isBlocked) AitvarasButton("Allow…", small = true) { session.showDevice(device) }
    }
    Group {
        val open = { choosing = true }
        ListRow("Device", symbol = device?.row?.symbol ?: R.drawable.sym_dns, onClick = open) { Next(device?.row?.name ?: "None") }
        ListRow("Model", symbol = if (settings.agent == ChatAgent.PI) LocalModels.symbol(settings.device, settings.local) else R.drawable.sym_cloud, onClick = open) { Next(modelTitle(settings)) }
        ListRow("Permissions", symbol = chat.mode.symbol, onClick = open) { Next(chat.mode.title) }
        if (chat.offersWorktree) SwitchRow("Own worktree", "", chat.worktree, symbol = R.drawable.sym_fork_right) { chat.worktree = it }
    }
    if (choosing) SettingsSheet(settings, { choosing = false })
    picking?.let { FolderSheet(it, chat.project.name, null, { picking = null }) { path -> session.projectActions.setFolder(it, chat.project.id, path) } }
}

/** Where the message goes: the projects, the one used last first. */
@Composable
private fun Destinations(session: Session, chat: NewChat) {
    val projects = byUse(session.projects.rows, session.allChats)
    val list = rememberLazyListState()
    LaunchedEffect(chat.project.id) {
        val at = projects.indexOfFirst { it.id == chat.project.id }
        if (at >= 0 && list.layoutInfo.visibleItemsInfo.none { it.index == at && it.offset >= 0 && it.offset + it.size <= list.layoutInfo.viewportEndOffset }) list.animateScrollToItem(at)
    }
    LazyRow(Modifier.fillMaxWidth(), list, PaddingValues(horizontal = Dock.edge), horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        items(projects, key = { it.id }) { project ->
            val on = project.id == chat.project.id
            Chip(
                project.name, Modifier.semantics {
                    selected = on
                    role = Role.RadioButton
                },
                project.icon.drawable, on, height = 40.dp,
            ) { if (!on) chat.choose(project) }
        }
    }
}

/** The projects by their newest chat, those without one last. */
fun byUse(projects: List<ProjectRow>, newestFirst: List<ChatOnDevice>): List<ProjectRow> {
    val order = newestFirst.map { it.chat.projectId }.distinct().withIndex().associate { it.value to it.index }
    return projects.sortedBy { order[it.id] ?: Int.MAX_VALUE }
}
