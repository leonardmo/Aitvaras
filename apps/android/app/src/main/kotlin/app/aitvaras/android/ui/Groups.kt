package app.aitvaras.android.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathOperation
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.layout
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import app.aitvaras.android.ui.chat.hint
import app.aitvaras.android.ui.chat.title
import app.aitvaras.tokens.AitvarasTokens as T

/** From a group's edge to what its rows say. */
internal val ROW_INSET = 14.dp

private val GROUP_RADIUS = T.Radius.lgTouch

@Composable
fun GroupTitle(text: String, modifier: Modifier = Modifier) = Text(
    text, modifier.padding(start = 14.dp, end = 14.dp, bottom = T.Space.sm).semantics { heading() },
    color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(T.FontWeight.semibold),
)

/** What a group says about itself, below it. */
@Composable
fun GroupNote(text: String) = Text(text, Modifier.padding(horizontal = ROW_INSET), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())

/** Rows on one piece of glass, with a hairline between them. */
@Composable
fun Group(modifier: Modifier = Modifier, title: String = "", content: @Composable () -> Unit) = Column {
    if (title.isNotEmpty()) GroupTitle(title)
    Divided(modifier.fillMaxWidth().surface(Surfaces.group(), GROUP_RADIUS).clip(RoundedCornerShape(GROUP_RADIUS)), content)
    Spacer(Modifier.height(T.Space.xl))
}

/** Children below each other, a hairline at the top of each but the first. A child that shows nothing gets none. */
@Composable
private fun Divided(modifier: Modifier, content: @Composable () -> Unit) {
    val lines = remember { mutableListOf<Float>() }
    val color = T.Color.Line.separator()
    Layout(content, modifier.drawWithContent {
        for (y in lines) drawRect(color, Offset(0f, y), Size(size.width, 1.dp.toPx()))
        drawContent()
    }) { measurables, constraints ->
        val placed = measurables.map { it.measure(constraints.copy(minHeight = 0)) }.filter { it.height > 0 }
        val height = placed.sumOf { it.height }
        layout(constraints.maxWidth, height.coerceAtLeast(constraints.minHeight)) {
            lines.clear()
            var y = 0
            for (child in placed) {
                if (y > 0) lines += y.toFloat()
                child.place(0, y)
                y += child.height
            }
        }
    }
}

/** A long group in a lazy list: every row draws its slice of the glass. */
fun <Row> LazyListScope.group(id: String, title: String, rows: List<Row>, key: (Row) -> Any, content: @Composable (Row) -> Unit) {
    if (rows.isEmpty()) return
    if (title.isNotEmpty()) item(key = "$id title") { GroupTitle(title, Modifier.animateItem()) }
    itemsIndexed(rows, key = { _, row -> "$id ${key(row)}" }) { index, row ->
        Box(Modifier.animateItem().fillMaxWidth().slice(index, rows.size)) { content(row) }
    }
    item(key = "$id end") { Spacer(Modifier.height(T.Space.xl)) }
}

@Composable
private fun Modifier.slice(index: Int, count: Int): Modifier {
    val style = Surfaces.group()
    val line = T.Color.Line.separator()
    val corner = GROUP_RADIUS
    val (first, last) = (index == 0) to (index == count - 1)
    val shape = RoundedCornerShape(if (first) corner else 0.dp, if (first) corner else 0.dp, if (last) corner else 0.dp, if (last) corner else 0.dp)
    return drawWithCache {
        // The glass goes on beyond a side that has a neighbor, and only the slice of it is drawn.
        val beyond = 2 * corner.toPx()
        val top = if (first) 0f else -beyond
        val bottom = size.height + if (last) 0f else beyond
        val radius = CornerRadius(corner.toPx())
        fun outline(shift: Float = 0f) = Path().apply { addRoundRect(RoundRect(0f, top + shift, size.width, bottom + shift, radius)) }
        val whole = outline()
        val lit = Path().apply { op(whole, outline(1.dp.toPx()), PathOperation.Difference) }
        // The gloss fades over the whole group, so each row has its part of the fade.
        fun gloss(at: Int) = style.gloss.copy(alpha = style.gloss.alpha * (1 - at / (count * style.glossEnd)).coerceAtLeast(0f))
        val fade = Brush.verticalGradient(listOf(gloss(index), gloss(index + 1)))
        val hair = 0.5.dp.toPx().coerceAtLeast(1f)
        onDrawBehind {
            clipRect {
                clipPath(whole) {
                    drawRect(style.fill)
                    drawRect(fade)
                }
                if (first) drawPath(lit, style.edge)
                drawRoundRect(style.hairline, Offset(hair / 2, top + hair / 2), Size(size.width - hair, bottom - top - hair), radius, Stroke(hair))
                if (!first) drawRect(line, size = Size(size.width, 1.dp.toPx()))
            }
        }
    }.clip(shape)
}

/** A row of a group: what it is, one quiet line below, and its control or [Next] at the end. */
@Composable
fun ListRow(
    label: String, hint: String = "", modifier: Modifier = Modifier, @DrawableRes symbol: Int? = null, online: Boolean = false, onClick: (() -> Unit)? = null,
    onLongClick: (() -> Unit)? = null, below: (@Composable () -> Unit)? = null, lead: (@Composable () -> Unit)? = null,
    /** A command, which has to read exactly as it is. */
    mono: Boolean = false, trailing: @Composable () -> Unit = {},
) = Row(
    modifier.fillMaxWidth().then(
        when {
            onLongClick != null -> Modifier.combinedClickable(role = Role.Button, onLongClick = onLongClick, onClick = onClick ?: {})
            onClick != null -> Modifier.clickable(role = Role.Button, onClick = onClick)
            else -> Modifier
        },
    ).heightIn(min = T.Layout.rowHeightTouch).padding(horizontal = ROW_INSET, vertical = T.Space.xs),
    horizontalArrangement = Arrangement.spacedBy(T.Space.md), verticalAlignment = Alignment.CenterVertically,
) {
    if (lead != null) lead() else if (symbol != null) Tile(symbol, online = online)
    Column(Modifier.weight(1f).padding(vertical = 5.dp)) {
        Text(label, color = T.Color.Text.primary(), style = TypeRole.Body.style().let { if (mono) it.copy(fontFamily = FontFamily.Monospace) else it })
        if (hint.isNotEmpty()) Text(hint, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        below?.invoke()
    }
    trailing()
}

/** A row that is one switch; the whole row turns it. */
@Composable
fun SwitchRow(label: String, hint: String, on: Boolean, enabled: Boolean = true, @DrawableRes symbol: Int? = null, change: (Boolean) -> Unit) =
    ListRow(label, hint, Modifier.toggleable(value = on, enabled = enabled, role = Role.Switch, onValueChange = change), symbol) { SwitchMark(on, enabled = enabled) }

/** A row that only says something. */
@Composable
fun TextRow(text: String) = Text(
    text, Modifier.fillMaxWidth().padding(horizontal = ROW_INSET, vertical = T.Space.lg), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
)

/** A button as wide as a group, on glass of its own: red and link text is too weak on the bare backdrop. */
@Composable
fun GlassButton(text: String, modifier: Modifier = Modifier, kind: ButtonKind = ButtonKind.Destructive, enabled: Boolean = true, height: Dp = T.Layout.rowHeightTouch, radius: Dp = GROUP_RADIUS, onClick: () -> Unit) =
    AitvarasButton(text, modifier.fillMaxWidth().surface(Surfaces.group().copy(shadow = null), radius), kind, enabled, height = height, radius = radius, onClick = onClick)
