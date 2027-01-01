package app.aitvaras.android.ui

import android.os.SystemClock
import android.provider.Settings
import androidx.annotation.DrawableRes
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.PlainTooltip
import androidx.compose.material3.Text
import androidx.compose.material3.TooltipAnchorPosition
import androidx.compose.material3.TooltipBox
import androidx.compose.material3.TooltipDefaults
import androidx.compose.material3.rememberTooltipState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathOperation
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import androidx.compose.ui.util.lerp
import app.aitvaras.android.R
import app.aitvaras.android.session.ChatFinder
import app.aitvaras.android.session.Dictation
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.chat.Composer
import app.aitvaras.android.ui.chat.InsteadOfComposer
import app.aitvaras.android.ui.chat.StartComposer
import app.aitvaras.android.ui.chat.runs
import app.aitvaras.tokens.AitvarasMotion
import app.aitvaras.tokens.AitvarasTokens as T
import kotlin.math.roundToInt
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatState

/** What the one piece of glass at the bottom is right now (android.md, "Shape"). */
sealed interface DockFace {
    data object Bar : DockFace

    /** A page without a dock. */
    data object None : DockFace
    data class Write(val chat: OpenChat) : DockFace

    /** In place of the composer: a copy, an archived or moving chat, or one whose device lost its last agent. */
    data class Instead(val chat: OpenChat, val why: Why) : DockFace {
        /** Kept with the face: while it fades out, the chat has changed already. */
        enum class Why { Copy, Archived, Moving, NoAgent }
    }
    data class Start(val chat: NewChat) : DockFace

    /** The field of a search, over all chats or in [chat]. */
    data class Find(val finder: ChatFinder, val chat: OpenChat?) : DockFace

    companion object {
        fun of(session: Session): DockFace {
            val chat = session.chat
            val start = session.newChat
            val search = session.search
            return when {
                chat != null && chat.finds -> Find(chat.finder, chat)
                chat != null && chat.device == null -> Instead(chat, Instead.Why.Copy)
                chat?.summary?.archived == true -> Instead(chat, Instead.Why.Archived)
                chat?.summary?.state == ChatState.MOVING -> Instead(chat, Instead.Why.Moving)
                chat?.summary?.let { it.agent != ChatAgent.PI } == true && chat.device?.needsAgent == true -> Instead(chat, Instead.Why.NoAgent)
                chat != null -> Write(chat)
                start != null -> Start(start)
                session.projectActions.page != null || session.settingsPage != null -> None
                search != null -> Find(search, null)
                else -> Bar
            }
        }
    }
}

@Stable
class DockState {
    /** 0: the bar with the button beside it. 1: as wide as the screen, with Send inside. */
    val wide = Animatable(0f)

    /** The user is dragging the chat away, and the bar already shows through. */
    var peeks by mutableStateOf(false)

    /** From the bottom of the screen to the top of the glass, in pixels. */
    var room by mutableIntStateOf(0)
    internal var target by mutableIntStateOf(0)
}

val LocalDock = staticCompositionLocalOf { DockState() }

/** What the round button does while it is Send. */
class DockSend(
    val ready: Boolean, val runs: Boolean, val send: () -> Unit, val stop: () -> Unit = {},
)

internal fun sendOf(face: DockFace, session: Session): DockSend? = when (face) {
    is DockFace.Write -> {
        val chat = face.chat
        val files = chat.attachments
        val can = !files.adding && !chat.sending && !chat.lacksModel
        val voice = session.dictation.field(chat.written.place)
        DockSend(
            sends(voice, can && (chat.draft.isNotBlank() || files.ready.isNotEmpty()), can), chat.transcript.live?.state?.runs == true,
            { if (voice is Dictation.Field.Recording) session.dictation.stop(chat::send) else chat.send() },
        ) { chat.device?.let { device -> session.act { device.core.stopChat(chat.id) } } }
    }
    is DockFace.Start -> {
        val chat = face.chat
        val voice = session.dictation.field(chat.written.place)
        DockSend(sends(voice, chat.canStart, chat.canStartOnceWritten), false, {
            if (voice is Dictation.Field.Recording) chat.starter()?.let(session.dictation::stop) else chat.start()
        })
    }
    else -> null
}

/** While the user speaks the message needs nothing written, and until that is text it isn't whole. */
private fun sends(voice: Dictation.Field, written: Boolean, speaking: Boolean) = when (voice) {
    Dictation.Field.Text -> written
    is Dictation.Field.Recording -> speaking
    is Dictation.Field.Transcribing -> false
}

/** The message whose field is on the screen, where the user sees that they are recorded. */
private val DockFace.composer
    get() = when (this) {
        is DockFace.Write -> chat.written.place
        is DockFace.Start -> chat.written.place
        else -> null
    }

/** The faces on screen: the current one, and those that still fade out. */
private class Faces {
    private val list = mutableListOf<DockFace>()
    private var gone by mutableIntStateOf(0)

    fun with(current: DockFace): List<DockFace> {
        gone
        // The current one last, so it is on top.
        if (list.lastOrNull() != current) {
            list.remove(current)
            list += current
        }
        return list.toList()
    }

    fun remove(face: DockFace) {
        if (face != list.lastOrNull() && list.remove(face)) gone++
    }
}

/** The bar, the composer and the search field are one piece of glass, and the Aitvaras button moves into it as Send (`phone.openChat`). */
@Composable
fun Dock(session: Session, source: BlurSource, state: DockState) {
    val face = DockFace.of(session)
    val current = if (face == DockFace.None) DockFace.Bar else face
    val wideNow = current != DockFace.Bar
    // The terminal's page covers the composer.
    val composer = if (session.terminal == null) face.composer else null
    DisposableEffect(composer) {
        session.dictation.shows(composer)
        onDispose {}
    }
    DisposableEffect(session) { onDispose { session.dictation.shows(null) } }
    LaunchedEffect(wideNow) { state.wide.animateTo(if (wideNow) 1f else 0f, Motion.snappy()) }
    val away by animateFloatAsState(if (face == DockFace.None) 1f else 0f, Motion.snappy(), label = "away")
    val ime = WindowInsets.ime
    val rest = Dock.bottom
    val density = LocalDensity.current

    /** From the screen's bottom to the glass: above the gesture line, or on the keyboard. */
    fun Density.lift(): Int {
        val low = rest.toPx()
        val typing = maxOf(low, ime.getBottom(this) + T.Space.sm.toPx())
        return (lerp(low, typing, state.wide.value) - away * (low + Dock.height.toPx() + T.Space.xl.toPx())).roundToInt()
    }
    Box(Modifier.fillMaxSize()) {
        Glass(session, source, state, current, Modifier.align(Alignment.BottomStart).offset { IntOffset(Dock.edge.roundToPx(), -density.lift()) }) {
            with(density) { lift() }
        }
        val finds = current is DockFace.Find || current is DockFace.Instead
        val seen by animateFloatAsState(if (finds) 0f else 1f, Motion.fade(), label = "button")
        if (seen > 0f) Orb(
            session, state, current,
            Modifier.align(Alignment.BottomEnd).offset {
                val wide = state.wide.value
                IntOffset(-lerp(Dock.edge.toPx(), 18.dp.toPx(), wide).roundToInt(), -density.lift() - lerp(0f, 6.dp.toPx(), wide).roundToInt())
            }.alpha(seen),
        )
    }
}

@Composable
private fun Glass(session: Session, source: BlurSource, state: DockState, current: DockFace, modifier: Modifier, lift: () -> Int) {
    val faces = remember { Faces() }
    val height = remember { Animatable(0f) }
    LaunchedEffect(state) {
        snapshotFlow { state.target }.collect { target ->
            // The first size is where it starts, not a movement.
            if (height.value == 0f) height.snapTo(target.toFloat()) else if (target > 0) height.animateTo(target.toFloat(), Motion.snappy())
        }
    }
    val shown = faces.with(current)
    val behind = state.peeks && DockFace.Bar !in shown
    val all = if (behind) listOf<DockFace>(DockFace.Bar) + shown else shown
    Layout(
        {
            for (face in all) key(face) {
                Face(face == current || (behind && face == DockFace.Bar), state, face == DockFace.Bar, { faces.remove(face) }) { FaceContent(session, face) }
            }
        },
        // Nothing under it can be pressed or swiped through it.
        modifier.glass(source, Dock.radius).clip(RoundedCornerShape(Dock.radius)).pointerInput(Unit) {},
    ) { measurables, constraints ->
        val full = constraints.maxWidth - 2 * Dock.edge.roundToPx()
        val narrow = full - Dock.height.roundToPx() - Dock.gap.roundToPx()
        val low = Dock.height.roundToPx()
        val placeables = measurables.mapIndexed { index, one ->
            val width = if (all[index] == DockFace.Bar) narrow else full
            one.measure(Constraints(width, width, low, constraints.maxHeight.coerceAtLeast(low)))
        }
        state.target = placeables[all.indexOf(current)].height
        val high = if (height.value == 0f) state.target else height.value.roundToInt().coerceAtLeast(low)
        layout(lerp(narrow.toFloat(), full.toFloat(), state.wide.value).roundToInt(), high) {
            state.room = high + lift()
            for (one in placeables) one.place(0, high - one.height)
        }
    }
}

/** One face, fading in a moment after the one before it has started to go. */
@Composable
private fun Face(on: Boolean, state: DockState, bar: Boolean, gone: () -> Unit, content: @Composable () -> Unit) {
    val alpha = remember { Animatable(if (on && state.target == 0) 1f else 0f) }
    LaunchedEffect(on) {
        alpha.animateTo(if (on) 1f else 0f, (if (on) AitvarasMotion.Phone.OpenChat.dockComposerOpacity else AitvarasMotion.Phone.OpenChat.dockPlacesOpacity).spec())
        if (!on) gone()
    }
    Box(
        Modifier.graphicsLayer {
            val through = if (state.peeks) (if (bar) 1 - state.wide.value else state.wide.value) else 1f
            this.alpha = alpha.value * through
        },
        contentAlignment = Alignment.BottomStart,
    ) { content() }
}

@Composable
private fun FaceContent(session: Session, face: DockFace) = when (face) {
    DockFace.Bar, DockFace.None -> PlacesBar(session.place, session.approvals.size, session::show)
    is DockFace.Write -> Composer(session, face.chat)
    is DockFace.Instead -> InsteadOfComposer(session, face.chat, face.why)
    is DockFace.Start -> StartComposer(session, face.chat)
    is DockFace.Find -> FindField(face.finder, face.chat) { face.chat?.endFind() ?: session.endSearch() }
}

val Place.symbol
    @DrawableRes get() = when (this) {
        Place.Chats -> R.drawable.sym_chat_bubble
        Place.Memory -> R.drawable.sym_menu_book
        Place.Activity -> R.drawable.sym_vital_signs
        Place.Settings -> R.drawable.sym_settings
    }

/** The four places, without labels: a long press shows the name, TalkBack reads it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PlacesBar(current: Place, waiting: Int, show: (Place) -> Unit) = Box(Modifier.fillMaxWidth().height(Dock.height).padding(6.dp)) {
    val at by animateFloatAsState(current.ordinal.toFloat(), Motion.snappy(), label = "place")
    Box(
        Modifier.fillMaxWidth(1f / Place.entries.size).fillMaxHeight().graphicsLayer { translationX = at * size.width }
            .background(T.Color.Surface.selection(), RoundedCornerShape(Dock.radius - 6.dp)),
    )
    Row(Modifier.selectableGroup()) {
        // The tooltip's own box passes on neither weight nor size, so each place has one around it.
        for (place in Place.entries) Box(Modifier.weight(1f).fillMaxHeight()) { TooltipBox(
            TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
            { PlainTooltip { Text(place.name, style = TypeRole.Footnote.style()) } }, rememberTooltipState(),
        ) {
            val name = if (place == Place.Activity && waiting > 0) "${place.name}, $waiting waiting for you" else place.name
            Box(
                Modifier.fillMaxSize().clip(CircleShape).selectable(place == current, role = Role.Tab) { show(place) }.semantics { contentDescription = name },
                contentAlignment = Alignment.Center,
            ) {
                Symbol(place.symbol, tint = if (place == current) T.Color.Text.primary() else T.Color.Text.secondary(), size = T.Space.s2xl)
                if (place == Place.Activity && waiting > 0) CountBadge(
                    waiting,
                    // Its left edge is 4 dp right of the icon's middle, however wide the number is.
                    Modifier.align(Alignment.TopCenter).layout { measurable, constraints ->
                        val badge = measurable.measure(constraints.copy(minWidth = 0, minHeight = 0))
                        layout(0, badge.height) { badge.place(4.dp.roundToPx(), 0) }
                    }.padding(top = 5.dp),
                )
            }
        } }
    }
}

/** Stop takes Send's place, so the second press of a double tap would end what the first one started. */
internal class SendThenStop(private val now: () -> Long = SystemClock::uptimeMillis) {
    private var sentAt: Long? = null

    fun sent() {
        sentAt = now()
    }

    fun mayStop() = sentAt.let { it == null || now() - it > 500 }
}

/** The Aitvaras button. It opens the start page; where something is written it is Send, and Stop while an agent runs. */
@Composable
private fun Orb(session: Session, state: DockState, face: DockFace, modifier: Modifier) {
    val send = sendOf(face, session)
    val stops = send != null && send.runs && !send.ready
    val presses = remember { SendThenStop() }
    val lit by animateFloatAsState(if (send == null || send.ready) 1f else 0f, Motion.fade(), label = "lit")
    val label = when {
        send == null -> "Aitvaras: start something"
        stops -> "Stop"
        else -> "Send"
    }
    Box(
        modifier.layout { measurable, _ ->
            val size = lerp(Dock.height.toPx(), T.Control.touch.toPx(), state.wide.value).roundToInt()
            val placeable = measurable.measure(Constraints.fixed(size, size))
            layout(size, size) { placeable.place(0, 0) }
        }.softShadow(T.Shadow.floating, Dock.radius) { 1 - state.wide.value }.clip(CircleShape)
            .background(T.Color.Fill.secondary())
            .combinedClickable(
                send == null || send.ready || stops, onClickLabel = label, role = Role.Button,
            ) {
                when {
                    send == null -> session.startNewChat()
                    stops -> if (presses.mayStop()) send.stop()
                    else -> {
                        presses.sent()
                        send.send()
                    }
                }
            }.semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.fillMaxSize().graphicsLayer { alpha = lit }.background(T.Color.Accent.primary().diagonal()).lit())
        Look(send == null) { DragonMark(34) }
        Look(send != null && !stops) { Symbol(R.drawable.sym_arrow_upward, tint = if (send?.ready == true) T.Color.Text.onAccent() else T.Color.Text.tertiary(), size = 22.dp) }
        Look(stops) { Box(Modifier.size(11.dp).background(T.Color.Text.primary(), RoundedCornerShape(1.5.dp))) }
    }
}

/** The light on the button's upper edge. */
@Composable
private fun Modifier.lit(): Modifier {
    val light = T.Palette.Neutral.n0.copy(alpha = 0.35f)
    return drawWithCache {
        val whole = Path().apply { addOval(Rect(Offset.Zero, size)) }
        val rim = Path().apply { op(whole, Path().apply { addOval(Rect(Offset(0f, 1.dp.toPx()), size)) }, PathOperation.Difference) }
        onDrawBehind { drawPath(rim, light) }
    }
}

/** The head cut of the mark in the button's own gradient, nearly white: it thins out towards the snout. */
@Composable
private fun DragonMark(size: Int) {
    val white = T.Color.Text.onAccent()
    val brush = remember(white) { listOf(0f to white, 1f to white.copy(alpha = white.alpha * 0.6f)).diagonal() }
    Symbol(
        R.drawable.dragon_head_cut,
        Modifier.graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen).drawWithContent {
            drawContent()
            drawRect(brush, blendMode = BlendMode.SrcIn)
        },
        tint = white, size = size.dp,
    )
}

@Composable
private fun Look(on: Boolean, content: @Composable () -> Unit) {
    val alpha by animateFloatAsState(if (on) 1f else 0f, Motion.quickFade(), label = "look")
    if (alpha > 0f) Box(Modifier.graphicsLayer { this.alpha = alpha }) { content() }
}
