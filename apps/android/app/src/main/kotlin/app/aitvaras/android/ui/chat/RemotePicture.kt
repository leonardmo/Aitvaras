package app.aitvaras.android.ui.chat

import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.ConnectivityManager
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import app.aitvaras.android.R
import app.aitvaras.android.session.PictureOffer
import app.aitvaras.android.session.PictureState
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.projects.FileWords
import app.aitvaras.tokens.AitvarasTokens as T
import java.io.File
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.aitvaras_viewmodels.ImageSource

/** The highest a picture stands in the chat, as on the Mac. */
private const val MAX_HEIGHT = 480f

/** The longest side in memory: a large picture never decodes at full size. */
internal const val MAX_DECODED = 2048

/** What stands in the picture's place until it is there; the last part is the link. */
internal fun pictureWords(state: PictureState?, bytes: ULong): Pair<String, String> = when (state) {
    PictureState.Loading -> "Loading picture…" to ""
    is PictureState.Failed -> "${state.why} " to "Try Again"
    is PictureState.Here -> "" to ""
    null -> "" to "Show Picture"
}

/**
 * A picture on the device that runs the chat (transcript-and-cards.md, "Code
 * and pictures"). Its room is there from the start. [offer] is null while
 * nothing can bring it, as in an answer that still streams in.
 */
@Composable
internal fun RemotePicture(alt: String, source: ImageSource.Elsewhere, link: String?, offer: PictureOffer?) {
    val context = LocalContext.current
    val uris = LocalUriHandler.current
    val state = offer?.state
    LaunchedEffect(offer == null, source) {
        if (offer != null && source.small && !metered(context)) offer.bring(asked = false)
    }
    val path = (state as? PictureState.Here)?.path
    var drawn by remember(path) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(path) {
        if (path == null) return@LaunchedEffect
        val decoded = withContext(Dispatchers.IO) { decode(path) }
        if (decoded == null) offer?.unreadable() else drawn = decoded.asImageBitmap()
    }
    val (before, action) = pictureWords(state, source.bytes)
    val after = if (state == null) " (${FileWords.size(source.bytes)})" else ""
    val name = alt.ifEmpty { "Image" }
    val says = if (offer == null || path != null) name else "$name. $before$action$after"
    val press: (() -> Unit)? = when {
        offer == null || state == PictureState.Loading -> null
        path == null -> ({ offer.bring(asked = true) })
        link != null -> ({ runCatching { uris.openUri(link) } })
        else -> ({ offer.open(path) })
    }
    val room = Modifier.layout { measurable, constraints ->
        // The other device says how large it is, so it can be anything.
        val (across, down) = maxOf(source.width.toFloat(), 1f) to maxOf(source.height.toFloat(), 1f)
        val scale = minOf(1f, MAX_HEIGHT / down)
        val wide = minOf((across * scale).dp.toPx(), constraints.maxWidth.toFloat())
        val width = wide.roundToInt().coerceAtLeast(1)
        val height = (wide * down / across).roundToInt().coerceAtLeast(1)
        val placed = measurable.measure(Constraints.fixed(width, height))
        // Not `placed`'s size: asked how high it wants to be, that is the content's.
        layout(width, height) { placed.place(0, 0) }
    }
    val shape = RoundedCornerShape(T.Radius.sm)
    Box(
        room.clip(shape).then(if (drawn == null) Modifier.background(T.Color.Fill.secondary()) else Modifier)
            .then(if (press == null) Modifier else Modifier.clickable(role = Role.Button, onClick = press))
            .semantics { contentDescription = says },
        Alignment.Center,
    ) {
        val picture = drawn
        if (picture != null) Image(picture, null, Modifier.fillMaxSize())
        else if (offer != null && path == null) WordsOrSymbol(before, action, after, state)
    }
}

/** The words, or a symbol where they don't fit. */
@Composable
private fun WordsOrSymbol(before: String, action: String, after: String, state: PictureState?) {
    val link = T.Color.Text.link()
    val words = buildAnnotatedString {
        append(before)
        withStyle(SpanStyle(color = link)) { append(action) }
        append(after)
    }
    Layout(
        {
            Text(
                words, color = T.Color.Text.tertiary(), textAlign = TextAlign.Center, maxLines = 3, overflow = TextOverflow.Ellipsis,
                style = TypeRole.Footnote.style(),
            )
            Symbol(if (state is PictureState.Failed) R.drawable.sym_refresh else R.drawable.sym_image, tint = T.Color.Text.tertiary())
        },
        Modifier.clearAndSetSemantics {},
    ) { (text, symbol), constraints ->
        // Asked how high it wants to be: the picture's room decides, not the words.
        if (!constraints.hasBoundedWidth || !constraints.hasBoundedHeight) return@Layout layout(0, 0) {}
        val edge = T.Space.s.roundToPx()
        val room = constraints.maxWidth - 2 * edge
        val fits = room >= (T.Control.touch * 2.5f).roundToPx() && text.maxIntrinsicHeight(room) <= constraints.maxHeight
        val side = minOf(T.Icon.frameMd.roundToPx(), constraints.maxWidth, constraints.maxHeight)
        val shown = if (fits) text.measure(Constraints(maxWidth = room, maxHeight = constraints.maxHeight)) else symbol.measure(Constraints.fixed(side, side))
        layout(constraints.maxWidth, constraints.maxHeight) {
            if (fits || state != PictureState.Loading) shown.place((constraints.maxWidth - shown.width) / 2, (constraints.maxHeight - shown.height) / 2)
        }
    }
}

/** Whether what the phone sends and gets costs the user something: mobile data, or a phone's hotspot. */
internal fun metered(context: Context): Boolean =
    context.getSystemService(ConnectivityManager::class.java)?.isActiveNetworkMetered != false

/** The picture at a size the screen can use; null when it can't be read. */
internal fun decode(path: String): Bitmap? = try {
    ImageDecoder.decodeBitmap(ImageDecoder.createSource(File(path))) { decoder, info, _ ->
        decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        val longest = maxOf(info.size.width, info.size.height)
        if (longest > MAX_DECODED) decoder.setTargetSampleSize((longest + MAX_DECODED - 1) / MAX_DECODED)
    }
} catch (_: java.io.IOException) {
    null
}
