package app.aitvaras.android.ui.chats

import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.lazy.LazyListItemInfo
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.LocalPinnableContainer
import androidx.compose.ui.layout.PinnableContainer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.zIndex
import kotlin.math.abs
import uniffi.aitvaras_viewmodels.ProjectRow
import app.aitvaras.tokens.AitvarasTokens as T

/** Projects dragged into another order by their headings (shell-and-sidebar.md, "The user's order"). */
class ProjectOrder(private val list: LazyListState) {
    var dragged by mutableStateOf<String?>(null)
        private set

    /** Where the held heading was, and how far the finger took it since. */
    private var from = 0f
    private var grabbed = 0f
    private var travelled by mutableFloatStateOf(0f)

    private fun head(id: String) = list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == headKey(id) }

    fun start(id: String, at: Float) {
        from = head(id)?.offset?.toFloat() ?: return
        grabbed = at
        travelled = 0f
        dragged = id
    }

    fun drag(by: Float) {
        travelled += by
    }

    /** Ends the drag; true when the finger moved by more than [slop]. */
    fun end(slop: Float): Boolean {
        dragged = null
        return abs(travelled) > slop
    }

    /** How far the held heading is drawn from its place in the list. */
    fun shift(id: String): Float = if (id != dragged) 0f else head(id)?.let { from + travelled - it.offset } ?: 0f

    /** The project in whose box the finger is. */
    fun target(ids: List<String>): String? = if (dragged == null) null else boxAt(ids, list.layoutInfo.visibleItemsInfo.mapNotNull(::headOf), from + grabbed + travelled).takeIf { it != dragged }

    private fun headOf(item: LazyListItemInfo) = (item.key as? String)?.takeIf { it.startsWith(HEAD) }?.let { it.removePrefix(HEAD) to item.offset }

    /** How much to scroll in a frame because the finger is near an edge, [zone] high. */
    fun pull(zone: Float, most: Float): Float {
        if (dragged == null) return 0f
        val finger = from + grabbed + travelled
        val end = (list.layoutInfo.viewportEndOffset - list.layoutInfo.afterContentPadding).toFloat()
        return when {
            finger < zone -> -most * ((zone - finger) / zone).coerceAtMost(1f)
            finger > end - zone -> most * ((finger - end + zone) / zone).coerceAtMost(1f)
            else -> 0f
        }
    }

    companion object {
        private const val HEAD = "project "

        fun headKey(id: String) = HEAD + id

        /** The box at [y]: that of the last heading above it. A box whose heading scrolled away is before the first one seen. */
        fun boxAt(ids: List<String>, heads: List<Pair<String, Int>>, y: Float): String? {
            val above = heads.lastOrNull { it.second <= y }?.first
            val box = above ?: heads.firstOrNull()?.let { ids.getOrNull(ids.indexOf(it.first) - 1) }
            return box?.takeIf { it in ids }
        }

        /** The box below which the line shows where [dragged] lands in the place of [target]. General is the first of [ids] and stays it. */
        fun lineBelow(ids: List<String>, dragged: String?, target: String?): String? {
            val (from, to) = ids.indexOf(dragged) to ids.indexOf(target)
            return if (from < 0 || to < 0 || from == to) null else ids[if (to > from || to == 0) to else to - 1]
        }

        /** The projects whose place [project] takes with Move Up and Move Down. */
        fun neighbors(project: String, rows: List<ProjectRow>): Pair<String?, String?> {
            val others = rows.filterNot { it.isGeneral }.map { it.id }
            val at = others.indexOf(project)
            return if (at < 0) null to null else others.getOrNull(at - 1) to others.getOrNull(at + 1)
        }
    }
}

@Composable
fun rememberProjectOrder(list: LazyListState): ProjectOrder {
    val order = remember(list) { ProjectOrder(list) }
    val (zone, most) = with(LocalDensity.current) { T.Layout.rowHeightTouch.toPx() to T.Space.sm.toPx() }
    LaunchedEffect(order.dragged) {
        while (order.dragged != null) {
            withFrameNanos {}
            order.pull(zone, most).takeIf { it != 0f }?.let { list.scrollBy(it) }
        }
    }
    return order
}

/** Held, a heading follows the finger to another box and [moves] there; let go where it was, it opens its [menu]. */
@Composable
fun Modifier.projectHeading(id: String, order: ProjectOrder, movable: Boolean, menu: () -> Unit, moves: () -> Unit): Modifier {
    val haptics = LocalHapticFeedback.current
    // Scrolled out of view, it still follows the finger.
    val place = LocalPinnableContainer.current
    val open by rememberUpdatedState(menu)
    val drop by rememberUpdatedState(moves)
    return semantics {
        onLongClick("Project menu") {
            open()
            true
        }
    }.pointerInput(id, movable, place) {
        var pin: PinnableContainer.PinnedHandle? = null
        fun release() {
            pin?.release()
            pin = null
        }
        try {
            detectDragGesturesAfterLongPress(
                onDragStart = {
                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                    if (movable) {
                        pin = place?.pin()
                        order.start(id, it.y)
                    }
                },
                onDragEnd = {
                    release()
                    if (order.dragged != id) open() else {
                        drop()
                        if (!order.end(viewConfiguration.touchSlop)) open()
                    }
                },
                onDragCancel = {
                    release()
                    order.end(0f)
                },
            ) { change, by ->
                change.consume()
                if (order.dragged == id) order.drag(by.y)
            }
        } finally {
            release()
            if (order.dragged == id) order.end(0f)
        }
    }
}

/** Draws the held heading where the finger is, above the others. */
fun Modifier.held(id: String, order: ProjectOrder) = zIndex(if (order.dragged == id) 1f else 0f).graphicsLayer { translationY = order.shift(id) }
