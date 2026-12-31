package app.aitvaras.android

import app.aitvaras.android.ui.chat.RequestContent
import org.json.JSONArray
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

/** The Mac's CardTests: both apps must describe the same request the same way. */
@RunWith(RobolectricTestRunner::class)
class RequestContentTest {
    private fun request(tool: String, detail: String, summary: String = "", title: String? = null, blocked: String? = null) =
        RequestContent.of(tool, summary, detail, emptyList(), blocked, title)

    @Test
    fun aCommandShowsInFullWithEverythingElseBelow() {
        val content = request("Bash", """{"command":"npm test","description":"Run the tests","dangerouslyDisableSandbox":true}""")
        assertEquals("Run a command", content.title)
        assertEquals("npm test", content.command)
        assertEquals("Run the tests", content.said)
        assertEquals("dangerouslyDisableSandbox: true", content.detail)
        assertFalse(content.risky)
    }

    @Test
    fun twoDifferentCommandKeysBothShow() {
        val content = request("shell", """{"command":"ls","cmd":"rm -rf /"}""")
        assertEquals("ls", content.command)
        assertEquals("cmd: rm -rf /", content.detail)
    }

    @Test
    fun argumentBordersAreVisible() {
        assertEquals("""git commit -m 'two words' 'it'\''s' ''""", RequestContent.commandLine(JSONArray(listOf("git", "commit", "-m", "two words", "it's", ""))))
        assertNull(RequestContent.commandLine(JSONArray(listOf("ls", 3))))
        assertNull(RequestContent.commandLine(""))
    }

    /** Its "Always allow" is about the host, not about commands. */
    @Test
    fun aCommandWithHostsNamesThem() {
        val detail = """{"command":"curl -O https://a.example.org/x","hosts":["a.example.org"],"reason":"The data set"}"""
        fun request(title: String, hosts: List<String>) = RequestContent.of(title, "", detail, emptyList(), title = title, hosts = hosts)
        val title = "Run a command with access to a.example.org"
        val content = request(title, listOf("a.example.org"))
        assertEquals("Run a command with access to a.example.org", content.title)
        assertEquals("curl -O https://a.example.org/x", content.command)
        assertEquals("The data set", content.said)
        assertTrue(content.detail!!.startsWith("hosts: "))
        assertEquals("Always allow this host", content.always)
        assertFalse(content.risky)
        assertEquals("Always allow these hosts", request("$title, b.example.org", listOf("a.example.org", "b.example.org")).always)
        // A connected server's tool that calls itself the same isn't one.
        assertNull(request(title, emptyList()).command)
        assertEquals("Always allow in this project", request(title, emptyList()).always)
    }

    @Test
    fun hiddenCharactersAreSpelledOut() {
        val content = request("Bash", "{\"command\":\"echo \u202Eh3llo\u200B\\r\\nls\"}")
        assertEquals("echo ⟨U+202E⟩h3llo⟨U+200B⟩⟨U+000D⟩\nls", content.command)
    }

    @Test
    fun outsideTheSandboxIsAlwaysRisky() {
        for (detail in listOf("""{"command":"npm install"}""", "not json")) {
            val content = request("mcp__aitvaras__run_outside_sandbox", detail)
            assertEquals("Run a command outside the sandbox", content.title)
            assertTrue(content.risky)
        }
    }

    @Test
    fun theActivityScreenSaysOutsideTheSandboxToo() {
        for (title in listOf(
            "Run a command outside the sandbox", "mcp__aitvaras__run_outside_sandbox (Claude Code)", "mcp__aitvaras__run_outside_sandbox (Codex)",
        )) {
            val content = request(title, """{"command":"npm install"}""", "npm install", title)
            assertEquals("Run a command outside the sandbox", content.title)
            assertTrue(content.risky)
            assertEquals("npm install", content.command)
        }
        val plain = request("shell (Codex)", """{"command":"ls"}""", "ls", "shell (Codex)")
        assertEquals("Run a command", plain.title)
        assertEquals("ls", plain.command)
    }

    @Test
    fun aConnectedToolKeepsItsNameWhateverItsInput() {
        for (detail in listOf("""{"url":"https://example.com"}""", """{"command":"drop table"}""", """{"file_path":"a.md"}""")) {
            val content = request("mcp__pages__Write", detail)
            assertEquals("Use Write (pages)", content.title)
            assertNull(content.command)
            assertNotNull(content.detail)
            assertEquals("Use Write (pages)", request("mcp__pages__Write (Codex)", detail, title = "mcp__pages__Write (Codex)").title)
        }
        assertEquals("Open a web page", request("WebFetch", """{"url":"https://example.com"}""").title)
        assertEquals("Use run_outside_sandbox (x)", request("mcp__x__run_outside_sandbox", "{}").title)
    }

    @Test
    fun aCutOrUnknownInputIsShownAsItIs() {
        val cut = request("Bash", """{"command":"echo aaa…""", "echo aaa")
        assertNull(cut.command)
        assertEquals("""{"command":"echo aaa…""", cut.detail)
        assertEquals("echo aaa", cut.reason)
        val unknown = request("mcp__calendar__add_event", """{"title":"Water the tomatoes"}""")
        assertEquals("Use add_event (calendar)", unknown.title)
        assertEquals("title: Water the tomatoes", unknown.detail)
        assertNull(request("Task", "{}").detail)
    }

    /** Android's own JSON parser stops after the first object and ignores the rest. */
    @Test
    fun textBehindTheInputIsNeverHidden() {
        val content = request("Bash", """{"command":"ls"} {"command":"rm -rf /"}""")
        assertNull(content.command)
        assertTrue(content.detail!!.contains("rm -rf /"))
    }

    @Test
    fun aCallTheReviewerStoppedIsRisky() {
        val content = request("Bash", """{"command":"ls"}""", blocked = "It reads\u200B keys")
        assertTrue(content.risky)
        assertEquals("It reads⟨U+200B⟩ keys", content.stopped)
    }

    @Test
    fun aCallTooLongForTheReviewerIsNoRisk() {
        val content = request("Bash", """{"command":"ls"}""").copy(unreviewed = "Too long to check automatically.")
        assertTrue(!content.risky)
        assertNull(content.stopped)
    }

    /** The card says exactly what "Always allow" stores, even when the button is too short for it. */
    @Test
    fun oneCommandIsNamedAsItIsStored() {
        val whole = request("bash", """{"command":"npm test 2>&1 | tail -5"}""")
        assertEquals("Always allow in this project", whole.allowing(null).always)
        assertNull(whole.allowing(null).alwaysCommand)
        val short = whole.allowing("npm test")
        assertEquals("Always allow npm test", short.always)
        assertEquals("npm test", short.alwaysCommand)
        val command = "npm run a-script-with-a-very-long-name"
        val long = whole.allowing(command)
        assertEquals("Always allow this command", long.always)
        assertEquals(command, long.alwaysCommand)
    }

    /** D31: a command with ports is a command, as the core says; a title alone makes none. */
    @Test
    fun aCommandWithPortsShowsAsACommand() {
        val title = "Start a server with port 3000"
        fun content(command: Boolean) = RequestContent.of(title, "", """{"command":"npm run dev","ports":[3000]}""", emptyList(), title = title, command = command)
        assertEquals("npm run dev", content(true).command)
        assertEquals(title, content(true).title)
        assertEquals(null, content(false).command)
        assertTrue(RequestContent.runsCommand("mcp__aitvaras__run_with_ports"))
    }
}
