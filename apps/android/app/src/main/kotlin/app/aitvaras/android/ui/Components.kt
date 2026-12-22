package app.aitvaras.android.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatState

/** An icon beside text that already names it; pass [label] when it stands alone. */
@Composable
fun Symbol(@DrawableRes id: Int, modifier: Modifier = Modifier, label: String? = null, tint: Color = T.Color.Text.primary(), size: Dp = T.TextTouch.title2) {
    Icon(painterResource(id), label, modifier.size(size), tint)
}

@Composable
fun IconAction(@DrawableRes id: Int, label: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    Box(
        modifier.size(T.Control.touch).clip(CircleShape).clickable(enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Symbol(id, label = label, tint = if (enabled) T.Color.Text.primary() else T.Color.Text.tertiary())
    }
}

enum class ButtonKind { Primary, Secondary, Plain, Destructive, DestructiveConfirm }

/** The four button kinds (buttons-and-controls.md), at touch size. */
@Composable
fun AitvarasButton(text: String, modifier: Modifier = Modifier, kind: ButtonKind = ButtonKind.Secondary, enabled: Boolean = true, onClick: () -> Unit) {
    val label = when {
        !enabled -> T.Color.Text.tertiary()
        kind == ButtonKind.Primary || kind == ButtonKind.DestructiveConfirm -> T.Color.Text.onAccent()
        kind == ButtonKind.Destructive -> T.Color.Accent.destructive()
        else -> T.Color.Text.primary()
    }
    val fill = when {
        !enabled && (kind == ButtonKind.Plain || kind == ButtonKind.Destructive) -> SolidColor(Color.Transparent)
        !enabled -> SolidColor(T.Color.Fill.secondary())
        kind == ButtonKind.Primary -> T.Color.Accent.primary().horizontal()
        kind == ButtonKind.DestructiveConfirm -> SolidColor(T.Color.Accent.destructiveFill())
        kind == ButtonKind.Secondary -> SolidColor(T.Color.Fill.secondary())
        else -> SolidColor(Color.Transparent)
    }
    Box(
        modifier
            .heightIn(min = T.Control.touch)
            .clip(RoundedCornerShape(T.Radius.sm))
            .background(fill)
            .clickable(enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = T.Control.paddingLg, vertical = T.Space.sm),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = label, style = TypeRole.Body.style(T.FontWeight.medium), textAlign = TextAlign.Center)
    }
}

/** A count that waits for the user: amber with ink digits. */
@Composable
fun CountBadge(count: Int, modifier: Modifier = Modifier) {
    Box(
        modifier.defaultMinSize(minWidth = T.TextTouch.title2).clip(CircleShape).background(T.Gradient.needsYou().diagonal()).padding(horizontal = T.Space.xs),
        contentAlignment = Alignment.Center,
    ) {
        Text("$count", color = T.Palette.Neutral.n950, style = TypeRole.Caption.style(T.FontWeight.bold))
    }
}

val ChatState.label: String?
    get() = when (this) {
        ChatState.RUNNING -> "Running"
        ChatState.NEEDS_YOU -> "Needs you"
        ChatState.FINISHED -> "Finished, new"
        ChatState.FAILED -> "Failed"
        ChatState.STOPPED -> "Stopped"
        ChatState.MOVING -> "Moving"
        ChatState.SEEN -> null
    }

/** The colored dot of a chat (shell-and-sidebar.md, "Chat row"). A seen chat has none. */
@Composable
fun StateDot(state: ChatState, modifier: Modifier = Modifier) {
    val label = state.label ?: return
    if (state == ChatState.MOVING) return
    val fill = when (state) {
        ChatState.RUNNING -> T.Gradient.running().horizontal()
        ChatState.NEEDS_YOU -> T.Gradient.needsYou().diagonal()
        ChatState.FINISHED -> T.Gradient.finished().diagonal()
        ChatState.FAILED -> SolidColor(T.Color.State.failed())
        else -> SolidColor(T.Color.State.stopped())
    }
    Canvas(modifier.size(T.Icon.badge).clip(CircleShape).background(fill).semantics { contentDescription = label }) {
        // Drawn in a 12 x 12 box, the same shapes as the catalog's.
        val unit = size.width / 12f
        fun bar(x: Float, y: Float, w: Float, h: Float, r: Float) =
            drawRoundRect(Color.White, Offset(x * unit, y * unit), Size(w * unit, h * unit), CornerRadius(r * unit))
        when (state) {
            ChatState.FAILED -> {
                bar(5.05f, 1.85f, 1.9f, 5.1f, 0.95f)
                bar(4.85f, 7.85f, 2.3f, 2.3f, 1.15f)
            }
            ChatState.STOPPED -> {
                bar(3.5f, 3f, 1.9f, 6f, 0.5f)
                bar(6.6f, 3f, 1.9f, 6f, 0.5f)
            }
            else -> {}
        }
    }
}
