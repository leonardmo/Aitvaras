package app.aitvaras.android.ui.settings

import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import app.aitvaras.android.session.Dictation
import app.aitvaras.android.session.DictationWords
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.SHEET_TEXT
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.SpeechModel
import uniffi.aitvaras_viewmodels.SpeechModelState
import uniffi.aitvaras_viewmodels.dictationNotices

/** The speech model on this phone's page (settings-and-empty-states.md). */
@Composable
internal fun DictationGroup(dictation: Dictation, model: SpeechModel) {
    var licenses by remember { mutableStateOf(false) }
    SpeechModelRow(model, { licenses = true }, dictation::download, dictation::pauseDownload, dictation::removeModel)
    if (licenses) Sheet("Licenses of dictation", { licenses = false }) {
        Text(remember { dictationNotices() }, Modifier.padding(horizontal = SHEET_TEXT), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
    }
}

/** The buttons stand below the words: a phone has no room for both beside them. */
@Composable
internal fun SpeechModelRow(model: SpeechModel, licenses: () -> Unit, download: () -> Unit, pause: () -> Unit, remove: () -> Unit) = Group(title = "Dictation") {
    ListRow(model.name, DictationWords.hint(model), below = {
        FlowRow(Modifier.offset(x = -T.Space.sm)) {
            when (model.state) {
                SpeechModelState.Missing -> LineButton("Download", onClick = download)
                is SpeechModelState.Downloading -> LineButton("Pause", onClick = pause)
                is SpeechModelState.Paused -> LineButton("Resume", onClick = download)
                SpeechModelState.Ready -> LineButton("Remove", onClick = remove)
            }
            LineButton("Licenses…", onClick = licenses)
        }
    })
}
