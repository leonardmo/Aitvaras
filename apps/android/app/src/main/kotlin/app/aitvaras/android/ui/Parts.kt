package app.aitvaras.android.ui

import android.text.format.DateUtils
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.aitvaras.android.ui.chat.title
import app.aitvaras.tokens.AitvarasTokens as T
import java.util.Date

/** A quiet action in words, on a card or a sheet; link text is too weak for the bare backdrop. */
@Composable
fun LineButton(title: String, modifier: Modifier = Modifier, onClick: () -> Unit) = Box(
    modifier.clip(RoundedCornerShape(T.Radius.smTouch)).clickable(role = Role.Button, onClick = onClick).heightIn(min = T.Control.touch).padding(horizontal = T.Space.sm),
    contentAlignment = Alignment.CenterStart,
) { Text(title, color = T.Color.Text.link(), style = TypeRole.Footnote.style(T.FontWeight.semibold)) }

/** "just now", "5 min. ago", "Yesterday", "Dec 3". */
fun age(ms: ULong, now: Long = System.currentTimeMillis()): String =
    if (now - ms.toLong() < DateUtils.MINUTE_IN_MILLIS) "just now"
    else DateUtils.getRelativeTimeSpanString(ms.toLong(), now, DateUtils.MINUTE_IN_MILLIS, DateUtils.FORMAT_ABBREV_RELATIVE).toString()

/** How long ago, as short as a row's end has room for: "now", "5 min", "3 h", "2 d", "Dec 3". */
fun shortAge(ms: ULong, now: Long = System.currentTimeMillis()): String {
    val passed = now - ms.toLong()
    return when {
        passed < DateUtils.MINUTE_IN_MILLIS -> "now"
        passed < DateUtils.HOUR_IN_MILLIS -> "${passed / DateUtils.MINUTE_IN_MILLIS} min"
        passed < DateUtils.DAY_IN_MILLIS -> "${passed / DateUtils.HOUR_IN_MILLIS} h"
        passed < DateUtils.WEEK_IN_MILLIS -> "${passed / DateUtils.DAY_IN_MILLIS} d"
        else -> java.text.SimpleDateFormat(android.text.format.DateFormat.getBestDateTimePattern(java.util.Locale.getDefault(), "MMMd"), java.util.Locale.getDefault())
            .format(java.util.Date(ms.toLong()))
    }
}
