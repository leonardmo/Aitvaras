package app.aitvaras.android.ui.chat

import android.Manifest
import android.net.Uri
import android.text.format.Formatter
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.device.ask
import app.aitvaras.android.session.Attachments
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.AttachmentKind
import uniffi.aitvaras_viewmodels.AttachmentView

/** Files of the message being written, above its text. */
@Composable
fun StagedFiles(attachments: Attachments) {
    if (attachments.items.isEmpty()) return
    FlowRow(horizontalArrangement = Arrangement.spacedBy(T.Space.s), verticalArrangement = Arrangement.spacedBy(T.Space.s)) {
        for (item in attachments.items) {
            val view = item.ready
            FileChip(
                item.name, item.refused ?: view?.let { fileDetail(it) } ?: "Adding…",
                if (item.refused != null) R.drawable.sym_error else fileSymbol(view?.kind), item.refused != null, remove = { attachments.remove(item) },
            )
        }
    }
}

/** A file: its name, and its kind and size, where it is, or why it can't go. */
@Composable
fun FileChip(name: String, detail: String, symbol: Int, refused: Boolean = false, remove: (() -> Unit)? = null, open: (() -> Unit)? = null) = Row(
    Modifier.widthIn(max = 260.dp).clip(RoundedCornerShape(T.Radius.sm)).background(if (refused) T.Color.Surface.cardWell() else T.Color.Fill.secondary())
        .then(if (open == null) Modifier else Modifier.clickable(onClickLabel = "Open", role = Role.Button, onClick = open))
        .heightIn(min = T.Control.touch).padding(start = T.Space.md, end = if (remove == null) T.Space.md else T.Space.xxs),
    horizontalArrangement = Arrangement.spacedBy(T.Space.s), verticalAlignment = Alignment.CenterVertically,
) {
    Symbol(symbol, tint = if (refused) T.Color.Accent.destructive() else T.Color.Text.secondary())
    Column(Modifier.weight(1f, fill = false).padding(vertical = T.Space.xs)) {
        Text(name, color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.MiddleEllipsis, style = TypeRole.Footnote.style())
        Text(
            detail, color = if (refused) T.Color.Accent.destructive() else T.Color.Text.secondary(), maxLines = 2, overflow = TextOverflow.Ellipsis,
            style = TypeRole.Caption.style(),
        )
    }
    if (remove != null) IconAction(R.drawable.sym_close, "Remove $name", onClick = remove)
}

fun fileSymbol(kind: AttachmentKind?) = when (kind) {
    AttachmentKind.IMAGE -> R.drawable.sym_image
    AttachmentKind.PDF -> R.drawable.sym_picture_as_pdf
    AttachmentKind.FILE, null -> R.drawable.sym_description
}

/** "PDF, 2.1 MB". */
@Composable
fun fileDetail(view: AttachmentView): String {
    val kind = if (view.kind == AttachmentKind.PDF) "PDF" else view.mediaType.substringAfterLast('/').substringAfterLast('.').uppercase().take(12)
    return "$kind, ${Formatter.formatShortFileSize(LocalContext.current, view.bytes.toLong())}"
}

/** The attach button and its sheet: Photos, Camera, Files. */
@Composable
fun AttachButton(session: Session, attachments: Attachments) {
    val activity = LocalActivity.current as? ComponentActivity ?: return
    var open by remember { mutableStateOf(false) }
    // Android may end this app while the camera app is in front.
    var photo by rememberSaveable { mutableStateOf<Uri?>(null) }
    val pictures = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia()) { attachments.add(it) }
    val documents = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { attachments.add(it) }
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { taken -> if (taken) photo?.let { attachments.add(listOf(it)) } }
    IconAction(R.drawable.sym_attach_file, "Attach") { open = true }
    if (open) Sheet("Attach", { open = false }) {
        ListRow("Photos", symbol = R.drawable.sym_image, onClick = {
            open = false
            pictures.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
        })
        ListRow("Camera", symbol = R.drawable.sym_photo_camera, onClick = {
            open = false
            session.act {
                if (activity.ask(Manifest.permission.CAMERA)) photo = session.files.forCamera().also(camera::launch)
                else session.lastError = "Android doesn't let Aitvaras use the camera. Allow it for Aitvaras in Android's settings."
            }
        })
        ListRow("Files", symbol = R.drawable.sym_folder, onClick = {
            open = false
            documents.launch(arrayOf("*/*"))
        })
    }
}
