package app.aitvaras.android.ui.chat

import androidx.compose.ui.geometry.Size
import android.content.Context
import android.text.format.Formatter
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.intl.Locale
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import app.aitvaras.android.session.Usage
import app.aitvaras.android.session.UsageReading
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.SHEET_TEXT
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.horizontal
import app.aitvaras.tokens.AitvarasTokens as T
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ContextGauge

/** 0 to 1; null while the agent hasn't reported it. */
val ContextGauge.share: Double?
    get() {
        val used = usedTokens?.toDouble() ?: return null
        val window = windowTokens?.toDouble() ?: return null
        return if (window > 0) used / window else null
    }

@Composable
private fun UsageReading.fill(): Brush = when (level) {
    UsageReading.Level.Low -> T.Gradient.gaugeLow().horizontal()
    UsageReading.Level.Elevated -> T.Gradient.gaugeElevated().horizontal()
    UsageReading.Level.High -> T.Gradient.gaugeHigh().horizontal()
    null -> SolidColor(T.Color.Fill.secondary())
}

/** The limits above, the context below, in one small capsule that opens the numbers. [local]: on a local model, whose speed counts instead of limits. */
@Composable
fun UsagePill(usage: Usage?, context: ContextGauge?, local: Boolean = false, compact: (() -> Unit)? = null) {
    var open by remember { mutableStateOf(false) }
    var now by remember { mutableStateOf(Instant.now()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(30_000)
            now = Instant.now()
        }
    }
    val readings = remember(usage, now) { UsageReading.of(usage?.capsule.orEmpty(), now) }
    if (readings.isEmpty() && context == null) return
    val spoken = readings.map { "${it.name}: ${it.percent?.let { used -> "$used% used" } ?: "not known"}" } +
        listOfNotNull(context?.let { "Context: ${it.share?.let(::percent)?.plus(" used") ?: "not reported"}" }, speed(context?.tokensPerSecond).takeIf { local && context != null })
    Box(
        // The capsule is small; the finger gets the full target.
        Modifier.height(T.Control.touch).clip(CircleShape).clickable(role = Role.Button) { open = true }
            .clearAndSetSemantics { contentDescription = "Usage. ${spoken.joinToString(", ")}" },
        contentAlignment = Alignment.Center,
    ) {
        Column(
            Modifier.size(46.dp, 26.dp).clip(CircleShape).background(T.Color.Fill.pressed()).border(0.5.dp, T.Color.Surface.glassShade(), CircleShape),
        ) {
            if (readings.isNotEmpty()) Limits(readings, Modifier.weight(1f))
            if (context != null) Box(Modifier.weight(1f).fillMaxWidth()) { Bar(context.share ?: 0.0, T.Gradient.dusk().horizontal(), Modifier.fillMaxHeight()) }
        }
    }
    if (open) Sheet("Usage", { open = false }, title = usage?.let { if (it.agent == ChatAgent.CODEX) "Codex usage" else "Claude usage" } ?: "Usage") { UsageBody(UsageReading.of(usage?.limits.orEmpty(), now), context, now, local, compact) }
}

@Composable
private fun Limits(readings: List<UsageReading>, modifier: Modifier) = Row(modifier) {
    for (reading in readings) Box(Modifier.weight(1f).fillMaxHeight().background(reading.fill()))
}

/** What an account has used of its limits, at the end of its row in the picker. [spoken]: for TalkBack, in numbers. */
@Composable
internal fun LimitsCapsule(readings: List<UsageReading>, spoken: Boolean = false) {
    val text = readings.joinToString(", ", "Used: ") { "${it.name} ${it.text}" }
    Limits(
        readings,
        Modifier.size(T.Space.s4xl, T.Space.md).clip(CircleShape).background(T.Color.Fill.pressed()).border(0.5.dp, T.Color.Surface.glassShade(), CircleShape)
            .then(if (spoken) Modifier.semantics { contentDescription = text } else Modifier),
    )
}

@Composable
internal fun UsageBody(readings: List<UsageReading>, context: ContextGauge?, now: Instant, local: Boolean = false, compact: (() -> Unit)? = null) {
    val zone = ZoneId.systemDefault()
    val locale = Locale.current.platformLocale
    for (reading in readings) Meter(
        reading.name, reading.text, (reading.percent ?: 0) / 100.0, reading.fill(), reading.resetText(now, zone, locale), reading.paceText(now, zone, locale),
        reading.elapsed(now)?.toFloat(),
    )
    if (context != null) {
        val used = context.usedTokens
        val window = context.windowTokens
        Meter(
            "Context", context.share?.let(::percent) ?: "–", context.share ?: 0.0, T.Gradient.dusk().horizontal(),
            "How full this chat is" + if (used != null && window != null) ", ${HandoverWords.tokens(used)} of ${HandoverWords.tokens(window)} tokens" else ". Not reported yet",
            "Aitvaras added ${Formatter.formatShortFileSize(LocalContext.current, context.addedBytes.toLong())} since the last reset",
        )
        // A local model has no limits; how fast it is stands in their place.
        if (local) {
            val speed = context.tokensPerSecond
            Text(if (speed == null) speed(null) else "Last answer: ${speed(speed)}", Modifier.padding(start = SHEET_TEXT, end = SHEET_TEXT, bottom = T.Space.xl), color = T.Color.Text.secondary(), style = TypeRole.Body.style())
        }
        if (compact != null && (context.canCompact || context.compactQueued)) AitvarasButton(
            if (context.compactQueued) "Compact Queued" else "Compact Now", Modifier.fillMaxWidth(), enabled = !context.compactQueued, onClick = compact,
        )
    }
}

private fun speed(tokens: UInt?) = when (tokens) {
    null -> "Speed: not measured yet"
    1u -> "1 token per second"
    else -> "$tokens tokens per second"
}

private fun percent(share: Double) = "%.0f%%".format(share * 100)

@Composable
private fun Bar(share: Double, fill: Brush, modifier: Modifier) = Box(modifier.fillMaxWidth(share.coerceIn(0.0, 1.0).toFloat()).background(fill))

/** One limit: how much is used, and a tick for how much of its time has passed. */
@Composable
private fun Meter(name: String, value: String, share: Double, fill: Brush, note: String, pace: String? = null, passed: Float? = null) = Column(
    Modifier.padding(start = SHEET_TEXT, end = SHEET_TEXT, bottom = T.Space.xl).semantics(mergeDescendants = true) {}, verticalArrangement = Arrangement.spacedBy(T.Space.sm),
) {
    Row {
        Text(name, Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold))
        Text(value, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold).copy(fontFeatureSettings = "tnum"))
    }
    val tick = T.Color.Text.primary()
    Box(
        Modifier.fillMaxWidth().height(14.dp).drawWithContent {
            drawContent()
            if (passed != null) drawRect(tick, Offset(size.width * passed, -3.dp.toPx()), Size(2.dp.toPx(), size.height + 6.dp.toPx()))
        }.clip(CircleShape).background(T.Color.Fill.secondary()),
    ) { Bar(share, fill, Modifier.fillMaxHeight().clip(CircleShape)) }
    Text(
        buildAnnotatedString {
            if (pace != null) withStyle(SpanStyle(color = T.Color.Text.primary())) { append(pace.trimEnd('.') + ". ") }
            append(note)
        },
        color = T.Color.Text.secondary(), style = TypeRole.Footnote.style(),
    )
}
