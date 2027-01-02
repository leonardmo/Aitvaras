package app.aitvaras.android.ui.chat

import android.Manifest
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.device.askWhileShown
import app.aitvaras.android.session.CorrectedTerm
import app.aitvaras.android.session.Dictation
import app.aitvaras.android.session.DictationWords
import app.aitvaras.android.session.Draft
import app.aitvaras.android.session.clock
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.delay
import uniffi.aitvaras_viewmodels.DictationProblem
import uniffi.aitvaras_viewmodels.DraftPlace
import uniffi.aitvaras_viewmodels.SpeechModelState

/** Dictation in one composer (composer.md, "Dictation"). */
internal class Voice(
    val field: Dictation.Field, val levels: () -> List<Float>, val enabled: Boolean, val draft: Draft?, val press: () -> Unit, val discard: () -> Unit,
) {
    val records get() = field is Dictation.Field.Recording
    val takesField get() = field != Dictation.Field.Text
}

/** Null in a copy of the app without the speech engine. */
@Composable
internal fun rememberVoice(dictation: Dictation, draft: Draft, enabled: Boolean): Voice? {
    if (!dictation.isThere) return null
    val activity = LocalActivity.current as? ComponentActivity
    val field = dictation.field(draft.place)
    if (dictation.asksToDownload == draft.place) DownloadQuestion(dictation)
    return Voice(
        field, dictation::levels, enabled, draft, { dictation.press(draft) { activity?.askWhileShown(Manifest.permission.RECORD_AUDIO) == true } },
    ) { dictation.discard(draft.place) }
}

@Composable
private fun DownloadQuestion(dictation: Dictation) {
    val model = dictation.view?.model ?: return
    val close = { dictation.asksToDownload = null }
    Ask(DictationWords.QUESTION, close, confirm = {
        AitvarasButton("Download", kind = ButtonKind.Primary) {
            close()
            dictation.download()
        }
    }) { AskText(DictationWords.explanation(model)) }
}

/** The mic before Send. */
@Composable
internal fun MicButton(voice: Voice) = IconAction(
    R.drawable.sym_mic, if (voice.records) "Stop and insert text" else "Dictate",
    if (voice.records) Modifier.background(T.Color.Fill.secondary(), CircleShape) else Modifier,
    enabled = voice.records || (voice.enabled && !voice.takesField), onClick = voice.press,
)

/** In the field's place while the user speaks or it becomes text. */
@Composable
internal fun DictationStrip(voice: Voice, modifier: Modifier = Modifier) = Row(
    // Nothing reaches the hidden field.
    modifier.pointerInput(Unit) {}, horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically,
) {
    IconAction(R.drawable.sym_close, "Discard recording", tint = T.Color.Text.secondary(), onClick = voice.discard)
    val field = voice.field
    if (field is Dictation.Field.Recording) {
        StaysOn()
        SoundWave(voice.levels, Modifier.weight(1f))
        Text(
            clock(field.since?.let { sinceStart(it) } ?: 0), Modifier.semantics { contentDescription = "Recording" }, color = T.Color.Text.secondary(), maxLines = 1,
            style = TypeRole.Footnote.style().steady(),
        )
    } else Text(
        "Transcribing…", Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite }, color = T.Color.Text.secondary(), maxLines = 1, overflow = TextOverflow.Ellipsis,
        style = TypeRole.Row.style(),
    )
}

/** The time since [since], renewed as each second of it is full. */
@Composable
private fun sinceStart(since: Long): Long {
    var now by remember(since) { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    LaunchedEffect(since) {
        while (true) {
            now = SystemClock.elapsedRealtime()
            delay(1_000 - (now - since).mod(1_000L))
        }
    }
    return now - since
}

/** The screen doesn't go dark while the user speaks: that would end the recording. */
@Composable
private fun StaysOn() {
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
}

/** With Reduce Motion the row stands, and one bar in so many changes. */
private const val CALM = 5

/** How loud it was, the latest at the right. */
@Composable
private fun SoundWave(levels: () -> List<Float>, modifier: Modifier) {
    val color = T.Color.Text.secondary()
    val still = rememberCoroutineScope().coroutineContext[MotionDurationScale]?.scaleFactor == 0f
    Canvas(modifier.fillMaxWidth().height(T.Control.heightSm).clearAndSetSemantics {}) {
        val bar = T.Space.xxs.toPx()
        val step = 2 * bar
        shownLevels(levels(), (size.width / step).toInt(), still).forEachIndexed { at, level ->
            val high = maxOf(bar, level * size.height)
            drawRoundRect(color, Offset(at * step, (size.height - high) / 2), Size(bar, high), CornerRadius(bar / 2))
        }
    }
}

/** One level per bar, left to right. */
internal fun shownLevels(levels: List<Float>, bars: Int, still: Boolean): List<Float> {
    if (bars <= 0) return emptyList()
    if (still) return List(bars) { if (it % CALM == 0) levels.lastOrNull() ?: 0f else 0f }
    val last = levels.takeLast(bars)
    return List(bars - last.size) { 0f } + last
}

/** The quiet lines above the field. */
@Composable
internal fun DictationLines(dictation: Dictation, place: DraftPlace) {
    val model = dictation.view?.model ?: return
    val message = dictation.message(place)
    val pointed = message.pointed
    val download = DictationWords.download(model)
    val note = dictation.note?.takeIf { it.place == place }
    val failed = dictation.failed(place)
    if (download == null && note == null && failed == null && pointed == null) return
    val context = LocalContext.current
    Column(Modifier.fillMaxWidth().padding(start = T.Space.lg, end = T.Space.sm, top = T.Space.s)) {
        if (download != null) DictationLine(download) {
            if (model.state is SpeechModelState.Downloading) LineButton("Pause", onClick = dictation::pauseDownload) else LineButton("Resume", onClick = dictation::download)
        }
        if (note != null) DictationLine(note.text) { if (note.opensSettings) LineButton("Open Settings") { openAppSettings(context) } }
        if (pointed != null) DictationLine("Heard: ${pointed.heard}") { LineButton("Undo") { message.undo(pointed) } }
        if (failed != null) DictationLine(DictationWords.failure(failed.problem, failed.seconds)) {
            if (failed.problem != DictationProblem.NO_MODEL || model.state == SpeechModelState.Ready) LineButton("Try Again") { dictation.retry(failed.id) }
            else if (model.state == SpeechModelState.Missing) LineButton("Download", onClick = dictation::download)
            LineButton("Delete") { dictation.discard(failed.id) }
        }
    }
}

@Composable
internal fun DictationLine(text: String, buttons: @Composable () -> Unit) = FlowRow(itemVerticalAlignment = Alignment.CenterVertically) {
    Text(
        text, Modifier.padding(end = T.Space.xs, top = T.Space.xs, bottom = T.Space.xs).semantics { liveRegion = LiveRegionMode.Polite }, color = T.Color.Text.secondary(),
        style = TypeRole.Footnote.style().steady(),
    )
    buttons()
}

/** Underlines the words that were written as terms of the chat. Only the look changes, so every place in the text stays. */
internal class CorrectedLook(private val terms: List<CorrectedTerm>) : VisualTransformation {
    override fun filter(text: AnnotatedString) = TransformedText(
        AnnotatedString.Builder(text).apply {
            // The field shows the text a moment before or after the message has it.
            for (term in terms) if (term.end <= text.length) addStyle(SpanStyle(textDecoration = TextDecoration.Underline), term.start, term.end)
        }.toAnnotatedString(),
        OffsetMapping.Identity,
    )

    override fun equals(other: Any?) = other is CorrectedLook && other.terms == terms
    override fun hashCode() = terms.hashCode()
}

/** A screen reader undoes them without the cursor. */
internal fun Modifier.undoesCorrected(draft: Draft?) = if (draft == null || draft.corrected.isEmpty()) this else semantics {
    customActions = draft.corrected.map { term ->
        CustomAccessibilityAction("Undo ${draft.text.substring(term.start, term.end)}, heard ${term.heard}") {
            draft.undo(term)
            true
        }
    }
}

/** Aitvaras in Android's settings, where the microphone can be allowed. */
private fun openAppSettings(context: Context) =
    context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
