package app.aitvaras.android.ui.chat

import androidx.compose.runtime.Composable
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.em
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.MdBlock
import uniffi.aitvaras_viewmodels.MdBlockKind
import uniffi.aitvaras_viewmodels.SpanKind

/**
 * The agent's own words in the panel and the box, with the formatting the
 * core kept (activity-panel.md, "Formatting"). [plain] is what a device from
 * before the formatting sends.
 */
@Composable
internal fun saidText(blocks: List<MdBlock>, plain: String): AnnotatedString {
    if (blocks.isEmpty()) return AnnotatedString(plain)
    val links = TextLinkStyles(SpanStyle(color = T.Color.Text.link(), textDecoration = TextDecoration.Underline))
    return buildAnnotatedString {
        for ((index, block) in blocks.withIndex()) {
            val spans = (block.kind as? MdBlockKind.Paragraph)?.spans ?: continue
            if (index > 0) append('\n')
            if (block.depth > 0u) {
                append("   ".repeat(block.depth.toInt() - 1))
                append(block.marker?.let { marker -> (marker.checked?.let { if (it) "☑" else "☐" } ?: marker.label) + " " } ?: "   ")
            }
            for (span in spans) {
                // A formula shows its source: these lines have no room to draw one.
                val mono = span.kind != SpanKind.TEXT
                val style = SpanStyle(
                    fontWeight = if (span.bold) T.FontWeight.semibold else null,
                    fontStyle = if (span.italic) FontStyle.Italic else null,
                    textDecoration = if (span.strike) TextDecoration.LineThrough else null,
                    fontFamily = if (mono) FontFamily.Monospace else null,
                    fontSize = if (mono) T.ChatRatio.codeSize.em else TextUnit.Unspecified,
                )
                // The core only passes http, https and mailto targets on.
                val target = span.link
                if (target == null) withStyle(style) { append(span.text) }
                else withLink(LinkAnnotation.Url(target, links)) { withStyle(style) { append(span.text) } }
            }
        }
    }
}
