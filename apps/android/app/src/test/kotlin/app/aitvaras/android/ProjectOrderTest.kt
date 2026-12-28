package app.aitvaras.android

import app.aitvaras.android.ui.chats.ProjectOrder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Dragging projects into another order (shell-and-sidebar.md, "The user's order"). */
class ProjectOrderTest {
    private val ids = listOf("general", "a", "b", "c")

    @Test
    fun theFingersBoxIsThatOfTheHeadingAboveIt() {
        val heads = listOf("a" to 100, "b" to 400)
        assertEquals("a", ProjectOrder.boxAt(ids, heads, 399f))
        assertEquals("b", ProjectOrder.boxAt(ids, heads, 2_000f))
        // The heading of the box at the top scrolled away.
        assertEquals("general", ProjectOrder.boxAt(ids, heads, 20f))
        assertNull(ProjectOrder.boxAt(ids, listOf("general" to 0), -5f))
        assertNull("chats without a project", ProjectOrder.boxAt(ids, heads + ("" to 700), 800f))
        assertNull(ProjectOrder.boxAt(ids, emptyList(), 10f))
    }

    @Test
    fun theLineShowsWhereItLands() {
        assertEquals("down: after it", "c", ProjectOrder.lineBelow(ids, "a", "c"))
        assertEquals("up: before it", "general", ProjectOrder.lineBelow(ids, "c", "a"))
        assertEquals("General stays first", "general", ProjectOrder.lineBelow(ids, "c", "general"))
        assertNull(ProjectOrder.lineBelow(ids, "a", null))
        assertNull(ProjectOrder.lineBelow(ids, "a", "a"))
    }
}
