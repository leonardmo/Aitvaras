package app.aitvaras.android

import app.aitvaras.android.session.LocalModels
import app.aitvaras.android.session.chatAgent
import app.aitvaras.android.session.id
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.BundledPi
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.DeviceDetails
import uniffi.aitvaras_viewmodels.DeviceUpdate
import uniffi.aitvaras_viewmodels.LocalModel
import uniffi.aitvaras_viewmodels.LocalModelState
import uniffi.aitvaras_viewmodels.ModelFit
import uniffi.aitvaras_viewmodels.ModelServerKind
import uniffi.aitvaras_viewmodels.ModelServerRow
import uniffi.aitvaras_viewmodels.SearchServiceKind
import uniffi.aitvaras_viewmodels.WebSearchService
import uniffi.aitvaras_viewmodels.WebSearchView
import app.aitvaras.android.ui.chat.toolSymbol
import app.aitvaras.android.ui.settings.searchHint
import uniffi.aitvaras_viewmodels.ModelServerTrust
import uniffi.aitvaras_viewmodels.ServerModel
import uniffi.aitvaras_viewmodels.SignInState

internal fun serverModel(id: String, tokens: ULong? = null, running: Boolean? = null, local: Boolean = true, unusable: String? = null) =
    ServerModel(id, tokens, 262_144uL, null, true, running, local, ModelFit.YES, "server/$id", unusable, null)

internal fun modelServer(
    vararg models: ServerModel, problem: String? = null, checking: Boolean = false, trust: ModelServerTrust? = ModelServerTrust.THIS_DEVICE,
    confirmable: String? = null,
) = ModelServerRow("server", "Mine", "http://127.0.0.1:11434", checking, problem, ModelServerKind.OLLAMA, trust, confirmable, models.toList())

class LocalModelsTest {
    @Test
    fun aModelSaysTheContextItRunsWithNeverItsMaximum() {
        assertEquals("32k context", LocalModels.hint(serverModel("a", 32_768uL, true)))
        assertEquals("", LocalModels.hint(serverModel("a", null, true)))
        assertEquals("Not running", LocalModels.hint(serverModel("a", running = false)))
        assertEquals("No tools", LocalModels.hint(serverModel("a", running = false, unusable = "No tools")))
        // Its size isn't known: it says what to do and can be picked.
        val unread = serverModel("a", running = false).copy(note = "Couldn't read its size. Load and check")
        assertEquals("Couldn't read its size. Load and check", LocalModels.hint(unread))
        assertTrue(LocalModels.any(listOf(modelServer(unread))))
        assertEquals("Not running. Counts as cloud", LocalModels.hint(serverModel("a", running = false, local = false)))
    }

    @Test
    fun aServerWithoutModelsSaysWhy() {
        assertEquals("Checking…", LocalModels.note(modelServer(checking = true)))
        assertEquals("Can't be reached", LocalModels.note(modelServer(problem = "Nothing answers.")))
        assertEquals("No models", LocalModels.note(modelServer()))
        assertNull(LocalModels.note(modelServer(serverModel("a"))))
    }

    @Test
    fun aServersHintSaysWhatItCountsAs() {
        assertEquals("Ollama, 1 model, http://127.0.0.1:11434", LocalModels.hint(modelServer(serverModel("a"))))
        assertEquals(
            "Ollama, 0 models, http://127.0.0.1:11434. Counts as cloud in this network.", LocalModels.hint(modelServer(trust = ModelServerTrust.CONFIRMED_ELSEWHERE)),
        )
        assertEquals("Nothing answers, http://127.0.0.1:11434", LocalModels.hint(modelServer(problem = "Nothing answers.", trust = null)))
    }

    /** The Web search row says what is missing before how it is set up. */
    @Test
    fun theWebSearchRowSaysWhyNothingIsSearched() {
        fun hint(problem: String? = null, address: String? = null, webAccess: Boolean = true) =
            searchHint(WebSearchView(WebSearchService(SearchServiceKind.BRAVE, "Brave Search", address, problem), webAccess))
        assertEquals("With your key", hint())
        assertEquals("http://127.0.0.1:8888", hint(address = "http://127.0.0.1:8888"))
        assertEquals("Web access is off, so nothing is searched.", hint(webAccess = false))
        assertEquals("The key is missing.", hint("The key is missing.", webAccess = false))
        assertEquals(R.drawable.sym_language, toolSymbol("mcp__aitvaras__aitvaras_web_search"))
    }

    @Test
    fun onlyAUsableModelCanRunAChat() {
        assertEquals(false, LocalModels.any(null))
        assertEquals(false, LocalModels.any(listOf(modelServer(), modelServer(serverModel("a", unusable = "No tools")))))
        assertEquals(true, LocalModels.any(listOf(modelServer(), modelServer(serverModel("a")))))
        // One that doesn't answer now may have one.
        assertEquals(false, LocalModels.mayRun(listOf(modelServer(), modelServer(serverModel("a", unusable = "No tools")))))
        assertEquals(true, LocalModels.mayRun(listOf(modelServer(problem = "Nothing answers."))))
    }

    @Test
    fun theChipSaysWhereItsModelIs() {
        assertEquals("Mine", LocalModels.stands(LocalModel("a", "Mine", LocalModelState.READY, false)))
        assertEquals("Mine, can't be reached, counts as cloud", LocalModels.stands(LocalModel("a", "Mine", LocalModelState.UNREACHABLE, true)))
        assertEquals("", LocalModels.stands(LocalModel("a", null, LocalModelState.GONE, false)))
    }

    @Test
    fun everyAgentIsStoredAndRead() {
        assertEquals(ChatAgent.entries, ChatAgent.entries.map { chatAgent(it.id) })
        assertEquals("an agent this version doesn't know", ChatAgent.CLAUDE_CODE, chatAgent("new"))
    }

    /** A default from another device is no reason to fail on one without local models, and nobody lands on an agent that isn't set up. */
    @Test
    fun aNewChatRunsWhereTheDeviceCan() {
        val claude = AgentAccount("claude", ChatAgent.CLAUDE_CODE, "Claude Code", "", SignInState.SIGNED_IN, null, null, emptyList(), null)
        fun details(accounts: List<AgentAccount> = listOf(claude), found: Boolean = true, vararg servers: ModelServerRow) = DeviceDetails(
            "Server", "1", DeviceUpdate.UpToDate, emptyList(), emptyList(), emptyList(), accounts = accounts, pi = BundledPi("1", found), modelServers = servers.toList(),
        )
        assertEquals(false, LocalModels.runs(ChatAgent.PI, "", false, details()))
        assertEquals(false, LocalModels.runs(ChatAgent.PI, "", false, details(found = false)))
        assertEquals("picked there", true, LocalModels.runs(ChatAgent.PI, "", true, details(found = false)))
        // The device's own default stays off the cloud, also when its model can't run now.
        val small = arrayOf(modelServer(serverModel("a", unusable = "Context too small")))
        assertEquals(true, LocalModels.runs(ChatAgent.PI, "server/a", false, details(servers = small)))
        assertEquals(false, LocalModels.runs(ChatAgent.PI, "other/a", false, details(servers = small)))
        assertEquals(true, LocalModels.runs(ChatAgent.PI, "", true, details()))
        assertEquals(true, LocalModels.runs(ChatAgent.PI, "", false, details(servers = arrayOf(modelServer(problem = "Nothing answers.")))))
        assertEquals(true, LocalModels.runs(ChatAgent.CLAUDE_CODE, "", false, details(accounts = emptyList())))
        assertEquals(false, LocalModels.runs(ChatAgent.CLAUDE_CODE, "", false, details(servers = arrayOf(modelServer(serverModel("a"))))))
        assertEquals("not known yet", true, LocalModels.runs(ChatAgent.PI, "", false, null))
    }
}
