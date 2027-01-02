package app.aitvaras.android.ui.chat

import android.os.SystemClock
import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.dp
import androidx.compose.ui.util.lerp
import app.aitvaras.android.R
import app.aitvaras.android.session.PanelMemory
import app.aitvaras.android.session.TurnStage
import app.aitvaras.android.session.TurnWords
import app.aitvaras.android.session.clock
import app.aitvaras.android.session.isActive
import app.aitvaras.android.session.isBad
import app.aitvaras.android.session.offersStop
import app.aitvaras.android.session.stopsBy
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.DotState
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Surfaces
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.android.ui.diagonal
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.horizontal
import app.aitvaras.android.ui.runningFlow
import app.aitvaras.android.ui.scrollsSideways
import app.aitvaras.android.ui.smooth
import app.aitvaras.android.ui.softShadow
import app.aitvaras.android.ui.surface
import app.aitvaras.tokens.AitvarasMotion
import app.aitvaras.tokens.AitvarasMotion.Activity as Moves
import app.aitvaras.tokens.AitvarasTokens as T
import kotlin.math.roundToInt
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.aitvaras_viewmodels.ActivityEntry
import uniffi.aitvaras_viewmodels.ActivityKind
import uniffi.aitvaras_viewmodels.ActivityStep
import uniffi.aitvaras_viewmodels.ActivityStepState
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase

/** The time now, renewed each second while something counts. */
@Composable
fun secondsNow(counts: Boolean): Long {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(counts) {
        while (counts) {
            now = System.currentTimeMillis()
            delay(1_000)
        }
    }
    return now
}

/** Numbers that count without making the line jump. */
internal fun TextStyle.steady() = copy(fontFeatureSettings = "tnum")

/** How the pill, the panel's surface and its content fade while one becomes the other. */
internal class PanelMoves private constructor(val pill: AitvarasMotion.Track, val surface: AitvarasMotion.Track, val content: AitvarasMotion.Track) {
    companion object {
        private val opens = PanelMoves(Moves.Expand.pillOpacity, Moves.Expand.panelOpacity, Moves.Expand.panelContentOpacity)
        private val closes = PanelMoves(Moves.Compact.pillOpacity, Moves.Compact.panelOpacity, Moves.Compact.panelContentOpacity)
        fun of(open: Boolean) = if (open) opens else closes
    }
}

private class Shape {
    var pill = 0
    var panel = 0
    fun at(part: Float) = lerp(pill.toFloat(), panel.toFloat(), part)
}

/**
 * What the agent does in one turn (activity-panel.md): the working pill, which
 * opens in place, and after the turn its summary. One shape changes between
 * pill and panel. [grew] hears by how many pixels it got higher, so the list
 * can keep its top where it is. [stop] ends a silent turn and goes on; a copy
 * has none. [review]: only in the last answer's box.
 */
@Composable
fun TurnPanel(
    activity: TurnActivity, modifier: Modifier = Modifier, starts: Boolean = false, memory: PanelMemory? = null, detailsOpen: Boolean = false,
    toggleDetails: () -> Unit = {}, stop: (() -> Unit)? = null, review: ReviewStart? = null, grew: (Float) -> Unit = {},
) {
    if (!activity.phase.isActive) TurnSummary(activity, detailsOpen, toggleDetails, modifier, review)
    else RunningTurn(activity, modifier, starts, memory, detailsOpen, toggleDetails, stop, grew)
}

@Composable
private fun RunningTurn(
    activity: TurnActivity, modifier: Modifier, starts: Boolean, memory: PanelMemory?, detailsOpen: Boolean, toggleDetails: () -> Unit, stop: (() -> Unit)?, grew: (Float) -> Unit,
) {
    val kept = remember { memory ?: PanelMemory() }
    var wanted by rememberSaveable { mutableStateOf(kept.isOpen(activity) ?: starts) }
    fun want(open: Boolean) {
        wanted = open
        kept.opened(activity, open)
    }
    val open = wanted && activity.panel
    val stage = remember { TurnStage(activity, kept) }
    LaunchedEffect(activity) {
        stage.update(activity)
        while (stage.step()) delay(100)
    }
    val part = remember { Animatable(if (open) 1f else 0f) }
    val shape = remember { Shape() }
    LaunchedEffect(open) {
        val to = if (open) 1f else 0f
        if (part.value == to) return@LaunchedEffect
        var before = shape.at(part.value)
        part.animateTo(to, Moves.Compact.shapeSize.spec()) {
            val high = shape.at(value)
            grew(high - before)
            before = high
        }
    }
    val moves = PanelMoves.of(open)
    val pillSeen by animateFloatAsState(if (open) 0f else 1f, moves.pill.spec(), label = "pill")
    val panelSeen by animateFloatAsState(if (open) 1f else 0f, moves.surface.spec(), label = "panel")
    val contentSeen by animateFloatAsState(if (open) 1f else 0f, moves.content.spec(), label = "content")
    val radius = with(LocalDensity.current) { lerp(T.Radius.lgTouch.toPx(), T.Radius.lg.toPx(), part.value).toDp() }
    Layout(
        {
            Box(Modifier.graphicsLayer { alpha = pillSeen }.then(if (open) Modifier.clearAndSetSemantics {} else Modifier)) {
                WorkingPill(activity, if (activity.panel) ({ want(true) }) else null, if (activity.hasDetails) toggleDetails else null, detailsOpen, stop)
            }
            // Takes every touch while it is open: the pill still lies behind it.
            Box(Modifier.pointerInput(Unit) {}) { if (activity.panel && (open || panelSeen > 0f || part.value > 0f)) Box(Modifier.graphicsLayer { alpha = contentSeen }) { PanelBody(stage, detailsOpen, toggleDetails, stop) { want(false) } } }
        },
        modifier.then(if (panelSeen > 0f) Modifier.softShadow(T.Shadow.floating, radius) { panelSeen } else Modifier).clip(RoundedCornerShape(radius))
            .then(if (panelSeen > 0f) Modifier.background(T.Color.Surface.card().copy(alpha = panelSeen)) else Modifier),
    ) { (pill, panel), constraints ->
        val small = pill.measure(Constraints(minWidth = constraints.maxWidth, maxWidth = constraints.maxWidth))
        val large = panel.measure(Constraints(minWidth = constraints.maxWidth, maxWidth = constraints.maxWidth))
        shape.pill = small.height
        if (large.height > 0) shape.panel = large.height
        layout(constraints.maxWidth, shape.at(part.value).roundToInt()) {
            large.place(0, 0, if (open) 1f else 0f)
            small.place(0, 0)
        }
    }
}

/**
 * The compact form, as wide as the panel: "Working", what it does now, and for
 * how long. [open] is missing for a task too small for a panel, whose pill
 * shows the [details].
 */
@Composable
private fun WorkingPill(activity: TurnActivity, open: (() -> Unit)?, details: (() -> Unit)?, detailsOpen: Boolean, stop: (() -> Unit)?) {
    val now = secondsNow(activity.phase == TurnPhase.WORKING)
    val stuck = activity.stopsBy
    val wash = T.Color.workingWash()
    val shape = RoundedCornerShape(T.Radius.lgTouch)
    val ground = when {
        stuck != null -> Modifier.background(T.Gradient.stuck().horizontal(), alpha = wash)
        activity.phase == TurnPhase.WAITING -> Modifier.background(T.Gradient.needsYou().horizontal(), alpha = wash)
        else -> Modifier.runningFlow(T.Duration.runningCycle * 2, wash)
    }
    val press = open ?: details
    val what = if (open != null) "Show the activity" else if (detailsOpen) "Hide the details" else "Show the details"
    Column(
        Modifier.fillMaxWidth().clip(shape).then(ground).border(HAIRLINE, T.Color.Line.border(), shape)
            .then(if (press == null) Modifier else Modifier.clickable(onClickLabel = what, role = Role.Button, onClick = press)),
    ) {
        Row(
            Modifier.heightIn(min = 40.dp).padding(start = 14.dp, end = if (open == null) 14.dp else 10.dp),
            horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
        ) {
            StateDot(activity.dot)
            val call = if (stuck == null) TurnWords.runningCall(activity, now) else null
            val doing = call?.let { RequestContent.visible(it.first) } ?: TurnWords.doing(activity)
            // Alone it may take all lines it needs.
            Text(
                TurnWords.title(activity, now), if (doing == null) Modifier.weight(1f).padding(vertical = T.Space.xs) else Modifier, color = T.Color.Text.primary(),
                style = TypeRole.Footnote.style(T.FontWeight.semibold).steady(),
            )
            if (doing != null) Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(T.Space.sm)) {
                Text(doing, Modifier.weight(1f, fill = false), color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
                if (call != null) Text(
                    call.second, Modifier.semantics { contentDescription = "running for ${call.second}" }, color = T.Color.Text.secondary(), maxLines = 1,
                    style = TypeRole.Footnote.style().steady(),
                )
            }
            if (stuck == null) TurnWords.elapsed(activity, now)?.let { Text(it, color = T.Color.Text.secondary(), maxLines = 1, style = TypeRole.Footnote.style().steady()) }
            if (open != null) Box(Modifier.size(20.dp).background(T.Color.Fill.secondary(), CircleShape), contentAlignment = Alignment.Center) {
                Symbol(R.drawable.sym_open_in_full, tint = T.Color.Text.secondary(), size = 12.dp)
            }
        }
        StopAndContinue(activity, stop, Modifier.padding(start = T.Space.s, bottom = T.Space.xs))
    }
}

/** The one thing to do about a silent agent, on a line of its own: beside the title there is no room. Nothing stops it by itself. */
@Composable
private fun StopAndContinue(activity: TurnActivity, stop: (() -> Unit)?, modifier: Modifier) {
    if (stop == null || !activity.offersStop) return
    var asked by remember { mutableStateOf(false) }
    LaunchedEffect(asked) {
        // It comes back when nothing came of it.
        if (asked) delay(8_000)
        asked = false
    }
    AitvarasButton("Stop and continue", modifier, enabled = !asked, small = true) {
        asked = true
        stop()
    }
}

private val TurnActivity.dot get() = if (stopsBy != null) DotState.Stuck else phase.dot

internal val TurnPhase.dot
    get() = when (this) {
        TurnPhase.WORKING -> DotState.Running
        TurnPhase.WAITING -> DotState.NeedsYou
        TurnPhase.FINISHED -> DotState.Finished
        TurnPhase.STOPPED -> DotState.Stopped
        TurnPhase.FAILED -> DotState.Failed
    }

/** The edge of the pill, the panel and the summary. */
internal val HAIRLINE = 0.5.dp
private val STAGE = 146.dp

@Composable
private fun PanelBody(stage: TurnStage, detailsOpen: Boolean, toggleDetails: () -> Unit, stop: (() -> Unit)?, close: () -> Unit) {
    val activity = stage.activity
    val stuck = activity.stopsBy != null
    val gloss = T.Color.Surface.gloss()
    val large = LocalDensity.current.fontScale.coerceAtLeast(1f)
    Column(
        Modifier.fillMaxWidth().then(if (stuck) Modifier.background(T.Gradient.stuck().horizontal(), alpha = T.Color.workingWash() * 0.55f) else Modifier).drawBehind {
            drawRect(Brush.verticalGradient(0f to gloss, 0.55f to gloss.copy(alpha = 0f)))
        }.border(HAIRLINE, T.Color.Line.separator(), RoundedCornerShape(T.Radius.lg)),
    ) {
        Head(activity, close)
        StopAndContinue(activity, stop, Modifier.padding(start = T.Space.s, bottom = T.Space.s))
        if (activity.steps.isNotEmpty()) {
            Progress(activity)
            Steps(activity.steps, stuck)
        }
        Box {
            Column {
                ToolBar(stage)
                Box(Modifier.padding(horizontal = T.Space.md).fillMaxWidth().height(STAGE * large).clip(RoundedCornerShape(T.Radius.sm))) { StageBox(stage) }
            }
            stage.landing?.let { shown ->
                val lands = remember(shown.id) { stage.lands }
                if (!lands) SideEffect { stage.landing = null } else key(shown.id) { Landing(shown.dark, stage.bubbles.lastOrNull()?.dark ?: shown.dark, stage.bubbles.size) { stage.landing = null } }
            }
        }
        Row(Modifier.padding(start = T.Space.md, end = T.Space.s, top = T.Space.sm, bottom = 10.dp), horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
            Narration(saidText(activity.said, activity.narration.orEmpty()), Modifier.weight(1f).height(42.dp * large))
            if (activity.hasDetails) DetailsButton(detailsOpen, toggleDetails)
        }
    }
}

@Composable
private fun Head(activity: TurnActivity, close: () -> Unit) {
    val now = secondsNow(activity.phase == TurnPhase.WORKING)
    Row(
        Modifier.fillMaxWidth().clickable(onClickLabel = "Show less", role = Role.Button, onClick = close).heightIn(min = 40.dp).padding(horizontal = T.Space.md),
        horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier.size(20.dp).clip(RoundedCornerShape(T.Radius.sm * 0.75f)).background((if (activity.stopsBy == null) T.Gradient.dusk() else T.Gradient.stuck()).diagonal()),
            contentAlignment = Alignment.Center,
        ) { Symbol(R.drawable.sym_vital_signs, tint = Color.White, size = 13.dp) }
        Text(TurnWords.title(activity, now), Modifier.weight(1f), color = T.Color.Text.primary(), style = TypeRole.Row.style(T.FontWeight.semibold).steady())
        Text(TurnWords.meta(activity, now), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style().steady())
        Box(Modifier.size(22.dp), contentAlignment = Alignment.Center) { Symbol(R.drawable.sym_close_fullscreen, tint = T.Color.Text.secondary(), size = 13.dp) }
    }
}

@Composable
private fun Progress(activity: TurnActivity) {
    val part by animateFloatAsState(
        activity.steps.count { it.state == ActivityStepState.DONE } / activity.steps.size.toFloat(), Moves.StepAdvance.progressFillScaleX.spec(), label = "progress",
    )
    val dusk = T.Gradient.dusk().horizontal()
    Box(
        Modifier.padding(horizontal = T.Space.md).padding(bottom = 6.dp).fillMaxWidth().height(3.dp).clip(CircleShape).background(T.Color.Fill.secondary()).drawBehind {
            clipRect(right = size.width * part) { drawRect(dusk) }
        },
    )
}

private const val MOST_STEPS = 6

@Composable
private fun Steps(steps: List<ActivityStep>, stuck: Boolean) {
    val large = LocalDensity.current.fontScale.coerceAtLeast(1f)
    val scroll = rememberScrollState()
    val active = steps.indexOfFirst { it.state != ActivityStepState.DONE }.let { if (it < 0) steps.size - 1 else it }
    val row = with(LocalDensity.current) { (28.dp * large).roundToPx() }
    var placed by remember { mutableStateOf(false) }
    LaunchedEffect(active) {
        val to = ((active - MOST_STEPS / 2) * row).coerceAtLeast(0)
        if (steps.size > MOST_STEPS) if (placed) scroll.animateScrollTo(to) else scroll.scrollTo(to)
        placed = true
    }
    Column(
        Modifier.fillMaxWidth().padding(start = T.Space.xs, end = T.Space.xs, top = 2.dp, bottom = T.Space.xs).heightIn(max = 28.dp * large * MOST_STEPS)
            .then(if (steps.size > MOST_STEPS) Modifier.verticalScroll(scroll) else Modifier),
    ) {
        for ((index, step) in steps.withIndex()) {
            val on = step.state == ActivityStepState.ACTIVE
            val before = steps.getOrNull(index - 1)
            val line = if (before?.state == ActivityStepState.DONE) T.Color.State.finished().copy(alpha = 0.55f) else T.Color.Line.border()
            Row(
                Modifier.fillMaxWidth().height(28.dp * large).drawBehind {
                    if (before != null) drawRoundRect(line, Offset(15.dp.toPx(), -4.dp.toPx()), Size(2.dp.toPx(), 8.dp.toPx()), CornerRadius(1.dp.toPx()))
                }.clip(RoundedCornerShape(T.Radius.sm)).background(if (on) T.Color.Surface.selection() else Color.Transparent).padding(horizontal = T.Space.sm)
                    .semantics(mergeDescendants = true) {
                        stateDescription = when (step.state) {
                            ActivityStepState.DONE -> "Done"
                            ActivityStepState.ACTIVE -> "In progress"
                            ActivityStepState.PENDING -> "To do"
                        }
                    },
                horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically,
            ) {
                StepMark(step.state, stuck)
                Text(
                    step.text, color = if (step.state == ActivityStepState.PENDING) T.Color.Text.secondary() else T.Color.Text.primary(), maxLines = 1,
                    overflow = TextOverflow.Ellipsis, style = TypeRole.Row.style(if (on) T.FontWeight.medium else T.FontWeight.regular),
                )
            }
        }
    }
}

/** A check, the running dot, or a ring. */
@Composable
internal fun StepMark(state: ActivityStepState, stuck: Boolean = false) {
    val size = Modifier.size(T.Icon.stepMarkTouch)
    when (state) {
        ActivityStepState.DONE -> Box(size.background(T.Gradient.finished().diagonal(), CircleShape), contentAlignment = Alignment.Center) { Symbol(R.drawable.sym_check, tint = Color.White, size = 12.dp) }
        ActivityStepState.ACTIVE -> StateDot(if (stuck) DotState.Stuck else DotState.Running, size = T.Icon.stepMarkTouch)
        ActivityStepState.PENDING -> Box(size.border(1.5.dp, T.Color.Line.border(), CircleShape))
    }
}

@DrawableRes
private fun symbolOf(kind: ActivityKind, name: String) = when (kind) {
    ActivityKind.TERMINAL -> R.drawable.sym_terminal
    ActivityKind.READ -> R.drawable.sym_description
    ActivityKind.SEARCH -> R.drawable.sym_search
    ActivityKind.EDIT -> R.drawable.sym_edit
    ActivityKind.WEB -> R.drawable.sym_language
    ActivityKind.OTHER, ActivityKind.NARRATION -> toolSymbol(name)
}

private val BUBBLE = 28.dp
private val BAR = 48.dp

/** One bubble per call or batch, the newest at the right. */
@Composable
private fun ToolBar(stage: TurnStage) {
    val scroll = rememberScrollState()
    LaunchedEffect(stage.bubbles.size, scroll.maxValue) { scroll.scrollTo(scroll.maxValue) }
    Box(
        Modifier.padding(start = T.Space.md, end = T.Space.md, top = T.Space.xs, bottom = T.Space.sm).fillMaxWidth().heightIn(min = BAR).clip(CircleShape).background(T.Color.Fill.secondary()),
        contentAlignment = Alignment.CenterStart,
    ) {
        if (stage.bubbles.isEmpty()) Text("Tool calls land here", Modifier.padding(start = T.Space.md), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
        else Row(Modifier.scrollsSideways(scroll).padding(horizontal = 6.dp, vertical = T.Space.s), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            for (bubble in stage.bubbles) key(bubble.id) { BubbleView(bubble, stage.isNew(bubble)) }
        }
    }
}

@Composable
private fun BubbleView(bubble: TurnStage.Bubble, isNew: Boolean) {
    val shown = remember { Animatable(if (isNew) 0f else 1f) }
    LaunchedEffect(Unit) { shown.animateTo(1f, Moves.ToolLand.toolbarSlotBubbleScale.spec()) }
    val label = bubble.label + if (bubble.failed) ", failed" else if (bubble.count > 1) ", ${bubble.count} calls" else ""
    Box(
        Modifier.size(BUBBLE).graphicsLayer {
            alpha = shown.value.coerceIn(0f, 1f)
            scaleX = lerp(Moves.ToolLand.toolbarSlotBubbleScale.start, 1f, shown.value)
            scaleY = scaleX
        }.semantics { contentDescription = label },
    ) {
        Box(
            Modifier.fillMaxSize().clip(CircleShape).actionGround(bubble.dark).border(HAIRLINE, T.Color.Line.border(), CircleShape), contentAlignment = Alignment.Center,
        ) { Symbol(symbolOf(bubble.kind, bubble.name), tint = actionInk(bubble.dark), size = 15.dp) }
        if (bubble.count > 1) Box(
            Modifier.align(Alignment.TopEnd).offset(4.dp, (-3).dp).defaultMinSize(14.dp, 14.dp)
                .background(if (bubble.failed) T.Color.State.failed() else T.Color.Text.secondary(), CircleShape).padding(horizontal = 3.dp),
            contentAlignment = Alignment.Center,
        ) {
            // Not larger with the system's text: it would cover the icon.
            val size = with(LocalDensity.current) { 9.dp.toSp() }
            Text("${bubble.count}", color = if (bubble.failed) Color.White else T.Color.Surface.content(), style = TypeRole.Caption.style(T.FontWeight.semibold).steady().copy(fontSize = size, lineHeight = size * 1.5f))
        } else if (bubble.failed) StateDot(DotState.Failed, Modifier.align(Alignment.TopEnd).offset(3.dp, (-3).dp))
    }
}

/** The finished view shrinks into its bubble: one outline, never scaled, a rounded rectangle until it is a circle. */
@Composable
private fun Landing(dark: Boolean, ontoDark: Boolean, bubbles: Int, landed: () -> Unit) {
    val part = remember { Animatable(0f) }
    val tint = remember { Animatable(0f) }
    val gone = remember { Animatable(1f) }
    LaunchedEffect(Unit) {
        // All start together; each track says how long it waits.
        coroutineScope {
            launch { part.animateTo(1f, Moves.LiveToToolbar.liveFrame.spec()) }
            launch { tint.animateTo(1f, Moves.LiveToToolbar.liveTintOpacity.spec()) }
            launch { gone.animateTo(0f, Moves.LiveToToolbar.liveOpacity.spec()) }
        }
        landed()
    }
    val from = if (dark) T.Color.Surface.terminal() else T.Color.Surface.code()
    val ground = T.Color.Surface.content()
    val to = if (ontoDark) T.Color.Surface.terminal() else T.Color.Surface.code()
    val large = LocalDensity.current.fontScale.coerceAtLeast(1f)
    Canvas(Modifier.fillMaxWidth().height(BAR + T.Space.md + STAGE * large)) {
        val edge = T.Space.md.toPx()
        val top = BAR.toPx() + T.Space.md.toPx()
        val bubble = BUBBLE.toPx()
        val first = edge + 6.dp.toPx()
        val x = (first + (bubbles - 1).coerceAtLeast(0) * (bubble + 6.dp.toPx())).coerceAtMost(size.width - first - bubble)
        val y = T.Space.xs.toPx() + (BAR.toPx() - bubble) / 2
        val at = part.value
        val left = lerp(edge, x, at)
        val high = lerp(top, y, at)
        val box = Size(lerp(size.width - 2 * edge, bubble, at).coerceAtLeast(0f), lerp(STAGE.toPx() * large, bubble, at).coerceAtLeast(0f))
        val corner = CornerRadius(lerp(T.Radius.sm.toPx(), bubble / 2, at))
        drawRoundRect(ground, Offset(left, high), box, corner, alpha = gone.value)
        drawRoundRect(from, Offset(left, high), box, corner, alpha = gone.value)
        if (ontoDark != dark) {
            drawRoundRect(ground, Offset(left, high), box, corner, alpha = gone.value * tint.value)
            drawRoundRect(to, Offset(left, high), box, corner, alpha = gone.value * tint.value)
        }
    }
}

/** The live view of the current call; between calls the model's thinking. */
@Composable
private fun StageBox(stage: TurnStage) {
    val rise = with(LocalDensity.current) { Moves.LiveOpen.liveOffsetY.start.dp.roundToPx() }
    Box(Modifier.fillMaxSize()) {
        Idle(stage)
        AnimatedContent(
            stage.live, contentKey = { it?.id }, label = "live",
            transitionSpec = {
                fadeIn(Moves.LiveOpen.liveOpacity.spec()) + slideInVertically(Moves.LiveOpen.liveOffsetY.spec()) { rise } togetherWith
                    fadeOut(Moves.LiveToToolbar.liveContentOpacity.spec())
            },
        ) { live -> if (live != null) LiveView(live.calls, live.dark, stage.activity) else Spacer(Modifier.fillMaxSize()) }
    }
}

/** Between calls: the model's thinking, else the last calls and what came of them, else what is next. */
@Composable
private fun Idle(stage: TurnStage) {
    val activity = stage.activity
    val waits = activity.phase == TurnPhase.WAITING
    val stuck = activity.stopsBy != null
    val wash = T.Color.workingWash() * 0.55f
    val ground = when {
        waits -> Modifier.background(T.Gradient.needsYou().horizontal(), alpha = wash)
        stuck -> Modifier.background(T.Gradient.stuck().horizontal(), alpha = wash)
        else -> Modifier.runningFlow(T.Duration.runningCycle * 3, wash)
    }
    Column(Modifier.fillMaxSize().then(ground).padding(horizontal = T.Space.md, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(T.Space.s)) {
        Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
            StateDot(activity.dot)
            // The head has the reason.
            Text(if (waits) "Waiting for you" else if (stuck) "Not responding" else "Thinking", color = T.Color.Text.primary(), style = TypeRole.Footnote.style(T.FontWeight.semibold))
            if (!waits && !stuck) {
                secondsNow(true)
                Text(clock(SystemClock.uptimeMillis() - stage.idleSince), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style().steady())
            }
        }
        val thinking = activity.thinking
        val recent = TurnWords.recentCalls(activity)
        val next = activity.steps.firstOrNull { it.state != ActivityStepState.DONE }
        if (thinking != null) Text(saidText(activity.thought, thinking), color = T.Color.Text.primary(), maxLines = 5, overflow = TextOverflow.StartEllipsis, style = TypeRole.Footnote.style())
        else if (recent.isNotEmpty()) Column(verticalArrangement = Arrangement.spacedBy(T.Space.xs)) { for (call in recent) RecentCall(call) }
        else if (next != null) Text("Next: ${next.text}", color = T.Color.Text.secondary(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style())
    }
}

/** "Searched the web: tomatoes   8 results" */
@Composable
private fun RecentCall(call: ActivityEntry) = Row(
    Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}, horizontalArrangement = Arrangement.spacedBy(T.Space.s), verticalAlignment = Alignment.CenterVertically,
) {
    Symbol(symbolOf(call.kind, call.name), tint = T.Color.Text.secondary(), size = T.Icon.frameSm)
    Text(RequestContent.visible(TurnWords.label(call)), Modifier.weight(1f), color = T.Color.Text.primary(), maxLines = 1, overflow = TextOverflow.MiddleEllipsis, style = TypeRole.Footnote.style())
    TurnWords.outcome(call)?.let {
        Text(
            RequestContent.visible(it), Modifier.widthIn(max = 120.dp), color = if (call.state.isBad) T.Color.State.failed() else T.Color.Text.secondary(), maxLines = 1,
            overflow = TextOverflow.Ellipsis, style = TypeRole.Footnote.style(),
        )
    }
}

/** What an action stands on, from its live view to its bubble. */
@Composable
private fun Modifier.actionGround(dark: Boolean) =
    if (dark) background(terminalGround()) else background(T.Color.Surface.content()).background(T.Color.Surface.code())

@Composable
private fun actionInk(dark: Boolean) = if (dark) T.Color.Text.terminal() else T.Color.Text.primary()

@Composable
private fun LiveView(calls: List<ActivityEntry>, dark: Boolean, activity: TurnActivity) {
    val one = calls.singleOrNull()
    val ink = actionInk(dark)
    val shape = RoundedCornerShape(T.Radius.sm)
    val edge = if (dark) Modifier else Modifier.border(HAIRLINE, T.Color.Line.separator(), shape)
    Column(Modifier.fillMaxSize().clip(shape).actionGround(dark).then(edge).padding(start = T.Space.md, end = T.Space.md, top = T.Space.sm, bottom = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Symbol(symbolOf(calls.first().kind, calls.first().name), tint = ink, size = 15.dp)
            Text(
                if (one == null) TurnWords.batch(calls) else if (dark) "Terminal" else RequestContent.visible(TurnWords.label(one)), Modifier.weight(1f), color = ink, maxLines = 1,
                overflow = TextOverflow.MiddleEllipsis, style = TypeRole.Footnote.style(T.FontWeight.semibold),
            )
            val now = secondsNow(one?.state == ToolRowState.RUNNING)
            val state = one?.let { call -> TurnWords.runningTime(call, activity, now)?.let { "running for $it" } ?: call.state?.word }
            if (state != null) Text(
                state, maxLines = 1, color = if (one.state == ToolRowState.FAILED) (if (dark) T.Color.Text.terminalFailed() else T.Color.Accent.destructive()) else ink.copy(alpha = 0.7f),
                style = TypeRole.Footnote.style().steady(),
            )
        }
        if (one == null) {
            val names = calls.map { it.text.ifEmpty { TurnWords.name(it) } }
            Text(
                RequestContent.visible((names.take(5) + if (names.size > 5) listOf("and ${names.size - 5} more") else emptyList()).joinToString("\n")), color = ink, style = monoText(),
                overflow = TextOverflow.Ellipsis,
            )
            return@Column
        }
        if (dark) Text(command(RequestContent.visible(one.text)), maxLines = 2, overflow = TextOverflow.Ellipsis, style = monoText())
        if (one.detail.isNotEmpty()) Text(
            RequestContent.visible(one.detail), Modifier.weight(1f, fill = false), color = ink, maxLines = 5, overflow = if (dark) TextOverflow.StartEllipsis else TextOverflow.Ellipsis,
            style = monoText(),
        )
    }
}

private val ToolRowState.word
    get() = when (this) {
        ToolRowState.RUNNING -> "running"
        ToolRowState.WAITING_FOR_APPROVAL -> "waiting for you"
        ToolRowState.FAILED -> "failed"
        ToolRowState.DENIED -> "denied"
        ToolRowState.NOT_RUN -> "not run"
        ToolRowState.SUCCEEDED -> null
    }

/** One sentence in a slot of two lines; the next one takes its place. */
@Composable
private fun Narration(text: AnnotatedString, modifier: Modifier) {
    val (rise, leave) = with(LocalDensity.current) { Moves.NarrationLine.narrationNewOffsetY.start.dp.roundToPx() to Moves.NarrationLine.narrationOldOffsetY.end.dp.roundToPx() }
    AnimatedContent(
        text, modifier, label = "narration",
        transitionSpec = {
            fadeIn(Moves.NarrationLine.narrationNewOpacity.spec()) + slideInVertically(Moves.NarrationLine.narrationNewOffsetY.spec()) { rise } togetherWith
                fadeOut(Moves.NarrationLine.narrationOldOpacity.spec()) + slideOutVertically(Moves.NarrationLine.narrationOldOffsetY.spec()) { leave }
        },
    ) { Text(it, Modifier.fillMaxSize(), color = T.Color.Text.primary(), maxLines = 2, overflow = TextOverflow.Ellipsis, style = TypeRole.Row.style()) }
}
