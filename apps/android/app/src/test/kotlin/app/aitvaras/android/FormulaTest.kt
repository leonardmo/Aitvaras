package app.aitvaras.android

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import app.aitvaras.android.ui.chat.Formula
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode

/** LaTeX drawn on the phone, or left as its source (chat.md, "Rendering"; #534). */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FormulaTest {
    private fun of(tex: String, display: Boolean = true) = Formula.of(tex, 40f, display)

    @Test
    fun usualFormulasAreDrawn() {
        for (tex in listOf(
            "E = mc^2", "\\frac{a}{b}", "\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}", "\\sqrt[3]{x^2+1}", "\\int_0^\\infty e^{-x^2}\\,dx", "f'(x)", "\\|x\\| \\le 1",
            "\\begin{pmatrix} 1 & 0 \\\\ 0 & 1 \\end{pmatrix}", "f(x) = \\begin{cases} x & \\text{if } x > 0 \\\\[4pt] 0 & \\text{otherwise} \\end{cases}",
            "\\begin{aligned} a &= b + c \\\\ &= d \\end{aligned}", "\\left( \\frac{1}{2} \\right)", "\\lim_{x \\to 0} \\frac{\\sin x}{x}", "\\mathbb{R}^n", "\\hat{y}_i", "\\alpha\\beta",
            "\\binom{n}{k}", "\\operatorname*{arg\\,max}_\\theta L", "a \\\\ b",
        )) for (display in listOf(true, false)) assertNotNull(tex, of(tex, display))
    }

    @Test
    fun whatCantBeDrawnKeepsItsSource() {
        for (tex in listOf(
            "", " ", "\\unknown{x}", "\\frac{a}", "{a", "a}", "\\left( a", "a^b^c", "\\begin{pmatrix} 1", "\\begin{tikzpicture}\\end{tikzpicture}", "\\begin{matrix} a \\end{pmatrix}",
            "\\color{red} x", "\\", "\\text{a \$x\$}", "\\mathbb{b}", "x_",
        )) assertNull(tex, of(tex))
        // An agent's text can be anything: no crash and no endless work.
        assertNull(of("{".repeat(3_000) + "}".repeat(3_000)))
        assertNull(of("{".repeat(1_500) + "x" + "}".repeat(1_500)))
        assertNull(of("\\sqrt".repeat(700) + "x"))
        assertNull(of("x".repeat(5_000)))
        assertNull(of("\\begin{matrix}" + "a&".repeat(1_000) + "a\\end{matrix}"))
    }

    @Test
    fun limitsStandAboveOnlyInAFormulaOfItsOwn() {
        val own = of("\\sum_{i=1}^{n} i")!!
        val inline = of("\\sum_{i=1}^{n} i", display = false)!!
        assertTrue(own.ascent + own.descent > inline.ascent + inline.descent)
        assertTrue(of("\\frac{a}{b}")!!.descent > of("a")!!.descent)
    }

    /** Nothing reaches out of the room it takes, else a line above or below would be covered. */
    @Test
    fun aFormulaStaysInItsRoom() {
        for (tex in listOf("\\frac{x^2}{y_1}", "\\sqrt[3]{\\frac{a}{b}}", "\\left\\{ \\frac{a}{b} \\right\\}", "\\sum_{i=1}^{n} \\hat{x}_i", "\\begin{bmatrix} a & b \\\\ c & d \\end{bmatrix}")) {
            val formula = of(tex)!!
            val (width, height) = (formula.width.toInt() + 1) to (formula.ascent + formula.descent).toInt() + 1
            val margin = 30
            val picture = Bitmap.createBitmap(width + 2 * margin, height + 2 * margin, Bitmap.Config.ARGB_8888)
            formula.draw(Canvas(picture), margin.toFloat(), margin + formula.ascent, Color.BLACK)
            var inside = 0
            var outside = 0
            for (x in 0 until picture.width) for (y in 0 until picture.height) if (Color.alpha(picture.getPixel(x, y)) > 40) {
                // Half a line's width of a stroke may stand over the edge.
                if (x in margin - 3..margin + width + 3 && y in margin - 3..margin + height + 3) inside++ else outside++
            }
            assertTrue(tex, inside > 50)
            assertEquals(tex, 0, outside)
        }
    }
}
