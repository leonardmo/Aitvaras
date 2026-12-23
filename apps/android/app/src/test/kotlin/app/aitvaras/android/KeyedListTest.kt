package app.aitvaras.android

import app.aitvaras.android.session.KeyedList
import app.aitvaras.android.session.ListEdit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KeyedListTest {
    private val list = KeyedList<String>()

    @Test
    fun editsApplyInOrder() {
        assertFalse(list.hasLoaded)
        list.apply(listOf(ListEdit.Reset(listOf("a", "b")), ListEdit.Insert(1, "x"), ListEdit.Remove(0), ListEdit.Update(1, "c")))
        assertEquals(listOf("x", "c"), list.rows)
        assertTrue(list.hasLoaded)
    }

    @Test
    fun anEditThatDoesNotFitKeepsTheListUntilTheNextReset() {
        list.apply(listOf(ListEdit.Reset(listOf("a"))))
        list.apply(listOf(ListEdit.Remove(4), ListEdit.Insert(3, "x"), ListEdit.Update(1, "y")))
        assertEquals(listOf("a"), list.rows)
        assertTrue(list.outOfSync)
        list.apply(listOf(ListEdit.Reset(listOf("b"))))
        assertEquals(listOf("b"), list.rows)
        assertFalse(list.outOfSync)
    }
}
