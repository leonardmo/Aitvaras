package app.aitvaras.android.ui.chat

import androidx.annotation.DrawableRes
import app.aitvaras.android.R
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener

/**
 * What an approval card says, read from a tool's name and input. Everything
 * in the input shows somewhere on the card: the user decides about all of it.
 * The same rules as the Mac's `RequestContent`.
 */
data class RequestContent(
    @param:DrawableRes val symbol: Int,
    val title: String,
    /** One secondary line: the agent's own reason, or the place. */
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
) {
    val risky get() = alwaysRisky || warnings.isNotEmpty() || stopped != null

    companion object {
        private const val OUTSIDE_TITLE = "Run a command outside the sandbox"

        /** How the title of a command with hosts of its own starts; they follow. */
        private const val WITH_HOSTS = "Run a command with access to "

        /** Tools whose `command` is a shell line. */
        private val shells = setOf("bash", "shell", "commandexecution")

        /**
         * The tool that leaves the sandbox: by its name, as the agents call
         * it, and by its title, which is all the Activity screen knows.
         */
        private val outsideTools = setOf("run_outside_sandbox", "mcp__aitvaras__run_outside_sandbox", OUTSIDE_TITLE)

        /**
         * [title] names the tool when nothing better is known; [detail] is
         * its input as JSON, which can be cut off at the end.
         */
        fun of(tool: String, summary: String, detail: String, warnings: List<String>, blocked: String? = null, title: String? = null): RequestContent {
            val plain = withoutAgent(tool)
            val name = plainName(plain)
            val outside = plain in outsideTools
            val hosts = plain.startsWith(WITH_HOSTS)
            val lower = plain.lowercase()
            val input = parse(detail)
            val stopped = blocked?.let(::visible)?.takeIf { it.isNotEmpty() }

            val line = if (outside || hosts || lower in shells) input?.let { commandLine(it["command"] ?: it["cmd"]) } else null
            if (input != null && line != null) {
                val rest = input.toMutableMap()
                rest.remove("command")
                // Both keys at once is odd: the second one stays in the detail.
                if (line == commandLine(rest["cmd"])) rest.remove("cmd")
                var reason: String? = null
                for (key in listOf("reason", "description")) {
                    val text = rest[key] as? String
                    if (reason == null && !text.isNullOrEmpty() && '\n' !in text) {
                        reason = visible(text)
                        rest.remove(key)
                    }
                }
                return RequestContent(
                    symbol = if (outside) R.drawable.sym_gpp_maybe else if (hosts) R.drawable.sym_language else R.drawable.sym_terminal,
                    title = if (outside) OUTSIDE_TITLE else if (hosts) plain else "Run a command",
                    reason = reason, command = visible(line), detail = lines(rest), warnings = warnings,
                    alwaysRisky = outside, stopped = stopped,
                    always = when {
                        !hosts -> "Always allow in this project"
                        ", " in plain -> "Always allow these hosts"
                        else -> "Always allow this host"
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

        /** The Activity screen's titles say who asks: "Bash (Claude Code)". */
        private fun withoutAgent(title: String) = title.removeSuffix(" (Claude Code)").removeSuffix(" (Codex)")

        /** "mcp__calendar__add_event" is "add_event (calendar)". */
        fun plainName(tool: String): String {
            val parts = tool.split("__")
            if (parts.size < 3 || parts[0] != "mcp") return tool
            return "${parts.drop(2).joinToString("__")} (${parts[1]})"
        }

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
