package app.aitvaras.android.session

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ExplainTarget
import uniffi.aitvaras_viewmodels.SettingRow

/** What a small model says a command does (D30), as far as it is known. */
sealed interface Explained {
    data object None : Explained
    data object Running : Explained

    /** The user has explanations off for the chat's agent. */
    data object Off : Explained
    data class Done(val text: String) : Explained
    data class Failed(val why: String) : Explained
}

/** One command's explanation, kept while its row scrolls away and back. */
class Explaining(first: Explained = Explained.None) {
    var state by mutableStateOf(first)
        private set

    /** Asks once; a failed one can be asked for again. [launch] runs the work on the main thread. */
    fun start(launch: (suspend () -> Unit) -> Unit, ask: suspend () -> String?) {
        if (state != Explained.None && state !is Explained.Failed) return
        state = Explained.Running
        launch {
            state = try {
                ask()?.let { Explained.Done(it) } ?: Explained.Off
            } catch (error: CancellationException) {
                state = Explained.None
                throw error
            } catch (error: Exception) {
                Explained.Failed(error.words())
            }
        }
    }
}

/** Has a command explained into an [Explaining]. */
typealias Explain = (Explaining) -> Unit

/** "Explain commands" in the settings: one menu per agent, which holds off, on and the model. */
object Explainers {
    private const val PREFIX = "chats.explain."
    const val OFF = "off"
    const val STANDARD = "default"

    /** The agent whose menu this setting is; null for every other setting. */
    fun agent(setting: String): ChatAgent? = if (setting.startsWith(PREFIX)) ChatAgent.entries.firstOrNull { it.id == setting.removePrefix(PREFIX) } else null

    /** Settings sync, so this holds for every device's chats. */
    fun isOn(settings: List<SettingRow>, agent: ChatAgent?): Boolean {
        val row = settings.firstOrNull { it.id == PREFIX + (agent ?: return false).id } ?: return false
        return SettingValues.string(row.valueJson) != OFF
    }

    /** Ids and names. A model picked on another device that isn't in [models] shows by its id. */
    fun options(agent: ChatAgent, value: String, models: List<Pair<String, String>>): List<Pair<String, String>> {
        val known = listOf(OFF to "Off", STANDARD to if (agent == ChatAgent.PI) "The chat's own model" else "Small model") + models
        return if (known.any { it.first == value }) known else known + (value to value)
    }

    /** The models [device] has for it. A local chat's commands stay on local models. */
    fun models(device: PairedDevice?, agent: ChatAgent): List<Pair<String, String>> =
        if (agent == ChatAgent.PI) device?.details?.modelServers.orEmpty().flatMap { it.models }.filter { it.local && it.unusable == null }.map { it.choice to it.id }
        else device?.models(agent, null).orEmpty().map { it.id to it.name }
}

/** What explains a command of [chat]; null where the user has it off, and in a copy, whose commands are on another device. */
fun Session.explain(device: PairedDevice?, chat: String?, target: ExplainTarget): Explain? {
    val agent = device?.chat(chat ?: return null)?.agent
    if (device == null || !Explainers.isOn(settings.rows, agent)) return null
    return { into -> into.start({ act(work = it) }) { device.core.explain(target) } }
}
