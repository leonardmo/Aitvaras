package app.aitvaras.android.session

import app.aitvaras.android.ui.settings.symbol
import app.aitvaras.android.R
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.LocalModel
import uniffi.aitvaras_viewmodels.LocalModelState
import uniffi.aitvaras_viewmodels.ModelServerKind
import uniffi.aitvaras_viewmodels.ModelServerRow
import uniffi.aitvaras_viewmodels.ModelServerTrust
import uniffi.aitvaras_viewmodels.ServerModel
import uniffi.aitvaras_viewmodels.localModel

/** How settings and accounts name it. */
val ChatAgent.id: String
    get() = when (this) {
        ChatAgent.CLAUDE_CODE -> "claude"
        ChatAgent.CODEX -> "codex"
        ChatAgent.PI -> "pi"
    }

/** The agent of a stored choice; an unknown one is the default. */
fun chatAgent(id: String): ChatAgent = ChatAgent.entries.firstOrNull { it.id == id } ?: ChatAgent.CLAUDE_CODE

/** The models of the servers a device's chats can use (composer.md, "Local models"). */
object LocalModels {
    /** A chat's model as its server stands now; null for the other agents and while none is named. */
    fun of(device: PairedDevice?, agent: ChatAgent?, model: String): LocalModel? =
        if (agent == ChatAgent.PI && model.isNotEmpty()) localModel(model, device?.details?.modelServers) else null

    /** Local models can run there: Pi came with its Aitvaras. */
    fun runOn(device: PairedDevice?) = device?.details?.pi?.found == true

    /** One of them can run a chat. */
    fun any(servers: List<ModelServerRow>?) = servers.orEmpty().any { server -> server.models.any { it.unusable == null } }

    /** A chat may run on one of them: also while a server doesn't answer. */
    fun mayRun(servers: List<ModelServerRow>?) = any(servers) || servers.orEmpty().any { it.checking || it.problem != null }

    /** Only local models can run a chat there: Pi is there, but no agent is set up. */
    fun only(details: DeviceDetails?) = details?.pi?.found == true && details.accounts.isEmpty()

    /**
     * Whether a new chat runs on a local model there, when its choice so far
     * is [agent] with [model]. One [picked] for the device, or one of its own
     * servers, never becomes a cloud agent by itself; a default from elsewhere
     * goes to the device's own agent where no local model can run it.
     */
    fun runs(agent: ChatAgent, model: String, picked: Boolean, details: DeviceDetails?): Boolean {
        if (only(details)) return true
        if (agent != ChatAgent.PI) return false
        if (details == null || picked || details.modelServers.any { model.startsWith("${it.id}/") }) return true
        return details.pi?.found == true && mayRun(details.modelServers)
    }

    /** What a chat's model stands with on its chip. */
    fun symbol(device: PairedDevice?, model: LocalModel?): Int = when {
        model?.state == LocalModelState.GONE || model?.state == LocalModelState.UNREACHABLE -> R.drawable.sym_warning
        model?.cloud == true -> R.drawable.sym_cloud
        device?.row?.symbol == R.drawable.sym_dns -> R.drawable.sym_dns
        else -> R.drawable.sym_memory
    }

    /** What the chip's symbol says, spelled out: the server, and whether it answers. */
    fun stands(model: LocalModel): String = listOfNotNull(
        model.server, if (model.state == LocalModelState.UNREACHABLE) "can't be reached" else null, if (model.cloud) "counts as cloud" else null,
    ).joinToString(", ")

    /** Below the server's name when it lists no models. */
    fun note(server: ModelServerRow): String? = when {
        server.checking -> "Checking…"
        server.problem != null -> "Can't be reached"
        server.models.isEmpty() -> "No models"
        else -> null
    }

    /** What a tile says under the name: why it can't run a chat or has to be tried, and what to do, or how it stands. An older device says only why. */
    fun hint(model: ServerModel): String {
        val stands = model.note ?: model.unusable ?: if (model.running == false) "Not running" else model.contextTokens?.let { "${tokens(it)} context" }
        return listOfNotNull(stands, if (model.local) null else "Counts as cloud").joinToString(". ")
    }

    /** Servers are given powers of two: 32768 is "32k" to everyone. */
    fun tokens(count: ULong): String = "${if (count % 1024u == 0uL) count / 1024u else (count + 500u) / 1000u}k"

    /** "Ollama, 4 models, http://127.0.0.1:11434", and what it counts as. */
    fun hint(server: ModelServerRow): String {
        val stands = when {
            server.checking -> listOf("Checking…")
            server.problem != null -> listOf(server.problem!!.removeSuffix("."))
            else -> listOfNotNull(server.kind?.title, if (server.models.size == 1) "1 model" else "${server.models.size} models")
        }
        val counts = when (server.trust) {
            ModelServerTrust.PUBLIC -> "On the internet, so its models count as cloud."
            ModelServerTrust.CONFIRMED_ELSEWHERE -> "Counts as cloud in this network."
            ModelServerTrust.UNCONFIRMED -> "Counts as cloud until you say it's yours."
            ModelServerTrust.THIS_DEVICE, ModelServerTrust.CONFIRMED, null -> null
        }
        return listOfNotNull((stands + server.address).joinToString(", "), counts).joinToString(". ")
    }

    private val ModelServerKind.title: String
        get() = when (this) {
            ModelServerKind.OLLAMA -> "Ollama"
            ModelServerKind.LLAMA_CPP -> "llama.cpp"
            ModelServerKind.LM_STUDIO -> "LM Studio"
            ModelServerKind.OTHER -> "OpenAI-compatible"
        }
}
