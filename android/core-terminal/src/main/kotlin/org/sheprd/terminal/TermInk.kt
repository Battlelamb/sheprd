package org.sheprd.terminal

import kotlin.math.pow

/** Colors for a [TermTheme], as 0xRRGGBB. */
object TermInk {
    private val names = listOf("black", "red", "green", "yellow", "blue", "magenta", "cyan", "white")
        .let { base -> (base + base.map { "bright_$it" }).withIndex().associate { (index, name) -> name to index } }

    /** A run's color in [theme]: an ANSI name takes the theme's, and `#rrggbb`, which a program set itself, stays. */
    fun color(name: String?, theme: TermTheme): Int? {
        if (name.isNullOrEmpty()) return null
        names[name]?.let { return theme.palette.getOrNull(it) }
        if (name.length != 7 || name[0] != '#' || !name.drop(1).all { it.digitToIntOrNull(16) != null }) return null
        return name.substring(1).toInt(16)
    }

    /** The first of [colors] that stands out on [background] as marks must (3:1), or [otherwise]. */
    fun standingOut(colors: List<Int>, background: Int, otherwise: Int): Int =
        colors.firstOrNull { contrast(it, background) >= 3 } ?: otherwise

    /** The WCAG contrast of two colors, from 1 to 21. */
    fun contrast(a: Int, b: Int): Double {
        val light = maxOf(luminance(a), luminance(b))
        val dark = minOf(luminance(a), luminance(b))
        return (light + 0.05) / (dark + 0.05)
    }

    private fun luminance(color: Int): Double {
        fun channel(shift: Int): Double {
            val value = (color shr shift and 0xFF) / 255.0
            return if (value <= 0.04045) value / 12.92 else ((value + 0.055) / 1.055).pow(2.4)
        }
        return 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }
}
