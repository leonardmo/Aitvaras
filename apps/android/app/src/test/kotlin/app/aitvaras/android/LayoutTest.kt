package app.aitvaras.android

import androidx.compose.foundation.layout.Box
import app.aitvaras.android.session.Dictation
import app.aitvaras.android.ui.chat.DictationLine
import app.aitvaras.android.ui.chat.DictationStrip
import app.aitvaras.android.ui.chat.MicButton
import app.aitvaras.android.ui.chat.Voice
import app.aitvaras.android.ui.settings.SpeechModelRow
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.SpeechModel
import uniffi.aitvaras_viewmodels.SpeechModelState
import app.aitvaras.android.ui.settings.AccessAskCardView
import app.aitvaras.android.ui.settings.AccessGroup
import uniffi.aitvaras_viewmodels.AccessLine
import uniffi.aitvaras_viewmodels.AccessAskLine
import uniffi.aitvaras_viewmodels.AccessAskCard
import app.aitvaras.android.ui.chat.CardSource
import app.aitvaras.android.ui.chat.LocalCardSource
import app.aitvaras.android.ui.chat.WorkerStart
import app.aitvaras.android.ui.chat.ServerLine
import app.aitvaras.android.ui.chat.Subchats
import app.aitvaras.android.ui.chats.SubchatFold
import app.aitvaras.android.session.PlacedSubchat
import uniffi.aitvaras_viewmodels.ProjectStatusKind
import uniffi.aitvaras_viewmodels.ProjectStatus
import uniffi.aitvaras_viewmodels.WorkerState
import uniffi.aitvaras_viewmodels.WorkerEdit
import uniffi.aitvaras_viewmodels.WorkerChoice
import uniffi.aitvaras_viewmodels.WorkerCard
import uniffi.aitvaras_viewmodels.ServerView
import uniffi.aitvaras_viewmodels.SubchatRow
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertContentDescriptionContains
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import app.aitvaras.android.session.CardInputs
import app.aitvaras.android.session.Explained
import app.aitvaras.android.session.Explaining
import app.aitvaras.android.session.StartProblem
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.GlassButton
import app.aitvaras.android.ui.Group
import app.aitvaras.android.ui.LineButton
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Next
import app.aitvaras.android.ui.Option
import app.aitvaras.android.ui.Segments
import app.aitvaras.android.ui.StartProblemPage
import app.aitvaras.android.ui.SwitchRow
import app.aitvaras.android.ui.TextDialog
import app.aitvaras.android.ui.chat.AskCard
import app.aitvaras.android.ui.chat.AttachBody
import app.aitvaras.android.ui.chat.CardButton
import app.aitvaras.android.ui.chat.CardTone
import app.aitvaras.android.ui.chat.FileChip
import app.aitvaras.android.ui.chat.FullAccess
import app.aitvaras.android.ui.chat.LocalTiles
import app.aitvaras.android.ui.chat.ModeChip
import app.aitvaras.android.ui.chat.LocalModelNotice
import app.aitvaras.android.ui.chat.AccountChoice
import app.aitvaras.android.ui.chat.partsShown
import uniffi.aitvaras_viewmodels.AgentAccount
import uniffi.aitvaras_viewmodels.SignInState
import uniffi.aitvaras_viewmodels.SwitchNote
import app.aitvaras.android.ui.chat.ModelChip
import app.aitvaras.android.ui.chat.QuestionBody
import app.aitvaras.android.ui.chat.ExplainBlock
import app.aitvaras.android.ui.chat.RequestCard
import app.aitvaras.android.ui.chat.RequestContent
import app.aitvaras.android.ui.chat.RunSettings
import app.aitvaras.android.ui.chat.SettingsBody
import app.aitvaras.android.ui.chat.ToolRow
import app.aitvaras.android.ui.chat.RestrictedChip
import app.aitvaras.android.ui.chat.RestrictedQuestion
import app.aitvaras.android.ui.chat.UnsandboxedChip
import app.aitvaras.android.ui.chats.ChatRow
import app.aitvaras.android.ui.chats.ChatOnDevice
import app.aitvaras.android.ui.chat.UsagePill
import app.aitvaras.android.ui.rememberField
import app.aitvaras.android.ui.chat.SecretField
import app.aitvaras.android.ui.settings.ModelServerRows
import app.aitvaras.android.ui.settings.SetUpSearchBody
import app.aitvaras.android.ui.settings.WebSearchRow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ContextGauge
import uniffi.aitvaras_viewmodels.QuestionOptionView
import uniffi.aitvaras_viewmodels.QuestionView
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.SearchServiceChoice
import uniffi.aitvaras_viewmodels.SearchServiceKind
import uniffi.aitvaras_viewmodels.WebSearchService
import uniffi.aitvaras_viewmodels.WebSearchView
import uniffi.aitvaras_viewmodels.TranscriptItem

/** android.md: buttons are at least 48 dp high, and nothing is cut off at 200% text, on a small phone. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h740dp-xhdpi")
class LayoutTest {
    @get:Rule
    val compose = createComposeRule()

    private fun show(scale: Float, content: @Composable () -> Unit) = compose.setContent {
        CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, scale)) {
            AitvarasTheme(dark = false) { Column(Modifier.verticalScroll(rememberScrollState())) { content() } }
        }
    }

    private fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)

    /** Every text that takes more room than it gets, unless its end is shortened on purpose. */
    private fun cutOff(allowed: Set<String> = emptySet()): List<String> = all(compose.onRoot(useUnmergedTree = true).fetchSemanticsNode()).mapNotNull { node ->
        val text = node.config.getOrNull(SemanticsProperties.Text)?.joinToString("") ?: return@mapNotNull null
        val results = mutableListOf<TextLayoutResult>()
        node.config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(results)
        results.firstOrNull { it.isCut }?.takeIf { text !in allowed }?.let { "$text ${it.size} of ${it.multiParagraph.width}x${it.multiParagraph.height}" }
    }

    /**
     * A line that ends past its box, a last line below it, or a shortened one.
     * `hasVisualOverflow` also counts the width the text was offered.
     */
    private val TextLayoutResult.isCut
        get() = didOverflowHeight || (0 until lineCount).any { isLineEllipsized(it) || getLineRight(it) - getLineLeft(it) > size.width + 1 }

    private fun assertTargets() {
        val density = compose.density.density
        val nodes = all(compose.onRoot().fetchSemanticsNode()).filter { hasClickAction().matches(it) }
        assertTrue("nothing to press was found", nodes.isNotEmpty())
        val small = nodes.filter { it.size.height / density < 47.5f }.map { it.config.toString().take(120) + " ${it.size.height / density}" }
        assertEquals(emptyList<String>(), small)
    }

    private val request = RequestContent(
        R.drawable.sym_terminal, "Run a command", said = "Checks whether the tests still pass", command = "cargo nextest run\n  --workspace\n  --locked\n  --no-fail-fast",
        warnings = listOf("Writes outside the project"),
    )

    @Composable
    private fun Everything() {
        RequestCard(request, "Notes on Server", true, CardInputs(), deny = {}, approve = {})
        // Explained, on its way, and failed (D30).
        for (state in listOf(Explained.Done("Runs all tests of the project at the versions it has fixed, and stops at none that fail."), Explained.Running, Explained.Failed("No model")))
            RequestCard(request, "Notes on Server", true, CardInputs(state), explain = {}, deny = {}, approve = {})
        for (state in listOf(Explained.None, Explained.Done("Runs the tests."), Explained.Failed("The model gave no answer."))) ExplainBlock(Explaining(state)) {}
        QuestionBody(
            QuestionView("q", "Which color should the button have?", listOf(QuestionOptionView("Blue", "Like the other ones"), QuestionOptionView("Red", "")), false, true),
            true, CardInputs(),
        )
        FileChip("a-long-name-of-a-file.pdf", "Too large: at most 100 MB", R.drawable.sym_error, refused = true, remove = {})
        SwitchRow("Update on its own", "Installs verified updates: a Mac when you quit the app, a server when no chat is working.", true) {}
        ListRow("Copies of chats", "Read-only, for when the device that runs them is offline.", onClick = {}) { LineButton("Remove") {} }
        val settings = RunSettings(
            null, emptyList(), ChatAgent.CLAUDE_CODE, "", "", ChatMode.FULL_ACCESS, {}, {}, {}, {}, {},
            fullAccess = FullAccess(endsMs = System.currentTimeMillis() + 3_590_000, turnSandboxed = true, addHour = {}),
        )
        ModelChip(settings) {}
        ModeChip(settings) {}
        SettingsBody(settings)
        SettingsBody(local(ChatMode.FULL_ACCESS, FullAccess(open = true, mayLeave = true, turnRuns = true)))
        LocalModelNotice {}
        AttachBody({}, {}, {})
        Segments(listOf(Option(1, "Claude Code"), Option(2, "Codex")), 1) {}
        Group(title = "Devices") { ListRow("Server", "Running 2 chats", symbol = R.drawable.sym_dns, online = true, onClick = {}) { Next("Opus, Medium") } }
        GlassButton("Unpair…") {}
        AccessGroup("May use Home server", listOf(AccessLine(
            "me", "This phone", "Can sync and read chat copies, but can't run anything.", allowed = false, canChange = false,
            ask = AccessAskLine("Allow this phone on Home server with the command below.", "7KQM-X4TD", "Ask on My Devices", "aitvarasd allow " + "ab".repeat(32)),
        )), ready = true, ask = {}) { _, _ -> }
        AccessAskCardView(
            AccessAskCard("Let “A laptop with a rather long name” use Home server?", "It asks to run chats.", "7KQM-X4TD", "Only if it shows this code."),
            CardInputs(), ready = true,
        ) {}
        UnsandboxedChip()
        RestrictedChip(restricted(), lift = {})
        ChatRow(ChatOnDevice("server", "Server", restricted())) {}
        SettingsBody(local(ChatMode.ASK, FullAccess(), newChat = {}))
        RequestCard(sensitive, "Server", false, CardInputs(), forChat = true, deny = {}, approve = {})
        UsagePill(null, ContextGauge(50_000uL, 200_000uL, 0uL, false, false, 42u), local = true)
        val mine = modelServer(serverModel("small:4b", 32_768uL, true), serverModel("large", running = false), serverModel("chat-only", unusable = "Can't use tools"), confirmable = "seen")
        LocalTiles(listOf(mine, modelServer(problem = "Nothing answers.")), "server/small:4b", null) {}
        LocalTiles(emptyList(), null, {}) {}
        LocalTiles(listOf(mine.copy(models = mine.models.map { it.copy(local = false) })), null, null, restricted = true) {}
        ModelServerRows(listOf(mine), {}) {}
        WebSearchRow(WebSearchView(null, true)) {}
        WebSearchRow(WebSearchView(WebSearchService(SearchServiceKind.BRAVE, "Brave Search", null, null), false)) {}
        SetUpSearchBody(
            listOf(SearchServiceChoice(SearchServiceKind.BRAVE, "Brave Search", true, "Searches send their words to this service.")),
            SearchServiceKind.BRAVE, "Brave Search refused the search. The key may be wrong.", false, true, {}, { SecretField("Key", "") {} },
        ) {}
    }

    @Test
    fun buttonsAreLargeEnoughAtTheUsualTextSize() {
        show(1f) { Everything() }
        assertTargets()
    }

    @Test
    fun nothingIsCutOffAtTwiceTheTextSize() {
        show(2f) { Everything() }
        assertTargets()
        // A file's name is shortened in the middle on purpose.
        assertEquals(emptyList<String>(), cutOff(setOf("a-long-name-of-a-file.pdf")))
    }

    @Test
    fun subchatsFitAtTwiceTheTextSize() {
        fun chat(id: String, title: String, state: ChatState) = restricted(state, restricted = false).copy(id = id, title = title, unseen = state == ChatState.FINISHED)
        fun subchat(chat: ChatSummary, step: String, since: ULong? = null) = PlacedSubchat(null, SubchatRow(chat, step, 0u, since, emptyList(), emptyList(), emptyList()))
        val choice = WorkerChoice(
            "server", "Home server", ChatAgent.CODEX, "a-model", "medium", worktrees = true, online = false,
            account = "codex@b2", accountName = "Private", accountNote = "This chat's account “Work” isn't available on Home server. The subchat runs on “Private”.",
        )
        fun card(state: WorkerState) = WorkerCard(
            "s", "a", "p", "It can run meanwhile.", listOf(choice, choice.copy(effort = "high")), WorkerEdit("Check the migration", 0u, ChatMode.AUTO, true), state, true,
        )
        val waits = chat("s1", "Check the migration", ChatState.NEEDS_YOU)
        show(2f) {
            for (state in WorkerState.entries) WorkerStart(card(state), "Check the migration", { null }, {}) {}
            Subchats(listOf(subchat(waits, "Wants to run a command", 0uL), subchat(chat("s2", "Docs", ChatState.FINISHED), "Finished")), true, {}, {}, {}) {}
            CompositionLocalProvider(LocalCardSource provides CardSource(R.drawable.sym_group, "Check the migration") {}) { RequestCard(request, null, true, CardInputs(), deny = {}, approve = {}) }
            ChatRow(ChatOnDevice("server", "Server", waits), fold = SubchatFold(2, true, ProjectStatus(ProjectStatusKind.NEEDS_YOU, "Subchat needs you: Docs"))) {}
        }
        assertTargets()
        // The chip cuts an account's name on purpose; the line below it has it in full.
        assertEquals(emptyList<String>(), cutOff(setOf(" · Private")))
    }

    /** A page of its own height, so it isn't one of [Everything]. */
    /** composer.md, "Dictation": the lines with their buttons, the strip in the field's place and the model in Settings. */
    @Test
    fun dictationFitsAtTwiceTheTextSize() {
        fun model(state: SpeechModelState) = SpeechModel("Parakeet v3", 668_757_119uL, state)
        fun voice(field: Dictation.Field) = Voice(field, { listOf(0.2f, 0.8f) }, true, null, {}) {}
        show(2f) {
            for (field in listOf(Dictation.Field.Recording(0), Dictation.Field.Transcribing("r"))) {
                Box(Modifier.width(300.dp).height(T.Control.touch)) { DictationStrip(voice(field)) }
                MicButton(voice(field))
            }
            DictationLine("Speech model: 210 of 669 MB. Too little free space.") { LineButton("Resume") {} }
            DictationLine("Aitvaras closed before this recording was text (0:42).") {
                LineButton("Try Again") {}
                LineButton("Delete") {}
            }
            for (state in listOf(SpeechModelState.Missing, SpeechModelState.Downloading(1uL), SpeechModelState.Paused(1uL, null), SpeechModelState.Ready)) SpeechModelRow(model(state), {}, {}, {}, {})
        }
        assertEquals(emptyList<String>(), cutOff())
        assertTargets()
    }

    @Test
    fun aFailedStartFitsAtTwiceTheTextSize() {
        val problem = StartProblem("Aitvaras couldn't back up your data", "Your data couldn't be backed up, so it wasn't updated. Nothing was changed.", "database disk image is malformed: page_of_a_table_with_a_very_long_name")
        var tries = 0
        compose.setContent {
            CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, 2f)) { AitvarasTheme(dark = false) { StartProblemPage(problem) { tries++ } } }
        }
        assertTargets()
        assertEquals(emptyList<String>(), cutOff())
        compose.onNodeWithText("Try Again").performScrollTo().performClick()
        assertEquals(1, tries)
    }

    @Test
    fun theCheckFindsTextThatIsCutOff() {
        show(2f) {
            Text("Too high", Modifier.height(10.dp))
            Text("Shortened at the end of the line", Modifier.width(40.dp), maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text("Fits")
        }
        assertEquals(listOf("Too high", "Shortened"), cutOff().map { if (it.startsWith("Too high")) "Too high" else it.substringBefore(" ") })
    }

    @Test
    fun aNameIsTypedAtItsEnd() {
        var saved = ""
        show(1f) { TextDialog("Rename", "Garden", 10, needsText = true, close = {}) { saved = it } }
        compose.onNode(hasSetTextAction()).performTextInput(" plans and more")
        compose.onNodeWithText("Save").performClick()
        assertEquals("cut at the limit", "Garden pla", saved)
    }

    @Test
    fun onlyAChatWithADraftSaysSo() {
        fun row(id: String) = ChatOnDevice("mac", "Mac", ChatSummary(
            id = id, projectId = "p", title = "Chat $id", glyph = "chat", archived = false, agentTitle = "", state = ChatState.SEEN, unseen = false, updatedMs = 0uL,
            mode = ChatMode.ASK, sandboxed = true, continuedFrom = null, continuedAs = emptyList(), worktree = null,
        ))
        show(2f) {
            Column {
                ChatRow(row("a"), draft = true) {}
                ChatRow(row("b")) {}
            }
        }
        compose.onNodeWithText("Chat a", substring = true).assertContentDescriptionContains("Unsent draft")
        compose.onAllNodesWithContentDescription("Unsent draft").assertCountEquals(1)
    }

    @Test
    fun aDraftGoesOnAtItsEnd() {
        val draft = androidx.compose.runtime.mutableStateOf("Water")
        show(1f) {
            val field = rememberField(draft.value)
            androidx.compose.foundation.text.BasicTextField(field.value, { field.value = it; draft.value = it.text })
        }
        compose.onNode(hasSetTextAction()).performTextInput(" the")
        assertEquals("Water the", draft.value)
        // Put back from elsewhere, such as a cancelled message.
        compose.runOnIdle { draft.value = "Plant" }
        compose.onNode(hasSetTextAction()).performTextInput(" it")
        assertEquals("Plant it", draft.value)
    }

    /** D31: a long command never pushes the time or Stop off the line. */
    @Test
    fun aRunningServerSaysItsPortAndStops() {
        var stopped = 0
        val server = ServerView(1u, "Server on port 3000", "npm run dev -- " + "--host 127.0.0.1 ".repeat(20), (System.currentTimeMillis() - 65_000).toULong())
        show(1.3f) { ServerLine(server) { stopped++ } }
        compose.onNodeWithText("Server on port 3000  1:0", substring = true).assertExists()
        compose.onNodeWithContentDescription("Stop Server on port 3000").performClick()
        assertEquals(1, stopped)
    }

    @Test
    fun theReviewersNoteShowsWithoutOpeningTheRow() {
        show(1f) {
            ToolRow(TranscriptItem.Tool("Bash", "rm notes.txt", ToolRowState.SUCCEEDED, null, "the output", false, emptyList(), flagged = "Deletes a file"))
        }
        compose.onNodeWithText("The reviewer would have stopped this: Deletes a file", useUnmergedTree = true).assertExists()
        compose.onNodeWithText("Show").assertExists()
        compose.onNodeWithText("the output", useUnmergedTree = true).assertDoesNotExist()
    }

    @Test
    fun fullAccessSaysHowLongItLasts() {
        val ends = System.currentTimeMillis() + 3_590_000
        show(1f) {
            for (mode in listOf(ChatMode.FULL_ACCESS, ChatMode.AUTO)) {
                ModeChip(RunSettings(null, emptyList(), ChatAgent.CODEX, "", "", mode, {}, {}, {}, {}, {}, fullAccess = FullAccess(endsMs = ends))) {}
            }
        }
        // Only the one that has it.
        compose.onNodeWithText("60m", useUnmergedTree = true).assertExists()
    }

    @Test
    fun onlyAModelThatCanRunAChatIsChosen() {
        val picked = mutableListOf<String>()
        show(1f) { LocalTiles(listOf(modelServer(serverModel("small:4b"), serverModel("chat-only", unusable = "Can't use tools"))), null, null) { picked += it } }
        compose.onNodeWithText("chat-only").performClick()
        compose.onNodeWithText("small:4b").performClick()
        assertEquals(listOf("server/small:4b"), picked)
    }

    @Test
    fun fullAccessAsksForItsLengthBeforeItStarts() {
        val started = mutableListOf<Boolean>()
        show(1f) {
            Column {
                SettingsBody(RunSettings(null, emptyList(), ChatAgent.CODEX, "", "", ChatMode.ASK, {}, {}, {}, {}, { error("changed at once") }, fullAccess = FullAccess(minutes = 15, start = started::add)))
            }
        }
        compose.onNodeWithText("Full access").performScrollTo().performClick()
        compose.onNodeWithText("For 15 minutes").assertExists()
        assertEquals(emptyList<Boolean>(), started)
        compose.onNodeWithText("Until I turn it off").performScrollTo().performClick()
        assertEquals(listOf(true), started)
    }

    private fun local(mode: ChatMode, full: FullAccess, agent: ChatAgent = ChatAgent.PI, newChat: (() -> Unit)? = null, set: (ChatMode) -> Unit = {}) =
        RunSettings(null, emptyList(), agent, "", "", mode, {}, {}, {}, {}, set, fullAccess = full, newChat = newChat)

    private fun restricted(state: ChatState = ChatState.SEEN, restricted: Boolean = true) = ChatSummary(
        id = "c", projectId = "p", title = "Chat", glyph = "chat", archived = false, agentTitle = "", state = state, unseen = false, updatedMs = 0uL,
        mode = ChatMode.ASK, sandboxed = true, restricted = restricted, continuedFrom = null, continuedAs = emptyList(), worktree = null,
    )

    private val sensitive = RequestContent.of("Use sensitive memories in this chat", "Your answer holds for this chat.", "{}", emptyList(), title = "Use sensitive memories in this chat").forChat(true)

    /** local-models.md, "Restricted chats": only the user lifts it, after the warning. */
    @Test
    fun liftingARestrictionAsksFirst() {
        var lifted = 0
        show(1f) { RestrictedChip(restricted()) { lifted++ } }
        compose.onNodeWithText("Local models only").performClick()
        compose.onNodeWithText("Cloud models may then get its text.", substring = true).assertExists()
        compose.onNodeWithText("Cancel").performClick()
        assertEquals(0, lifted)
        compose.onNodeWithText("Local models only").performClick()
        compose.onNodeWithText("Allow Cloud Models").performClick()
        assertEquals(1, lifted)
    }

    /** A turn that starts while the question is open takes the button away. */
    @Test
    fun aRestrictionStaysDuringATurn() {
        val chat = androidx.compose.runtime.mutableStateOf(restricted())
        show(1f) { RestrictedChip(chat.value) { error("lifted") } }
        compose.onNodeWithText("Local models only").performClick()
        for (state in listOf(ChatState.RUNNING, ChatState.NEEDS_YOU, ChatState.MOVING)) {
            chat.value = restricted(state)
            compose.onNodeWithText("Allow Cloud Models").assertDoesNotExist()
            compose.onNodeWithText("once the turn has ended", substring = true).assertExists()
        }
        chat.value = restricted(restricted = false)
        compose.onNodeWithText("Close").assertDoesNotExist()
    }

    /** Whoever opened the question hears that it is over, or a chat restricted again would ask by itself. */
    @Test
    fun aQuestionThatNoLongerMattersCloses() {
        val chat = androidx.compose.runtime.mutableStateOf(restricted())
        var closed = 0
        show(1f) { RestrictedQuestion(chat.value, { closed++ }) { error("lifted") } }
        assertEquals(0, closed)
        chat.value = restricted(restricted = false)
        compose.waitForIdle()
        assertEquals(1, closed)
    }

    /** Also when the chat's own agent is a cloud one, whose turn never starts. */
    @Test
    fun aRestrictedChatOffersOnlyLocalModelsAndANewChat() {
        var started = 0
        val agent = androidx.compose.runtime.mutableStateOf(ChatAgent.PI)
        show(1f) { Column { SettingsBody(local(ChatMode.ASK, FullAccess(), agent.value, newChat = { started++ })) } }
        for (one in listOf(ChatAgent.PI, ChatAgent.CLAUDE_CODE)) {
            agent.value = one
            compose.onNodeWithText("Local").assertExists()
            for (cloud in listOf("Claude Code", "Codex")) compose.onNodeWithText(cloud).assertDoesNotExist()
        }
        compose.onNodeWithText("New chat").performScrollTo().performClick()
        assertEquals(1, started)
    }

    @Test
    fun aModelThatCountsAsCloudIsGreyedInARestrictedChat() {
        val picked = mutableListOf<String>()
        val away = serverModel("away:8b").copy(local = false)
        show(1f) { LocalTiles(listOf(modelServer(serverModel("small:4b"), away)), null, null, restricted = true) { picked += it } }
        compose.onNodeWithText("away:8b").assertIsNotEnabled().performClick()
        compose.onNodeWithText("small:4b").performClick()
        assertEquals(1, picked.size)
    }

    /** The answer holds for the chat, so the card never says "once". */
    @Test
    fun theQuestionAboutSensitiveMemoriesIsAnsweredForTheChat() {
        val project = mutableListOf<Boolean>()
        show(1f) { RequestCard(sensitive, null, false, androidx.compose.runtime.remember { CardInputs() }, forChat = true, deny = { error("denied") }, approve = { project += it }) }
        compose.onNodeWithText("Allow once").assertDoesNotExist()
        compose.onNodeWithText("{}").assertDoesNotExist()
        compose.onNodeWithText("Allow in this chat").performClick()
        assertEquals(listOf(false), project)
    }

    /** local-models.md, "Warnings": the dialog has the two lengths, and nothing changes before one is tapped. */
    @Test
    fun fullAccessOnALocalModelWarnsFirst() {
        val started = mutableListOf<Boolean>()
        show(1f) { Column { SettingsBody(local(ChatMode.ASK, FullAccess(minutes = 15, start = started::add)) { error("changed at once") }) } }
        compose.onNodeWithText("Asks more here", substring = true).assertExists()
        compose.onNodeWithText("Only the sandbox limits it.", substring = true).assertExists()
        compose.onNodeWithText("Leave the sandbox…").assertDoesNotExist()
        compose.onNodeWithText("Full access").performScrollTo().performClick()
        compose.onNodeWithText("Use Full access?").assertExists()
        assertEquals(emptyList<Boolean>(), started)
        compose.onNodeWithText("Cancel").performClick()
        compose.onNodeWithText("Use Full access?").assertDoesNotExist()
        compose.onNodeWithText("Full access").performScrollTo().performClick()
        compose.onNodeWithText("For 15 Minutes").performClick()
        assertEquals(listOf(false), started)
    }

    @Test
    fun leavingTheSandboxAsksAndComingBackDoesNot() {
        val chosen = mutableListOf<Boolean>()
        val outside = androidx.compose.runtime.mutableStateOf(false)
        show(1f) { Column { SettingsBody(local(ChatMode.FULL_ACCESS, FullAccess(open = true, outside = outside.value, mayLeave = true, leaveSandbox = chosen::add))) } }
        compose.onNodeWithText("Leave the sandbox…").performScrollTo().performClick()
        compose.onNodeWithText("send it anywhere, without asking", substring = true).assertExists()
        assertEquals(emptyList<Boolean>(), chosen)
        compose.onNodeWithText("Leave the Sandbox").performClick()
        assertEquals(listOf(true), chosen)
        outside.value = true
        compose.onNodeWithText("No sandbox limits it.", substring = true).assertExists()
        compose.onNodeWithText("Back into the sandbox").performScrollTo().performClick()
        assertEquals(listOf(true, false), chosen)
    }

    /** What the menu says comes from the chat's row, also where it offers no choice: another agent's turn while a switch waits. */
    @Test
    fun theRowSaysWhereAFullAccessRuns() {
        fun row(sandboxed: Boolean, next: Boolean? = null, mayLeave: Boolean = true, mode: ChatMode = ChatMode.FULL_ACCESS, state: ChatState = ChatState.SEEN) =
            FullAccess.of(ChatSummary(
                id = "c", projectId = "p", title = "Chat", glyph = "chat", archived = false, agentTitle = "", state = state, unseen = false, updatedMs = 0uL,
                mode = mode, sandboxed = sandboxed, sandboxNext = next, mayLeaveSandbox = mayLeave, continuedFrom = null, continuedAs = emptyList(), worktree = null,
            ), 60)
        fun says(it: FullAccess) = Triple(it.outside, it.mayLeave, it.turnRuns)
        assertEquals(Triple(false, true, false), says(row(sandboxed = true)))
        assertEquals(Triple(true, true, false), says(row(sandboxed = false)))
        assertEquals(Triple(true, true, true), says(row(sandboxed = false, state = ChatState.RUNNING)))
        assertEquals(Triple(false, true, true), says(row(sandboxed = true, state = ChatState.NEEDS_YOU)))
        assertEquals(Triple(true, false, true), says(row(sandboxed = false, mayLeave = false, state = ChatState.RUNNING)))
        assertEquals(Triple(false, false, true), says(row(sandboxed = true, next = false, mayLeave = false, state = ChatState.RUNNING)))
        assertEquals(Triple(false, true, true), says(row(sandboxed = false, next = true, state = ChatState.RUNNING)))
        assertEquals(Triple(true, true, true), says(row(sandboxed = true, next = false, state = ChatState.RUNNING)))
        assertEquals(Triple(false, false, true), says(row(sandboxed = false, next = true, mayLeave = false, mode = ChatMode.ASK, state = ChatState.RUNNING)))
    }

    @Test
    fun theSandboxStaysAsItIsDuringATurn() {
        show(1f) { Column { SettingsBody(local(ChatMode.FULL_ACCESS, FullAccess(open = true, mayLeave = true, turnRuns = true, leaveSandbox = { error("left") }))) } }
        compose.onNodeWithText("Leave the sandbox…").performScrollTo().assertIsNotEnabled().performClick()
        compose.onNodeWithText("Once this turn has ended", useUnmergedTree = true).assertExists()
        compose.onNodeWithText("Leave the Sandbox").assertDoesNotExist()
    }

    private fun account(id: String, title: String, name: String = "", agent: ChatAgent = ChatAgent.CLAUDE_CODE) =
        AgentAccount(id, agent, title, name, SignInState.SIGNED_IN, null, null, emptyList(), null)

    /** composer.md, "Pickers": also when the first account was removed, as Codex's here. */
    @Test
    fun aRunningChatHasATileForEveryAccount() {
        val picked = mutableListOf<Pair<ChatAgent, String?>>()
        val accounts = AccountChoice(
            listOf(account("claude", "Claude Code"), account("claude@work", "Claude Code (Work)", "Work"), account("codex@work", "Codex (Work)", "Work", ChatAgent.CODEX)),
            "claude@work", "Work", "claude@work",
            listOf(SwitchNote("claude", "12 new", "Has a session, 12 new"), SwitchNote("codex@work", "New here", "Starts fresh")),
        ) { agent, id -> picked += agent to id }
        val settings = RunSettings(null, emptyList(), ChatAgent.CLAUDE_CODE, "Sonnet", "high", ChatMode.AUTO, {}, { error("not the agent alone") }, {}, {}, {}, accounts = accounts)
        show(1f) {
            Column {
                ModelChip(settings) {}
                SettingsBody(settings)
            }
        }
        compose.onNodeWithContentDescription("Claude Code (Work), Sonnet, High").assertExists()
        compose.onNodeWithText("Runs this chat").assertExists()
        compose.onNodeWithText("Starts fresh").performScrollTo().performClick()
        compose.onNodeWithText("Has a session, 12 new").performScrollTo().performClick()
        // Its own one again changes nothing.
        compose.onNodeWithText("Runs this chat").performScrollTo().performClick()
        assertEquals(listOf(ChatAgent.CODEX to "codex@work", ChatAgent.CLAUDE_CODE to null), picked)
    }

    /** One account each in a new chat: nothing to tell apart. */
    @Test
    fun oneAccountEachStaysASegment() {
        val choice = AccountChoice(listOf(account("claude@work", "Claude Code (Work)", "Work"), account("codex", "Codex", agent = ChatAgent.CODEX)), "claude@work")
        assertEquals(false, choice.tiles)
        assertEquals(true, AccountChoice(choice.all + account("claude", "Claude Code"), "claude").tiles)
    }

    /** A chat keeps the row of an account that was removed. */
    @Test
    fun anAgentWithoutAnAccountIsOnlyThereForItsChat() {
        val all = listOf(account("codex", "Codex", agent = ChatAgent.CODEX))
        fun ids(chosen: String) = AccountChoice(all, chosen, running = chosen).options(ChatAgent.entries).map { it.value }
        assertEquals(listOf("claude", "codex", "pi"), ids("claude"))
        assertEquals(listOf("codex", "pi"), ids("codex"))
    }

    @Test
    fun theEffortGoesBeforeTheAccount() = assertEquals(listOf(2, 1, 1, 0), listOf(100, 99, 80, 79).map { partsShown(it, 50, 30, 20) })

    /** While the user writes, the mode is in the model's button: a review's says that it only reads. */
    @Test
    fun aReviewReadsOnlyWhileTheUserWrites() {
        show(1f) { ModelChip(RunSettings(null, emptyList(), ChatAgent.CODEX, "", "", ChatMode.AUTO, {}, {}, {}, {}, {}, readsOnly = true), withMode = true) {} }
        compose.onNodeWithContentDescription("Read only", substring = true).assertExists()
        compose.onNodeWithContentDescription("Permissions", substring = true).assertDoesNotExist()
    }

    @Test
    fun fullAccessWithoutALimitEndsWithOneTap() {
        var ended = 0
        show(1f) {
            val settings = RunSettings(null, emptyList(), ChatAgent.CODEX, "", "", ChatMode.FULL_ACCESS, {}, {}, {}, {}, {}, fullAccess = FullAccess(open = true, end = { ended++ }))
            Column {
                ModeChip(settings) {}
                SettingsBody(settings)
            }
        }
        compose.onNodeWithText("∞", useUnmergedTree = true).assertExists()
        compose.onNodeWithText("No time limit").assertExists()
        compose.onNodeWithText("End Full access").performScrollTo().performClick()
        assertEquals(1, ended)
    }

    @Test
    fun anUnfinishedCardCanBeRefused() {
        var refused = 0
        show(1f) {
            AskCard(
                R.drawable.sym_tune, "Change your configuration?", null, CardTone.NeedsYou,
                listOf(CardButton("Reject", ButtonKind.Secondary, needsReady = false) { refused++ }, CardButton("Approve", ButtonKind.Primary) { refused = 99 }),
                androidx.compose.runtime.remember { CardInputs() }, ready = false,
            )
        }
        compose.onNodeWithText("Approve").assertIsNotEnabled()
        compose.onNodeWithText("Reject").performClick()
        assertEquals(1, refused)
    }

    @Test
    fun aSecondTapDoesNotAnswerTwice() {
        var answers = 0
        show(1f) { RequestCard(request, null, false, androidx.compose.runtime.remember { CardInputs() }, deny = { answers++ }, approve = { answers++ }) }
        compose.onNodeWithText("Allow once").performClick()
        compose.onNodeWithText("Allow once").performClick()
        compose.onNodeWithText("Deny").performClick()
        assertEquals(1, answers)
    }
}
