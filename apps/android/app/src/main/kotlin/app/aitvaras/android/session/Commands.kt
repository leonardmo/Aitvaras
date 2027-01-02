package app.aitvaras.android.session

import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.UUID
import app.aitvaras.android.ui.chats.Reach
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.aitvaras_ffi.RemoteCore
import uniffi.aitvaras_ffi.ScreenSubscription
import uniffi.aitvaras_viewmodels.CommandRow
import uniffi.aitvaras_viewmodels.CommandStart
import uniffi.aitvaras_viewmodels.CommandState
import uniffi.aitvaras_viewmodels.CommandStop
import uniffi.aitvaras_viewmodels.CommandsListener
import uniffi.aitvaras_viewmodels.RunCommand
import uniffi.aitvaras_viewmodels.TerminalCursor
import uniffi.aitvaras_viewmodels.TerminalInput
import uniffi.aitvaras_viewmodels.TerminalLine
import uniffi.aitvaras_viewmodels.TerminalListener
import uniffi.aitvaras_viewmodels.TerminalPatch

/** A command in an agent's answer that the user can run. */
data class SuggestedCommand(val chat: String, val seq: ULong, val command: String)

private val CommandRow.suggested get() = SuggestedCommand(chat, seq, command)

/** What the Run button of a code block does. */
class RunOffer(val commands: Commands, val command: SuggestedCommand)

/** What a chat's terminal shows. */
sealed interface CommandPanel {
    /** The user has to see the whole command before it runs. */
    data class Asks(val command: SuggestedCommand, val warnings: List<String>, val folder: String) : CommandPanel
    data class Failed(val command: SuggestedCommand, val reason: String) : CommandPanel
    data class Run(val id: String) : CommandPanel
}

/**
 * The commands the user runs on one paired device (D43), and the terminal each
 * of its chats shows (terminal-panel.md). Only a press of the user calls
 * [press], [confirm] and [runAgain]; nothing that arrives does.
 */
class Commands(
    private val core: RemoteCore, private val main: CoroutineScope, device: String,
    /** Tests move it. */
    private val now: () -> Long = SystemClock::elapsedRealtime, private val report: (Exception) -> Unit,
) {
    var rows by mutableStateOf<List<CommandRow>>(emptyList())
        private set
    val panels = mutableStateMapOf<String, CommandPanel>()

    /** The device's name. */
    var device by mutableStateOf(device)
        private set

    /** Off while it can't be reached: what runs there goes on. */
    var reachable by mutableStateOf(true)
        private set

    /** Stops that wait until it can be reached again. */
    private var waits by mutableStateOf<Set<String>>(emptySet())

    /** Commands that ended and whose terminal showed it. */
    private var seen by mutableStateOf<Set<String>>(emptySet())

    /** Just started: its terminal gets the keyboard. */
    private var fresh: String? = null

    /** The terminal's size in characters, for the next command's start. */
    private var size: Pair<UShort, UShort> = 48.toUShort() to 24.toUShort()
    private val starting = mutableSetOf<SuggestedCommand>()

    /** The runs whose output is on its way to the chat. */
    private val sending = mutableSetOf<String>()
    private val changed = mutableMapOf<String, Long>()

    private val subscription = core.subscribeCommands(object : CommandsListener {
        override fun onCommands(commands: List<CommandRow>) {
            main.launch { show(commands) }
        }
    })

    suspend fun close() = subscription.end()

    /** The device's name and connection now. */
    fun follow(name: String, reach: Reach) {
        device = name
        reachable = reach != Reach.OFFLINE
        // It ended what this phone started there, and says nothing more.
        if (reach != Reach.NOT_ALLOWED || rows.isEmpty()) return
        val running = rows.filter { it.running }
        show(emptyList())
        for (row in running) if (row.chat in panels) panels[row.chat] = CommandPanel.Failed(row.suggested, "$name doesn't let this phone use it any more.")
    }

    fun show(rows: List<CommandRow>) {
        val before = this.rows.associateBy { it.id }
        this.rows = rows
        val known = rows.associateBy { it.id }
        for ((chat, panel) in panels.toMap()) {
            // Only the answer to the tap got lost.
            if (panel is CommandPanel.Failed) started(panel.command, before.keys)?.let { set(chat, CommandPanel.Run(it.id)) }
            if (panel !is CommandPanel.Run) continue
            val row = known[panel.id]
            val was = before[panel.id]
            if (row == null && was != null) {
                // Its chat is gone, it made room for newer ones, or it was closed on another device.
                // When this phone last heard of it, it still ran: it may have finished meanwhile.
                if (was.running) panels[chat] = CommandPanel.Failed(was.suggested, "It's unknown how this ended: Aitvaras on $device quit, or the terminal was closed on another device.") else panels.remove(chat)
                changed[chat] = now()
            } else if (row != null && !row.running) {
                if (was?.running == true) changed[chat] = now()
                seen += row.id
            }
        }
        seen = seen intersect known.keys
        // It got the Stop, also when that didn't end it.
        waits = waits.filter { id -> known[id]?.let { it.running && it.state != CommandState.Stopping && it.state != CommandState.CantStop } == true }.toSet()
    }

    fun row(id: String) = rows.firstOrNull { it.id == id }

    /** The commands of a chat, the newest first. */
    fun of(chat: String) = rows.filter { it.chat == chat }.reversed()

    fun running(chat: String) = rows.lastOrNull { it.chat == chat && it.running }

    enum class Button { Run, Show, Again }

    /** Show: it runs, or ended without the user having seen that. */
    fun button(command: SuggestedCommand): Button {
        val row = latest(command) ?: return Button.Run
        return if (row.running || row.id !in seen) Button.Show else Button.Again
    }

    fun title(command: SuggestedCommand) = when (button(command)) {
        Button.Run -> "Run on $device"
        Button.Show -> "Show"
        Button.Again -> "Run Again"
    }

    /** The command that a tap started although no answer came. */
    private fun started(command: SuggestedCommand, known: Set<String>) = latest(command)?.takeIf { it.id !in known }

    private fun latest(command: SuggestedCommand) = rows.lastOrNull { it.suggested == command }

    /** What the terminal's head and foot say about a command. */
    fun head(row: CommandRow) = when {
        !row.running -> TerminalHead.of(row.state)
        row.id in waits -> TerminalHead(TerminalHead.Mark.Away, "Stops as soon as $device answers", TerminalHead.Foot.Stopping)
        !reachable -> TerminalHead(TerminalHead.Mark.Away, "$device can't be reached. What runs there goes on.", TerminalHead.Foot.Stop)
        else -> TerminalHead.of(row.state)
    }

    /** The button on the code block. */
    fun press(command: SuggestedCommand) {
        val row = latest(command)
        if (row != null && button(command) == Button.Show) open(row)
        // A quick command can be over before a double tap is.
        else if (settled(command.chat)) start(command, confirmed = false)
    }

    /** Run in the terminal, below the whole command. */
    fun confirm(chat: String) {
        val panel = panels[chat] as? CommandPanel.Asks ?: return
        if (settled(chat)) start(panel.command, confirmed = true)
    }

    fun runAgain(chat: String) {
        if (!settled(chat)) return
        when (val panel = panels[chat]) {
            is CommandPanel.Run -> row(panel.id)?.takeIf { !it.running }?.let { start(it.suggested, confirmed = false) }
            is CommandPanel.Failed -> start(panel.command, confirmed = false)
            is CommandPanel.Asks, null -> {}
        }
    }

    /** A press this soon after the terminal changed is the end of a double tap, or was meant for the button before. */
    private fun settled(chat: String) = changed[chat]?.let { now() - it >= GUARD_MS } ?: true

    private fun start(command: SuggestedCommand, confirmed: Boolean) {
        // One press starts it once, however fast the next one comes.
        if (!starting.add(command)) return
        val click = RunCommand(command.chat, command.seq, command.command, UUID.randomUUID().toString(), confirmed, size.first, size.second)
        val known = rows.map { it.id }.toSet()
        main.launch {
            try {
                when (val start = core.runCommand(click)) {
                    is CommandStart.Runs -> {
                        fresh = start.run
                        set(command.chat, CommandPanel.Run(start.run))
                    }
                    is CommandStart.Asks -> set(command.chat, CommandPanel.Asks(command, start.warnings, start.folder))
                }
            } catch (error: kotlinx.coroutines.CancellationException) {
                throw error
            } catch (error: Exception) {
                set(command.chat, started(command, known)?.let { CommandPanel.Run(it.id) } ?: CommandPanel.Failed(command, error.words()))
            } finally {
                starting.remove(command)
            }
        }
    }

    private fun set(chat: String, panel: CommandPanel?) {
        if (panel == null) panels.remove(chat) else panels[chat] = panel
        changed[chat] = now()
        if (panel is CommandPanel.Run && row(panel.id)?.running == false) seen += panel.id
    }

    fun open(row: CommandRow) = set(row.chat, CommandPanel.Run(row.id))

    /** Hides the terminal. What runs goes on; what ended is forgotten. */
    fun close(chat: String) {
        set(chat, null)
        for (row in of(chat)) if (!row.running && row.id in seen) runCatching { core.forgetCommand(row.id) }
    }

    /** Not by the end of a double tap on Run, which was in the same place. */
    fun stop(row: CommandRow) {
        if (settled(row.chat)) attempt { if (core.stopCommand(row.id) == CommandStop.WAITS) waits += row.id }
    }

    /** The output stays between the user and the device until this press. One meant for Stop sends nothing. */
    fun send(row: CommandRow, sent: () -> Unit) {
        // One press sends it once, however fast the next one comes.
        if (settled(row.chat) && sending.add(row.id)) attempt {
            try {
                core.sendCommandOutput(row.id)
                sent()
            } finally {
                sending -= row.id
            }
        }
    }

    private fun attempt(work: suspend () -> Unit) {
        main.launch {
            try {
                work()
            } catch (error: kotlinx.coroutines.CancellationException) {
                throw error
            } catch (error: Exception) {
                report(error)
            }
        }
    }

    /** True once after the user started it. */
    fun takeFocus(run: String) = (fresh == run).also { if (it) fresh = null }

    /** Null when it was forgotten just now; its row goes too. */
    fun output(run: String): TerminalOutput? {
        val output = TerminalOutput()
        val listener = object : TerminalListener {
            override fun onPatches(patches: List<TerminalPatch>) {
                main.launch { output.apply(patches) }
            }
        }
        output.subscription = runCatching { core.subscribeCommandOutput(run, listener) }.getOrNull() ?: return null
        return output
    }

    fun type(run: String, input: TerminalInput) {
        // Nothing typed is kept for later: it could arrive at another prompt.
        if (!reachable || row(run)?.running == false) return
        try {
            core.typeIntoCommand(run, input)
        } catch (error: Exception) {
            report(error)
        }
    }

    fun resize(run: String, columns: Int, rows: Int) {
        size = columns.toUShort() to rows.toUShort()
        if (row(run)?.running != false) runCatching { core.resizeCommand(run, size.first, size.second) }
    }

    companion object {
        const val GUARD_MS = 500L
    }
}

/** What the terminal's head and foot say (terminal-panel.md, "States"). */
data class TerminalHead(val mark: Mark, val title: String, val foot: Foot, val risky: Boolean = false) {
    enum class Mark { Terminal, Warning, Running, Failed, Stopped, Check, Away }
    enum class Foot { Confirm, Stop, Stopping, Again, Ended }

    companion object {
        fun asks(risky: Boolean) = TerminalHead(if (risky) Mark.Warning else Mark.Terminal, "Run this command?", Foot.Confirm, risky)

        fun failed(reason: String) = TerminalHead(Mark.Failed, reason, Foot.Again)

        fun of(state: CommandState) = when (state) {
            is CommandState.Running -> TerminalHead(Mark.Running, "Running", Foot.Stop)
            is CommandState.Background -> TerminalHead(Mark.Running, "Still running in the background", Foot.Stop)
            is CommandState.Stopping -> TerminalHead(Mark.Running, "Stopping", Foot.Stopping)
            is CommandState.CantStop -> TerminalHead(Mark.Failed, "Couldn't be stopped. It may run with admin rights.", Foot.Stop)
            is CommandState.Ended -> when (val code = state.code) {
                null -> TerminalHead(Mark.Failed, "Ended by a signal", Foot.Ended)
                0 -> TerminalHead(Mark.Check, "Finished", Foot.Ended)
                else -> TerminalHead(Mark.Failed, "Ended with code $code", Foot.Ended)
            }
            is CommandState.StoppedByUser -> TerminalHead(Mark.Stopped, "Stopped by you", Foot.Ended)
            is CommandState.Unreadable -> TerminalHead(Mark.Failed, "Stopped: its output couldn't be shown", Foot.Ended)
        }
    }
}

/** One command's output, kept in step with the core's patches. */
class TerminalOutput {
    /** The number of the first line. */
    var first by mutableStateOf(0uL)
        private set
    var lines by mutableStateOf<List<TerminalLine>>(emptyList())
        private set
    var cursor by mutableStateOf<TerminalCursor?>(null)
        private set

    /** The program takes a paste as one piece, so it needs no question. */
    var takesPaste by mutableStateOf(false)
        private set

    /** Sent to the chat, with nothing new since. */
    var sent by mutableStateOf(false)
        private set
    private var changes = 0
    internal var subscription: ScreenSubscription? = null

    suspend fun close() {
        subscription?.end()
        subscription = null
    }

    /** To call once what is here now was sent. Lines that came meanwhile weren't. */
    fun sending(): () -> Unit {
        val before = changes
        return { if (changes == before) sent = true }
    }

    fun apply(patches: List<TerminalPatch>) {
        var first = first
        var lines = lines
        for (patch in patches) when (patch) {
            is TerminalPatch.Reset -> {
                first = patch.first
                lines = patch.lines
                cursor = patch.cursor
                takesPaste = patch.takesPaste
                isNew()
            }
            is TerminalPatch.Lines -> if (patch.from >= first && patch.from - first <= lines.size.toULong()) {
                lines = lines.subList(0, (patch.from - first).toInt()) + patch.lines
                isNew()
            }
            is TerminalPatch.Trim -> if (patch.first > first) {
                lines = lines.drop(minOf(lines.size.toULong(), patch.first - first).toInt())
                first = patch.first
            }
            is TerminalPatch.Cursor -> cursor = patch.cursor
            is TerminalPatch.TakesPaste -> takesPaste = patch.takesPaste
        }
        this.first = first
        this.lines = lines
    }

    private fun isNew() {
        changes++
        sent = false
    }
}
