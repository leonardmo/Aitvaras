package app.aitvaras.android.ui.chat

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
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.intl.Locale
import androidx.compose.ui.unit.dp
import app.aitvaras.android.session.UsageReading
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.horizontal
import app.aitvaras.tokens.AitvarasTokens as T
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.AgentUsage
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

/** The limits above, the context below, in one small capsule that opens the numbers. */
@Composable
fun UsagePill(usage: AgentUsage?, context: ContextGauge?) {
    var open by remember { mutableStateOf(false) }
    var now by remember { mutableStateOf(Instant.now()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(30_000)
            now = Instant.now()
        }
    }
    val readings = remember(usage, now) { usage?.let { UsageReading.of(it, now) }.orEmpty() }
    if (readings.isEmpty() && context == null) return
    val spoken = readings.map { "${it.name}: ${it.percent?.let { used -> "$used% used" } ?: "not known"}" } +
        listOfNotNull(context?.let { "Context: ${it.share?.let(::percent)?.plus(" used") ?: "not reported"}" })
    Box(
        // The capsule is small; the finger gets the full target.
        Modifier.height(T.Control.touch).clip(CircleShape).clickable(role = Role.Button) { open = true }
            .clearAndSetSemantics { contentDescription = "Usage. ${spoken.joinToString(", ")}" },
        contentAlignment = Alignment.Center,
    ) {
        Column(
            Modifier.size(T.Composer.usageMiniWidth, T.Space.xl).clip(CircleShape).background(T.Color.Fill.pressed()).border(0.5.dp, T.Color.Surface.glassShade(), CircleShape),
        ) {
            if (readings.isNotEmpty()) Row(Modifier.weight(1f)) {
                for (reading in readings) Box(Modifier.weight(1f).fillMaxHeight().background(reading.fill()))
            }
            if (context != null) Box(Modifier.weight(1f).fillMaxWidth()) { Bar(context.share ?: 0.0, T.Gradient.dusk().horizontal(), Modifier.fillMaxHeight()) }
        }
    }
    if (open) Sheet(if (usage?.agent == ChatAgent.CODEX) "Codex usage" else "Claude usage", { open = false }) {
        Column(Modifier.padding(horizontal = T.Space.lg), verticalArrangement = Arrangement.spacedBy(T.Space.lg)) {
            val zone = ZoneId.systemDefault()
            val locale = Locale.current.platformLocale
            for (reading in readings) Meter(
                reading.name, reading.text, (reading.percent ?: 0) / 100.0, reading.fill(), reading.resetText(now, zone, locale),
                reading.paceText(now, zone, locale),
            )
            if (context != null) {
                val used = context.usedTokens
                val window = context.windowTokens
                Meter(
                    "Context", context.share?.let(::percent) ?: "–", context.share ?: 0.0, T.Gradient.dusk().horizontal(),
                    if (used != null && window != null) "${HandoverWords.tokens(used)} of ${HandoverWords.tokens(window)} tokens" else "Not reported yet",
                )
            }
        }
    }
}

private fun percent(share: Double) = "%.0f%%".format(share * 100)

@Composable
private fun Bar(share: Double, fill: Brush, modifier: Modifier) = Box(modifier.fillMaxWidth(share.coerceIn(0.0, 1.0).toFloat()).background(fill))

@Composable
private fun Meter(name: String, value: String, share: Double, fill: Brush, note: String, warning: String? = null) = Column(
    Modifier.semantics(mergeDescendants = true) {}, verticalArrangement = Arrangement.spacedBy(T.Space.xs),
) {
    Row {
        Text(name, Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Body.style())
        Text(value, color = T.Color.Text.primary(), style = TypeRole.Body.style(T.FontWeight.semibold))
    }
    Box(Modifier.fillMaxWidth().height(T.Space.s).clip(CircleShape).background(T.Color.Fill.pressed())) { Bar(share, fill, Modifier.fillMaxHeight()) }
    if (warning != null) Text(warning, color = T.Color.Text.primary(), style = TypeRole.Footnote.style(T.FontWeight.medium))
    Text(note, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
}
