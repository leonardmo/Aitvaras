package app.aitvaras.android.session

import java.time.Instant
import java.time.ZoneId
import java.util.Locale
import uniffi.aitvaras_viewmodels.NextStart

/** What starts a chat by itself next, or that nothing does (composer.md, "Starts by itself"). The core decides which. */
fun NextStart.text(now: Instant, zone: ZoneId, locale: Locale): String = when (this) {
    is NextStart.WakeUp -> {
        val due = Instant.ofEpochMilli(dueMs.toLong())
        // Due, and it waits for the chat.
        if (due.isAfter(now)) "Continues by itself ${UsageReading.moment(due, "at", now, zone, locale)}" else "Continues by itself soon"
    }
    is NextStart.Subchats -> if (count == 1u) "Waiting for a subchat" else "Waiting for $count subchats"
    NextStart.Never -> "This chat doesn't start by itself."
}
