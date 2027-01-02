package app.aitvaras.android

import app.aitvaras.android.session.HandedWords
import app.aitvaras.android.ui.chats.signal
import app.aitvaras.android.ui.chats.ChatOnDevice
import app.aitvaras.android.ui.chats.ChatFolder
import app.aitvaras.android.session.SubchatStart
import app.aitvaras.android.session.Subchats
import app.aitvaras.android.session.SubchatStrip
import app.aitvaras.android.session.PlacedSubchat
import uniffi.aitvaras_viewmodels.WorkerState
import uniffi.aitvaras_viewmodels.PublishText
import uniffi.aitvaras_viewmodels.PublishView
import uniffi.aitvaras_viewmodels.WorkerEdit
import uniffi.aitvaras_viewmodels.WorkerChoice
import uniffi.aitvaras_viewmodels.WorkerCard
import uniffi.aitvaras_viewmodels.SubchatRow
import uniffi.aitvaras_viewmodels.ChatMode
import uniffi.aitvaras_viewmodels.ChatAgent
import uniffi.aitvaras_viewmodels.ChatSummary
import app.aitvaras.android.session.Fact
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Placed
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.session.TurnFacts
import app.aitvaras.android.ui.chat.RequestContent
import app.aitvaras.android.ui.chat.head
import app.aitvaras.android.session.Explained
import app.aitvaras.android.session.TurnWords
import app.aitvaras.android.session.cardCount
import app.aitvaras.android.session.offersStop
import app.aitvaras.android.session.place
import app.aitvaras.android.session.ReviewWords
import app.aitvaras.android.session.shownSuggestions
import uniffi.aitvaras_viewmodels.ReviewState
import uniffi.aitvaras_viewmodels.ReviewView
import app.aitvaras.android.session.note
import app.aitvaras.android.session.waits
import app.aitvaras.android.session.ways
import app.aitvaras.android.ui.chat.countedBelow
import app.aitvaras.android.ui.chat.limitTitle
import java.io.File
import java.time.Instant
import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.aitvaras_viewmodels.ActivityStep
import uniffi.aitvaras_viewmodels.ActivityStepState
import uniffi.aitvaras_viewmodels.ChatState
import uniffi.aitvaras_viewmodels.CheckResult
import uniffi.aitvaras_viewmodels.DeviceLink
import uniffi.aitvaras_viewmodels.DeviceRow
import uniffi.aitvaras_viewmodels.FileChange
import uniffi.aitvaras_viewmodels.Markdown
import uniffi.aitvaras_viewmodels.MarkerTone
import uniffi.aitvaras_viewmodels.ProposalServerView
import uniffi.aitvaras_viewmodels.ProposalView
import uniffi.aitvaras_viewmodels.HandoverCardView
import uniffi.aitvaras_viewmodels.QueuedMessage
import uniffi.aitvaras_viewmodels.StuckKind
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase
import uniffi.aitvaras_viewmodels.TurnStuck
import uniffi.aitvaras_viewmodels.UsageLimitOptions
import app.aitvaras.android.session.ServerAnswer
import app.aitvaras.android.session.ServerAnswers
import app.aitvaras.android.ui.ButtonKind
import app.aitvaras.android.ui.chat.serverButtons
import app.aitvaras.android.ui.chat.serverWords
import uniffi.aitvaras_viewmodels.ChatServer
import uniffi.aitvaras_viewmodels.ServerAskView
import uniffi.aitvaras_viewmodels.ServerChoiceView
import uniffi.aitvaras_viewmodels.ServerConfirmView

/** design/turns.json: the Mac app tests the same cases (`SharedTurnsTests.swift`), so a chat reads the same on both. */
@RunWith(RobolectricTestRunner::class)
class SharedTurnsTest {
    private val cases = JSONObject(File(System.getProperty("aitvaras.turns")!!).readText())

    private fun <A> JSONArray?.map(each: (Any?) -> A): List<A> = if (this == null) emptyList() else List(length()) { each(if (isNull(it)) null else get(it)) }

    private fun activity(phase: TurnPhase = TurnPhase.WORKING, first: ULong = 0uL, below: ULong = 0uL) =
        TurnActivity(phase, true, emptyList(), emptyList(), 1u, 0u, null, null, null, null, 0uL, first = first, below = below)

    private fun item(kind: String): TranscriptItem {
        val text = Markdown("", emptyList())
        fun approval(waits: Boolean) = TranscriptItem.Approval("r", "c".takeIf { waits }, "Bash", "", "{}", emptyList(), true, null, !waits, waits, null, null)
        return when (kind) {
            "user" -> TranscriptItem.User("Go", true, emptyList())
            "handed" -> TranscriptItem.Handed("Task from", "Release", "a", "Go", "Go", "You are a subchat.", false)
            "answer" -> TranscriptItem.Assistant(text, false)
            "tool" -> TranscriptItem.Tool("Read", "a.rs", ToolRowState.SUCCEEDED, null, "", false, emptyList(), null, null)
            "approval" -> approval(true)
            "answered" -> approval(false)
            "plan" -> TranscriptItem.Plan("p", text, false, true)
            "reconnected" -> TranscriptItem.Marker("Connection was lost, continued automatically", MarkerTone.INFO)
            "question" -> TranscriptItem.Questions("q", emptyList(), false, true)
            else -> error(kind)
        }
    }

    @Test
    fun whatTheUserDidntTypeSaysTheSame() {
        val handed = cases.getJSONArray("handed").map { it as JSONObject }
        assertTrue(handed.isNotEmpty())
        fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)
        for (case in handed) {
            val name = case.getString("name")
            val item = case.getJSONObject("item")
            val words = HandedWords(
                TranscriptItem.Handed(
                    item.getString("summary"), item.text("from"), item.text("chat"), item.getString("line"), item.getString("text"),
                    item.getString("instructions"), item.getBoolean("edited"),
                ),
            )
            assertEquals(name, case.getString("row"), words.row)
            assertEquals(name, case.text("note"), words.note)
            assertEquals(name, case.text("opens"), words.opens)
            assertEquals(name, case.getJSONArray("open").map { (it as JSONArray).let { part -> part.getString(0) to part.getString(1) } }, words.open)
        }
    }

    @Test
    fun rowsAndPanelsHaveTheSamePlace() {
        val places = cases.getJSONArray("place").map { it as JSONObject }
        assertTrue(places.isNotEmpty())
        for (case in places) {
            val name = case.getString("name")
            val rows = case.getJSONArray("rows").map { row ->
                row as JSONObject
                val seq = row.getLong("seq").toULong()
                val turn = row.optJSONObject("activity")?.let { activity(first = it.optLong("first", seq.toLong()).toULong(), below = it.getLong("below").toULong()).copy(hasDetails = it.optBoolean("hasDetails", true)) }
                TranscriptRow(seq, item(row.getString("item")), grouped = row.optBoolean("grouped"), details = row.optBoolean("details"), activity = turn)
            }
            val placed = place(rows, case.optJSONArray("open").map { (it as Int).toULong() }.toSet())
            val shown = placed.map { if (it is Placed.Panel) "turn ${it.turn}" else "${it.seq}" }
            assertEquals(name, case.getJSONArray("shown").map { it as String }, shown)
            if (case.has("details")) assertEquals(name, case.getJSONArray("details").map { (it as Int).toULong() }, rows.filter { it.activity?.hasDetails == true }.map { it.seq })
            val waiting = placed.count { it is Placed.Row && it.row.item.waits }
            assertEquals(name, case.optJSONArray("waiting").map { it as String? }, List(waiting) { cardCount(it, waiting) })
        }
    }

    @Test
    fun aSummarySaysTheSame() {
        val summaries = cases.getJSONArray("summary").map { it as JSONObject }
        assertTrue(summaries.isNotEmpty())
        for (case in summaries) {
            val name = case.getString("name")
            val turn = activity(TurnPhase.valueOf(case.getString("phase").uppercase())).copy(
                steps = case.optJSONArray("steps").map { step -> (step as JSONArray).let { ActivityStep(it.getString(0), ActivityStepState.valueOf(it.getString(1).uppercase())) } },
                files = case.getInt("files").toUInt(), narration = if (case.has("narration")) case.getString("narration") else null,
                startedMs = 1_000uL, stoppedMs = 1_000uL + case.getLong("worked").toULong() * 1_000uL,
                commands = case.optInt("commands").toUInt(), memories = case.optInt("memories").toUInt(), alerts = case.optJSONArray("alerts").map { it as String },
                warned = if (case.has("warned")) case.getString("warned") else null,
                changes = case.optJSONArray("changes").map { change -> (change as JSONArray).let { FileChange(it.getString(0), it.number(1), it.number(2)) } },
                checks = case.optJSONArray("checks").map { check -> (check as JSONArray).let { CheckResult(it.getString(0), if (it.isNull(1)) null else it.getBoolean(1)) } },
                open = case.optBoolean("open"),
            )
            assertEquals(name, case.getString("title"), TurnWords.title(turn, 0))
            assertEquals(name, if (case.isNull("said")) null else case.getString("said"), turn.narration)
            assertEquals(name, case.getString("color"), TurnFacts.tint(turn).name.lowercase())
            assertEquals(name, case.getString("meta"), TurnFacts.meta(turn, 0))
            assertEquals(name, case.getJSONArray("facts").map { it as String }, TurnFacts.of(turn).map(::line))
        }
    }

    @Test
    fun aTurnThatDoesntGetOnSaysTheSame() {
        val stuck = cases.getJSONArray("stuck").map { it as JSONObject }
        assertTrue(stuck.isNotEmpty())
        for (case in stuck) {
            val name = case.getString("name")
            val note = if (case.has("note")) case.getString("note") else null
            val turn = activity().copy(stuck = TurnStuck(StuckKind.valueOf(case.getString("kind").uppercase()), 1_000uL, note))
            assertEquals(name, case.getString("title"), TurnWords.title(turn, 1_000 + case.getLong("seconds") * 1_000))
            assertEquals(name, case.getBoolean("button"), turn.offersStop)
        }
    }

    @Test
    fun theSameRequestReadsTheSame() {
        val requests = cases.getJSONArray("requests").map { it as JSONObject }
        assertTrue(requests.isNotEmpty())
        for (case in requests) {
            val name = case.getString("name")
            val input = case.getJSONObject("input")
            val warnings = case.optJSONArray("warnings").map { it as String }
            val content = RequestContent.of(case.getString("tool"), "", input.toString(), warnings)
            fun text(key: String) = if (case.isNull(key)) null else case.getString(key)
            assertEquals(name, text("title"), content.title)
            assertEquals(name, text("command") to text("reason"), content.shown(all = false))
            assertEquals(name, text("more"), content.more)
            assertEquals(name, warnings, content.warnings)
            assertEquals(name, input.getString("command"), content.shown(all = true).first)
            assertEquals(name, null, content.detail)
        }
    }

    @Test
    fun anExplanationReadsTheSame() {
        val explains = cases.getJSONArray("explains").map { it as JSONObject }
        assertTrue(explains.isNotEmpty())
        for (case in explains) {
            val name = case.getString("name")
            val warnings = case.optJSONArray("warnings").map { it as String }
            val content = RequestContent.of(case.getString("tool"), "", case.getJSONObject("input").toString(), warnings)
            val state = when (case.getString("state")) {
                "running" -> Explained.Running
                "done" -> Explained.Done(case.getString("text"))
                "failed" -> Explained.Failed("why")
                "off" -> Explained.Off
                else -> null
            }
            val words = content.head(state)
            fun text(key: String) = if (case.isNull(key)) null else case.getString(key)
            assertEquals(name, Triple(text("headline"), text("note"), text("said")), Triple(words.headline, words.note, words.said))
            assertEquals(name, case.getBoolean("button"), words.retries)
            assertEquals(name, warnings, content.warnings)
            assertEquals(name, case.optBoolean("risky"), content.risky)
        }
    }

    /** The core's test reads the same cases up to the card's data; here all of it shows, whole. */
    @Test
    fun whatIsSentShowsWhole() {
        val sent = cases.getJSONArray("publishes").map { it as JSONObject }
        assertTrue(sent.isNotEmpty())
        for (case in sent) {
            val name = case.getString("name")
            val texts = case.getJSONArray("texts").map { it as JSONArray }.map { it.getString(0) to it.getString(1) }
            val raw = texts.map { (label, text) -> PublishText(label, text.replace("⟨U+202E⟩", "\u202E")) }
            val pushes = case.getString("tool") == "aitvaras_git_push"
            val title = case.getString("title")
            val warnings = case.optJSONArray("warnings").map { it as String }
            val content = RequestContent.of(title, "s", "{\"text\":\"x\"}", warnings, title = title)
                .publishing(PublishView(pushes, case.getString("place"), raw), title)
            assertEquals(name, title to case.getString("place"), content.title to content.reason)
            assertEquals(name, texts, content.texts)
            assertEquals(name, null, content.detail)
            assertEquals(name, null, content.more)
            assertEquals(name, warnings.isNotEmpty(), content.risky)
        }
    }

    /** A server's card says all the core says, and has its own answers. */
    @Test
    fun theSameServerCards() {
        val cards = cases.getJSONArray("servers").map { it as JSONObject }
        assertTrue(cards.isNotEmpty())
        for (case in cards) {
            val name = case.getString("name")
            val title = case.getString("title")
            val lines = case.optJSONArray("lines").map { it as JSONArray }.map { it.getString(0) to it.getString(1) }
            val keys = case.optJSONArray("keys").map { it as String }
            val warnings = case.optJSONArray("warnings").map { it as String }
            val buttons = case.getJSONArray("buttons").map { it as String }
            val command = if (case.has("command")) case.getString("command") else null
            val reason = if (case.has("reason")) case.getString("reason") else null
            val asks = case.optJSONArray("asks").map { it as JSONArray }.map { ServerChoiceView(it.getString(0), it.getString(1), it.getString(2) == "change") }
            val warns = case.optBoolean("warns")
            // The core sends the labels of a question about whose server it is.
            val confirm = if (case.getString("tool") == "aitvaras_server" || asks.isNotEmpty()) null else (if (warns) buttons.reversed() else buttons).let { (no, yes) -> ServerConfirmView(yes, no, warns) }
            val place = case.getString("place")
            val view = ServerAskView(place, lines.map { PublishText(it.first, it.second) }, reason, command, keys, asks, asks.isNotEmpty(), confirm)
            val content = RequestContent.of(title, "s", "{\"command\":\"x\"}", warnings, title = title).onServer(view, title)
            assertEquals(name, title to place.ifEmpty { null }, content.title to content.reason)
            assertEquals(name, command, content.command)
            assertEquals(name, null, content.detail)
            // A command there is explained like any other (D30); a question about a server isn't.
            assertEquals(name, command != null, RequestContent.runsCommand("mcp__aitvaras__${case.getString("tool")}"))
            assertEquals(name, if (command == null) title else "Lists files.", content.head(Explained.Done("Lists files.")).headline)
            assertEquals(name, lines.map { it.second } + listOfNotNull(reason, keys.joinToString("\n").ifEmpty { null }), content.texts.map { it.second })
            assertEquals(name, warnings.isNotEmpty() || warns, content.risky)
            // Each button does what it says.
            val sent = mutableListOf<String>()
            val answers = ServerAnswers()
            val shown = serverButtons(view, answers, { sent += "no" }, { sent += "yes" }) { look, change, always -> sent += "$look $change $always" }
            if (shown == null) {
                assertEquals(name, listOf("Deny", "Allow once"), buttons)
                continue
            }
            assertEquals(name, buttons, shown.map { it.title })
            assertEquals(name, listOf(shown.last()), shown.filter { it.kind == ButtonKind.Primary })
            for (button in shown) button.action()
            val expected = buttons.map {
                when (it) {
                    "Only look" -> "[home] [] false"
                    "Look and change" -> "[] [home] false"
                    "Allow" -> "[backup] [home] false"
                    "Contact it", "Yes, it's mine", "Connect anyway" -> "yes"
                    else -> "no"
                }
            }
            assertEquals(name, expected, sent)
            if (asks.size < 2) continue
            answers[asks[0]] = ServerAnswer.Not
            answers.always = true
            shown.last().action()
            assertEquals(name, "[backup] [] true", sent.last())
            answers[asks[1]] = ServerAnswer.Not
            assertEquals(name, false, answers.any(asks))
        }
        assertEquals("home: look and change", serverWords(ChatServer("home", true)))
        assertEquals("nas: only look", serverWords(ChatServer("nas", false)))
    }

    @Test
    fun theSameProposalsWait() {
        val proposals = cases.getJSONArray("proposals").map { it as JSONObject }
        assertTrue(proposals.isNotEmpty())
        for (case in proposals) {
            val servers = case.getJSONArray("servers").map { ProposalServerView("s", "s", it as String, emptyList(), false, false, emptyList(), emptyList(), false, null) }
            assertEquals(case.getString("name"), case.getBoolean("waits"), ProposalView("p", 1u, case.getString("status"), false, emptyList(), emptyList(), servers).waits)
        }
    }

    /** The count on the cards below the transcript goes by it. */
    @Test
    fun onlyProposalsThatWaitCount() {
        fun proposal(id: String, server: String) =
            ProposalView(id, 1u, "approved", false, emptyList(), emptyList(), listOf(ProposalServerView("s", "s", server, emptyList(), false, false, emptyList(), emptyList(), false, null)))
        val row = DeviceRow("a", "a", true, DeviceLink.ONLINE, null, false, null, true)
        val device = PairedDevice(SilentRemote(), row, CoroutineScope(Dispatchers.Unconfined)) { _, _ -> }
        val transcript = Transcript { }
        val live = TranscriptLive(state = ChatState.RUNNING, queue = emptyList(), stop = null, nextWakeupMs = null, proposals = listOf(proposal("open", "ready"), proposal("done", "enabled")))
        transcript.apply(listOf(TranscriptPatch.Reset(emptyList(), 0uL, 0uL, live, null)))
        assertEquals(listOf("open"), countedBelow(device, "chat", transcript, emptyList()))
    }

    private fun chat(id: String, state: String, parent: String? = null, archived: Boolean = false, stuck: Boolean = false) = ChatSummary(
        id, "p", id, "bug", archived, "Claude Code", ChatAgent.CLAUDE_CODE, null, ChatState.valueOf(state.replace(Regex("[A-Z]")) { "_${it.value}" }.uppercase()), false, 1uL,
        ChatMode.AUTO, true, null, null, emptyList(), null, parent = parent, stuck = if (stuck) StuckKind.SILENT else null,
    )

    private fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)

    /** The core decides the status of a folded parent; its own tests and the Mac's compare the words. Here: that it's asked with the right chats. */
    @Test
    fun subchatsStandUnderTheirParent() {
        val lists = cases.getJSONArray("subchatList").map { it as JSONObject }
        assertTrue(lists.isNotEmpty())
        for (case in lists) {
            val name = case.getString("name")
            val chats = case.getJSONArray("chats").map { it as JSONObject }.map { chat(it.getString("id"), it.getString("state"), it.text("parent"), it.optBoolean("archived")) }
            val folded = case.optJSONArray("folded").map { it as String }
            val nodes = ChatFolder("p", "P", chats.filterNot { it.archived }.map { ChatOnDevice("mac", "Mac", it) }).recent
            val asked = mutableListOf<String>()
            val rows = nodes.flatMap { node ->
                val id = node.row.chat.id
                if (id !in folded) return@flatMap listOf(id) + node.subchats.map { "> ${it.chat.id}" }
                node.status { parent, subchats ->
                    assertEquals(name, node.row.chat.signal, parent)
                    asked += subchats.map { it.title }
                    null
                }
                assertEquals(name, node.subchats.map { it.chat.title }, asked)
                listOf("$id (${node.subchats.size})")
            }
            assertEquals(name, case.getJSONArray("rows").map { it as String }, rows)
        }
    }

    @Test
    fun theStripSaysTheSame() {
        val strips = cases.getJSONArray("strip").map { it as JSONObject }
        assertTrue(strips.isNotEmpty())
        for (case in strips) {
            val name = case.getString("name")
            val rows = case.getJSONArray("subchats").map { it as JSONObject }.map {
                val chat = chat(it.getString("id"), it.getString("state"), stuck = it.optBoolean("stuck")).copy(proposalWaits = it.optBoolean("proposalWaits"))
                PlacedSubchat(null, SubchatRow(chat, "", it.getInt("urgency").toUInt(), null, emptyList(), emptyList(), emptyList()))
            }
            val strip = SubchatStrip(Subchats.merged(rows))
            assertEquals(name, case.getString("title"), strip.title)
            assertEquals(name, case.getJSONArray("shown").map { it as String }, strip.shown.map { it.id })
            assertEquals(name, case.text("more"), strip.more)
            assertEquals(name, case.getBoolean("stopAll"), strip.canStop)
        }
    }

    @Test
    fun aStartSaysTheSame() {
        val starts = cases.getJSONArray("starts").map { it as JSONObject }
        assertTrue(starts.isNotEmpty())
        for (case in starts) {
            val name = case.getString("name")
            val card = WorkerCard(
                "s", "a", "p", "", listOf(WorkerChoice("server", "Home server", ChatAgent.CLAUDE_CODE, "sonnet", "medium", worktrees = true, online = true)),
                WorkerEdit("Check it", 0u, ChatMode.ASK, false), WorkerState.valueOf(case.getString("state").uppercase()), true,
            )
            val start = SubchatStart(card, case.text("subchat"))
            assertEquals(name, case.getString("title"), start.title)
            assertEquals(name, case.text("button"), start.action?.title)
            assertEquals(name, case.getBoolean("waits"), start.waits)
        }
    }

    @Test
    fun suggestedMessagesShowTheSame() {
        val suggested = cases.getJSONArray("suggested").map { it as JSONObject }
        assertTrue(suggested.isNotEmpty())
        for (case in suggested) {
            val shown = shownSuggestions(case.getJSONArray("suggestions").map { it as String }, case.getString("text"), case.getInt("attachments"))
            assertEquals(case.getString("name"), case.getJSONArray("shown").map { it as String }, shown)
        }
    }

    @Test
    fun aReviewOffersTheSame() {
        val reviews = cases.getJSONArray("reviews").map { it as JSONObject }
        assertEquals(ReviewState.entries.toSet(), reviews.map { ReviewState.valueOf(it.getString("state").uppercase()) }.toSet())
        for (case in reviews) {
            val name = case.getString("name")
            val words = ReviewWords(ReviewView("r1", ReviewState.valueOf(case.getString("state").uppercase()), "", canFix = case.getBoolean("canFix")))
            assertEquals(name, case.getString("tile"), if (words.finished) "finished" else "neutral")
            assertEquals(name, case.getJSONArray("buttons").map { it as String }, words.actions.map { it.title + if (words.isOn(it)) "" else " (off)" })
        }
    }

    @Test
    fun aWaitingMessageSaysTheSame() {
        val waiting = cases.getJSONArray("waiting").map { it as JSONObject }
        assertTrue(waiting.isNotEmpty())
        for (case in waiting) {
            val name = case.getString("name")
            val said = case.getJSONObject("message")
            val message = QueuedMessage(
                "a", "Hi", said.optBoolean("held"), said.text("waitingOn"), said.optBoolean("undelivered"), said.optBoolean("intoTurn"), said.optBoolean("fitsTurn"),
            )
            val working = case.getBoolean("working")
            val card = case.text("card")?.let { HandoverCardView("a", null, it == "summarizing", null) }
            assertEquals(name, case.text("note"), message.note(working, case.optBoolean("paused"), card))
            assertEquals(name, case.getJSONArray("buttons").map { it as String }, message.ways(working, card).map { it.title })
        }
    }

    @Test
    fun aUsageLimitSaysWhichAndWhen() {
        val limits = cases.getJSONArray("limits").map { it as JSONObject }
        assertTrue(limits.isNotEmpty())
        for (case in limits) {
            val resets = case.text("resets")?.let { Instant.parse(it).toEpochMilli().toULong() }
            val title = limitTitle(UsageLimitOptions(true, resets, false, emptyList()), case.getString("reason"), Instant.parse(case.getString("now")), ZoneOffset.UTC, Locale.US)
            assertEquals(case.getString("name"), case.getString("title"), title.replace('\u202f', ' '))
        }
    }

    private fun JSONArray.number(index: Int) = if (isNull(index)) null else getInt(index).toUInt()

    private fun line(fact: Fact) = "${fact.kind.name.lowercase()} ${fact.text}" + if (fact.added != null && fact.removed != null) " +${fact.added} −${fact.removed}" else ""
}
