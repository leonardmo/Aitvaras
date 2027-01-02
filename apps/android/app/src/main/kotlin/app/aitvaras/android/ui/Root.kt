package app.aitvaras.android.ui

import android.Manifest
import android.os.Build
import android.provider.Settings
import androidx.activity.BackEventCompat
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import app.aitvaras.android.device.ask
import app.aitvaras.android.session.ChatFinder
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.Start
import app.aitvaras.android.ui.activity.ActivityScreen
import app.aitvaras.android.ui.chat.ChangesPage
import app.aitvaras.android.ui.chat.ChatScreen
import app.aitvaras.android.ui.chat.TerminalPage
import app.aitvaras.android.ui.chats.ChatsScreen
import app.aitvaras.android.ui.chats.MoveSheet
import app.aitvaras.android.ui.chats.SearchHits
import app.aitvaras.android.ui.chats.StartPage
import app.aitvaras.android.ui.memory.MemoryScreen
import app.aitvaras.android.ui.pairing.PairingScreen
import app.aitvaras.android.ui.projects.NewProjectSheet
import app.aitvaras.android.ui.projects.ProjectScreen
import app.aitvaras.android.ui.settings.InstallQuestion
import app.aitvaras.android.ui.settings.SettingsScreen
import app.aitvaras.tokens.AitvarasTokens as T
import kotlin.coroutines.cancellation.CancellationException
import uniffi.aitvaras_viewmodels.GroupState

@Composable
fun Root(session: Session?, start: Start<*>, crashed: Boolean, read: () -> Unit) {
    val note = when {
        session == null -> null
        crashed -> ErrorNote(CRASHED, read)
        else -> session.lastError?.let { ErrorNote(it) { session.lastError = null } }
    }
    CompositionLocalProvider(LocalErrorNote provides note) { Screens(session, start) }
}

@Composable
private fun Screens(session: Session?, start: Start<*>) {
    val problem = start.problem
    Box(Modifier.fillMaxSize().background(T.Color.Surface.content())) {
        when {
            problem != null || (start.triesAgain && session == null) -> Box(Modifier.fillMaxSize()) {
                BackdropPicture(emptyList())
                if (problem != null) StartProblemPage(problem, start::tryAgain) else OpeningPage()
            }
            session == null || (!session.devicesLoaded && session.devicesProblem == null) -> BackdropPicture(session?.settings?.rows.orEmpty())
            session.group.state == GroupState.Member -> Member(session)
            else -> Box(Modifier.fillMaxSize()) {
                BackdropPicture(session.settings.rows)
                PairingScreen(session)
            }
        }
        // Among the chats it stands above the dock.
        if (session?.group?.state != GroupState.Member) ErrorBar(Modifier.align(Alignment.BottomCenter).imePadding().padding(T.Space.lg).padding(bottom = systemBottom))
    }
}

/** What lies on the backdrop, under a chat. */
private sealed interface Behind {
    data class Of(val place: Place) : Behind
    data class Start(val chat: NewChat) : Behind
    data class Project(val id: String) : Behind
    data class Page(val id: String) : Behind
    data class Hits(val finder: ChatFinder) : Behind

    companion object {
        fun of(session: Session): Behind {
            val start = session.newChat
            val project = session.projectActions.page
            val page = session.settingsPage
            val search = session.search
            return when {
                start != null -> Start(start)
                project != null -> Project(project)
                page != null -> Page(page)
                search != null -> Hits(search)
                else -> Of(session.place)
            }
        }
    }
}

/**
 * The Mac's window, folded onto one screen (android.md, "Shape"): the places
 * on the backdrop, a chat as a sheet that slides over them, and the dock,
 * which floats above both.
 */
@Composable
internal fun Member(session: Session) {
    val activity = LocalActivity.current as? ComponentActivity
    // Asked for once there is something to notify about: after pairing. Android remembers the answer.
    LaunchedEffect(activity) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) activity?.ask(Manifest.permission.POST_NOTIFICATIONS)
    }
    val source = rememberBlurSource()
    val dock = remember { DockState() }

    /** 0: the chat covers the screen. 1: it is out of sight at the right. */
    val away = remember { Animatable(if (session.chat == null) 1f else 0f) }
    var last by remember { mutableStateOf(session.chat) }
    val open = session.chat
    LaunchedEffect(open) {
        if (open != null) {
            last = open
            away.animateTo(0f, Motion.snappy())
        } else {
            away.animateTo(1f, Motion.snappy())
            last = null
        }
    }
    val scope = rememberCoroutineScope()
    val drag = remember(session) { ChatDrag(session, dock, away, scope) { Behind.of(session) is Behind.Of } }
    val starts = remember { SwipeStarts() }
    CompositionLocalProvider(LocalDock provides dock, LocalSwipeStarts provides starts, LocalUserIsHere provides session::userIsHereNow) {
        // What is typed over the terminal, maybe a password, never reaches a field or a button under it.
        val under = Modifier.focusProperties { onEnter = { if (session.terminal != null || session.changes != null) cancelFocusChange() } }.focusGroup()
        BoxWithConstraints(Modifier.fillMaxSize().then(under)) {
            val width = with(LocalDensity.current) { maxWidth.toPx() }
            // A cutout at the side of a phone held sideways stays free.
            val sides = Modifier.windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
            Box(Modifier.fillMaxSize().blurSource(source)) {
                BackdropPicture(session.settings.rows)
                val covered = open != null && away.value == 0f
                Box(
                    Modifier.graphicsLayer { translationX = -84.dp.toPx() * (1 - away.value.coerceIn(0f, 1f)) }.then(sides)
                        .then(if (covered) Modifier.clearAndSetSemantics {} else Modifier),
                ) { BackLayer(session) }
                val shown = open ?: last
                if (shown != null) Box(
                    (if (open == null) Modifier else Modifier.swipesBack(open, drag, starts)).graphicsLayer { translationX = width * 1.02f * away.value }.softShadow(T.Shadow.popover, 0.dp).background(T.Color.Surface.content())
                        // Nothing under it can be pressed through it.
                        .pointerInput(Unit) {}.then(sides),
                ) { ChatScreen(session, shown) }
            }
            Box(sides) { Dock(session, source, dock) }
            Box(Modifier.align(Alignment.BottomCenter).offset { IntOffset(0, -dock.room - T.Space.sm.roundToPx()) }.then(sides)) {
                // The terminal covers it and has its own.
                if (session.terminal == null && session.changes == null) ErrorBar(Modifier.padding(horizontal = Dock.edge), source)
            }
        }
        BackHandlers(session, drag)
        Changes(session)
        Terminal(session)
    }
    session.moving?.let { MoveSheet(session, it) }
    InstallQuestion(session)
    session.projectActions.draft?.let { NewProjectSheet(session, it) }
}

/** Over the chat and the dock. Back goes from a file to the files, and then to the chat; what was started goes on. */
@Composable
private fun Changes(session: Session) {
    val open = session.changes
    var last by remember { mutableStateOf(open) }
    if (open != null) last = open
    val focus = LocalFocusManager.current
    DisposableEffect(open != null) {
        if (open != null) focus.clearFocus(force = true)
        onDispose {}
    }
    AnimatedVisibility(open != null, enter = slideInVertically(Motion.snappy()) { it }, exit = slideOutVertically(Motion.snappy()) { it }) {
        last?.let { key(it) { ChangesPage(session, it, session::closeChanges) } }
    }
    if (open != null) BackHandler { if (open.file != null) open.closeFile() else session.closeChanges() }
}

/** Over the chat and the dock. Back hides it, and what runs goes on. */
@Composable
private fun Terminal(session: Session) {
    val open = session.terminal
    var last by remember { mutableStateOf(open) }
    if (open != null) last = open
    val focus = LocalFocusManager.current
    // Before the page is there, which may take the keyboard itself.
    DisposableEffect(open != null) {
        if (open != null) focus.clearFocus(force = true)
        onDispose {}
    }
    AnimatedVisibility(open != null, enter = slideInVertically(Motion.snappy()) { it }, exit = slideOutVertically(Motion.snappy()) { it }) {
        last?.let { (commands, chat, panel) -> key(commands, chat) { TerminalPage(commands, chat, panel) } }
    }
    if (open != null) BackHandler { open.first.close(open.second) }
}

@Composable
internal fun BackLayer(session: Session) {
    val kept = rememberSaveableStateHolder()
    AnimatedContent(Behind.of(session), Modifier.fillMaxSize(), transitionSpec = { change(initialState, targetState) }, label = "place") { behind ->
        when (behind) {
            is Behind.Of -> kept.SaveableStateProvider(behind.place) {
                when (behind.place) {
                    Place.Chats -> ChatsScreen(session)
                    Place.Memory -> MemoryScreen(session)
                    Place.Activity -> ActivityScreen(session)
                    Place.Settings -> SettingsScreen(session, null)
                }
            }
            is Behind.Start -> StartPage(session, behind.chat)
            is Behind.Project -> ProjectScreen(session, behind.id)
            is Behind.Page -> SettingsScreen(session, behind.id)
            is Behind.Hits -> kept.SaveableStateProvider("hits") { SearchHits(session, behind.finder) }
        }
    }
}

/** `phone.start` for the start page, `phone.changePlace` between everything else. */
private fun change(from: Behind, to: Behind): ContentTransform = when {
    to is Behind.Start && from is Behind.Start -> EnterTransition.None togetherWith fadeOut(Motion.quickFade())
    to is Behind.Start -> fadeIn(Motion.fade()) + slideInVertically(Motion.snappy()) { it / 100 } togetherWith fadeOut(Motion.quickFade())
    else -> fadeIn(Motion.fade()) togetherWith fadeOut(Motion.fade())
}

/** Back undoes the last step. One that is on top is registered later, so it is asked first. */
@Composable
private fun BackHandlers(session: Session, drag: ChatDrag) {
    BackHandler(session.place != Place.Chats) { session.show(Place.Chats) }
    if (session.search != null) BackHandler { session.endSearch() }
    if (session.settingsPage != null) BackHandler { session.settingsPage = null }
    if (session.projectActions.page != null) BackHandler { session.projectActions.close() }
    if (session.newChat != null) BackHandler { session.backFromNewChat() }
    val chat = session.chat ?: return
    if (chat.finds) BackHandler { chat.endFind() } else ChatBack(chat, drag)
}

/** Android's own back gesture, from the edge. */
@Composable
private fun ChatBack(chat: OpenChat, drag: ChatDrag) {
    val width = LocalWindowInfo.current.containerSize.width.coerceAtLeast(1).toFloat()
    PredictiveBackHandler { events ->
        try {
            events.collect { event ->
                val by = if (event.swipeEdge == BackEventCompat.EDGE_RIGHT) width - event.touchX else event.touchX
                // A held back button has no finger, only its progress.
                drag.to(chat, if (by.isNaN()) event.progress else by / width)
            }
            drag.leave(chat)
        } catch (stopped: CancellationException) {
            drag.putBack(chat)
            throw stopped
        }
    }
}
