package app.aitvaras.android.ui.activity

import android.content.ClipData
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.text.style.TextOverflow
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.launch
import uniffi.aitvaras_viewmodels.UndeliveredRow

/** Messages that can't reach their chat any more (pages.md, "Activity"). They stay until the user deletes them. */
@Composable
fun UndeliveredGroup(rows: List<UndeliveredRow>, delete: (String) -> Unit) = Group(title = "Not delivered") {
    for (row in rows) Undelivered(row) { delete(row.id) }
}

@Composable
private fun Undelivered(row: UndeliveredRow, delete: () -> Unit) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Column(Modifier.fillMaxWidth().padding(horizontal = T.Space.lg, vertical = T.Space.sm)) {
        Text(row.title, color = T.Color.Text.primary(), style = TypeRole.Body.style(), maxLines = 3, overflow = TextOverflow.Ellipsis)
        Text(row.line, color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
            if (row.text.isNotEmpty()) LineButton("Copy") { scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("Message", row.text))) } }
            LineButton("Delete", onClick = delete)
        }
    }
}

/** What the user wrote, and how many files go with it. */
internal val UndeliveredRow.title: String
    get() = listOfNotNull(
        text.ifEmpty { null },
        when (files) {
            0u -> null
            1u -> "1 file"
            else -> "$files files"
        },
    ).joinToString("\n")
