package app.aitvaras.android.ui.settings

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import app.aitvaras.android.session.SettingValues
import app.aitvaras.android.session.WordList
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.WellField
import app.aitvaras.android.ui.rememberField
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow

/** The words dictation writes the user's way, for every project or one (settings-and-empty-states.md, "Pages"). */
@Composable
internal fun WordsGroup(row: SettingRow, marked: Boolean = false, change: (String) -> Unit) {
    val limits = row.control as? SettingControl.Words ?: return
    val words = SettingValues.strings(row.valueJson)
    var typed by rememberSaveable { mutableStateOf("") }
    var problem by rememberSaveable { mutableStateOf<String?>(null) }
    var field by rememberField(typed)
    fun add() {
        if (WordList.trimmed(typed).isEmpty()) return
        problem = WordList.problem(typed, words, limits.most.toInt(), limits.maxLength.toInt())
        if (problem != null) return
        change(SettingValues.array(words + WordList.trimmed(typed)))
        typed = ""
    }
    Group(title = row.group) {
        Marked(marked) { ListRow(row.name, row.hint) }
        for (word in words) key(word) {
            ListRow(word) { LineButton("Remove", Modifier.semantics { contentDescription = "Remove $word" }) { change(SettingValues.array(words - word)) } }
        }
        Column(Modifier.padding(T.Space.sm)) {
            WellField(
                field, "Add a word", maxLines = 1, keyboard = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Done),
                actions = KeyboardActions { add() },
            ) {
                field = it
                if (it.text != typed) problem = null
                typed = it.text
            }
            problem?.let {
                Text(
                    it, Modifier.padding(start = T.Space.sm, top = T.Space.sm).semantics { liveRegion = LiveRegionMode.Polite }, color = T.Color.Text.secondary(),
                    style = TypeRole.Footnote.style(),
                )
            }
        }
    }
}
