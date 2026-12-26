package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.ChatMode

/** What the app says about local models (local-models.md, "Warnings"). It only informs: no message and no running turn waits for it. */
object LocalModelWarnings {
    const val FIRST = "Models can follow instructions hidden in web pages, mails and files, and weaker ones do it more often."

    /** The permanent line at a mode. Ask has none. */
    fun line(mode: ChatMode, outside: Boolean): String? = when (mode) {
        ChatMode.ASK -> null
        ChatMode.AUTO -> "Asks more here, such as before commands you haven’t allowed. Text it reads can mislead it."
        ChatMode.FULL_ACCESS -> if (outside) "No sandbox limits it. Text it reads can mislead it." else "Only the sandbox limits it. Text it reads can mislead it."
    }

    /** What is asked before a mode changes. */
    enum class Question(val title: String) { FullAccess("Use Full access?"), LeaveSandbox("Let this chat leave the sandbox?") }

    /** [device] is the one that runs the chat. */
    fun message(question: Question, device: String): String = when (question) {
        Question.FullAccess -> "The chat stops asking before it runs commands, edits files or uses tools. $FIRST The sandbox stays on."
        Question.LeaveSandbox ->
            "It can then read, change and delete everything your account can on $device, other projects and saved logins included, " +
                "and send it anywhere, without asking. This ends with Full access."
    }
}
