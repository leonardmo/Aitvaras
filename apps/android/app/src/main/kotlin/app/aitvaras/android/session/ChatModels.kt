package app.aitvaras.android.session

import android.content.SharedPreferences
import androidx.compose.runtime.mutableStateMapOf
import androidx.core.content.edit
import java.math.RoundingMode
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatModel
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.LocalModelState
import uniffi.aitvaras_viewmodels.SignInState

/**
 * The model a stored value means: a chat holds a model's id, a default in the settings the name its CLI offers
 * the newest of a kind under (#637), which is another model after an update.
 */
internal fun List<ChatModel>.holding(value: String): ChatModel? = firstOrNull { it.id == value } ?: firstOrNull { it.kind == value }

/** What a chat runs on is gone from its device: Send waits for another choice (docs/features/chat.md, "Model"). */
object ChatModels {
    /** No longer in its CLI's list. Without a list nobody knows. */
    fun isRetired(model: String, models: List<ChatModel>) = model.isNotEmpty() && models.isNotEmpty() && models.holding(model) == null

    /** The chat's account was removed there; an agent's first one has the agent's id. */
    fun accountGone(agent: ChatAgent?, account: String?, accounts: List<AgentAccount>) =
        agent != null && agent != ChatAgent.PI && accounts.isNotEmpty() && accounts.none { it.id == (account ?: agent.id) }

    /** Not while the device is away: no other can be picked then, and the message says so. */
    fun holdsSend(device: PairedDevice?, chat: ChatSummary?, local: (String) -> LocalModelState? = { LocalModels.of(device, ChatAgent.PI, it)?.state }): Boolean {
        val details = device?.takeIf { it.takesChats }?.details ?: return false
        if (chat == null) return false
        // Its server may only be away, which isn't gone.
        if (chat.agent == ChatAgent.PI) return local(chat.model) == LocalModelState.GONE
        return accountGone(chat.agent, chat.account, details.accounts) || isRetired(chat.model, device.models(chat.agent, chat.account))
    }

    /** Why an account can't run there; null when it can, or the device couldn't tell. */
    fun problem(state: SignInState): String? = when (state) {
        SignInState.MISSING -> "Not installed"
        SignInState.SIGNED_OUT -> "Signed out"
        SignInState.SIGNED_IN, SignInState.API_KEY, SignInState.UNKNOWN -> null
    }
}

/**
 * How large each model's context is. The CLIs don't list it; they report it with a turn, so it is known once a
 * chat ran on the model, and kept on this phone from then on.
 */
class ContextSizes(private val kept: SharedPreferences? = null) {
    private val tokens = mutableStateMapOf<String, Long>().apply { kept?.all?.forEach { (name, size) -> if (size is Long) put(name, size) } }

    /** Chats whose size is still their former model's, and how many turns have to end until it is the new one's. */
    private val waits = mutableMapOf<String, Int>()

    fun changed(chat: String, working: Boolean) {
        waits[chat] = if (working) 2 else 1
    }

    /** The CLI reports the size as a turn ends. */
    fun turnEnded(chat: String) {
        waits[chat]?.let { if (it > 1) waits[chat] = it - 1 else waits.remove(chat) }
    }

    fun of(agent: ChatAgent?, model: String): Long? = agent?.let { tokens[name(it, model)] }

    /** Nothing for the CLI's unnamed default: which model that is can change. */
    fun note(chat: String, window: ULong?, agent: ChatAgent?, model: String) {
        if (chat in waits) return
        val size = window?.toLong() ?: return
        if (size <= 0 || agent == null || agent == ChatAgent.PI || model.isEmpty() || of(agent, model) == size) return
        tokens[name(agent, model)] = size
        kept?.edit { putLong(name(agent, model), size) }
    }

    private fun name(agent: ChatAgent, model: String) = "${agent.id}/$model"

    companion object {
        /** "200k", "1M". */
        fun text(tokens: Long): String =
            if (tokens >= 1_000_000) tokens.toBigDecimal().movePointLeft(6).setScale(1, RoundingMode.HALF_UP).stripTrailingZeros().toPlainString() + "M"
            else "${(tokens + 500) / 1000}k"
    }
}
