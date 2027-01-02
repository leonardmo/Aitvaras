package app.aitvaras.android.ui.chat

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.focusTarget
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.Clipboard
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import app.aitvaras.android.R
import app.aitvaras.android.session.CommandPanel
import app.aitvaras.android.session.Commands
import app.aitvaras.android.session.TerminalHead
import app.aitvaras.android.session.TerminalOutput
import app.aitvaras.android.ui.AitvarasButton
import app.aitvaras.android.ui.Ask
import app.aitvaras.android.ui.AskText
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.DotState
import app.aitvaras.android.ui.ErrorBar
import app.aitvaras.android.ui.IconAction
import app.aitvaras.android.ui.LocalUserIsHere
import app.aitvaras.android.ui.MenuRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.StateDot
import app.aitvaras.android.ui.Symbol
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import uniffi.aitvaras_viewmodels.CommandRow
import uniffi.aitvaras_viewmodels.TerminalColor
import uniffi.aitvaras_viewmodels.TerminalCursor
import uniffi.aitvaras_viewmodels.TerminalInput
import uniffi.aitvaras_viewmodels.TerminalKey
import uniffi.aitvaras_viewmodels.TerminalLine
import uniffi.aitvaras_viewmodels.TerminalStyle

/** A chat's terminal over the whole screen (android.md, "Terminal"): the question before a command runs, or the command with its output. */
@Composable
fun TerminalPage(commands: Commands, chat: String, panel: CommandPanel) {
    val close = { commands.close(chat) }
    val page = remember { FocusRequester() }
    LaunchedEffect(panel) { page.requestFocus() }
    CompositionLocalProvider(LocalTerminalFocus provides page) {
        Box(
            // With a connected keyboard Back would only leave the field or the button.
            Modifier.onKeyEvent {
                if (it.key != Key.Back) return@onKeyEvent false
                if (it.type == KeyEventType.KeyUp) close()
                true
            }.focusRequester(page).focusTarget(),
        ) { Panel(commands, chat, panel, close) }
    }
}

/** The page itself. It has the focus whenever the output doesn't: Tab goes on from there, and a stray Return presses nothing. */
private val LocalTerminalFocus = staticCompositionLocalOf<FocusRequester?> { null }

/** For a button that starts a command: only a tap does (terminal-panel.md). */
private val NO_KEYS = Modifier.focusProperties { canFocus = false }

@Composable
private fun Panel(commands: Commands, chat: String, panel: CommandPanel, close: () -> Unit) {
    when (panel) {
        is CommandPanel.Asks -> TerminalFrame(
            TerminalHead.asks(panel.warnings.isNotEmpty()), panel.command.command, commands.device, panel.folder, panel.warnings, close = close, run = { commands.confirm(chat) },
        )
        is CommandPanel.Failed -> TerminalFrame(TerminalHead.failed(panel.reason), panel.command.command, commands.device, close = close, again = { commands.runAgain(chat) })
        // The row may come a moment after the start.
        is CommandPanel.Run -> commands.row(panel.id)?.let {
            // Each command has its own page: no key and no paste of one goes to another.
            key(it.id) { RunningPage(commands, it, close) }
        } ?: Box(Modifier.fillMaxSize().background(T.Color.Surface.content()).pointerInput(Unit) { detectTapGestures {} })
    }
}

@Composable
private fun RunningPage(commands: Commands, row: CommandRow, close: () -> Unit) {
    val output = remember(row.id) { commands.output(row.id) }
    DisposableEffect(output) { onDispose { output?.let { CoroutineScope(Dispatchers.Main).launch { it.close() } } } }
    var paste by remember(row.id) { mutableStateOf<String?>(null) }
    var picks by remember { mutableStateOf(false) }
    val others = commands.of(row.chat)
    TerminalFrame(
        commands.head(row), row.command, commands.device, row.folder, time = row.startedMs to row.endedMs, sent = output?.sent == true, close = close,
        pick = { picks = true }.takeIf { others.size > 1 }, stop = { commands.stop(row) }, again = { commands.runAgain(row.chat) }, send = { output?.let { commands.send(row, it.sending()) } },
    ) {
        if (output != null) TerminalText(
            output, "Output of ${row.command}", row.running && commands.reachable, takesFocus = { commands.takeFocus(row.id) }, send = { commands.type(row.id, it) },
            resized = { columns, rows -> commands.resize(row.id, columns, rows) },
        ) { paste = it }
    }
    paste?.let { text ->
        Ask("Paste ${lineCount(text)} lines?", { paste = null }, confirm = {
            AitvarasButton("Paste", kind = ButtonKind.Primary) {
                paste = null
                commands.type(row.id, TerminalInput.Paste(text))
            }
        }) { AskText("The command gets each line as if you pressed Return after it.") }
    }
    if (picks) Sheet("Commands of this chat", { picks = false }) {
        Column { for (other in others) MenuRow("${oneLine(other.command)}: ${commands.head(other).title}", if (other.id == row.id) R.drawable.sym_check else R.drawable.sym_terminal) {
            picks = false
            commands.open(other)
        } }
    }
}

/**
 * The page's look, apart from where its content comes from. While the keyboard is up, only the head, the output and the keys show,
 * and on a phone held sideways not even the head: the output would have no room.
 */
@Composable
internal fun TerminalFrame(
    head: TerminalHead, command: String, device: String, folder: String? = null, warnings: List<String> = emptyList(), time: Pair<ULong, ULong?>? = null, sent: Boolean = false,
    typing: Boolean = WindowInsets.ime.getBottom(LocalDensity.current) > 0, close: () -> Unit, pick: (() -> Unit)? = null, run: () -> Unit = {}, stop: () -> Unit = {},
    again: () -> Unit = {}, send: () -> Unit = {}, output: (@Composable () -> Unit)? = null,
) {
    val asks = head.foot == TerminalHead.Foot.Confirm
    val stops = head.foot == TerminalHead.Foot.Stop || head.foot == TerminalHead.Foot.Stopping
    Column(
        // Nothing under it can be pressed through it.
        Modifier.fillMaxSize().background(T.Color.Surface.content()).pointerInput(Unit) { detectTapGestures {} }.semantics { paneTitle = "Terminal" }
            .windowInsetsPadding(WindowInsets.safeDrawing).padding(horizontal = T.Space.md, vertical = T.Space.xs),
        verticalArrangement = Arrangement.spacedBy(T.Space.sm),
    ) {
        ErrorBar(Modifier.fillMaxWidth())
        val ink = if (head.risky) T.Color.Risk.text() else T.Color.Text.primary()
        if (!typing || LocalConfiguration.current.screenHeightDp >= LOW_DP) Row(horizontalArrangement = Arrangement.spacedBy(T.Space.sm), verticalAlignment = Alignment.CenterVertically) {
            Mark(head.mark, ink)
            Row(
                Modifier.weight(1f).clip(RoundedCornerShape(T.Radius.smTouch))
                    .then(if (pick == null) Modifier else Modifier.clickable(onClickLabel = "The commands of this chat", role = Role.DropdownList, onClick = pick)).heightIn(min = T.Control.touch),
                horizontalArrangement = Arrangement.spacedBy(T.Space.xs), verticalAlignment = Alignment.CenterVertically,
            ) {
                // Its end is read aloud, new lines aren't.
                Text(head.title, Modifier.weight(1f, fill = false).semantics { heading(); liveRegion = LiveRegionMode.Polite }, color = ink, style = TypeRole.Body.style(T.FontWeight.semibold))
                if (pick != null) Symbol(R.drawable.sym_expand_more, tint = T.Color.Text.secondary(), size = T.Icon.frameMd)
            }
            if (time != null) Clock(time.first, time.second)
            if (typing && stops) AitvarasButton("Stop", small = true, enabled = head.foot == TerminalHead.Foot.Stop, onClick = stop)
            IconAction(R.drawable.sym_close, "Close the terminal", onClick = close)
        }
        if (!typing) {
            val lines = @Composable { Text(command(command), Modifier.fillMaxWidth().padding(T.Space.md), style = monoText()) }
            val scroll = rememberScrollState()
            Box(
                // While it runs, the output has the room.
                (if (asks) Modifier.weight(1f, fill = false) else Modifier.heightIn(max = with(LocalDensity.current) { monoText().lineHeight.toDp() } * 4 + T.Space.md * 2)).fillMaxWidth().clip(WELL).background(T.Color.Surface.terminal()).verticalScroll(scroll),
            ) { SelectionContainer { lines() } }
            Text(place(device, folder), color = T.Color.Text.secondary(), style = TypeRole.Caption.style())
            Warnings(warnings)
        }
        Box(if (asks && output == null) Modifier else Modifier.weight(1f)) { output?.invoke() }
        if (!typing) Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(T.Space.sm, Alignment.End)) {
            val sendButton = @Composable { kind: ButtonKind -> AitvarasButton(if (sent) "Sent" else "Send to Chat", kind = kind, enabled = !sent, onClick = send) }
            val againButton = @Composable { AitvarasButton("Run Again", NO_KEYS, onClick = again) }
            when (head.foot) {
                TerminalHead.Foot.Confirm -> {
                    AitvarasButton("Cancel", onClick = close)
                    AitvarasButton("Run", NO_KEYS, kind = ButtonKind.Primary, onClick = run)
                }
                TerminalHead.Foot.Stop, TerminalHead.Foot.Stopping -> {
                    // Nothing but Stop can be kept for a device that doesn't answer.
                    if (head.mark != TerminalHead.Mark.Away) sendButton(ButtonKind.Plain)
                    AitvarasButton("Stop", enabled = head.foot == TerminalHead.Foot.Stop, onClick = stop)
                }
                TerminalHead.Foot.Again -> againButton()
                TerminalHead.Foot.Ended -> {
                    againButton()
                    sendButton(ButtonKind.Primary)
                }
            }
        }
    }
}

private val WELL = RoundedCornerShape(T.Radius.smTouch)

/** Lower than any phone held upright, higher than one held sideways. */
private const val LOW_DP = 480

internal fun place(device: String, folder: String?) = "On $device" + (folder?.let { ", in the folder $it" } ?: "") + ". With your rights there, outside the sandbox."

internal fun oneLine(command: String): String {
    val line = command.lineSequence().first { it.isNotBlank() }
    return if (line.length > 40 || line.length < command.length) line.take(40) + "…" else line
}

@Composable
private fun Mark(mark: TerminalHead.Mark, ink: Color) = Box(Modifier.size(T.Space.s2xl), contentAlignment = Alignment.Center) {
    when (mark) {
        TerminalHead.Mark.Terminal -> Symbol(R.drawable.sym_terminal, tint = ink)
        TerminalHead.Mark.Warning -> Symbol(R.drawable.sym_gpp_maybe, tint = ink)
        TerminalHead.Mark.Check -> Symbol(R.drawable.sym_check, tint = ink)
        TerminalHead.Mark.Away -> Symbol(R.drawable.sym_wifi_off, tint = ink)
        TerminalHead.Mark.Running -> StateDot(DotState.Running)
        TerminalHead.Mark.Failed -> StateDot(DotState.Failed)
        TerminalHead.Mark.Stopped -> StateDot(DotState.Stopped)
    }
}

/** How long it runs, or ran: "0:08", "1:02:10". */
@Composable
private fun Clock(started: ULong, ended: ULong?) {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    if (ended == null) LaunchedEffect(started) {
        while (true) {
            now = System.currentTimeMillis()
            delay(1_000)
        }
    }
    Text(clock(((ended?.toLong() ?: now) - started.toLong()) / 1_000), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style().copy(fontFeatureSettings = "tnum"))
}

internal fun clock(seconds: Long): String {
    val s = seconds.coerceAtLeast(0)
    val end = "%02d".format(s % 60)
    return if (s < 3_600) "${s / 60}:$end" else "${s / 3_600}:%02d:$end".format(s / 60 % 60)
}

internal fun lineCount(text: String) = text.trim('\n', '\r').lines().size

/** The output, which follows its end until the user scrolls back, and the keys below it. */
@Composable
private fun TerminalText(
    output: TerminalOutput, label: String, takesKeys: Boolean, takesFocus: () -> Boolean, send: (TerminalInput) -> Unit, resized: (Int, Int) -> Unit, askPaste: (String) -> Unit,
) {
    val here = LocalUserIsHere.current
    var follows by remember(output) { mutableStateOf(true) }
    var view by remember { mutableStateOf<TerminalKeyView?>(null) }
    var focused by remember { mutableStateOf(false) }
    val give = { input: TerminalInput ->
        here()
        follows = true
        send(input)
    }
    val put = { text: String ->
        // One line stays unsent until the user presses Enter.
        if (output.takesPaste) give(TerminalInput.Paste(text)) else if (lineCount(text) > 1) askPaste(text) else give(TerminalInput.Paste(text.trim('\n', '\r')))
    }
    val keys = remember(output) { TerminalKeys(put, give) }
    val page = LocalTerminalFocus.current
    LaunchedEffect(view, takesKeys) {
        val shown = view ?: return@LaunchedEffect
        shown.keys = keys.takeIf { takesKeys }
        if (takesKeys && takesFocus()) shown.showKeyboard() else if (!takesKeys && focused) {
            shown.hideKeyboard()
            // Left to Android, the focus goes to some button, and the next Return presses it.
            page?.requestFocus()
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(T.Space.xs)) {
        Box(Modifier.weight(1f).fillMaxWidth().clip(WELL).background(T.Color.Surface.terminal())) {
            // Android takes the focus, and with it the keyboard, from a view without a size.
            AndroidView({ TerminalKeyView(it).also { made -> view = made; made.focusChanged = { on -> focused = on } } }, Modifier.requiredSize(T.Space.xxs))
            OutputLines(output, label, follows, { follows = it }, focused && takesKeys, resized) { if (takesKeys) view?.showKeyboard() }
        }
        if (takesKeys) KeyRow(keys) {
            put(pasted(it) ?: return@KeyRow)
        }
    }
}

private fun pasted(context: Context): String? {
    val clip = context.getSystemService(ClipboardManager::class.java).primaryClip ?: return null
    return if (clip.itemCount == 0) null else clip.getItemAt(0).coerceToText(context)?.toString()?.takeIf { it.isNotEmpty() }
}

/** The keys a phone's keyboard doesn't have. Ctrl holds for the next key. */
@Composable
internal fun KeyRow(keys: TerminalKeys, paste: (Context) -> Unit) = BoxWithConstraints(Modifier.fillMaxWidth()) {
    val context = androidx.compose.ui.platform.LocalContext.current
    // Whole pixels, or the last key is cut off.
    val width = with(LocalDensity.current) { ((constraints.maxWidth - T.Space.xs.roundToPx() * 7) / 8).toDp() }
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(T.Space.xs)) {
        val word = @Composable { text: String -> Text(text, color = T.Color.Text.primary(), maxLines = 1, softWrap = false, style = TypeRole.Footnote.style(T.FontWeight.medium)) }
        val cell = Modifier.widthIn(min = width).heightIn(min = T.Control.touch).clip(WELL)
        val key = @Composable { label: String, press: () -> Unit, content: @Composable () -> Unit ->
            Box(cell.background(T.Color.Fill.secondary()).clickable(role = Role.Button, onClick = press).semantics { contentDescription = label }, contentAlignment = Alignment.Center) { content() }
        }
        key("Escape", { keys.key(TerminalKey.ESCAPE) }) { word("Esc") }
        key("Tab", { keys.key(TerminalKey.TAB) }) { word("Tab") }
        val held = keys.control
        Box(
            cell.background(if (held) T.Color.Surface.selection() else T.Color.Fill.secondary()).toggleable(held, role = Role.Checkbox) { keys.control = it }.semantics { contentDescription = "Control" },
            contentAlignment = Alignment.Center,
        ) { word("Ctrl") }
        for ((label, symbol, to) in ARROWS) key(label, { keys.key(to) }) { Symbol(symbol) }
        key("Paste", { paste(context) }) { word("Paste") }
    }
}

private val ARROWS = listOf(
    Triple("Left", R.drawable.sym_chevron_left, TerminalKey.LEFT), Triple("Down", R.drawable.sym_expand_more, TerminalKey.DOWN),
    Triple("Up", R.drawable.sym_expand_less, TerminalKey.UP), Triple("Right", R.drawable.sym_chevron_right, TerminalKey.RIGHT),
)

@Composable
internal fun OutputLines(output: TerminalOutput, label: String, follows: Boolean, follow: (Boolean) -> Unit, focused: Boolean, resized: (Int, Int) -> Unit, tapped: () -> Unit) {
    val style = monoText()
    val measurer = rememberTextMeasurer()
    val cell = remember(style, LocalDensity.current) { measurer.measure("0".repeat(20), style).size.let { Size(it.width / 20f, it.height.toFloat()) } }
    val list = rememberLazyListState()
    val edge = with(LocalDensity.current) { T.Space.sm.roundToPx() }
    var room by remember { mutableStateOf(IntSize.Zero) }
    LaunchedEffect(output, cell) {
        // The keyboard and a turn of the phone change it in many small steps.
        snapshotFlow { room }.collectLatest { size ->
            delay(RESIZE_MS)
            val columns = ((size.width - 2 * edge) / cell.width).toInt()
            val rows = ((size.height - 2 * edge) / cell.height).toInt()
            if (columns > 0 && rows > 0) resized(columns, rows)
        }
    }
    LaunchedEffect(list) {
        snapshotFlow { list.isScrollInProgress to (list.firstVisibleItemIndex == 0 && list.firstVisibleItemScrollOffset < cell.height) }.collect { (scrolls, atEnd) -> if (scrolls) follow(atEnd) }
    }
    val lines = output.lines
    LaunchedEffect(lines, follows, room) { if (follows && !list.isScrollInProgress) list.scrollToItem(0) }
    val clipboard = LocalClipboard.current
    androidx.compose.runtime.CompositionLocalProvider(LocalClipboard provides remember(clipboard) { JoinedLines(clipboard) }) {
        SelectionContainer(Modifier.fillMaxSize().onSizeChanged { room = it }) {
            LazyColumn(
                Modifier.fillMaxSize().semantics { contentDescription = label; isTraversalGroup = true }.pointerInput(tapped) { detectTapGestures { tapped() } },
                list, contentPadding = PaddingValues(T.Space.sm), reverseLayout = true, verticalArrangement = Arrangement.Top,
            ) {
                // By the number a line has in the whole output, which stays when older lines go.
                val last = output.first + lines.size.toULong() - 1uL
                itemsIndexed(lines.asReversed(), key = { index, _ -> (last - index.toULong()).toLong() }) { index, line ->
                    OutputLine(line, output.cursor?.takeIf { it.line == last - index.toULong() }, cell, focused)
                }
            }
        }
    }
}

@Composable
private fun OutputLine(line: TerminalLine, cursor: TerminalCursor?, cell: Size, focused: Boolean) {
    val text = remember(line) { TerminalLook.text(line) }
    val caret = T.Color.Text.terminalCommand()
    var laid by remember { mutableStateOf<TextLayoutResult?>(null) }
    Text(
        text,
        Modifier.fillMaxWidth().then(if (cursor == null) Modifier else Modifier.drawWithContent {
            drawContent()
            val layout = laid ?: return@drawWithContent
            val (index, columns) = TerminalLook.place(text.text, cursor.column.toInt())
            val box = layout.getCursorRect(index.coerceAtMost(layout.layoutInput.text.length))
            // Beyond the text there is nothing to measure.
            val from = Offset(box.left + (cursor.column.toInt() - columns).coerceAtLeast(0) * cell.width, box.top)
            if (focused) drawRect(caret, from, cell, alpha = T.Color.terminalDim.light) else drawRect(caret, from, cell, style = Stroke(T.Space.xxs.toPx()))
        }),
        color = T.Color.Text.terminal(), style = monoText(), onTextLayout = { laid = it },
    )
}

private const val RESIZE_MS = 150L

/** Marks a line's real end for a copy. It takes no room and no terminal program prints it for something else. */
internal const val LINE_END = '\u2060'

/** What is copied has the line ends the program wrote, not the ones of a narrow phone. */
internal fun joined(copied: String): String {
    val end = LINE_END.toString()
    val once = copied.replace("$end\n", end).replace("\n", "")
    return once.removeSuffix(end).replace(LINE_END, '\n')
}

private class JoinedLines(private val clipboard: Clipboard) : Clipboard by clipboard {
    override suspend fun setClipEntry(clipEntry: ClipEntry?) {
        val text = clipEntry?.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text ?: return clipboard.setClipEntry(clipEntry)
        clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("Output", joined(text.toString()))))
    }
}

/** How the terminal's colors and styles look on `surface.terminal`, as on the Mac. */
internal object TerminalLook {
    private val named = with(T.Color.Terminal) {
        listOf(black, red, green, yellow, blue, magenta, cyan, white, brightBlack, brightRed, brightGreen, brightYellow, brightBlue, brightMagenta, brightCyan, brightWhite)
    }.map { it.light }

    /** The ground in light mode, the harder one to read light text on. */
    private val ground = T.Color.Surface.terminal.light
    private val plain = T.Color.Text.terminal.light

    fun color(color: TerminalColor) = when (color) {
        is TerminalColor.Named -> named[color.index.toInt() % named.size]
        is TerminalColor.Rgb -> Color(color.red.toInt(), color.green.toInt(), color.blue.toInt())
    }

    fun style(style: TerminalStyle): SpanStyle {
        var text = style.color?.let(::color)
        var back = style.background?.let(::color)
        if (style.inverse) (back ?: ground).also { back = text ?: plain; text = it }
        val shown = if (text == null && back == null) plain else readable(text ?: T.Palette.Neutral.paper, back ?: ground)
        return SpanStyle(
            color = if (style.dim) shown.copy(alpha = T.Color.terminalDim.light) else shown, background = back ?: Color.Unspecified, fontWeight = if (style.bold) FontWeight.Bold else null,
            fontStyle = if (style.italic) FontStyle.Italic else null, textDecoration = if (style.underline) TextDecoration.Underline else null,
        )
    }

    /** [color], or black or white where it could hardly be read: output can't hide text in the color of its ground. */
    fun readable(color: Color, back: Color): Color {
        if (contrast(color, back) >= 3) return color
        return if (contrast(T.Palette.Neutral.paper, back) >= contrast(T.Palette.Neutral.ink, back)) T.Palette.Neutral.paper else T.Palette.Neutral.ink
    }

    fun contrast(a: Color, b: Color): Float {
        val (x, y) = a.luminance() to b.luminance()
        return (maxOf(x, y) + 0.05f) / (minOf(x, y) + 0.05f)
    }

    fun text(line: TerminalLine): AnnotatedString = buildAnnotatedString {
        for (span in line.spans) withStyle(style(span.style)) { append(span.text) }
        if (!line.wrapped) append(LINE_END)
    }

    /** Where column [column] is in [text]: the index, and the columns before it. */
    fun place(text: String, column: Int): Pair<Int, Int> {
        var index = 0
        var columns = 0
        while (index < text.length && text[index] != LINE_END && columns < column) {
            val point = text.codePointAt(index)
            columns += width(point)
            index += Character.charCount(point)
        }
        return index to columns
    }

    /** How many columns a character takes in a terminal. */
    private fun width(point: Int) = when (point) {
        in 0x300..0x36F, 0x200D, in 0xFE00..0xFE0F -> 0
        in 0x1100..0x115F, in 0x2E80..0x303E, in 0x3041..0xA4CF, in 0xAC00..0xD7A3, in 0xF900..0xFAFF, in 0xFE30..0xFE6F, in 0xFF00..0xFF60, in 0xFFE0..0xFFE6, in 0x1F300..0x1F64F,
        in 0x1F680..0x1F6FF, in 0x1F900..0x1F9FF, in 0x20000..0x3FFFD,
        -> 2
        else -> 1
    }
}
