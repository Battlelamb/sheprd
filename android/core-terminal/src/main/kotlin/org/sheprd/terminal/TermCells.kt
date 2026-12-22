package org.sheprd.terminal

import org.sheprd.model.TermScreen
import org.sheprd.model.TermSize

/**
 * The cell grid a `term_screen` row covers, as terminals lay it out (iOS
 * `TermCells`): two cells for each Chinese, Japanese, or Korean character,
 * full-width form, or emoji, and one for anything else.
 */
object TermCells {
    /** One character of a row, the column it starts at, and the cells it covers. */
    data class Laid(val character: String, val column: Int, val cells: Int)

    /** The cells [text] covers. */
    fun cells(text: String): Int = TermInput.graphemes(text).sumOf { cellsOf(it) }

    /** The cells one character (a grapheme) covers. */
    fun cellsOf(character: String): Int {
        if (character.isEmpty()) return 0
        val first = character.codePointAt(0)
        if (character.contains('\uFE0F') || isEmojiPresentation(first)) return 2
        return if (wide.any { first in it }) 2 else 1
    }

    /** A row's characters, each with its column and cells; hidden text (SGR 8) is blank. */
    fun laidOut(row: List<TermScreen.Run>): List<Laid> {
        var column = 0
        val laid = ArrayList<Laid>()
        for (run in row) {
            for (character in TermInput.graphemes(run.text)) {
                val cells = cellsOf(character)
                laid += Laid(if (run.hidden) " " else character, column, cells)
                column += cells
            }
        }
        return laid
    }

    /** The cells a row covers. */
    fun span(row: List<TermScreen.Run>): Int = row.sumOf { cells(it.text) }

    /**
     * The columns the phone fits the screen to: its widest row, in cells, and
     * while the terminal is held at [held], never fewer than that size's columns.
     */
    fun fitColumns(screen: TermScreen, held: TermSize?): Int =
        screen.rows.fold(maxOf(screen.columns, held?.cols ?: 0)) { widest, row -> maxOf(widest, span(row)) }

    /**
     * The background a row leaves for the rest of its line: its last run's,
     * as a program erasing to the end of a line paints it. Reverse video is
     * not carried into erased cells.
     */
    fun fill(row: List<TermScreen.Run>): String? {
        val last = row.lastOrNull() ?: return null
        return if (last.inverse) null else last.bg
    }

    /** The screen's own background color name: the one most rows end in, or null for the default. */
    fun paper(screen: TermScreen): String? {
        val counts = HashMap<String, Int>()
        for (row in screen.rows) {
            if (row.isEmpty()) continue
            val name = fill(row) ?: ""
            counts[name] = (counts[name] ?: 0) + 1
        }
        return counts.maxByOrNull { it.value }?.key?.ifEmpty { null }
    }

    /** East Asian Wide and Fullwidth ranges outside emoji. */
    private val wide = listOf(
        0x1100..0x115F, // Hangul Jamo leading consonants
        0x2E80..0x303E, // CJK radicals, symbols, and punctuation
        0x3041..0x33FF, // kana, Bopomofo, Hangul compatibility Jamo, CJK compatibility
        0x3400..0x4DBF, // CJK extension A
        0x4E00..0x9FFF, // CJK unified ideographs
        0xA000..0xA4CF, // Yi
        0xA960..0xA97F, // Hangul Jamo extended A
        0xAC00..0xD7A3, // Hangul syllables
        0xF900..0xFAFF, // CJK compatibility ideographs
        0xFE10..0xFE19, // vertical forms
        0xFE30..0xFE6F, // CJK compatibility and small forms
        0xFF00..0xFF60, // fullwidth forms
        0xFFE0..0xFFE6, // fullwidth signs
        0x20000..0x3FFFD, // CJK extensions B and later
    )

    /** Characters drawn as emoji by default (Emoji_Presentation), which terminals give two cells. */
    private fun isEmojiPresentation(codePoint: Int): Boolean = when (codePoint) {
        in 0x1F300..0x1F64F, in 0x1F680..0x1F6FF, in 0x1F900..0x1F9FF, in 0x1FA70..0x1FAFF -> true
        in 0x1F1E6..0x1F1FF, 0x1F004, 0x1F0CF, 0x1F18E, in 0x1F191..0x1F19A, in 0x1F7E0..0x1F7EB -> true
        0x231A, 0x231B, in 0x23E9..0x23EC, 0x23F0, 0x23F3, 0x25FD, 0x25FE, 0x2614, 0x2615 -> true
        in 0x2648..0x2653, 0x267F, 0x2693, 0x26A1, 0x26AA, 0x26AB, 0x26BD, 0x26BE, 0x26C4, 0x26C5 -> true
        0x26CE, 0x26D4, 0x26EA, 0x26F2, 0x26F3, 0x26F5, 0x26FA, 0x26FD, 0x2705, 0x270A, 0x270B, 0x2728 -> true
        0x274C, 0x274E, in 0x2753..0x2755, 0x2757, in 0x2795..0x2797, 0x27B0, 0x27BF -> true
        0x2B1B, 0x2B1C, 0x2B50, 0x2B55 -> true
        else -> false
    }
}

/**
 * A block element or vertical line, drawn as a shape filling its cell so
 * bars and scrollbars join; a glyph stops short of the line height. The
 * fields are fractions of the cell.
 */
data class TermBlock(
    val x: Float = 0f,
    val y: Float = 0f,
    val width: Float = 1f,
    val height: Float = 1f,
    val opacity: Float = 1f,
) {
    companion object {
        fun of(character: String): TermBlock? {
            if (character.codePointCount(0, character.length) != 1) return null
            return when (val scalar = character.codePointAt(0)) {
                0x2588 -> TermBlock()
                0x2580 -> TermBlock(height = 0.5f)
                0x2594 -> TermBlock(height = 0.125f)
                in 0x2581..0x2587 -> {
                    val part = (scalar - 0x2580) / 8f
                    TermBlock(y = 1 - part, height = part)
                }
                in 0x2589..0x258F -> TermBlock(width = (0x2590 - scalar) / 8f)
                0x2590 -> TermBlock(x = 0.5f, width = 0.5f)
                0x2595 -> TermBlock(x = 0.875f, width = 0.125f)
                0x2591 -> TermBlock(opacity = 0.25f)
                0x2592 -> TermBlock(opacity = 0.5f)
                0x2593 -> TermBlock(opacity = 0.75f)
                // Light and heavy vertical lines, plain and dashed.
                0x2502, 0x2506, 0x250A, 0x254E -> TermBlock(x = 0.45f, width = 0.1f)
                0x2503, 0x2507, 0x250B, 0x254F -> TermBlock(x = 0.4f, width = 0.2f)
                else -> null
            }
        }
    }
}
