package app.aitvaras.android.ui

import androidx.annotation.DrawableRes
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.aitvaras.android.R
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary

/** An icon beside text that already names it; pass [label] when it stands alone. */
@Composable
fun Symbol(@DrawableRes id: Int, modifier: Modifier = Modifier, label: String? = null, tint: Color = T.Color.Text.primary(), size: Dp = 20.dp) {
    Icon(painterResource(id), label, modifier.size(size), tint)
}

/** A round button without a surface of its own: 44 dp to see, 48 dp to press. */
@Composable
fun IconAction(
    @DrawableRes id: Int, label: String, modifier: Modifier = Modifier, enabled: Boolean = true, tint: Color = T.Color.Text.primary(), size: Dp = 20.dp,
    onClick: () -> Unit,
) {
    Box(
        modifier.size(T.Control.touch).clip(CircleShape).clickable(enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Symbol(id, label = label, tint = if (enabled) tint else T.Color.Text.tertiary(), size = size)
    }
}

/** The round glass button over a transcript or a page. [source] is what it blurs. */
@Composable
fun GlassAction(@DrawableRes id: Int, label: String, source: BlurSource?, modifier: Modifier = Modifier, onClick: () -> Unit) {
    Box(modifier.size(T.Control.touch).clip(CircleShape).clickable(role = Role.Button, onClick = onClick), contentAlignment = Alignment.Center) {
        val glass = if (source == null) Modifier.surface(Surfaces.round(), 22.dp) else Modifier.glass(source, 22.dp, Surfaces.round())
        Box(Modifier.size(44.dp).then(glass), contentAlignment = Alignment.Center) { Symbol(id, label = label) }
    }
}

enum class ButtonKind { Primary, Secondary, Plain, Destructive, DestructiveConfirm }

/** The button kinds (buttons-and-controls.md) at touch size. A [small] one stands in a row: a lower capsule, still 48 dp to press. */
@Composable
fun AitvarasButton(
    text: String, modifier: Modifier = Modifier, kind: ButtonKind = ButtonKind.Secondary, enabled: Boolean = true, small: Boolean = false,
    @DrawableRes symbol: Int? = null, height: Dp = T.Control.touch, radius: Dp = T.Radius.smTouch, onClick: () -> Unit,
) {
    val ink = when {
        !enabled -> T.Color.Text.tertiary()
        kind == ButtonKind.Primary || kind == ButtonKind.DestructiveConfirm -> T.Color.Text.onAccent()
        kind == ButtonKind.Destructive -> T.Color.Accent.destructive()
        kind == ButtonKind.Plain -> T.Color.Text.link()
        else -> T.Color.Text.primary()
    }
    val fill = when {
        kind == ButtonKind.Plain || kind == ButtonKind.Destructive -> SolidColor(Color.Transparent)
        !enabled || kind == ButtonKind.Secondary -> SolidColor(T.Color.Fill.secondary())
        kind == ButtonKind.Primary -> T.Color.Accent.primary().angled(100f)
        else -> SolidColor(T.Color.Accent.destructiveFill())
    }
    val shape = if (small) CircleShape else RoundedCornerShape(radius)
    val press = Modifier.clip(shape).clickable(enabled, role = Role.Button, onClick = onClick)
    val label = @Composable { ground: Modifier ->
        Row(
            ground.clip(shape).background(fill).padding(horizontal = if (small) 14.dp else T.Space.lg, vertical = T.Space.xs),
            horizontalArrangement = Arrangement.spacedBy(T.Space.sm, Alignment.CenterHorizontally), verticalAlignment = Alignment.CenterVertically,
        ) {
            if (symbol != null) Symbol(symbol, tint = ink)
            Text(
                text, color = ink, textAlign = TextAlign.Center,
                style = (if (small) TypeRole.Footnote else if (height > T.Control.touch) TypeRole.Title3 else TypeRole.Body).style(T.FontWeight.semibold),
            )
        }
    }
    if (small) Box(modifier.heightIn(min = T.Control.touch).then(press), contentAlignment = Alignment.Center) { label(Modifier.heightIn(min = T.Control.heightLg)) }
    else label(modifier.heightIn(min = height).then(press))
}

/** How many of a project's chats run or wait for the user, beside its name. */
@Composable
fun ActiveCount(running: Int, waiting: Int) {
    if (running + waiting == 0) return
    val words = listOfNotNull("$waiting waiting".takeIf { waiting > 0 }, "$running running".takeIf { running > 0 }).joinToString(", ")
    val ground = if (waiting > 0) Modifier.background(T.Gradient.needsYou().diagonal(), CircleShape) else Modifier.background(T.Color.Fill.secondary(), CircleShape)
    Box(ground.defaultMinSize(T.Icon.frameMd, T.Icon.frameMd).padding(horizontal = T.Space.s), contentAlignment = Alignment.Center) {
        Text(
            "${running + waiting}", Modifier.clearAndSetSemantics { contentDescription = words },
            color = if (waiting > 0) T.Palette.Neutral.ink else T.Color.Text.secondary(), style = TypeRole.Caption.style(T.FontWeight.semibold),
        )
    }
}

/** A count that waits for the user: ink on the needs-you gradient. */
@Composable
fun CountBadge(count: Int, modifier: Modifier = Modifier) {
    Box(
        modifier.defaultMinSize(17.dp, 17.dp).clip(CircleShape).background(T.Gradient.needsYou().diagonal()).padding(horizontal = T.Space.xs),
        contentAlignment = Alignment.Center,
    ) {
        // Not larger with the system's text: it would cover the icon it sits on.
        Text("$count", color = T.Palette.Neutral.ink, style = TypeRole.Caption.style(T.FontWeight.semibold).copy(fontSize = 11.sp, lineHeight = 17.sp))
    }
}

/** What a chat's dot says. [Seen] has none. */
enum class DotState(val label: String?) {
    Running("Running"), Stuck("Not responding"), NeedsYou("Needs you"), Finished("Finished, new"), Failed("Failed"), Stopped("Stopped"), Seen(null),
}

/** An open proposal needs the user as much as a card does, and outlives the turn. A running turn that doesn't get on says so. */
val ChatSummary.dot: DotState
    get() = if (proposalWaits) DotState.NeedsYou else when (state) {
        ChatState.RUNNING -> if (this.stuck == null) DotState.Running else DotState.Stuck
        ChatState.NEEDS_YOU -> DotState.NeedsYou
        ChatState.FINISHED -> DotState.Finished
        ChatState.FAILED -> DotState.Failed
        ChatState.STOPPED -> DotState.Stopped
        // A row that moves says so in its line.
        ChatState.MOVING, ChatState.SEEN -> DotState.Seen
    }

/** The colored dot of a chat (shell-and-sidebar.md, "Chat row"). A seen chat has none. */
@Composable
fun StateDot(state: DotState, modifier: Modifier = Modifier, size: Dp = T.Icon.badgeTouch, label: String? = state.label) {
    if (state == DotState.Seen) return
    Dot(state, modifier.semantics { if (label != null) contentDescription = label }, size)
}

/** The dot of a device that can be reached. */
@Composable
fun OnlineDot(modifier: Modifier = Modifier, size: Dp = T.Icon.badgeTouch) = Dot(DotState.Finished, modifier, size)

@Composable
private fun Dot(state: DotState, modifier: Modifier, size: Dp) {
    val fill = when (state) {
        DotState.Running -> Modifier.runningFlow()
        DotState.Stuck -> Modifier.background(T.Gradient.stuck().diagonal())
        DotState.NeedsYou -> Modifier.background(T.Gradient.needsYou().diagonal())
        DotState.Finished -> Modifier.background(T.Gradient.finished().diagonal())
        DotState.Failed -> Modifier.background(T.Color.State.failed())
        else -> Modifier.background(T.Color.State.stopped())
    }
    Canvas(modifier.size(size).clip(CircleShape).then(fill)) {
        // Drawn in a 12 x 12 box, the same shapes as the catalog's.
        val unit = this.size.width / 12f
        fun bar(x: Float, y: Float, w: Float, h: Float, r: Float) =
            drawRoundRect(Color.White, Offset(x * unit, y * unit), Size(w * unit, h * unit), CornerRadius(r * unit))
        when (state) {
            DotState.Stuck -> for (x in listOf(2.5f, 5.1f, 7.7f)) drawOval(T.Palette.Neutral.ink, Offset(x * unit, 5.1f * unit), Size(1.8f * unit, 1.8f * unit))
            DotState.Failed -> {
                bar(5.05f, 1.85f, 1.9f, 5.1f, 0.95f)
                bar(4.85f, 7.85f, 2.3f, 2.3f, 1.15f)
            }
            DotState.Stopped -> {
                bar(3.5f, 3f, 1.9f, 6f, 0.5f)
                bar(6.6f, 3f, 1.9f, 6f, 0.5f)
            }
            else -> {}
        }
    }
}

/** A chat's glyph with its state on the corner. [ring] cuts the dot out of the glyph where the ground is one color. */
@Composable
fun ChatGlyph(@DrawableRes glyph: Int, state: DotState?, modifier: Modifier = Modifier, dim: Boolean = false, ring: Color? = null) {
    Box(modifier.size(28.dp), contentAlignment = Alignment.Center) {
        Symbol(glyph, Modifier.alpha(if (dim) 0.6f else 1f))
        if (state != null && !dim) StateDot(
            state,
            Modifier.align(Alignment.BottomEnd).then(if (ring == null) Modifier.offset((-2).dp, (-2).dp) else Modifier.border(2.dp, ring, CircleShape).padding(2.dp)),
        )
    }
}

/** The round tile that leads a row (`.svc-icon`), with a dot when the thing can be reached. */
@Composable
fun Tile(@DrawableRes symbol: Int, modifier: Modifier = Modifier, online: Boolean = false, size: Dp = T.Control.heightLg, icon: Dp = 19.dp, raised: Boolean = false) {
    Box(modifier.size(size)) {
        val ground = if (raised) Modifier.surface(Surfaces.group().copy(edge = Color.Transparent, hairline = Color.Transparent), size / 2)
        else Modifier.background(T.Color.Fill.secondary(), CircleShape)
        Box(Modifier.fillMaxSize().then(ground), contentAlignment = Alignment.Center) { Symbol(symbol, size = icon) }
        if (online) {
            val dot = if (raised) T.Icon.badgeLargeTouch else T.Icon.badgeTouch
            val out = if (raised) 0.dp else 3.dp
            OnlineDot(Modifier.align(Alignment.BottomEnd).offset(out, out).background(T.Color.Surface.content(), CircleShape).padding(2.dp), dot)
        }
    }
}

/** What a row says at its end when it opens something. */
@Composable
fun Next(text: String = "") = Row(horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically) {
    if (text.isNotEmpty()) Text(text, color = T.Color.Text.secondary(), style = TypeRole.Body.style(), textAlign = TextAlign.End)
    Symbol(R.drawable.sym_chevron_right, tint = T.Color.Text.secondary(), size = 17.dp)
}

/** The switch itself, 48 x 28 dp. The row around it is what is pressed. */
@Composable
fun SwitchMark(on: Boolean, modifier: Modifier = Modifier, enabled: Boolean = true) {
    val lit by animateFloatAsState(if (on) 1f else 0f, Motion.fade(), label = "lit")
    val at by animateDpAsState(if (on) 23.dp else 3.dp, Motion.snappy(), label = "thumb")
    Box(modifier.size(48.dp, 28.dp).alpha(if (enabled) 1f else 0.5f).clip(CircleShape).background(T.Color.Fill.pressed())) {
        Box(Modifier.fillMaxSize().alpha(lit).background(T.Color.Accent.primary().angled(100f)))
        Box(Modifier.offset(at, 3.dp).size(22.dp).softShadow(T.Shadow.card, 11.dp).background(T.Palette.Neutral.n0, CircleShape))
    }
}

/** A capsule that says or chooses something. */
@Composable
fun Chip(
    text: String, modifier: Modifier = Modifier, @DrawableRes symbol: Int? = null, on: Boolean = false, risky: Boolean = false, height: Dp = T.Control.heightLg,
    onClick: (() -> Unit)? = null,
) {
    val ink = if (risky) T.Color.Risk.text() else T.Color.Text.primary()
    val ground = when {
        risky -> Modifier.background(T.Color.Risk.fill(), CircleShape)
        on -> Modifier.softShadow(T.Shadow.card, height / 2).background(T.Color.Surface.card(), CircleShape).border(1.5.dp, T.Color.Line.focus(), CircleShape)
        else -> Modifier.background(T.Color.Fill.secondary(), CircleShape)
    }
    Box(
        modifier.then(if (onClick == null) Modifier else Modifier.heightIn(min = T.Control.touch).clip(CircleShape).clickable(role = Role.Button, onClick = onClick)),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            Modifier.heightIn(min = height).then(ground).padding(horizontal = if (height > T.Control.heightLg) 14.dp else T.Space.md),
            horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            if (symbol != null) Symbol(symbol, tint = if (risky) ink else T.Color.Text.secondary(), size = if (height < T.Control.heightLg) 14.dp else 15.dp)
            Text(text, color = ink, style = TypeRole.Footnote.style(T.FontWeight.medium))
        }
    }
}
