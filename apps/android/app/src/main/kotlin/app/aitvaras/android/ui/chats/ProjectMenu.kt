package app.aitvaras.android.ui.chats

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import app.aitvaras.android.R
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.drawable
import app.aitvaras.tokens.AitvarasGlyph
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ProjectRow

private enum class ProjectAsking { Menu, Name, Icon }

/** A project's menu as a sheet, from its heading, with the Mac's entries. */
@Composable
fun ProjectMenu(session: Session, project: ProjectRow, close: () -> Unit) {
    var asking by remember { mutableStateOf(ProjectAsking.Menu) }
    if (asking == ProjectAsking.Name) return TextDialog("Rename project", project.name, 200, "Name", action = "Rename", needsText = true, close = close) {
        session.act { session.core.renameProject(project.id, it) }
    }

    fun go(work: () -> Unit) = {
        close()
        work()
    }
    Sheet(project.name, close) {
        if (asking == ProjectAsking.Icon) {
            GlyphGrid(project.icon, AitvarasGlyph.entries.filter { it != AitvarasGlyph.Chat }) { go { session.act { session.core.setProjectGlyph(project.id, it.id) } }() }
            if (project.glyphChosen) MenuRow("Automatic", R.drawable.sym_auto_awesome, onClick = go { session.act { session.core.setProjectGlyph(project.id, null) } })
        } else {
            MenuRow("New chat", R.drawable.sym_edit_square, onClick = go { session.startNewChat(project.id) })
            if (!project.isGeneral) MenuRow("Rename", R.drawable.sym_edit) { asking = ProjectAsking.Name }
            MenuRow("Choose icon", project.icon.drawable) { asking = ProjectAsking.Icon }
            val (up, down) = ProjectOrder.neighbors(project.id, session.projects.rows)
            if (up != null) MenuRow("Move up", R.drawable.sym_arrow_upward, onClick = go { session.act { session.core.moveProject(project.id, up) } })
            if (down != null) MenuRow("Move down", R.drawable.sym_arrow_downward, onClick = go { session.act { session.core.moveProject(project.id, down) } })
            MenuRow("Project settings", R.drawable.sym_settings, onClick = go { session.projectActions.open(project.id) })
        }
    }
}

/** The set to choose from, for a chat or a project. */
@Composable
fun GlyphGrid(chosen: AitvarasGlyph?, glyphs: List<AitvarasGlyph>, pick: (AitvarasGlyph) -> Unit) = FlowRow(Modifier.fillMaxWidth()) {
    for (glyph in glyphs) Box(if (glyph == chosen) Modifier.background(T.Color.Surface.selection(), CircleShape) else Modifier) {
        IconAction(glyph.drawable, glyph.use, Modifier.semantics { selected = glyph == chosen }) { pick(glyph) }
    }
}
