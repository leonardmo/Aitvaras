package app.aitvaras.android.ui

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.AnimationVector1D
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.systemGestures
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.PointerType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.input.pointer.util.addPointerInputChange
import androidx.compose.ui.platform.LocalLayoutDirection
import app.aitvaras.android.session.OpenChat
import app.aitvaras.android.session.Session
import kotlin.math.abs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

/**
 * An open chat under a finger, from Android's back gesture or a swipe right in
 * it (`phone.openChat`): it follows, and the composer turns back into the bar
 * on the way. A chat that was closed or replaced meanwhile isn't touched.
 */
internal class ChatDrag(
    private val session: Session, private val dock: DockState, private val away: Animatable<Float, AnimationVector1D>, private val scope: CoroutineScope,
    /** Whether the bar comes back where the composer is. */
    private val showsBar: () -> Boolean,
) {
    val at get() = away.value

    fun to(chat: OpenChat, part: Float) = scope.launch {
        if (session.chat !== chat) return@launch
        val to = part.coerceIn(0f, 1f)
        val bar = showsBar()
        // Before anything that waits: a chat that is let go meanwhile must have the last word.
        if (bar) dock.peeks = true
        away.snapTo(to)
        if (bar && session.chat === chat) dock.wide.snapTo(1 - (to / 0.4f).coerceIn(0f, 1f))
    }

    fun leave(chat: OpenChat) = scope.launch {
        dock.peeks = false
        if (session.chat === chat) session.closeChat() else putBack(chat)
    }

    /** Another chat that took its place meanwhile comes in by itself, but needs the whole composer too. */
    fun putBack(chat: OpenChat) = scope.launch {
        dock.peeks = false
        if (session.chat == null) return@launch
        launch { dock.wide.animateTo(1f, Motion.snappy()) }
        if (session.chat === chat) away.animateTo(0f, Motion.snappy())
    }
}

/** Where the finger came down on something that needs a drag sideways for itself. */
internal class SwipeStarts {
    var kept: PointerId? = null
}

internal val LocalSwipeStarts = staticCompositionLocalOf<SwipeStarts?> { null }

/** For a text field in a chat: a finger there places the cursor, it never leaves the chat. */
@Composable
internal fun Modifier.keepsSwipes(): Modifier {
    val starts = LocalSwipeStarts.current ?: return this
    return pointerInput(starts) {
        awaitEachGesture {
            starts.kept = awaitFirstDown(requireUnconsumed = false).id
            // Another window, such as a dialog, counts its fingers anew.
            try {
                do { val event = awaitPointerEvent() } while (event.changes.any { it.pressed })
            } finally {
                starts.kept = null
            }
        }
    }
}

/**
 * Swiping right leads back (android.md, "Gestures"). Whatever is inside sees
 * each movement first and wins by consuming it, and has the first half of the
 * way to do so. It belongs outside what moves the chat, or the finger would
 * seem to stand still.
 */
@Composable
internal fun Modifier.swipesBack(chat: OpenChat, drag: ChatDrag, starts: SwipeStarts): Modifier {
    val gestures = WindowInsets.systemGestures
    val direction = LocalLayoutDirection.current
    return pointerInput(chat, drag, starts, direction) {
        awaitEachGesture {
            // Buttons take it at once, but a swipe may start on them.
            val down = awaitFirstDown(requireUnconsumed = false)
            val edges = gestures.getLeft(this, direction)..size.width - gestures.getRight(this, direction)
            if (down.type != PointerType.Touch || starts.kept == down.id || down.position.x.toInt() !in edges) return@awaitEachGesture
            // Nothing inside is pressed for long any more once the finger moves. Before that, it may become a long press.
            val slop = viewConfiguration.touchSlop
            // From the first touch on: a short flick has only a few movements.
            val speed = VelocityTracker()
            speed.addPointerInputChange(down)
            withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) { toTheRight(down, slop, speed) } ?: return@awaitEachGesture
            val start = toTheRight(down, 2 * slop, speed) ?: return@awaitEachGesture
            val from = drag.at
            var left = false
            try {
                var now = start
                while (true) {
                    now.consume()
                    val part = from + (now.position.x - start.position.x) / size.width
                    if (!now.pressed) {
                        // One that would cross the screen within a second: then its direction counts, not how far it went.
                        val flick = speed.calculateVelocity().x
                        left = if (abs(flick) > size.width) flick > 0 else part > 1 / 3f
                        break
                    }
                    drag.to(chat, part)
                    // Before the rows, so nothing inside scrolls or is pressed any more.
                    val next = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == down.id }
                    // Android took the finger over, for its own gesture.
                    if (next == null || next.isConsumed) break
                    now = next
                    speed.addPointerInputChange(now)
                }
            } finally {
                if (left) drag.leave(chat) else drag.putBack(chat)
            }
        }
    }
}

/** Scrolls sideways where there is more than fits. The rest leaves the finger to the chat. */
@Composable
internal fun Modifier.scrollsSideways(state: ScrollState = rememberScrollState()): Modifier = horizontalScroll(state, enabled = state.maxValue > 0)

/** The movement with which it has gone [far] to the right, or null when it is something else. */
private suspend fun AwaitPointerEventScope.toTheRight(down: PointerInputChange, far: Float, speed: VelocityTracker): PointerInputChange? {
    val slop = viewConfiguration.touchSlop
    while (true) {
        val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: return null
        if (change.isConsumed || !change.pressed) return null
        speed.addPointerInputChange(change)
        val by = change.position - down.position
        if (abs(by.y) > slop || by.x < -slop) return null
        if (by.x > far) return change
    }
}
