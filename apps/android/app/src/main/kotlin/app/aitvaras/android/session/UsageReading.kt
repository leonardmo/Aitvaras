package app.aitvaras.android.session

import java.time.Duration
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.time.format.TextStyle
import java.time.temporal.ChronoUnit
import java.util.Locale
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.UsageLimitView
import uniffi.aitvaras_viewmodels.capsuleLimits

/** One usage limit (composer.md, "Usage capsule"), read at a moment. */
data class UsageReading(
    val name: String,
    /** 0 to 100; null once the limit's reset has passed, until the agent reports again. */
    val percent: Int?,
    val resets: Instant?,
    /** How long the limit's window is, when reported. */
    val length: Duration?,
) {
    enum class Level { Low, Elevated, High }

    val level: Level? get() = percent?.let { if (it >= 85) Level.High else if (it >= 50) Level.Elevated else Level.Low }

    val text get() = percent?.let { "$it%" } ?: "–"

    fun resetText(now: Instant, zone: ZoneId, locale: Locale): String = when {
        percent == null -> "No new numbers since the reset"
        resets == null -> "Reset time not reported"
        else -> "Resets ${moment(resets, "at", now, zone, locale)}"
    }

    /** The share of the window's time that has passed, 0 to 1. */
    fun elapsed(now: Instant): Double? {
        if (percent == null || resets == null || !resets.isAfter(now) || length == null || length <= Duration.ZERO) return null
        return (1 - Duration.between(now, resets).toMillis().toDouble() / length.toMillis()).coerceIn(0.0, 1.0)
    }

    /**
     * When the limit is reached if its use goes on as it did; null unless
     * that is before the reset. Before a tenth of the window has passed, a
     * few messages would decide it.
     */
    fun runsOut(now: Instant): Instant? {
        val elapsed = elapsed(now) ?: return null
        if (percent == null || length == null || percent >= 100 || elapsed < 0.1 || percent <= elapsed * 100) return null
        return now.plusMillis((elapsed * length.toMillis() * (100 - percent) / percent).toLong())
    }

    /** An estimate, so rounded down: to 5 minutes today, else to the hour. */
    fun paceText(now: Instant, zone: ZoneId, locale: Locale): String? {
        val out = runsOut(now) ?: return null
        val local = out.atZone(zone)
        val today = local.toLocalDate() == now.atZone(zone).toLocalDate()
        val rounded = local.truncatedTo(ChronoUnit.MINUTES).minusMinutes((if (today) local.minute % 5 else local.minute).toLong()).toInstant()
        return "Ahead of pace: at this rate the limit is reached ${moment(if (rounded.isAfter(now)) rounded else out, "at about", now, zone, locale)}"
    }

    companion object {
        fun of(limits: List<UsageLimitView>, now: Instant): List<UsageReading> = limits.map { it.reading(now) }

        private fun UsageLimitView.reading(now: Instant): UsageReading {
            val resets = resetsMs?.let { Instant.ofEpochMilli(it.toLong()) }
            val outdated = resets != null && !resets.isAfter(now)
            return UsageReading(title, if (outdated) null else usedPercent.toInt(), resets.takeUnless { outdated }, lengthMs?.let { Duration.ofMillis(it.toLong()) })
        }

        /** "at 16:00", or "on Friday at 16:00" when that isn't today. */
        private fun moment(at: Instant, word: String, now: Instant, zone: ZoneId, locale: Locale): String {
            val local = at.atZone(zone)
            val time = "$word ${local.format(DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale))}"
            if (local.toLocalDate() == now.atZone(zone).toLocalDate()) return time
            return "on ${local.dayOfWeek.getDisplayName(TextStyle.FULL, locale)} $time"
        }
    }
}

/** The limits of the account a chat runs on, and the ones its small capsule has room for. */
class Usage(val agent: ChatAgent, val limits: List<UsageLimitView>, val capsule: List<UsageLimitView>) {
    companion object {
        /** [model]: the chosen one, for a limit of its own. */
        fun of(device: PairedDevice?, agent: ChatAgent?, account: String?, model: String): Usage? {
            val usage = device?.details?.usage?.firstOrNull { it.agent == agent && it.account == account } ?: return null
            if (usage.limits.isEmpty()) return null
            // A limit names its model in words, so the name helps as well as the id.
            val name = if (model.isEmpty()) null else runCatching { device.core.agentModels(usage.agent) }.getOrNull()?.firstOrNull { it.id == model }?.name
            return Usage(usage.agent, usage.limits, capsuleLimits(usage.limits, listOfNotNull(model.ifEmpty { null }, name)))
        }
    }
}
