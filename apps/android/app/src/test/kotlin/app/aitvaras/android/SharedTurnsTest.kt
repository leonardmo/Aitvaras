package app.aitvaras.android

import app.aitvaras.android.session.Fact
import app.aitvaras.android.session.PairedDevice
import app.aitvaras.android.session.Placed
import app.aitvaras.android.session.Transcript
import app.aitvaras.android.session.TurnFacts
import app.aitvaras.android.ui.chat.RequestContent
import app.aitvaras.android.session.TurnWords
import app.aitvaras.android.session.cardCount
import app.aitvaras.android.session.offersStop
import app.aitvaras.android.session.place
import app.aitvaras.android.session.waits
import app.aitvaras.android.ui.chat.countedBelow
import java.io.File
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
import uniffi.aitvaras_viewmodels.StuckKind
import uniffi.aitvaras_viewmodels.ToolRowState
import uniffi.aitvaras_viewmodels.TranscriptItem
import uniffi.aitvaras_viewmodels.TranscriptLive
import uniffi.aitvaras_viewmodels.TranscriptPatch
import uniffi.aitvaras_viewmodels.TranscriptRow
import uniffi.aitvaras_viewmodels.TurnActivity
import uniffi.aitvaras_viewmodels.TurnPhase
import uniffi.aitvaras_viewmodels.TurnStuck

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
    fun rowsAndPanelsHaveTheSamePlace() {
        val places = cases.getJSONArray("place").map { it as JSONObject }
        assertTrue(places.isNotEmpty())
        for (case in places) {
            val name = case.getString("name")
            val rows = case.getJSONArray("rows").map { row ->
                row as JSONObject
                val seq = row.getLong("seq").toULong()
                val turn = row.optJSONObject("activity")?.let { activity(first = it.optLong("first", seq.toLong()).toULong(), below = it.getLong("below").toULong()) }
                TranscriptRow(seq, item(row.getString("item")), grouped = row.optBoolean("grouped"), details = row.optBoolean("details"), activity = turn)
            }
            val placed = place(rows, case.optJSONArray("open").map { (it as Int).toULong() }.toSet())
            val shown = placed.map { if (it is Placed.Panel) "turn ${it.turn}" else "${it.seq}" }
            assertEquals(name, case.getJSONArray("shown").map { it as String }, shown)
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
            )
            assertEquals(name, case.getString("title"), TurnWords.title(turn, 0))
            assertEquals(name, if (case.isNull("said")) null else case.getString("said"), TurnWords.narration(turn))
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
        assertEquals(listOf("open"), countedBelow(device, "chat", transcript))
    }

    private fun JSONArray.number(index: Int) = if (isNull(index)) null else getInt(index).toUInt()

    private fun line(fact: Fact) = "${fact.kind.name.lowercase()} ${fact.text}" + if (fact.added != null && fact.removed != null) " +${fact.added} −${fact.removed}" else ""
}
