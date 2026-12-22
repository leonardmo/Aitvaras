package app.aitvaras.android.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.aitvaras.tokens.AitvarasTokens as T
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

/** The core's Markdown blocks (transcript-and-cards.md, "Text"). */
@Composable
fun MarkdownView(blocks: List<MdBlock>, color: Color, modifier: Modifier = Modifier) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(T.Space.sm)) {
        for (block in blocks) Block(block, color)
    }
}

@Composable
private fun Block(block: MdBlock, color: Color) {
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
        Box(Modifier.weight(1f)) { Kind(block.kind, ink) }
    }
}

@Composable
private fun Kind(kind: MdBlockKind, color: Color) {
    when (kind) {
        is MdBlockKind.Paragraph -> Text(styled(kind.spans), color = color, style = chatText())
        is MdBlockKind.Heading -> Text(
            styled(kind.spans), Modifier.padding(top = T.Space.s), color = color,
            style = chatText(
                when (kind.level.toInt()) {
                    1 -> T.TextTouch.title1
                    2 -> T.TextTouch.title2
                    3 -> T.TextTouch.title3
                    else -> T.Chat.sizeTouch
                }.value,
            ).copy(fontWeight = T.FontWeight.semibold),
        )
        is MdBlockKind.Code -> CodeBlock(if (kind.cut) kind.code + "\n…" else kind.code)
        is MdBlockKind.Math -> CodeBlock(kind.tex)
        is MdBlockKind.Table -> Table(kind)
        is MdBlockKind.Image -> ImageLine(kind)
        is MdBlockKind.Rule -> HorizontalDivider(Modifier.padding(vertical = T.Space.s), color = T.Color.Line.separator())
    }
}

/** Code never wraps: it scrolls sideways in its own block. */
@Composable
fun CodeBlock(code: String, background: Color = T.Color.Surface.code(), color: Color = T.Color.Text.primary()) {
    Box(Modifier.fillMaxWidth().clip(RoundedCornerShape(T.Radius.sm)).background(background).horizontalScroll(rememberScrollState())) {
        Text(code.removeSuffix("\n"), Modifier.padding(T.Space.md), color = color, style = monoText(), softWrap = false)
    }
}

@Composable
private fun Table(table: MdBlockKind.Table) {
    fun align(column: Int) = when (table.alignments.getOrNull(column)) {
        ColumnAlignment.CENTER -> TextAlign.Center
        ColumnAlignment.RIGHT -> TextAlign.End
        else -> TextAlign.Start
    }
    // Columns are as wide as their longest cell, so the table scrolls sideways when it must.
    Row(Modifier.horizontalScroll(rememberScrollState()).height(IntrinsicSize.Min)) {
        for ((column, header) in table.header.withIndex()) {
            Column(Modifier.width(IntrinsicSize.Max)) {
                Cell(header, align(column), header = true)
                for (row in table.rows) {
                    HorizontalDivider(color = T.Color.Line.separator())
                    Cell(row.getOrElse(column) { emptyList() }, align(column), header = false)
                }
            }
        }
    }
}

@Composable
private fun Cell(spans: List<MdSpan>, align: TextAlign, header: Boolean) = Text(
    styled(spans), Modifier.fillMaxWidth().padding(horizontal = T.Space.sm, vertical = T.Space.s), color = T.Color.Text.primary(), textAlign = align,
    style = chatText(T.TextTouch.footnote.value).copy(fontWeight = if (header) T.FontWeight.semibold else T.FontWeight.regular),
    // One line per cell keeps the rows of all columns the same height.
    maxLines = 1, softWrap = false,
)

/**
 * A picture isn't fetched: one on the web is a link, one in the chat's folder
 * is on the other device, so its name shows.
 */
@Composable
private fun ImageLine(image: MdBlockKind.Image) {
    val source = image.source
    val target = image.link ?: (source as? ImageSource.Remote)?.url
    val name = image.alt.ifEmpty { (source as? ImageSource.File)?.path?.substringAfterLast('/') ?: target ?: "Picture" }
    Text(
        buildAnnotatedString {
            if (target == null) append(name) else withLink(LinkAnnotation.Url(target, linkStyle(T.Color.Text.link()))) { append(name) }
        },
        color = T.Color.Text.secondary(), style = chatText(),
    )
}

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
