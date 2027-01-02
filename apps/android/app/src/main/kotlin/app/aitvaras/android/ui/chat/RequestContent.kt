package app.aitvaras.android.ui.chat

import androidx.annotation.DrawableRes
import app.aitvaras.android.R
import app.aitvaras.android.session.ToolNames
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener
import uniffi.aitvaras_viewmodels.PublishView
import uniffi.aitvaras_viewmodels.ServerAskView

/**
 * What an approval card says, read from a tool's name and input. Everything
 * in the input shows somewhere on the card: the user decides about all of it.
 * The same rules as the Mac's `RequestContent`.
 */
data class RequestContent(
    @param:DrawableRes val symbol: Int,
    val title: String,
    /** One secondary line: what it is about, such as the file. */
    val reason: String? = null,
    /** The whole command, in its terminal. */
    val command: String? = null,
    /** The rest of the input, in mono. */
    val detail: String? = null,
    val warnings: List<String> = emptyList(),
    /** Dangerous even without a warning. */
    val alwaysRisky: Boolean = false,
    /** Why the Auto reviewer stopped this call (D33). */
    val stopped: String? = null,
    /** Why the reviewer couldn't judge this call at all, such as one too long for it: a note, not a risk. */
    val unreviewed: String? = null,
    /**
     * What the button that remembers the answer says. For a command with
     * hosts of its own it opens the hosts, and later commands still ask.
     */
    val always: String = "Always allow in this project",
    /** The one command it would store instead, exactly as it is stored (#543). The card shows it whole. */
    val alwaysCommand: String? = null,
    /** Why the agent wants to run a command, in its own words. A claim: the card marks it as one (D19). */
    val said: String? = null,
    /** What goes out in the user's name: each text whole, with where it belongs, such as a line of a file. */
    val texts: List<Pair<String, String>> = emptyList(),
    /** The card about the user's servers, for its answers. */
    val server: ServerAskView? = null,
) {
    /** A comment, a review or a push, in the core's words instead of the input's. */
    fun publishing(publish: PublishView?, title: String): RequestContent = if (publish == null) this else copy(
        symbol = if (publish.pushes) R.drawable.sym_arrow_upward else R.drawable.sym_chat_bubble,
        title = visible(title), reason = visible(publish.place), detail = null,
        texts = publish.texts.map { visible(it.label) to visible(it.text) },
    )

    /** One of the user's servers, or one command there (D42), in the core's words instead of the input's. */
    fun onServer(server: ServerAskView?, title: String): RequestContent = if (server == null) this else copy(
        symbol = if (server.confirm?.warns == true) R.drawable.sym_warning else R.drawable.sym_dns, title = visible(title), reason = visible(server.place).ifEmpty { null }, said = null,
        command = server.command?.let(::visible), detail = null,
        texts = server.lines.map { visible(it.label) to visible(it.text) } +
            listOfNotNull(
                server.reason?.let { SERVER_REASON to visible(it) },
                server.keys.takeIf { it.isNotEmpty() }?.let { keys -> keysTitle(server) to keys.joinToString("\n", transform = ::visible) },
            ),
        alwaysRisky = server.confirm?.warns == true, server = server,
    )

    /** The command and the reason as the card shows them. */
    fun shown(all: Boolean): Pair<String?, String?> =
        if (all) command to said else command?.let { cut(it, MOST_OF_COMMAND) ?: it } to said?.let { cut(it, MOST_OF_REASON) ?: it }

    /** What the button that shows the rest says; null when nothing is cut. */
    val more: String?
        get() {
            if (shown(all = false) == (command to said)) return null
            val lines = command?.split('\n')?.size ?: 0
            return if (lines > MOST_LINES) "Show all $lines lines" else "Show all"
        }

    /** The same request, whose "Always allow" stores only [command]. */
    fun allowing(command: String?): RequestContent {
        val shown = visible(command ?: return this)
        return copy(alwaysCommand = shown, always = if (shown.length > LONGEST_ON_BUTTON) "Always allow this command" else "Always allow $shown")
    }

    /** The answer holds for the whole chat: whether it may use sensitive memories although it has web access. */
    fun forChat(whole: Boolean) = if (whole) copy(symbol = R.drawable.sym_lock) else this

    val risky get() = alwaysRisky || warnings.isNotEmpty() || stopped != null

    companion object {
        /** Over the agent's reason on a server's card: nobody has checked it (D19). */
        const val SERVER_REASON = "Why, in the agent's words, not checked"

        private fun keysTitle(server: ServerAskView) = when {
            server.confirm?.warns == true -> "The key now"
            server.asks.size > 1 -> "The servers' keys"
            else -> "The server's key"
        }

        /** How much of a command and of a reason shows before Show all. */
        private const val MOST_LINES = 3
        private const val MOST_OF_COMMAND = 200
        private const val MOST_OF_REASON = 160

        /** The start of a longer text; null when it shows whole. */
        private fun cut(text: String, most: Int): String? {
            val lines = text.split('\n').take(MOST_LINES).joinToString("\n")
            val start = if (lines.codePointCount(0, lines.length) > most) lines.substring(0, lines.offsetByCodePoints(0, most)) else lines
            return if (start.length < text.length) start.trimEnd() + "…" else null
        }

        /** Line breaks and other gaps become one space, so a reason can't set itself apart from the card. */
        private fun oneLine(text: String): String? =
            text.split(Regex("[\\s\\p{Z}\u0085]+")).filter { it.isNotEmpty() }.joinToString(" ").ifEmpty { null }?.let(::visible)

        /** What the list can't promise; Settings says it too. */
        const val LIST_NOTE = "It can still do anything the sandbox allows: the agent can change the files it runs."

        /** The longest command a button names itself. */
        private const val LONGEST_ON_BUTTON = 32

        private const val OUTSIDE_TITLE = "Run a command outside the sandbox"

        /** Tools whose `command` is a shell line. */
        internal val shells = setOf("bash", "monitor", "shell", "commandexecution")

        /**
         * The tool that leaves the sandbox: by its name, as the agents call
         * it, and by its title, which is all the Activity screen knows.
         */
        internal val outsideTools = setOf("run_outside_sandbox", "mcp__aitvaras__run_outside_sandbox", OUTSIDE_TITLE)

        /**
         * [title] names the tool when nothing better is known; [detail] is
         * its input as JSON, which can be cut off at the end. [hosts]: what
         * this one command would reach, and [command]: that it is a shell
         * command, as the core says.
         */
        fun of(
            tool: String, summary: String, detail: String, warnings: List<String>, blocked: String? = null, title: String? = null,
            hosts: List<String> = emptyList(), command: Boolean = false,
        ): RequestContent {
            val plain = withoutAgent(tool)
            val name = plainName(plain)
            val outside = plain in outsideTools
            val withHosts = hosts.isNotEmpty()
            val lower = plain.lowercase()
            val input = parse(detail)
            val stopped = blocked?.let(::visible)?.takeIf { it.isNotEmpty() }

            val line = if (outside || withHosts || command || lower in shells) input?.let { commandLine(it["command"] ?: it["cmd"]) } else null
            if (input != null && line != null) {
                val rest = input.toMutableMap()
                rest.remove("command")
                // Both keys at once is odd: the second one stays in the detail.
                if (line == commandLine(rest["cmd"])) rest.remove("cmd")
                var said: String? = null
                for (key in listOf("reason", "description")) {
                    val text = rest[key] as? String
                    if (said == null && text != null) {
                        said = oneLine(text) ?: continue
                        rest.remove(key)
                    }
                }
                return RequestContent(
                    symbol = if (outside) R.drawable.sym_gpp_maybe else if (withHosts) R.drawable.sym_language else R.drawable.sym_terminal,
                    title = if (outside) OUTSIDE_TITLE else if (withHosts || lower !in shells) plain else "Run a command",
                    said = said, command = visible(line), detail = lines(rest), warnings = warnings,
                    alwaysRisky = outside, stopped = stopped,
                    always = when (hosts.size) {
                        0 -> "Always allow in this project"
                        1 -> "Always allow this host"
                        else -> "Always allow these hosts"
                    },
                )
            }

            val names = input != null && (input["file_path"] is String || input["path"] is String)
            val (symbol, heading) = when {
                outside -> R.drawable.sym_gpp_maybe to OUTSIDE_TITLE
                lower == "webfetch" && input?.get("url") is String -> R.drawable.sym_language to "Open a web page"
                names && lower == "write" -> R.drawable.sym_edit to "Write a file"
                names && lower in setOf("edit", "multiedit", "notebookedit") -> R.drawable.sym_edit to "Edit a file"
                names && lower == "read" -> R.drawable.sym_description to "Read a file"
                // A connected tool always shows its own name.
                else -> R.drawable.sym_extension to if (name == plain && title != null) title else "Use $name"
            }
            val reason = summary.takeIf { it.isNotEmpty() && it != plain }?.let(::visible)
            val shown = if (input != null) lines(input) else detail.takeIf { it != "" && it != "null" }?.let(::visible)
            return RequestContent(
                symbol, heading, reason,
                // Without its details, the summary is all there is.
                detail = shown.takeIf { it != reason }, warnings = warnings, alwaysRisky = outside, stopped = stopped,
            )
        }

        private val gatewayCommands = setOf("mcp__aitvaras__run_with_hosts", "mcp__aitvaras__run_with_ports", "mcp__aitvaras__aitvaras_server")

        /** Whether [tool] runs a command, as an agent calls it. */
        fun runsCommand(tool: String) = tool.lowercase() in shells || tool in outsideTools || tool in gatewayCommands

        /** The Activity screen's titles say who asks: "Bash (Claude Code)". */
        private fun withoutAgent(title: String) = title.removeSuffix(" (Claude Code)").removeSuffix(" (Codex)")

        /** "mcp__calendar__add_event" is "add_event (calendar)". */
        fun plainName(tool: String): String = ToolNames.plain(tool)

        /** A command as one shell line; arguments with spaces are quoted so that their borders can be seen. */
        fun commandLine(value: Any?): String? = when (value) {
            is String -> value.ifEmpty { null }
            is JSONArray -> List(value.length()) { value.get(it) as? String ?: return null }
                .takeIf { it.isNotEmpty() }
                ?.joinToString(" ") { argument ->
                    val plain = argument.isNotEmpty() && argument.none { it.isWhitespace() || it in "'\"\\$`|&;<>()*?" }
                    if (plain) argument else "'" + argument.replace("'", "'\\''") + "'"
                }
            else -> null
        }

        /**
         * The input's keys, or null when it isn't one whole JSON object.
         * Android's parser stops after the object; text behind it would
         * otherwise go unseen.
         */
        private fun parse(detail: String): Map<String, Any>? = try {
            val tokens = JSONTokener(detail)
            val value = tokens.nextValue()
            if (value is JSONObject && tokens.nextClean() == '\u0000') value.keys().asSequence().associateWith { value.get(it) } else null
        } catch (_: JSONException) {
            null
        }

        private fun lines(input: Map<String, Any>): String? =
            input.toSortedMap().map { (key, value) -> "$key: ${text(value)}" }.joinToString("\n").ifEmpty { null }?.let(::visible)

        private fun text(value: Any): String = when (value) {
            is JSONObject -> value.toString().replace("\\/", "/")
            is JSONArray -> value.toString().replace("\\/", "/")
            else -> value.toString()
        }

        /**
         * Invisible characters spelled out: a direction override or a
         * control character could make a command read as another one.
         */
        fun visible(text: String): String = buildString {
            text.codePoints().forEach { point ->
                val hidden = when (Character.getType(point).toByte()) {
                    Character.CONTROL -> point != '\n'.code && point != '\t'.code
                    Character.FORMAT, Character.LINE_SEPARATOR, Character.PARAGRAPH_SEPARATOR, Character.PRIVATE_USE, Character.SURROGATE -> true
                    else -> false
                }
                if (hidden) append("⟨U+%04X⟩".format(point)) else appendCodePoint(point)
            }
        }
    }
}
