package app.aitvaras.android.ui.chat

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.card
import app.aitvaras.android.session.waitingSource
import app.aitvaras.android.ui.ChatGlyph
import app.aitvaras.android.ui.Dock
import app.aitvaras.android.ui.DotState
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.LocalDock
import app.aitvaras.android.ui.Surfaces
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.diagonal
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.surface
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.WaitingShown

/**
 * "1 chat needs you" over the open chat, and the card it opens (transcript-and-cards.md, "From any chat"; android.md, "Chat").
 * No sheet: that would close the keyboard, and a swipe could take it away. [top]: the header's lower edge, in pixels.
 */
@Composable
internal fun WaitingOver(session: Session, top: () -> Int) {
    val waiting = session.waiting
    DisposableEffect(waiting) { onDispose { waiting.close() } }
    val view = waiting.view
    val shown = view.shown
    LaunchedEffect(shown) {
        val wait = shown?.lookInMs ?: return@LaunchedEffect
        delay(wait.toLong())
        waiting.look()
    }
    LaunchedEffect(waiting.rests) {
        if (!waiting.rests) return@LaunchedEffect
        delay(REST)
        waiting.rested()
    }
    val dock = LocalDock.current
    val room = Modifier.fillMaxWidth().layout { measurable, constraints ->
        val gap = T.Space.sm.roundToPx()
        val high = (constraints.maxHeight - top() - dock.room - 2 * gap).coerceAtLeast(0)
        val placed = measurable.measure(constraints.copy(minHeight = 0, maxHeight = high))
        layout(placed.width, constraints.maxHeight) { placed.place(0, top() + gap) }
    }
    if (shown != null) {
        BackHandler { waiting.close() }
        val behind = T.Color.Surface.content().copy(alpha = COVERS)
        // A tap beside the card puts it away.
        Box(Modifier.fillMaxSize().background(behind).pointerInput(waiting) { detectTapGestures { waiting.close() } })
        Box(room) { Panel(session, shown) }
    } else {
        if (waiting.rests) Box(Modifier.fillMaxSize().pointerInput(waiting) { detectTapGestures {} })
        view.bar?.let { bar -> Box(room, contentAlignment = Alignment.TopCenter) { WaitingBar(bar, waiting::open) } }
    }
}

/** How much the page behind an open card is covered: it still shows at 40%, as on the Mac. */
private const val COVERS = 0.6f

/** How long the chat behind takes no tap once a card went, in milliseconds. */
private const val REST = 800L

@Composable
internal fun WaitingBar(text: String, open: () -> Unit) = Row(
    Modifier.clip(CircleShape).surface(Surfaces.floating().copy(fill = T.Color.Surface.card()), T.Control.touch / 2)
        .background(Brush.horizontalGradient(listOf(T.Color.State.needsYouCard(), T.Color.State.needsYouCardEnd())))
        .clickable(onClickLabel = "Show what it needs", role = Role.Button, onClick = open).heightIn(min = T.Control.touch).padding(horizontal = T.Space.lg)
        // Read when it appears, without moving there.
        .semantics { liveRegion = LiveRegionMode.Polite },
    horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
) {
    Box(Modifier.size(T.Icon.badge).background(T.Gradient.needsYou().diagonal(), CircleShape))
    Text(text, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.medium))
}

/** The whole card, with the chat and the device it is from. */
@Composable
private fun Panel(session: Session, shown: WaitingShown) {
    val waiting = session.waiting
    val card = session.card(shown) ?: return
    val device = card.subchat.device ?: return
    // The same while the card changes, so what the user entered stays, as in its own chat.
    key(shown.device, card.id) { WaitingPanel {
        WaitingFrom(shown, { session.open(device, shown.chat.id) }, waiting::next, waiting::close)
        CompositionLocalProvider(LocalCardGate provides CardGate(shown.armed) { waiting.takes(shown.turn) }) { FromSubchat(session, card, overChat = true) }
    } }
}

/** What the panel stands on. */
@Composable
internal fun WaitingPanel(content: @Composable ColumnScope.() -> Unit) = Column(
    Modifier.padding(horizontal = Dock.edge).fillMaxWidth().surface(Surfaces.floating().copy(fill = T.Color.Surface.content()), T.Radius.lgTouch)
        .clip(RoundedCornerShape(T.Radius.lgTouch)).pointerInput(Unit) { detectTapGestures {} }.verticalScroll(rememberScrollState()).padding(T.Space.sm),
    content = content,
)

/** The panel's first line. */
@Composable
internal fun WaitingFrom(shown: WaitingShown, open: () -> Unit, skip: () -> Unit, close: () -> Unit) = Row(
    Modifier.fillMaxWidth().padding(start = T.Space.sm), horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically,
) {
    Row(
        Modifier.weight(1f).clip(RoundedCornerShape(T.Radius.smTouch)).clickable(onClickLabel = "Open the chat", role = Role.Button, onClick = open).heightIn(min = T.Control.touch),
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
    ) {
        ChatGlyph(AitvarasGlyph.of(shown.chat.glyph).drawable, DotState.NeedsYou)
        Column {
            Text(shown.chat.title, color = T.Color.Text.link(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style(T.FontWeight.semibold))
            Text("on ${shown.deviceName}", color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        }
    }
    shown.count?.let {
        Text(it, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style().steady())
        LineButton("Skip", onClick = skip)
    }
    IconAction(R.drawable.sym_close, "Close", tint = T.Color.Text.secondary(), size = T.Icon.frameSm, onClick = close)
}
