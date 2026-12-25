package app.aitvaras.android.ui.chats

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.MoveRequest
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.chat.RiskLine
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.projects.FolderBrowser
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.FolderDifferences
import uniffi.aitvaras_viewmodels.MoveOptions
import uniffi.aitvaras_viewmodels.MovePreview
import uniffi.aitvaras_viewmodels.MoveStarted
import uniffi.aitvaras_viewmodels.ProjectStorage

/** Moving a chat to another device (devices-and-sync.md, "Moving a chat"): what it will do, then Move. */
@Composable
fun MoveSheet(session: Session, move: MoveRequest) {
    val target = move.to.row.name
    var preview by remember(move) { mutableStateOf<MovePreview?>(null) }
    var problem by remember(move) { mutableStateOf<String?>(null) }
    var round by remember(move) { mutableIntStateOf(0) }
    var prepare by remember(move) { mutableStateOf(true) }
    var moving by remember(move) { mutableStateOf(false) }
    var picking by remember(move) { mutableStateOf(false) }
    val close = { session.moving = null }
    LaunchedEffect(move, round) {
        try {
            preview = move.from.core.previewMove(move.chat.id, move.to.id, null)
            problem = null
        } catch (error: kotlinx.coroutines.CancellationException) {
            throw error
        } catch (error: Exception) {
            problem = error.words()
        }
    }
    val shown = preview
    val differences = shown?.differences?.takeUnless { MoveWords.same(it) }
    Sheet(if (picking) "Folder on $target" else if (shown?.refused == null) "Move to $target" else "Can't move to $target", close) {
        if (picking) {
            FolderBrowser(move.to, null) { path ->
                picking = false
                session.act {
                    if (path == null) move.to.core.createProjectFolder(move.chat.projectId) else move.to.core.setProjectFolder(move.chat.projectId, path)
                    round++
                }
            }
            return@Sheet
        }
        Column(Modifier.padding(horizontal = 10.dp).padding(bottom = T.Space.md), verticalArrangement = Arrangement.spacedBy(T.Space.md)) {
            Text(
                problem ?: when {
                    shown == null -> "Checking…"
                    shown.refused != null -> shown.refused!!
                    shown.needsFolder != null -> "$target has no folder for this project yet."
                    else -> MoveWords.summary(shown, target)
                },
                color = T.Color.Text.secondary(), style = TypeRole.Body.style(),
            )
            if (differences != null) {
                val text = MoveWords.differences(differences, target)
                Box(Modifier.clip(RoundedCornerShape(T.Radius.smTouch))) { RiskLine(R.drawable.sym_gpp_maybe, text, "Careful: $text") }
                for (path in differences.paths.take(8)) Text(
                    path, color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.MiddleEllipsis,
                    style = TypeRole.Footnote.style().copy(fontFamily = FontFamily.Monospace),
                )
            }
            if (shown?.needsFolder != null && shown.refused == null) AitvarasButton("Choose Folder…", Modifier.fillMaxWidth(), ButtonKind.Primary) { picking = true }
        }
        if (shown != null && shown.refused == null && shown.needsFolder == null) {
            Group { SwitchRow("Let the agent prepare", "One more turn here, then it moves.", prepare) { prepare = it } }
            AitvarasButton(
                when {
                    differences != null -> "Move Anyway"
                    shown.afterTurn -> "Move When This Turn Ends"
                    prepare -> "Prepare and Move"
                    else -> "Move"
                },
                Modifier.fillMaxWidth(), ButtonKind.Primary, enabled = !moving,
            ) {
                moving = true
                session.act {
                    try {
                        val started = move.from.core.moveChat(move.chat.id, move.to.id, MoveOptions(null, differences != null, prepare))
                        if (started == MoveStarted.MOVED) session.follow(move)
                        close()
                    } finally {
                        moving = false
                    }
                }
            }
        }
    }
}

object MoveWords {
    fun summary(preview: MovePreview, target: String): String {
        val folder = preview.folder?.let { " It works in $it there." }.orEmpty()
        val turn = if (preview.afterTurn) " It moves when the running turn ends." else ""
        return when (preview.storage) {
            is ProjectStorage.Git -> "The branch and uncommitted changes move along; ignored files stay."
            is ProjectStorage.OneDevice -> "The chat continues on $target."
            is ProjectStorage.LinkedFolder, null -> "The files are on both devices; only the chat moves."
        } + folder + turn
    }

    fun same(differences: FolderDifferences) = differences.differ == 0u && differences.missingOnTarget == 0u && differences.onlyOnTarget == 0u

    /** "14 files differ, 3 are missing on Server". */
    fun differences(differences: FolderDifferences, target: String): String = listOfNotNull(
        differences.differ.takeIf { it > 0u }?.let { if (it == 1u) "1 file differs" else "$it files differ" },
        differences.missingOnTarget.takeIf { it > 0u }?.let { "$it ${if (it == 1u) "is" else "are"} missing on $target" },
        differences.onlyOnTarget.takeIf { it > 0u }?.let { "$it only there" },
    ).joinToString(", ")
}
