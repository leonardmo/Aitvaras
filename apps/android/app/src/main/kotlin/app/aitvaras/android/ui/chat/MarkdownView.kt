package app.aitvaras.android.ui.chat

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.heightIn
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.semantics.Role
import app.aitvaras.android.R
import app.aitvaras.android.session.PictureOffer
import app.aitvaras.android.session.RunOffer
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.scrollsSideways
import app.aitvaras.tokens.AitvarasTokens as T
import java.io.File
import uniffi.aitvaras_viewmodels.ColumnAlignment
import uniffi.aitvaras_viewmodels.ImageSource
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.MdSpan
import uniffi.aitvaras_viewmodels.SpanKind

/** The chat's text, in sp so it follows the system's font size. */
fun chatText(size: Float = T.Chat.sizeTouch.value) = TextStyle(fontSize = size.sp, lineHeight = (size * T.ChatRatio.lineHeight).sp)

fun monoText(size: Float = T.TextTouch.footnote.value) =
    TextStyle(fontFamily = FontFamily.Monospace, fontSize = size.sp, lineHeight = (size * 1.4f).sp)

/** Code in the chat and commands on a card. */
val CODE = T.Chat.sizeTouch.value * 0.875f

/** The core's Markdown blocks (transcript-and-cards.md, "Text"). */
@Composable
fun MarkdownView(
    blocks: List<MdBlock>, color: Color, modifier: Modifier = Modifier, picture: (ImageSource.Elsewhere) -> PictureOffer? = { null },
    offer: (String) -> RunOffer? = { null },
) {
    Column(modifier) {
        for ((index, block) in blocks.withIndex()) {
            blocks.getOrNull(index - 1)?.let { Spacer(Modifier.height(room(it, block))) }
            Block(block, color, picture, offer)
        }
    }
}

/** The room between two blocks, in shares of the text size. */
private fun room(before: MdBlock, next: MdBlock): Dp = T.Chat.sizeTouch * when {
    next.kind is MdBlockKind.Heading -> T.ChatRatio.headingSpacing
    before.kind is MdBlockKind.Heading -> 0.4f
    before.depth > 0u && next.depth > 0u -> 0.25f
    else -> T.ChatRatio.paragraphSpacing
}

@Composable
private fun Block(block: MdBlock, color: Color, picture: (ImageSource.Elsewhere) -> PictureOffer?, offer: (String) -> RunOffer?) {
    val quotes = block.quote.toInt()
    val ink = if (quotes > 0) T.Color.Text.secondary() else color
    Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min)) {
        repeat(quotes) {
            Box(Modifier.padding(end = T.Space.md).width(3.dp).fillMaxHeight().background(T.Color.Line.border()))
        }
        val depth = block.depth.toInt()
        if (depth > 0) {
            val marker = block.marker
            val label = when (marker?.checked) {
                true -> "☑"
                false -> "☐"
                null -> marker?.label.orEmpty()
            }
            Text(
                label, Modifier.padding(start = T.Space.lg * (depth - 1)).widthIn(min = T.Space.s2xl).padding(end = T.Space.s),
                color = T.Color.Text.secondary(), style = chatText(),
            )
        }
        Box(Modifier.weight(1f)) { Kind(block.kind, ink, picture, offer) }
    }
}

@Composable
private fun Kind(kind: MdBlockKind, color: Color, picture: (ImageSource.Elsewhere) -> PictureOffer?, offer: (String) -> RunOffer?) {
    when (kind) {
        is MdBlockKind.Paragraph -> Text(styled(kind.spans), color = color, style = chatText())
        is MdBlockKind.Heading -> Text(
            styled(kind.spans), color = color,
            style = chatText(
                when (kind.level.toInt()) {
                    1 -> T.TextTouch.title1
                    2 -> T.TextTouch.title2
                    3 -> T.TextTouch.title3
                    else -> T.Chat.sizeTouch
                }.value,
            ).copy(fontWeight = T.FontWeight.semibold),
        )
        is MdBlockKind.Code -> CodeCard(kind, if (kind.runs) offer(kind.code) else null)
        is MdBlockKind.Math -> CodeBlock(kind.tex)
        is MdBlockKind.Table -> Table(kind)
        is MdBlockKind.Image -> when (val source = kind.source) {
            is ImageSource.Elsewhere -> RemotePicture(kind.alt, source, kind.link, picture(source))
            else -> ImageLine(kind)
        }
        is MdBlockKind.Rule -> HorizontalDivider(Modifier.padding(vertical = T.Space.s), color = T.Color.Line.separator())
    }
}

/** Compose can't lay out what is wider or higher than about 260,000 pixels, and crashes. */
private const val WIDEST = 60_000
internal const val MOST_LINES = 1_500

internal fun shortened(code: String): String {
    var end = -1
    repeat(MOST_LINES) {
        end = code.indexOf('\n', end + 1)
        if (end < 0) return code
    }
    return code.take(end) + "\n…"
}

/** Code of an answer: its language, Run for a command the agent suggests, and Copy, which copies what the block has in full. */
@Composable
private fun CodeCard(block: MdBlockKind.Code, run: RunOffer?) {
    val context = LocalContext.current
    var copied by remember(block.code) { mutableStateOf(false) }
    val shape = RoundedCornerShape(T.Radius.lg)
    Column(Modifier.fillMaxWidth().clip(shape).background(T.Color.Surface.code()).border(1.dp, T.Color.Line.separator(), shape)) {
        Row(Modifier.padding(start = T.Space.md, end = T.Space.xs), verticalAlignment = Alignment.CenterVertically) {
            // Copy keeps its place; a long device name is cut.
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                Text(block.language.orEmpty(), color = T.Color.Text.secondary(), maxLines = 1, style = TypeRole.Footnote.style())
                Row(Modifier.weight(1f), Arrangement.End) { if (run != null) RunButton(run) }
            }
            LineButton(if (copied) "Copied" else "Copy") {
                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Code", block.code))
                copied = true
            }
        }
        CodeText(if (block.cut) block.code + "\n…" else block.code, T.Color.Text.primary(), Modifier.padding(bottom = T.Space.md))
    }
}

/** Only a tap presses it: a key or a selection never does (terminal-panel.md, "The Run button"). */
@Composable
private fun RunButton(run: RunOffer) = Row(
    Modifier.clip(RoundedCornerShape(T.Radius.smTouch)).focusProperties { canFocus = false }.clickable(role = Role.Button) { run.commands.press(run.command) }
        .heightIn(min = T.Control.touch).padding(horizontal = T.Space.sm),
    horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically,
) {
    Symbol(R.drawable.sym_play_arrow, tint = T.Color.Text.link(), size = T.Icon.frameMd)
    Text(run.commands.title(run.command), color = T.Color.Text.link(), maxLines = 1, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style(T.FontWeight.semibold))
}

/** Code never wraps: it scrolls sideways in its own block. */
@Composable
fun CodeBlock(code: String, modifier: Modifier = Modifier, color: Color = T.Color.Text.primary()) {
    val shape = RoundedCornerShape(T.Radius.lg)
    Box(modifier.fillMaxWidth().clip(shape).background(T.Color.Surface.code()).border(1.dp, T.Color.Line.separator(), shape)) {
        CodeText(code, color, Modifier.padding(vertical = T.Space.md))
    }
}

@Composable
private fun CodeText(code: String, color: Color, modifier: Modifier) = Box(Modifier.fillMaxWidth().scrollsSideways()) {
    Text(shortened(code.removeSuffix("\n")), modifier.padding(horizontal = T.Space.md), color = color, style = monoText(CODE), softWrap = false)
}

/** Columns share the width by what is in them; when that isn't enough, the table scrolls sideways. */
@Composable
private fun Table(table: MdBlockKind.Table) {
    val columns = table.header.size
    if (columns == 0) return
    val rows = listOf(table.header) + table.rows
    val line = T.Color.Line.separator()
    val lines = remember { mutableListOf<Float>() }
    Layout(
        {
            for ((index, row) in rows.withIndex()) for (column in 0 until columns) Cell(
                row.getOrElse(column) { emptyList() }, header = index == 0,
                align = when (table.alignments.getOrNull(column)) {
                    ColumnAlignment.CENTER -> TextAlign.Center
                    ColumnAlignment.RIGHT -> TextAlign.End
                    else -> TextAlign.Start
                },
            )
        },
        // The scroll hands its own width on as the least one. No BoxWithConstraints: the row around it asks for heights beforehand.
        Modifier.fillMaxWidth().scrollsSideways().drawBehind { for (y in lines) drawRect(line, Offset(0f, y), Size(size.width, 1.dp.toPx())) },
    ) { cells, constraints ->
        val room = constraints.minWidth
        val needs = List(columns) { column -> rows.indices.maxOf { cells[it * columns + column].maxIntrinsicWidth(Constraints.Infinity) }.coerceAtMost(WIDEST) }
        val spare = (room - needs.sum()).coerceAtLeast(0)
        val widths = needs.map { it + (spare.toLong() * it / needs.sum().coerceAtLeast(1)).toInt() }
        val placed = cells.mapIndexed { index, cell -> cell.measure(Constraints.fixedWidth(widths[index % columns])) }.chunked(columns)
        val heights = placed.map { row -> row.maxOf { it.height } }
        layout(maxOf(widths.sum(), 0), heights.sum()) {
            lines.clear()
            var y = 0
            for ((index, row) in placed.withIndex()) {
                var x = 0
                for ((column, cell) in row.withIndex()) {
                    cell.place(x, y)
                    x += widths[column]
                }
                y += heights[index]
                lines += y - 1.dp.toPx()
            }
        }
    }
}

@Composable
private fun Cell(spans: List<MdSpan>, header: Boolean, align: TextAlign) = Text(
    styled(spans), Modifier.padding(horizontal = 11.dp, vertical = 7.dp), color = T.Color.Text.primary(), textAlign = align,
    style = chatText(T.Chat.sizeTouch.value * 0.95f).copy(fontWeight = if (header) T.FontWeight.semibold else T.FontWeight.regular),
    // One line per cell: a wide table scrolls.
    maxLines = 1, softWrap = false,
)

/** A picture that doesn't show: one on the web is a link, and one of the chat says why. */
@Composable
private fun ImageLine(image: MdBlockKind.Image) {
    val source = image.source
    val target = image.link ?: (source as? ImageSource.Remote)?.url
    val name = image.alt.ifEmpty { (source as? ImageSource.File)?.path?.substringAfterLast('/') ?: target ?: "Picture" }
    Text(
        buildAnnotatedString {
            if (source is ImageSource.Unavailable) append(missingPicture(image.alt, source))
            else if (target == null) append(name) else withLink(LinkAnnotation.Url(target, linkStyle(T.Color.Text.link()))) { append(name) }
        },
        color = T.Color.Text.secondary(), style = chatText(),
    )
}

/** "Image: the chart  out/chart.png isn't in this chat's folder", as on the Mac. */
internal fun missingPicture(alt: String, source: ImageSource.Unavailable) =
    "Image" + (if (alt.isEmpty()) "" else ": $alt") + "  ${source.reference} ${source.note}"

private fun linkStyle(color: Color) = TextLinkStyles(SpanStyle(color = color, textDecoration = TextDecoration.Underline))

@Composable
fun styled(spans: List<MdSpan>): AnnotatedString {
    val link = T.Color.Text.link()
    val code = T.Color.Surface.code()
    return buildAnnotatedString {
        for (span in spans) {
            val style = SpanStyle(
                fontWeight = if (span.bold) T.FontWeight.semibold else null,
                fontStyle = if (span.italic) FontStyle.Italic else null,
                textDecoration = if (span.strike) TextDecoration.LineThrough else null,
                fontFamily = if (span.kind == SpanKind.TEXT) null else FontFamily.Monospace,
                fontSize = if (span.kind == SpanKind.TEXT) TextUnit.Unspecified else T.ChatRatio.codeSize.em,
                background = if (span.kind == SpanKind.TEXT) Color.Unspecified else code,
            )
            // The core only passes http, https and mailto targets on.
            val target = span.link
            if (target == null) {
                withStyle(style) { append(span.text) }
            } else {
                withLink(LinkAnnotation.Url(target, linkStyle(link))) { withStyle(style) { append(span.text) } }
            }
        }
    }
}
