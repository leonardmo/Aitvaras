package app.aitvaras.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.ui.chat.hint
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.pairing.Mark
import app.aitvaras.tokens.AitvarasTokens as T

/** Where the floating glass sits (android.md, "Shape"). */
object Dock {
    /** From the sides of the screen. */
    val edge = T.Space.md
    val height = 60.dp
    val radius = height / 2

    /** Between the bar and the Aitvaras button. */
    val gap = T.Space.sm

    /** From the bottom of the screen: just above the gesture line, or above the three buttons. */
    val bottom: Dp @Composable get() = systemBottom + T.Space.xxs
}

val systemTop: Dp @Composable get() = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()

/** Never less than what looks right on a phone without anything there. */
val systemBottom: Dp @Composable get() = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding().coerceAtLeast(T.Space.lg)

val keyboard: Dp @Composable get() = WindowInsets.ime.asPaddingValues().calculateBottomPadding()

/** What stays free at the end of a page: the dock as high as it is now, or where it would be. */
class DockRoom(
    private val room: () -> Int, private val density: Density, private val top: Dp, private val side: Dp = Dock.edge, private val free: Dp = 34.dp,
) : PaddingValues {
    // The list asks while it is laid out, so a dock that grows moves it without composing it again.
    override fun calculateBottomPadding() = with(density) { room().toDp() } + free
    override fun calculateTopPadding() = top
    override fun calculateLeftPadding(layoutDirection: LayoutDirection) = side
    override fun calculateRightPadding(layoutDirection: LayoutDirection) = side
}

/** The room a dock of one line takes, in pixels. */
val dockAtRest: () -> Int
    @Composable get() {
        val room = with(LocalDensity.current) { (Dock.bottom + Dock.height).roundToPx() }
        return { room }
    }

/** The room the system's bar takes, in pixels. */
private val barAtRest: () -> Int
    @Composable get() {
        val room = with(LocalDensity.current) { systemBottom.roundToPx() }
        return { room }
    }

/** Content runs under the system's bars and the dock and fades there, with no line or bar. [room] is the dock's upper edge. */
@Composable
fun Modifier.fadedEnds(room: () -> Int = dockAtRest): Modifier {
    val top = systemTop
    return graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen).drawWithContent {
        drawContent()
        val full = (top + 12.dp).toPx()
        drawRect(Brush.verticalGradient(listOf(Color.Transparent, Color.Black), (top / 2).toPx(), full), size = size.copy(height = full), blendMode = BlendMode.DstIn)
        val start = size.height - room() - 10.dp.toPx()
        val end = size.height - (room() - 72.dp.toPx()).coerceAtLeast(0f)
        drawRect(Brush.verticalGradient(listOf(Color.Black, Color.Transparent), start, end), Offset(0f, start), size.copy(height = size.height - start), blendMode = BlendMode.DstIn)
    }
}

/** The same under a chat, where only the lower end fades: the header has a ground of its own. */
fun Modifier.fadedEnd(room: () -> Int): Modifier = graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen).drawWithContent {
    drawContent()
    val start = size.height - room() + 26.dp.toPx()
    drawRect(Brush.verticalGradient(listOf(Color.Black, Color.Transparent), start, start + 48.dp.toPx()), Offset(0f, start), size.copy(height = (size.height - start).coerceAtLeast(0f)), blendMode = BlendMode.DstIn)
}

/** One of the four places: a large title with its actions, then rows, on the backdrop. */
@Composable
fun PlacePage(title: String, actions: @Composable () -> Unit = {}, list: LazyListState = rememberLazyListState(), content: LazyListScope.() -> Unit) {
    LazyColumn(
        Modifier.fillMaxSize().fadedEnds(), list, contentPadding = DockRoom(dockAtRest, LocalDensity.current, systemTop + T.Space.sm),
    ) {
        item(key = "title") {
            Row(
                Modifier.fillMaxWidth().heightIn(min = T.Layout.rowHeightTouch).padding(start = T.Space.sm, end = T.Space.xxs), verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(title, Modifier.weight(1f).semantics { heading() }, color = T.Color.Text.primary(), style = TypeRole.Title1.style(T.FontWeight.bold))
                actions()
            }
        }
        item(key = "below title") { Spacer(Modifier.height(T.Space.s)) }
        content()
    }
}

/** A page that opens from a place, such as a device's: the round back button and its name, and no dock. */
@Composable
fun SubPage(
    title: String, back: () -> Unit, trailing: @Composable () -> Unit = {}, list: LazyListState = rememberLazyListState(), content: LazyListScope.() -> Unit,
) = LazyColumn(
    // Without the dock, only the system's bar covers something.
    Modifier.fillMaxSize().fadedEnds(barAtRest), list,
    contentPadding = PaddingValues(Dock.edge, systemTop + T.Space.s, Dock.edge, maxOf(systemBottom + T.Space.s2xl, keyboard + T.Space.lg)),
) {
    item(key = "title") {
        Row(Modifier.fillMaxWidth().padding(bottom = 14.dp), horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
            GlassAction(R.drawable.sym_chevron_left, "Back", null, Modifier.offset((-2).dp), back)
            Text(
                title, Modifier.weight(1f).semantics { heading() }, color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Row.style(T.FontWeight.semibold),
            )
            trailing()
        }
    }
    content()
}

/** What a screen says when it has nothing to show. The dragon is gray where nothing is wrong, and in color where the user can begin (settings-and-empty-states.md). */
@Composable
fun EmptyState(title: String, text: String = "", modifier: Modifier = Modifier, gray: Boolean = true) = Column(
    modifier.fillMaxWidth().heightIn(min = 520.dp).padding(horizontal = T.Space.s3xl), horizontalAlignment = Alignment.CenterHorizontally,
    verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterVertically),
) {
    Mark(64, gray)
    Text(title, color = T.Color.Text.primary(), style = TypeRole.Title2.style(T.FontWeight.bold), textAlign = TextAlign.Center)
    if (text.isNotEmpty()) Text(
        text, color = T.Color.Text.secondary(), style = TypeRole.Body.style().copy(lineBreak = LineBreak.Heading), textAlign = TextAlign.Center,
    )
}

/** The search of one place, below its title. It opens from the title's button. */
@Composable
fun PageSearch(query: String, hint: String, close: () -> Unit, change: (String) -> Unit) {
    var field by rememberField(query)
    val focus = remember { FocusRequester() }
    val manager = LocalFocusManager.current
    LaunchedEffect(Unit) { if (query.isEmpty()) focus.requestFocus() }
    Box(Modifier.padding(bottom = T.Space.lg)) {
        BasicTextField(
            field,
            typing {
                field = it
                if (it.text != query) change(it.text)
            },
            Modifier.fillMaxWidth().focusRequester(focus).semantics { contentDescription = hint }, singleLine = true,
            textStyle = TypeRole.Row.style().copy(color = T.Color.Text.primary()), cursorBrush = SolidColor(T.Color.Line.focus()),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions { manager.clearFocus() },
            decorationBox = { inner ->
                Row(Modifier.surface(Surfaces.group(), 24.dp).padding(start = T.Space.lg), verticalAlignment = Alignment.CenterVertically) {
                    Symbol(R.drawable.sym_search, tint = T.Color.Text.secondary(), size = 18.dp)
                    Box(Modifier.weight(1f).heightIn(min = T.Control.touch).padding(horizontal = T.Space.md), contentAlignment = Alignment.CenterStart) {
                        if (field.text.isEmpty()) Text(hint, color = T.Color.Text.secondary(), style = TypeRole.Row.style())
                        inner()
                    }
                    IconAction(R.drawable.sym_close, "Close the search", tint = T.Color.Text.secondary(), size = 18.dp) {
                        change("")
                        close()
                    }
                }
            },
        )
    }
}
