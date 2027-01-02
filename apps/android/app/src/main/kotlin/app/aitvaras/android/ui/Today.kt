package app.aitvaras.android.ui

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/** Which day it is, and where: a day begins at another moment in another time zone. */
data class Today(val day: LocalDate, val zone: ZoneId) {
    companion object {
        fun at(ms: Long): Today = ZoneId.systemDefault().let { Today(Instant.ofEpochMilli(ms).atZone(it).toLocalDate(), it) }
    }
}

/**
 * The current day, for titles such as "Today" that stay on screen over midnight. Android tells the time every minute
 * while the phone is awake, and at once when it wakes up or the clock or the time zone is changed.
 */
@Composable
fun rememberToday(clock: () -> Long = System::currentTimeMillis): Today {
    val context = LocalContext.current
    var today by remember { mutableStateOf(Today.at(clock())) }
    DisposableEffect(context) {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                today = Today.at(clock())
            }
        }
        val ticks = IntentFilter(Intent.ACTION_TIME_TICK).apply {
            addAction(Intent.ACTION_TIME_CHANGED)
            addAction(Intent.ACTION_TIMEZONE_CHANGED)
        }
        // The system's own broadcasts; no other app can send them.
        context.registerReceiver(receiver, ticks, notExported)
        today = Today.at(clock())
        onDispose { context.unregisterReceiver(receiver) }
    }
    return today
}
