package app.aitvaras.android.ui.chat

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Typeface

/**
 * LaTeX math drawn natively (chat.md, "Rendering"). [of] is null for whatever it can't draw, and the caller then
 * shows the source. The text comes from an agent, so its length and depth are limited.
 */
internal class Formula private constructor(private val box: Box) {
    val width get() = box.width

    /** Never negative: an underscore lies wholly below the baseline, a quote mark wholly above it. */
    val ascent get() = box.ascent.coerceAtLeast(0f)
    val descent get() = box.descent.coerceAtLeast(0f)

    /** With its left end at [x] and its baseline at [y]. */
    fun draw(canvas: Canvas, x: Float, y: Float, color: Int) = box.draw(canvas, x, y, color)

    companion object {
        private const val LONGEST = 4_000

        /** In pixels. Compose keeps both sizes of a layout in one number, and crashes when they don't fit in it. */
        private const val WIDEST = 30_000f
        private const val HIGHEST = 8_000f

        /** [size]: of the text around it, in pixels. [display]: a formula of its own, with its limits above and below. */
        fun of(tex: String, size: Float, display: Boolean): Formula? {
            if (tex.length > LONGEST) return null
            return try {
                val box = Parser(tex).all(Style(size, display))
                Formula(box).takeIf { it.width > 0 && it.width <= WIDEST && it.ascent + it.descent > 0 && it.ascent + it.descent <= HIGHEST }
            } catch (_: Undrawable) {
                null
            }
        }
    }
}

private class Undrawable : Exception()

private fun undrawable(): Nothing = throw Undrawable()

private enum class Kind { Ordinary, Operator, Binary, Relation, Open, Close, Punctuation }

/** Something with a baseline. */
private class Box(
    val width: Float, val ascent: Float, val descent: Float, val kind: Kind = Kind.Ordinary,
    /** Scripts stand above and below it where there is room. */
    val limits: Boolean = false,
    val draw: (Canvas, Float, Float, Int) -> Unit = { _, _, _, _ -> },
) {
    fun like(kind: Kind, limits: Boolean = false) = Box(width, ascent, descent, kind, limits, draw)
}

private data class Style(val size: Float, val display: Boolean, val script: Int = 0, val face: Face = Face.Math) {
    /** Of a power, an index or a limit. */
    fun smaller() = if (script >= 2) copy(display = false) else copy(size = size * 0.72f, display = false, script = script + 1)

    /** Of what stands above or below the line of a fraction. */
    fun part() = if (display) copy(display = false) else smaller()

    /** Where the line of a fraction is, above the baseline. */
    val axis get() = size * 0.26f
    val line get() = (size * 0.05f).coerceAtLeast(1f)
}

private enum class Face { Math, Upright, Bold, Italic, Sans, Mono, Double, Script }

private class Parser(private val tex: String) {
    private var at = 0
    private var depth = 0

    fun all(style: Style): Box {
        val box = lines(style)
        if (at < tex.length) undrawable()
        return box
    }

    /** Lines apart from each other by a double backslash, as some agents write them without an environment. */
    private fun lines(style: Style): Box {
        val rows = mutableListOf(listOf(row(style)))
        while (newLine()) rows += listOf(row(style))
        return if (rows.size == 1) rows[0][0] else table(rows, style, "l")
    }

    private fun peek() = tex.getOrNull(at)

    private fun takes(text: String): Boolean = tex.startsWith(text, at).also { if (it) at += text.length }

    /** A double backslash, also with the room it asks for after it: "\\[4pt]". */
    private fun newLine(): Boolean {
        if (!takes("\\\\")) return false
        Regex("""\s*\[[-0-9. a-z]*]""").matchAt(tex, at)?.let { at = it.range.last + 1 }
        return true
    }

    private fun skipBlanks() {
        while (peek()?.isWhitespace() == true) at++
    }

    private fun command(): String? {
        if (peek() != '\\') return null
        val from = at + 1
        var end = from
        while (tex.getOrNull(end)?.let { it in 'a'..'z' || it in 'A'..'Z' } == true) end++
        if (end == from) end++
        return if (end > tex.length) undrawable() else tex.substring(from, end)
    }

    private fun ends(): Boolean {
        skipBlanks()
        return when (peek()) {
            null, '}', '&' -> true
            '\\' -> command() in setOf("\\", "right", "end")
            else -> false
        }
    }

    private fun row(style: Style): Box {
        if (++depth > DEEPEST) undrawable()
        val boxes = mutableListOf<Box>()
        while (!ends()) boxes += scripted(style)
        depth--
        return joined(boxes, style)
    }

    /** `{…}`, or the one thing that comes next. */
    private fun argument(style: Style): Box {
        skipBlanks()
        if (peek() == null) undrawable()
        if (!takes("{")) return atom(style)
        val box = row(style)
        if (!takes("}")) undrawable()
        return box
    }

    /** What is between the braces, as it is. */
    private fun words(): String {
        skipBlanks()
        if (!takes("{")) undrawable()
        val from = at
        var open = 1
        while (true) {
            when (peek() ?: undrawable()) {
                '\\' -> at++
                '{' -> open++
                '}' -> if (--open == 0) return tex.substring(from, at++)
            }
            at++
        }
    }

    private fun scripted(style: Style): Box {
        var base = if (peek() == '^' || peek() == '_') Box(0f, style.size * 0.5f, 0f) else atom(style)
        var above: Box? = null
        var below: Box? = null
        var primes = ""
        while (true) {
            skipBlanks()
            when {
                takes("\\limits") -> base = base.like(base.kind, limits = true)
                takes("\\nolimits") -> base = base.like(base.kind)
                takes("'") -> primes += "′"
                takes("^") -> if (above == null) above = argument(style.smaller()) else undrawable()
                takes("_") -> if (below == null) below = argument(style.smaller()) else undrawable()
                else -> break
            }
        }
        if (primes.isNotEmpty()) above = joined(listOfNotNull(text(primes, style.smaller().copy(face = Face.Upright)), above), style.smaller())
        if (above == null && below == null) return base
        return if (base.limits && style.display) stacked(base, above, below, style) else beside(base, above, below, style)
    }

    private fun atom(style: Style): Box {
        if (++depth > DEEPEST) undrawable()
        return one(style).also { depth-- }
    }

    private fun one(style: Style): Box {
        val char = peek() ?: undrawable()
        if (char == '\\') return command(style)
        if (takes("{")) {
            val box = row(style)
            if (!takes("}")) undrawable()
            return box
        }
        val code = tex.codePointAt(at)
        at += Character.charCount(code)
        val sign = String(Character.toChars(code))
        return when {
            char == '~' -> space(style, 0.25f)
            char in "^_}&#%$" -> undrawable()
            char == '-' -> symbol("−", style, Kind.Binary)
            char == '*' -> symbol("∗", style, Kind.Binary)
            char in "+" -> symbol(sign, style, Kind.Binary)
            char in "=<>:" -> symbol(sign, style, Kind.Relation)
            char in ",;" -> symbol(sign, style, Kind.Punctuation)
            char in "([" -> symbol(sign, style, Kind.Open)
            char in ")]!?" -> symbol(sign, style, Kind.Close)
            else -> text(sign, style)
        }
    }

    private fun command(style: Style): Box {
        val name = command() ?: undrawable()
        at += 1 + name.length
        SPACES[name]?.let { return space(style, it) }
        SYMBOLS[name]?.let { return symbol(it, style, Kind.Ordinary) }
        BINARY[name]?.let { return symbol(it, style, Kind.Binary) }
        RELATIONS[name]?.let { return symbol(it, style, Kind.Relation) }
        BIG[name]?.let { return big(it, style, limits = !name.contains("int")) }
        if (name in FUNCTIONS) return text(FUNCTIONS.getValue(name), style.copy(face = Face.Upright)).like(Kind.Operator, limits = name in WITH_LIMITS)
        FACES[name]?.let { face -> return argument(style.copy(face = face)) }
        ACCENTS[name]?.let { return accent(it, argument(style), style) }
        return when (name) {
            "frac" -> fraction(argument(style.part()), argument(style.part()), style)
            "dfrac", "cfrac" -> style.copy(display = true).let { fraction(argument(it.part()), argument(it.part()), it) }
            "tfrac" -> style.copy(display = false).let { fraction(argument(it.part()), argument(it.part()), it) }
            "binom" -> fenced("(", fraction(argument(style.part()), argument(style.part()), style, line = false), ")", style)
            "sqrt" -> {
                skipBlanks()
                val index = if (takes("[")) root(style.smaller().smaller()) else null
                radical(argument(style), index, style)
            }
            "text", "textrm", "textnormal", "mbox" -> plain(style, Face.Upright)
            "textbf" -> plain(style, Face.Bold)
            "textit", "emph" -> plain(style, Face.Italic)
            "texttt" -> plain(style, Face.Mono)
            "operatorname" -> {
                val limits = takes("*")
                argument(style.copy(face = Face.Upright)).like(Kind.Operator, limits)
            }
            "overline", "bar" -> ruled(argument(style), style, above = true)
            "underline" -> ruled(argument(style), style, above = false)
            "left" -> {
                val open = delimiter()
                val inside = row(style)
                if (!takes("\\right")) undrawable()
                fenced(open, inside, delimiter(), style)
            }
            "big", "bigl", "bigr", "bigm" -> sized(style, 1.2f)
            "Big", "Bigl", "Bigr", "Bigm" -> sized(style, 1.8f)
            "bigg", "biggl", "biggr", "biggm" -> sized(style, 2.4f)
            "Bigg", "Biggl", "Biggr", "Biggm" -> sized(style, 3f)
            "displaystyle" -> row(style.copy(display = true))
            "textstyle" -> row(style.copy(display = false))
            "stackrel", "overset" -> {
                val above = argument(style.smaller())
                stacked(argument(style), above, null, style).like(Kind.Relation)
            }
            "underset" -> {
                val below = argument(style.smaller())
                stacked(argument(style), null, below, style).like(Kind.Relation)
            }
            "tag" -> joined(listOf(space(style, 2f), text("(", style), plain(style, Face.Upright), text(")", style)), style)
            "begin" -> environment(style)
            "{" -> symbol("{", style, Kind.Open)
            "}" -> symbol("}", style, Kind.Close)
            "langle", "lfloor", "lceil", "lbrace", "lbrack", "lvert", "lVert" -> symbol(DELIMITERS.getValue("\\$name"), style, Kind.Open)
            "rangle", "rfloor", "rceil", "rbrace", "rbrack", "rvert", "rVert" -> symbol(DELIMITERS.getValue("\\$name"), style, Kind.Close)
            else -> undrawable()
        }
    }

    /** The index of a root, up to its bracket. */
    private fun root(style: Style): Box {
        val boxes = mutableListOf<Box>()
        while (!takes("]")) {
            if (ends()) undrawable()
            boxes += scripted(style)
        }
        return joined(boxes, style)
    }

    private fun plain(style: Style, face: Face): Box {
        val words = words()
        // Math inside words, and commands other than an escaped sign.
        if (Regex("""\$|\\[a-zA-Z]""").containsMatchIn(words)) undrawable()
        return text(words.replace(Regex("""\\(.)"""), "$1").replace('~', ' ').ifEmpty { return Box(0f, 0f, 0f) }, style.copy(face = face))
    }

    private fun delimiter(): String {
        skipBlanks()
        val name = command()?.let { "\\$it" } ?: peek()?.toString() ?: undrawable()
        at += name.length
        return DELIMITERS[name] ?: undrawable()
    }

    private fun sized(style: Style, times: Float): Box {
        val sign = delimiter()
        val half = style.size * times / 2
        val kind = if (sign in "([{⟨⌊⌈") Kind.Open else if (sign in ")]}⟩⌋⌉") Kind.Close else Kind.Ordinary
        return fence(sign, style.axis + half, half - style.axis, style).like(kind)
    }

    private fun environment(style: Style): Box {
        val name = words().removeSuffix("*")
        var columns = "c"
        if (name == "array") columns = words().filter { it in "lcr" }.ifEmpty { "c" }
        val (open, close) = when (name) {
            "matrix", "smallmatrix", "array", "aligned", "align", "gathered", "gather", "split", "equation" -> "" to ""
            "pmatrix" -> "(" to ")"
            "bmatrix" -> "[" to "]"
            "Bmatrix" -> "{" to "}"
            "vmatrix" -> "|" to "|"
            "Vmatrix" -> "‖" to "‖"
            "cases" -> "{" to ""
            else -> undrawable()
        }
        val aligned = name in setOf("aligned", "align", "split")
        if (aligned) columns = "rl"
        if (name == "cases") columns = "ll"
        val inner = if (aligned || name.startsWith("gather") || name == "equation") style else style.copy(display = false)
        val rows = mutableListOf<List<Box>>()
        do {
            val cells = mutableListOf(row(inner))
            while (takes("&")) cells += row(inner)
            rows += cells
            if (rows.sumOf { it.size } > MOST_CELLS) undrawable()
        } while (newLine())
        if (!takes("\\end")) undrawable()
        if (words().removeSuffix("*") != name) undrawable()
        // An empty last line only ends the one before it.
        if (rows.size > 1 && rows.last().all { it.width == 0f }) rows.removeAt(rows.lastIndex)
        return fenced(open, table(rows, inner, columns, tight = aligned), close, style)
    }

    private companion object {
        const val DEEPEST = 60
        const val MOST_CELLS = 400
    }
}

private fun space(style: Style, ems: Float) = Box(style.size * ems, 0f, 0f)

private fun typeface(face: Face, letter: Boolean): Typeface = when (face) {
    Face.Math, Face.Script -> if (letter) Typeface.create(Typeface.SERIF, Typeface.ITALIC) else Typeface.SERIF
    Face.Italic -> Typeface.create(Typeface.SERIF, Typeface.ITALIC)
    Face.Bold -> Typeface.create(Typeface.SERIF, Typeface.BOLD)
    Face.Upright, Face.Double -> Typeface.SERIF
    Face.Sans -> Typeface.SANS_SERIF
    Face.Mono -> Typeface.MONOSPACE
}

private fun pen(style: Style, letter: Boolean = false) = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    textSize = style.size
    typeface = typeface(style.face, letter)
}

private fun text(words: String, style: Style): Box {
    val shown = if (style.face == Face.Double) words.map { DOUBLE[it] ?: undrawable() }.joinToString("") else words
    val pen = pen(style, words.length == 1 && words[0].isLetter())
    var from = 0
    while (from < shown.length) {
        val sign = String(Character.toChars(shown.codePointAt(from)))
        // Better the source than an empty box.
        if (sign.isNotBlank() && !pen.hasGlyph(sign)) undrawable()
        from += sign.length
    }
    val bounds = android.graphics.Rect()
    pen.getTextBounds(shown, 0, shown.length, bounds)
    // A slanted letter may reach out of its own width.
    val width = maxOf(pen.measureText(shown), bounds.right.toFloat())
    return Box(width, -bounds.top.toFloat(), bounds.bottom.toFloat()) { canvas, x, y, color ->
        pen.setColor(color)
        canvas.drawText(shown, x, y, pen)
    }
}

private fun symbol(sign: String, style: Style, kind: Kind) =
    text(sign, if (style.face == Face.Bold) style else style.copy(face = Face.Upright)).like(kind)

private fun big(sign: String, style: Style, limits: Boolean): Box {
    val box = text(sign, style.copy(size = style.size * if (style.display) 1.7f else 1.2f, face = Face.Upright))
    // Centered on the line of a fraction.
    val down = (box.ascent - box.descent) / 2 - style.axis
    return Box(box.width, box.ascent - down, box.descent + down, Kind.Operator, limits) { canvas, x, y, color -> box.draw(canvas, x, y + down, color) }
}

private fun gap(before: Kind, next: Kind, style: Style): Float {
    if (style.script > 0) return if (before == Kind.Operator && next == Kind.Ordinary) style.size * 0.12f else 0f
    return style.size * when {
        before == Kind.Relation && next == Kind.Relation -> 0f
        before == Kind.Relation || next == Kind.Relation -> 0.28f
        before == Kind.Binary || next == Kind.Binary -> 0.22f
        before == Kind.Punctuation -> 0.17f
        before == Kind.Operator && next != Kind.Open && next != Kind.Close && next != Kind.Punctuation -> 0.17f
        next == Kind.Operator && (before == Kind.Ordinary || before == Kind.Close) -> 0.17f
        else -> 0f
    }
}

private fun joined(boxes: List<Box>, style: Style): Box {
    if (boxes.size == 1) return boxes[0]
    // A sign with nothing before it belongs to what comes after: "−x".
    val kinds = boxes.map { it.kind }.toMutableList()
    for (index in kinds.indices) if (kinds[index] == Kind.Binary) {
        val before = kinds.getOrNull(index - 1)
        if (before == null || index == kinds.lastIndex || before in setOf(Kind.Binary, Kind.Relation, Kind.Open, Kind.Punctuation, Kind.Operator)) kinds[index] = Kind.Ordinary
    }
    val at = FloatArray(boxes.size)
    var width = 0f
    for ((index, box) in boxes.withIndex()) {
        if (index > 0) width += gap(kinds[index - 1], kinds[index], style)
        at[index] = width
        width += box.width
    }
    return Box(width, boxes.maxOfOrNull { it.ascent } ?: 0f, boxes.maxOfOrNull { it.descent } ?: 0f) { canvas, x, y, color ->
        for ((index, box) in boxes.withIndex()) box.draw(canvas, x + at[index], y, color)
    }
}

private fun beside(base: Box, above: Box?, below: Box?, style: Style): Box {
    val em = style.size
    var up = maxOf(em * 0.38f, base.ascent - em * 0.28f)
    var down = maxOf(em * 0.18f, base.descent + em * 0.08f)
    if (above != null) up = maxOf(up, above.descent + em * 0.2f)
    if (above != null && below != null) {
        val between = up - above.descent + down - below.ascent
        if (between < em * 0.12f) (em * 0.12f - between).let {
            up += it / 2
            down += it / 2
        }
    }
    val space = em * 0.04f
    return Box(
        base.width + space + maxOf(above?.width ?: 0f, below?.width ?: 0f) + space,
        maxOf(base.ascent, above?.let { up + it.ascent } ?: 0f), maxOf(base.descent, below?.let { down + it.descent } ?: 0f), base.kind,
    ) { canvas, x, y, color ->
        base.draw(canvas, x, y, color)
        above?.draw(canvas, x + base.width + space, y - up, color)
        below?.draw(canvas, x + base.width + space, y + down, color)
    }
}

private fun stacked(base: Box, above: Box?, below: Box?, style: Style): Box {
    val space = style.size * 0.14f
    val width = maxOf(base.width, above?.width ?: 0f, below?.width ?: 0f)
    val up = base.ascent + space + (above?.descent ?: 0f)
    val down = base.descent + space + (below?.ascent ?: 0f)
    return Box(width, if (above == null) base.ascent else up + above.ascent, if (below == null) base.descent else down + below.descent, base.kind) { canvas, x, y, color ->
        base.draw(canvas, x + (width - base.width) / 2, y, color)
        above?.draw(canvas, x + (width - above.width) / 2, y - up, color)
        below?.draw(canvas, x + (width - below.width) / 2, y + down, color)
    }
}

private fun stroke(style: Style, color: Int, width: Float = style.line) = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    this.style = Paint.Style.STROKE
    strokeWidth = width
    strokeJoin = Paint.Join.ROUND
    setColor(color)
}

private fun fraction(top: Box, bottom: Box, style: Style, line: Boolean = true): Box {
    val space = style.size * if (style.display) 0.16f else 0.1f
    val side = style.size * 0.1f
    val width = maxOf(top.width, bottom.width) + 2 * side
    val up = style.axis + space + top.descent
    val down = bottom.ascent + space - style.axis
    return Box(width + 2 * side, up + top.ascent, down + bottom.descent) { canvas, x, y, color ->
        top.draw(canvas, x + side + (width - top.width) / 2, y - up, color)
        bottom.draw(canvas, x + side + (width - bottom.width) / 2, y + down, color)
        if (line) canvas.drawLine(x + side, y - style.axis, x + side + width, y - style.axis, stroke(style, color))
    }
}

private fun radical(inside: Box, index: Box?, style: Style): Box {
    val em = style.size
    val hook = em * 0.55f
    val top = maxOf(inside.ascent, em * 0.6f) + em * 0.16f
    val low = maxOf(inside.descent, em * 0.05f) + em * 0.04f
    val before = index?.let { (it.width - hook * 0.45f).coerceAtLeast(0f) } ?: 0f
    val lift = (top + low) * 0.55f - low
    return Box(before + hook + inside.width + em * 0.1f, maxOf(top + style.line, index?.let { lift + it.descent + it.ascent } ?: 0f), low) { canvas, x, y, color ->
        val from = x + before
        val path = Path().apply {
            moveTo(from + em * 0.04f, y + low - (top + low) * 0.42f)
            lineTo(from + em * 0.16f, y + low - (top + low) * 0.48f)
            lineTo(from + em * 0.3f, y + low)
            lineTo(from + hook - em * 0.04f, y - top)
            lineTo(from + hook + inside.width + em * 0.06f, y - top)
        }
        canvas.drawPath(path, stroke(style, color))
        inside.draw(canvas, from + hook, y, color)
        index?.draw(canvas, x, y - lift - index.descent, color)
    }
}

private fun ruled(inside: Box, style: Style, above: Boolean): Box {
    val space = style.size * 0.12f
    return Box(inside.width, inside.ascent + if (above) space + style.line else 0f, inside.descent + if (above) 0f else space + style.line, inside.kind) { canvas, x, y, color ->
        inside.draw(canvas, x, y, color)
        val at = if (above) y - inside.ascent - space else y + inside.descent + space
        canvas.drawLine(x, at, x + inside.width, at, stroke(style, color))
    }
}

private fun accent(sign: String, inside: Box, style: Style): Box {
    val mark = text(sign, style.copy(face = Face.Upright))
    val up = inside.ascent + style.size * 0.08f + mark.descent
    val width = maxOf(inside.width, mark.width)
    return Box(width, up + mark.ascent, inside.descent, inside.kind) { canvas, x, y, color ->
        inside.draw(canvas, x + (width - inside.width) / 2, y, color)
        mark.draw(canvas, x + (width - mark.width) / 2, y - up, color)
    }
}

private fun fenced(open: String, inside: Box, close: String, style: Style): Box {
    // As far above the line of a fraction as below it.
    val half = maxOf(inside.ascent - style.axis, inside.descent + style.axis, style.size * 0.5f) + style.size * 0.06f
    val parts = listOf(fence(open, style.axis + half, half - style.axis, style), inside, fence(close, style.axis + half, half - style.axis, style))
    return joined(parts.map { it.like(Kind.Ordinary) }, style)
}

/** A bracket of any height. */
private fun fence(sign: String, ascent: Float, descent: Float, style: Style): Box {
    if (sign.isEmpty()) return Box(0f, 0f, 0f)
    val em = style.size
    val wide = em * if (sign in "|‖/\\") 0.24f else 0.36f
    return Box(wide, ascent, descent) { canvas, x, y, color ->
        val top = y - ascent
        val end = y + descent
        val middle = (top + end) / 2
        // Drawn as the left one; the right one is its mirror.
        val mirrored = sign in ")]}⟩⌋⌉"
        fun at(share: Float) = x + wide * if (mirrored) 1 - share else share
        val path = Path()
        when (sign) {
            "(", ")" -> {
                path.moveTo(at(0.8f), top)
                path.cubicTo(at(0.1f), top + (end - top) * 0.28f, at(0.1f), end - (end - top) * 0.28f, at(0.8f), end)
            }
            "{", "}" -> {
                val turn = minOf(em * 0.3f, (end - top) / 4)
                path.moveTo(at(0.85f), top)
                path.quadTo(at(0.5f), top, at(0.5f), top + turn)
                path.lineTo(at(0.5f), middle - turn)
                path.quadTo(at(0.5f), middle, at(0.12f), middle)
                path.quadTo(at(0.5f), middle, at(0.5f), middle + turn)
                path.lineTo(at(0.5f), end - turn)
                path.quadTo(at(0.5f), end, at(0.85f), end)
            }
            "⟨", "⟩" -> {
                path.moveTo(at(0.75f), top)
                path.lineTo(at(0.25f), middle)
                path.lineTo(at(0.75f), end)
            }
            "|" -> {
                path.moveTo(at(0.5f), top)
                path.lineTo(at(0.5f), end)
            }
            "‖" -> for (share in listOf(0.25f, 0.75f)) {
                path.moveTo(at(share), top)
                path.lineTo(at(share), end)
            }
            "/", "\\" -> {
                path.moveTo(at(if (sign == "/") 1f else 0f), top)
                path.lineTo(at(if (sign == "/") 0f else 1f), end)
            }
            else -> {
                path.moveTo(at(0.8f), top)
                if (sign in "⌊⌋") path.moveTo(at(0.3f), top) else path.lineTo(at(0.3f), top)
                path.lineTo(at(0.3f), end)
                if (sign !in "⌈⌉") path.lineTo(at(0.8f), end)
            }
        }
        canvas.drawPath(path, stroke(style, color, style.line * 1.2f))
    }
}

/** [columns]: l, c or r for each, the last one for all after it. [tight]: the pairs of an aligned equation belong together. */
private fun table(rows: List<List<Box>>, style: Style, columns: String, tight: Boolean = false): Box {
    val em = style.size
    val count = rows.maxOf { it.size }
    fun place(column: Int) = if (tight) columns[column % 2] else columns.getOrElse(column) { columns.last() }
    val widths = List(count) { column -> rows.maxOf { it.getOrNull(column)?.width ?: 0f } }
    fun before(column: Int) = if (column == 0) 0f else em * if (!tight) 0.9f else if (column % 2 == 1) 0.28f else 1.6f
    val ascents = rows.map { row -> maxOf(row.maxOf { it.ascent }, em * 0.7f) }
    val descents = rows.map { row -> maxOf(row.maxOf { it.descent }, em * 0.22f) }
    val space = em * 0.32f
    val height = ascents.sum() + descents.sum() + space * (rows.size - 1)
    val top = height / 2 + style.axis
    val width = widths.sum() + widths.indices.sumOf { before(it).toDouble() }.toFloat()
    return Box(width, top, height - top) { canvas, x, y, color ->
        var line = y - top
        for ((index, row) in rows.withIndex()) {
            line += ascents[index]
            var left = x
            for (column in 0 until count) {
                left += before(column)
                row.getOrNull(column)?.let {
                    val room = widths[column] - it.width
                    it.draw(canvas, left + when (place(column)) { 'l' -> 0f; 'r' -> room; else -> room / 2 }, line, color)
                }
                left += widths[column]
            }
            line += descents[index] + space
        }
    }
}

private val SPACES = mapOf("," to 0.17f, ":" to 0.22f, ">" to 0.22f, ";" to 0.28f, "!" to -0.17f, " " to 0.25f, "\n" to 0.25f, "quad" to 1f, "qquad" to 2f, "thinspace" to 0.17f)

private val FACES = mapOf(
    "mathrm" to Face.Upright, "mathbf" to Face.Bold, "boldsymbol" to Face.Bold, "bm" to Face.Bold, "mathit" to Face.Italic, "mathsf" to Face.Sans, "mathtt" to Face.Mono,
    "mathbb" to Face.Double, "mathcal" to Face.Script, "mathscr" to Face.Script,
)

private val ACCENTS = mapOf("hat" to "ˆ", "widehat" to "ˆ", "tilde" to "˜", "widetilde" to "˜", "vec" to "→", "overrightarrow" to "→", "dot" to "˙", "ddot" to "¨", "check" to "ˇ")

private val DOUBLE = mapOf('C' to "ℂ", 'H' to "ℍ", 'N' to "ℕ", 'P' to "ℙ", 'Q' to "ℚ", 'R' to "ℝ", 'Z' to "ℤ", 'E' to "𝔼", 'F' to "𝔽", 'K' to "𝕂", '1' to "𝟙")

private val FUNCTIONS = listOf(
    "arccos", "arcsin", "arctan", "arg", "cos", "cosh", "cot", "coth", "csc", "deg", "det", "dim", "exp", "gcd", "hom", "inf", "ker", "lg", "lim", "ln", "log", "max", "min",
    "Pr", "sec", "sin", "sinh", "sup", "tan", "tanh",
).associateWith { it } + mapOf("liminf" to "lim inf", "limsup" to "lim sup", "argmax" to "arg max", "argmin" to "arg min")

private val WITH_LIMITS = setOf("det", "gcd", "inf", "lim", "liminf", "limsup", "max", "min", "Pr", "sup", "argmax", "argmin")

private val BIG = mapOf(
    "sum" to "∑", "prod" to "∏", "coprod" to "∐", "int" to "∫", "iint" to "∬", "iiint" to "∭", "oint" to "∮", "bigcup" to "⋃", "bigcap" to "⋂", "bigvee" to "⋁", "bigwedge" to "⋀",
    "bigoplus" to "⨁", "bigotimes" to "⨂",
)

private val SYMBOLS = mapOf(
    "alpha" to "α", "beta" to "β", "gamma" to "γ", "delta" to "δ", "epsilon" to "ϵ", "varepsilon" to "ε", "zeta" to "ζ", "eta" to "η", "theta" to "θ", "vartheta" to "ϑ",
    "iota" to "ι", "kappa" to "κ", "lambda" to "λ", "mu" to "μ", "nu" to "ν", "xi" to "ξ", "pi" to "π", "varpi" to "ϖ", "rho" to "ρ", "varrho" to "ϱ", "sigma" to "σ",
    "varsigma" to "ς", "tau" to "τ", "upsilon" to "υ", "phi" to "ϕ", "varphi" to "φ", "chi" to "χ", "psi" to "ψ", "omega" to "ω", "Gamma" to "Γ", "Delta" to "Δ",
    "Theta" to "Θ", "Lambda" to "Λ", "Xi" to "Ξ", "Pi" to "Π", "Sigma" to "Σ", "Upsilon" to "Υ", "Phi" to "Φ", "Psi" to "Ψ", "Omega" to "Ω", "infty" to "∞", "partial" to "∂",
    "nabla" to "∇", "forall" to "∀", "exists" to "∃", "nexists" to "∄", "emptyset" to "∅", "varnothing" to "∅", "neg" to "¬", "lnot" to "¬", "top" to "⊤", "bot" to "⊥",
    "angle" to "∠", "triangle" to "△", "square" to "□", "hbar" to "ℏ", "ell" to "ℓ", "Re" to "ℜ", "Im" to "ℑ", "aleph" to "ℵ", "prime" to "′", "dots" to "…", "ldots" to "…",
    "cdots" to "⋯", "vdots" to "⋮", "ddots" to "⋱", "degree" to "°", "dagger" to "†", "%" to "%", "$" to "$", "#" to "#", "&" to "&", "_" to "_", "|" to "‖", "backslash" to "\\",
    "imath" to "ı", "blacksquare" to "■", "checkmark" to "✓",
)

private val BINARY = mapOf(
    "cdot" to "⋅", "times" to "×", "div" to "÷", "pm" to "±", "mp" to "∓", "ast" to "∗", "star" to "⋆", "circ" to "∘", "bullet" to "∙", "cap" to "∩", "cup" to "∪",
    "wedge" to "∧", "land" to "∧", "vee" to "∨", "lor" to "∨", "oplus" to "⊕", "ominus" to "⊖", "otimes" to "⊗", "odot" to "⊙", "setminus" to "∖",
)

private val RELATIONS = mapOf(
    "le" to "≤", "leq" to "≤", "ge" to "≥", "geq" to "≥", "ne" to "≠", "neq" to "≠", "lt" to "<", "gt" to ">", "ll" to "≪", "gg" to "≫", "approx" to "≈", "equiv" to "≡",
    "sim" to "∼", "simeq" to "≃", "cong" to "≅", "propto" to "∝", "in" to "∈", "notin" to "∉", "ni" to "∋", "subset" to "⊂", "subseteq" to "⊆", "supset" to "⊃", "supseteq" to "⊇",
    "mid" to "∣", "nmid" to "∤", "parallel" to "∥", "perp" to "⊥", "models" to "⊨", "vdash" to "⊢", "to" to "→", "rightarrow" to "→", "longrightarrow" to "⟶", "leftarrow" to "←",
    "gets" to "←", "leftrightarrow" to "↔", "Rightarrow" to "⇒", "implies" to "⟹", "Longrightarrow" to "⟹", "Leftarrow" to "⇐", "Leftrightarrow" to "⇔", "iff" to "⟺",
    "mapsto" to "↦", "uparrow" to "↑", "downarrow" to "↓", "hookrightarrow" to "↪", "colon" to ":", "prec" to "≺", "succ" to "≻", "preceq" to "⪯", "succeq" to "⪰",
)

private val DELIMITERS = mapOf(
    "." to "", "(" to "(", ")" to ")", "[" to "[", "]" to "]", "|" to "|", "/" to "/", "\\{" to "{", "\\}" to "}", "\\|" to "‖", "\\langle" to "⟨", "\\rangle" to "⟩",
    "\\lfloor" to "⌊", "\\rfloor" to "⌋", "\\lceil" to "⌈", "\\rceil" to "⌉", "\\lbrace" to "{", "\\rbrace" to "}", "\\lbrack" to "[", "\\rbrack" to "]", "\\vert" to "|",
    "\\lvert" to "|", "\\rvert" to "|", "\\Vert" to "‖", "\\lVert" to "‖", "\\rVert" to "‖", "\\backslash" to "\\",
)
