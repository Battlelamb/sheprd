package org.sheprd.remote.ui.terminal

import android.content.Context
import android.graphics.Paint
import android.graphics.Typeface
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.core.content.res.ResourcesCompat
import org.sheprd.model.AppFont
import org.sheprd.model.TermScreen
import org.sheprd.remote.R
import org.sheprd.remote.ui.design.termColor
import org.sheprd.terminal.TermBlock
import org.sheprd.terminal.TermCells
import org.sheprd.terminal.TermHandles
import org.sheprd.terminal.TermInk
import org.sheprd.terminal.TermInput
import org.sheprd.terminal.TermSelection
import org.sheprd.terminal.TermTheme

/** The terminal's colors in the person's theme; what a program colors itself stays. */
internal class TermColors(val theme: TermTheme) {
    /** Behind a screen whose program paints nothing. */
    val background: Color = termColor(theme.background)
    val foreground: Color = termColor(theme.foreground)
    val selection: Color? = theme.selection?.let(::termColor)
    val selectionText: Color? = theme.selectionText?.let(::termColor)

    fun color(name: String?): Color? = TermInk.color(name, theme)?.let(::termColor)

    /** The screen's own background: the one most rows end in, so a light themed program is not framed in dark. */
    fun paper(screen: TermScreen?): Color = screen?.let { color(TermCells.paper(it)) } ?: background

    fun rowBackground(row: List<TermScreen.Run>): Color? = color(TermCells.fill(row))

    fun ink(run: TermScreen.Run): Color {
        val ink = if (run.inverse) color(run.bg) ?: background else color(run.fg) ?: foreground
        return if (run.dim) ink.copy(alpha = 0.6f) else ink
    }

    fun runBackground(run: TermScreen.Run): Color? = if (run.inverse) color(run.fg) ?: foreground else color(run.bg)

    /** [wanted], or a color of the theme when that would not stand out on [screen], for marks drawn over it. */
    fun mark(wanted: Color, screen: TermScreen?): Color {
        val paper = paper(screen).toArgb() and 0xFFFFFF
        return termColor(TermInk.standingOut(listOf(wanted.toArgb() and 0xFFFFFF, theme.foreground), paper, theme.background))
    }
}

/** The monospaced font the grid is drawn in, and its metrics as ratios to its size, each font's own. */
internal class TermFont(private val regular: Typeface, private val bold: Typeface) {
    // Linear, so a letter's advance is the cell's at every size and long runs do not drift.
    val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG or Paint.LINEAR_TEXT_FLAG).apply {
        typeface = regular
        // Coding fonts join or shift letters, which would leave their cells.
        fontFeatureSettings = "'liga' 0, 'calt' 0, 'dlig' 0"
    }
    val fill = Paint()

    /** A cell's width per pixel of font size. */
    val cellRatio: Float

    /** A line's height per pixel of font size. */
    val lineRatio: Float
    private val ascentRatio: Float
    private val glyphRatio: Float

    /** Fits bold letters to the regular ones' cell. */
    private val boldScale: Float

    init {
        paint.textSize = 100f
        cellRatio = advance() / 100f
        val metrics = paint.fontMetrics
        lineRatio = (metrics.descent - metrics.ascent + metrics.leading) / 100f
        ascentRatio = -metrics.ascent / 100f
        glyphRatio = (metrics.descent - metrics.ascent) / 100f
        paint.typeface = bold
        val boldRatio = advance() / 100f
        boldScale = if (boldRatio > 0f) cellRatio / boldRatio else 1f
        paint.typeface = regular
    }

    /** A letter's exact width; `measureText` rounds it up to a whole pixel, which adds up along a row. */
    private fun advance(): Float = FloatArray(1).also { paint.getTextWidths("M", it) }[0]

    companion object {
        /** The terminal's typefaces for a monospaced [font]; the system's when it cannot be read. */
        fun of(context: Context, font: AppFont): TermFont {
            fun bundled(id: Int): Typeface? = runCatching { ResourcesCompat.getFont(context, id) }.getOrNull()
            val (regular, bold) = when (font) {
                AppFont.FIRA_CODE -> R.font.fira_code_regular to R.font.fira_code_bold
                AppFont.MONASPACE_NEON -> R.font.monaspace_neon_regular to R.font.monaspace_neon_bold
                AppFont.MONASPACE_KRYPTON -> R.font.monaspace_krypton_regular to R.font.monaspace_krypton_bold
                AppFont.VICTOR_MONO -> R.font.victor_mono_regular to R.font.victor_mono_bold
                AppFont.FANTASQUE -> R.font.fantasque_sans_mono_regular to R.font.fantasque_sans_mono_bold
                else -> null
            } ?: return TermFont(Typeface.MONOSPACE, Typeface.create(Typeface.MONOSPACE, Typeface.BOLD))
            val face = bundled(regular) ?: Typeface.MONOSPACE
            return TermFont(face, bundled(bold) ?: Typeface.create(face, Typeface.BOLD))
        }
    }

    /** Where text sits in a line [lineHeight] tall at [size]: centered, as iOS sets it. */
    fun baseline(size: Float, lineHeight: Float): Float = (lineHeight - glyphRatio * size) / 2 + ascentRatio * size

    fun style(run: TermScreen.Run, size: Float, ink: Color) {
        paint.textSize = size
        paint.typeface = if (run.bold) bold else regular
        paint.textScaleX = if (run.bold) boldScale else 1f
        paint.textSkewX = if (run.italic) -0.2f else 0f
        paint.isUnderlineText = run.underline
        paint.isStrikeThruText = run.strike
        paint.color = ink.toArgb()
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
    val colors: TermColors,
)

/**
 * Draws [frame]'s visible rows cell by cell, as terminals draw them: run
 * backgrounds the full line height so blocks have no seams, block elements
 * as shapes, ASCII as the font sets it, and anything else (CJK, emoji, `❯`)
 * centered in its one or two cells and shrunk if wider, so its width never
 * moves what follows. Then the selection, in the theme's colors or [accent],
 * and its handles.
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
    val colors = frame.colors
    fill.color = colors.paper(frame.screen).toArgb()
    drawRect(0f, 0f, frame.width, frame.height, fill)
    val first = ((-frame.originY) / frame.lineHeight).toInt().coerceAtLeast(0)
    val last = ((frame.height - frame.originY) / frame.lineHeight).toInt().coerceAtMost(frame.screen.rows.lastIndex)
    for (index in first..last) {
        val row = frame.screen.rows[index]
        val top = frame.originY + index * frame.lineHeight
        colors.rowBackground(row)?.let {
            fill.color = it.toArgb()
            drawRect(0f, top, frame.width, top + frame.lineHeight, fill)
        }
        drawRow(row, top, frame, font, selected = false)
        selection?.let { highlighted(index) }?.let { range ->
            val left = frame.originX + range.first * frame.cellWidth
            val right = left + (range.last - range.first + 1) * frame.cellWidth
            fill.color = (colors.selection ?: accent.copy(alpha = 0.35f)).toArgb()
            drawRect(left, top, right, top + frame.lineHeight, fill)
            if (colors.selection != null) {
                // The theme's highlight is opaque: the text goes over it again, in the theme's color for it.
                save()
                clipRect(left, top, right, top + frame.lineHeight)
                drawRow(row, top, frame, font, selected = true)
                restore()
            }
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

/** One row's runs; [selected] ones take the theme's selected text color over the highlight already drawn. */
private fun android.graphics.Canvas.drawRow(row: List<TermScreen.Run>, top: Float, frame: TermFrame, font: TermFont, selected: Boolean) {
    val colors = frame.colors
    val baseline = top + font.baseline(frame.size, frame.lineHeight)
    var column = 0
    for (run in row) {
        val characters = TermInput.graphemes(run.text)
        val cells = characters.sumOf { TermCells.cellsOf(it) }
        val x = frame.originX + column * frame.cellWidth
        if (!selected) {
            colors.runBackground(run)?.let {
                font.fill.color = it.toArgb()
                drawRect(x, top, x + cells * frame.cellWidth, top + frame.lineHeight, font.fill)
            }
        }
        // Hidden text (SGR 8) keeps its cells but paints nothing.
        if (!run.hidden) {
            font.style(run, frame.size, (if (selected) colors.selectionText else null) ?: colors.ink(run))
            drawRun(characters, x, top, baseline, frame, font)
        }
        column += cells
    }
}

private fun android.graphics.Canvas.drawRun(
    characters: List<String>,
    origin: Float,
    top: Float,
    baseline: Float,
    frame: TermFrame,
    font: TermFont,
) {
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
