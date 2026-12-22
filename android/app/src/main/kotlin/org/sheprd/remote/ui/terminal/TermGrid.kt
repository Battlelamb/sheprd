package org.sheprd.remote.ui.terminal

import android.graphics.Paint
import android.graphics.Typeface
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import org.sheprd.model.TermScreen
import org.sheprd.remote.ui.theme.SheprdColors
import org.sheprd.terminal.TermBlock
import org.sheprd.terminal.TermCells
import org.sheprd.terminal.TermHandles
import org.sheprd.terminal.TermInput
import org.sheprd.terminal.TermSelection

/** The terminal's colors, as iOS draws them, so both phones show a program alike. */
internal object TermColors {
    /** Behind a screen whose program paints nothing. */
    val background: Color = SheprdColors.TerminalBackground
    val foreground = Color(0xFFDBDBDB)

    private val palette: Map<String, Color> = mapOf(
        "black" to rgb(0.1, 0.1, 0.1), "red" to rgb(0.87, 0.3, 0.3), "green" to rgb(0.45, 0.8, 0.4),
        "yellow" to rgb(0.9, 0.78, 0.35), "blue" to rgb(0.35, 0.55, 0.95), "magenta" to rgb(0.78, 0.45, 0.85),
        "cyan" to rgb(0.35, 0.78, 0.85), "white" to rgb(0.85, 0.85, 0.85),
        "bright_black" to rgb(0.45, 0.45, 0.45), "bright_red" to rgb(1.0, 0.45, 0.42), "bright_green" to rgb(0.55, 0.92, 0.5),
        "bright_yellow" to rgb(1.0, 0.9, 0.5), "bright_blue" to rgb(0.5, 0.68, 1.0), "bright_magenta" to rgb(0.9, 0.6, 1.0),
        "bright_cyan" to rgb(0.5, 0.9, 0.95), "bright_white" to rgb(1.0, 1.0, 1.0),
    )

    private fun rgb(r: Double, g: Double, b: Double) = Color(r.toFloat(), g.toFloat(), b.toFloat())

    fun color(name: String?): Color? {
        if (name.isNullOrEmpty()) return null
        palette[name]?.let { return it }
        if (name.length != 7 || name[0] != '#') return null
        val value = name.substring(1).toIntOrNull(16) ?: return null
        return Color(0xFF000000L or value.toLong())
    }

    /** The screen's own background: the one most rows end in, so a light themed program is not framed in dark. */
    fun paper(screen: TermScreen): Color = color(TermCells.paper(screen)) ?: background

    fun rowBackground(row: List<TermScreen.Run>): Color? = color(TermCells.fill(row))

    fun ink(run: TermScreen.Run): Color {
        val ink = if (run.inverse) color(run.bg) ?: background else color(run.fg) ?: foreground
        return if (run.dim) ink.copy(alpha = 0.6f) else ink
    }

    fun runBackground(run: TermScreen.Run): Color? = if (run.inverse) color(run.fg) ?: foreground else color(run.bg)
}

/** The monospaced font the grid is drawn in, and its metrics as ratios to its size. */
internal class TermFont {
    private val regular: Typeface = Typeface.MONOSPACE
    private val bold: Typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
    val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG).apply { typeface = regular }
    val fill = Paint()

    /** A cell's width per pixel of font size. */
    val cellRatio: Float

    /** A line's height per pixel of font size. */
    val lineRatio: Float
    private val ascentRatio: Float
    private val glyphRatio: Float

    init {
        paint.textSize = 100f
        cellRatio = paint.measureText("M") / 100f
        val metrics = paint.fontMetrics
        lineRatio = (metrics.descent - metrics.ascent + metrics.leading) / 100f
        ascentRatio = -metrics.ascent / 100f
        glyphRatio = (metrics.descent - metrics.ascent) / 100f
    }

    /** Where text sits in a line [lineHeight] tall at [size]: centered, as iOS sets it. */
    fun baseline(size: Float, lineHeight: Float): Float = (lineHeight - glyphRatio * size) / 2 + ascentRatio * size

    fun style(run: TermScreen.Run, size: Float) {
        paint.textSize = size
        paint.typeface = if (run.bold) bold else regular
        paint.textSkewX = if (run.italic) -0.2f else 0f
        paint.isUnderlineText = run.underline
        paint.isStrikeThruText = run.strike
        paint.color = TermColors.ink(run).toArgb()
    }
}

/** What one frame of the grid draws: sizes in pixels, the grid's top-left at ([originX], [originY]). */
internal class TermFrame(
    val screen: TermScreen,
    val size: Float,
    val cellWidth: Float,
    val lineHeight: Float,
    val originX: Float,
    val originY: Float,
    val width: Float,
    val height: Float,
    val paper: Color,
)

/**
 * Draws [frame]'s visible rows cell by cell, as terminals draw them: run
 * backgrounds the full line height so blocks have no seams, block elements
 * as shapes, ASCII as the font sets it, and anything else (CJK, emoji, `❯`)
 * centered in its one or two cells and shrunk if wider, so its width never
 * moves what follows. Then the selection's highlight and handles.
 */
internal fun android.graphics.Canvas.drawTermGrid(
    frame: TermFrame,
    font: TermFont,
    selection: TermSelection?,
    highlighted: (row: Int) -> IntRange?,
    handles: TermHandles?,
    accent: Color,
) {
    val fill = font.fill
    fill.color = frame.paper.toArgb()
    drawRect(0f, 0f, frame.width, frame.height, fill)
    val first = ((-frame.originY) / frame.lineHeight).toInt().coerceAtLeast(0)
    val last = ((frame.height - frame.originY) / frame.lineHeight).toInt().coerceAtMost(frame.screen.rows.lastIndex)
    val baseline = font.baseline(frame.size, frame.lineHeight)
    for (index in first..last) {
        val row = frame.screen.rows[index]
        val top = frame.originY + index * frame.lineHeight
        TermColors.rowBackground(row)?.let {
            fill.color = it.toArgb()
            drawRect(0f, top, frame.width, top + frame.lineHeight, fill)
        }
        var column = 0
        for (run in row) {
            val characters = TermInput.graphemes(run.text)
            val cells = characters.sumOf { TermCells.cellsOf(it) }
            val x = frame.originX + column * frame.cellWidth
            TermColors.runBackground(run)?.let {
                fill.color = it.toArgb()
                drawRect(x, top, x + cells * frame.cellWidth, top + frame.lineHeight, fill)
            }
            // Hidden text (SGR 8) keeps its cells but paints nothing.
            if (!run.hidden) drawRun(run, characters, x, top, top + baseline, frame, font)
            column += cells
        }
        selection?.let { highlighted(index) }?.let { range ->
            fill.color = accent.copy(alpha = 0.35f).toArgb()
            val left = frame.originX + range.first * frame.cellWidth
            drawRect(left, top, left + (range.last - range.first + 1) * frame.cellWidth, top + frame.lineHeight, fill)
        }
    }
    if (handles != null) {
        fill.color = accent.toArgb()
        for (end in TermSelection.End.entries) {
            val bar = handles.bar(end)
            val knob = handles.knob(end)
            drawRect(frame.originX + bar.left - 1.5f, frame.originY + bar.top, frame.originX + bar.right + 1.5f, frame.originY + bar.bottom, fill)
            drawOval(frame.originX + knob.left, frame.originY + knob.top, frame.originX + knob.right, frame.originY + knob.bottom, fill)
        }
    }
}

private fun android.graphics.Canvas.drawRun(
    run: TermScreen.Run,
    characters: List<String>,
    origin: Float,
    top: Float,
    baseline: Float,
    frame: TermFrame,
    font: TermFont,
) {
    font.style(run, frame.size)
    val ink = font.paint.color
    var column = 0
    val ascii = StringBuilder()
    var asciiColumn = 0
    fun flush() {
        if (ascii.isEmpty()) return
        drawText(ascii, 0, ascii.length, origin + asciiColumn * frame.cellWidth, baseline, font.paint)
        ascii.clear()
    }
    for (character in characters) {
        val cells = TermCells.cellsOf(character)
        val block = TermBlock.of(character)
        when {
            block != null -> {
                flush()
                val left = origin + column * frame.cellWidth
                font.fill.color = ink
                font.fill.alpha = (font.fill.alpha * block.opacity).toInt()
                drawRect(
                    left + frame.cellWidth * block.x, top + frame.lineHeight * block.y,
                    left + frame.cellWidth * (block.x + block.width), top + frame.lineHeight * (block.y + block.height),
                    font.fill,
                )
            }
            character.length == 1 && character[0].code < 0x80 -> {
                if (ascii.isEmpty()) asciiColumn = column
                ascii.append(character)
            }
            else -> {
                flush()
                val slot = cells * frame.cellWidth
                val measured = font.paint.measureText(character).coerceAtLeast(1f)
                val scale = minOf(1f, slot / measured)
                val left = origin + column * frame.cellWidth + (slot - measured * scale) / 2
                save()
                translate(left, baseline)
                scale(scale, scale)
                drawText(character, 0f, 0f, font.paint)
                restore()
            }
        }
        column += cells
    }
    flush()
}
