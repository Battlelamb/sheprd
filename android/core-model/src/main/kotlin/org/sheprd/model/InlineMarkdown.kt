package org.sheprd.model

/** One styled inline run produced by [InlineMarkdown.parse]. */
data class InlineSpan(
    val text: String,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val strike: Boolean = false,
    val code: Boolean = false,
    val link: String? = null,
)

/**
 * Recursive, bounded inline Markdown parser for chat message blocks on Android.
 *
 * Handles nested emphasis (`**…**`, `__…__`, `***…***`, `*…*`, `_…_`, `~~…~~`),
 * multi-backtick inline code, backslash escapes, balanced Markdown links `[label](target)`
 * (including links inside bold/italic runs and formatting inside link labels),
 * Markdown pictures `![caption](target)`, bare `sheprd://file/…` URLs, and bare
 * stream video URLs.
 *
 * Only safe destinations (`http`/`https`, `SharedFileLink`, `ScreenLink`, or valid
 * local/workspace [FileLink]) become clickable links; anything else stays plain styled text.
 */
object InlineMarkdown {
    private const val MAX_DEPTH = 8
    private val SCHEME = Regex("^([A-Za-z][A-Za-z0-9+.-]*):")

    /** Whether [target] is a clickable link in inline chat Markdown. */
    fun isClickableTarget(target: String): Boolean =
        ReplyLink.opens(target) || FileLink.parse(target) != null

    fun parse(text: String): List<InlineSpan> {
        if (text.isEmpty()) return emptyList()
        if (text.startsWith("https://") && text.length <= 8192 && VideoSource.isStream(text)) {
            return listOf(InlineSpan(text, link = text))
        }
        val out = mutableListOf<InlineSpan>()
        parseInto(
            text = text,
            bold = false,
            italic = false,
            strike = false,
            link = null,
            depth = 0,
            out = out,
        )
        return out
    }

    private fun parseInto(
        text: String,
        bold: Boolean,
        italic: Boolean,
        strike: Boolean,
        link: String?,
        depth: Int,
        out: MutableList<InlineSpan>,
    ) {
        val plain = StringBuilder()
        fun flush() {
            if (plain.isNotEmpty()) {
                out += InlineSpan(plain.toString(), bold = bold, italic = italic, strike = strike, link = link)
                plain.clear()
            }
        }
        fun emitCode(value: String) {
            flush()
            out += InlineSpan(value, bold = bold, italic = italic, strike = strike, code = true, link = link)
        }

        var i = 0
        while (i < text.length) {
            val c = text[i]
            val next: Int? = when {
                c == '\\' && i + 1 < text.length && isAsciiPunctuation(text[i + 1]) -> {
                    plain.append(text[i + 1])
                    i + 2
                }
                c == '`' -> {
                    var run = 0
                    while (i + run < text.length && text[i + run] == '`') run++
                    val end = closingTicks(text, i + run, run)
                    if (end != null) {
                        var inner = text.substring(i + run, end - run)
                        if (inner.length >= 2 && inner.startsWith(' ') && inner.endsWith(' ') && inner.any { it != ' ' }) {
                            inner = inner.substring(1, inner.length - 1)
                        }
                        emitCode(inner)
                        end
                    } else {
                        plain.append(text, i, i + run)
                        i + run
                    }
                }
                depth < MAX_DEPTH && text.startsWith("***", i) -> {
                    val end = findCloser(text, "***", i + 3)
                    if (end > i + 3 && wraps(text, i + 3, end)) {
                        flush()
                        parseInto(text.substring(i + 3, end), bold = true, italic = true, strike = strike, link = link, depth = depth + 1, out = out)
                        end + 3
                    } else null
                }
                depth < MAX_DEPTH && (text.startsWith("**", i) || text.startsWith("__", i)) -> {
                    val mark = text.substring(i, i + 2)
                    val end = findCloser(text, mark, i + 2)
                    if (end > i + 2 && wraps(text, i + 2, end) && (c == '*' || atWordEdges(text, i, end + 1))) {
                        flush()
                        parseInto(text.substring(i + 2, end), bold = true, italic = italic, strike = strike, link = link, depth = depth + 1, out = out)
                        end + 2
                    } else null
                }
                depth < MAX_DEPTH && text.startsWith("~~", i) -> {
                    val end = findCloser(text, "~~", i + 2)
                    if (end > i + 2 && wraps(text, i + 2, end)) {
                        flush()
                        parseInto(text.substring(i + 2, end), bold = bold, italic = italic, strike = true, link = link, depth = depth + 1, out = out)
                        end + 2
                    } else null
                }
                depth < MAX_DEPTH && (c == '*' || c == '_') -> {
                    val mark = c.toString()
                    val end = findCloser(text, mark, i + 1)
                    if (end > i + 1 && wraps(text, i + 1, end) && (c == '*' || atWordEdges(text, i, end))) {
                        flush()
                        parseInto(text.substring(i + 1, end), bold = bold, italic = true, strike = strike, link = link, depth = depth + 1, out = out)
                        end + 1
                    } else null
                }
                // A Markdown picture of a local file shows as its caption: the daemon adds
                // the picture itself after the message. A web picture stays a clickable link.
                text.startsWith("![", i) -> parseBracketedLink(text, i + 1)?.let { (caption, target, endIdx) ->
                    if (isLocalPicture(target)) {
                        plain.append(caption)
                    } else {
                        flush()
                        val safeTarget = target.takeIf { link == null && isClickableTarget(it) } ?: link
                        val shown = caption.ifBlank { target }
                        out += InlineSpan(shown, bold = bold, italic = italic, strike = strike, link = safeTarget)
                    }
                    endIdx
                }
                c == '[' && link == null && depth < MAX_DEPTH -> parseBracketedLink(text, i)?.let { (label, target, endIdx) ->
                    flush()
                    val safeTarget = target.takeIf { isClickableTarget(it) }
                    if (label.isNotEmpty()) {
                        parseInto(label, bold = bold, italic = italic, strike = strike, link = safeTarget, depth = depth + 1, out = out)
                    } else if (safeTarget != null) {
                        out += InlineSpan(safeTarget, bold = bold, italic = italic, strike = strike, link = safeTarget)
                    }
                    endIdx
                }
                link == null && text.startsWith("sheprd://file/", i) -> {
                    var end = i + "sheprd://file/".length
                    while (end < text.length && !text[end].isWhitespace() && text[end] !in ")]>,") end++
                    val rawUrl = text.substring(i, end).trimEnd('.')
                    flush()
                    out += InlineSpan(rawUrl, bold = bold, italic = italic, strike = strike, link = rawUrl)
                    i + rawUrl.length
                }
                else -> null
            }
            if (next != null) {
                i = next
            } else {
                plain.append(c)
                i++
            }
        }
        flush()
    }

    private data class ParsedLink(val label: String, val target: String, val nextIndex: Int)

    /** Parses `[label](target)` starting at `[` at [open], handling nested brackets, code spans, `<…>`, and balanced `()`. */
    private fun parseBracketedLink(text: String, open: Int): ParsedLink? {
        if (open >= text.length || text[open] != '[') return null
        val closeBracket = findClosingBracket(text, open + 1)
        if (closeBracket < 0 || closeBracket + 1 >= text.length || text[closeBracket + 1] != '(') return null
        val label = text.substring(open + 1, closeBracket)
        val closeParen = findTargetEnd(text, closeBracket + 2)
        if (closeParen < 0) return null
        var target = text.substring(closeBracket + 2, closeParen).trim()
        target = if (target.startsWith('<') && '>' in target) {
            target.substring(1, target.indexOf('>'))
        } else {
            // Drop optional quoted title after whitespace (`url "title"`).
            val spaceIdx = target.indexOfFirst { it.isWhitespace() }
            if (spaceIdx >= 0) target.substring(0, spaceIdx) else target
        }
        if (target.isBlank()) return null
        return ParsedLink(label, target, closeParen + 1)
    }

    private fun findClosingBracket(text: String, from: Int): Int {
        var depth = 0
        var i = from
        while (i < text.length) {
            when (text[i]) {
                '\\' -> i += 2
                '`' -> {
                    var run = 0
                    while (i + run < text.length && text[i + run] == '`') run++
                    i = closingTicks(text, i + run, run) ?: (i + run)
                }
                '[' -> { depth++; i++ }
                ']' -> {
                    if (depth == 0) return i
                    depth--
                    i++
                }
                else -> i++
            }
        }
        return -1
    }

    private fun findTargetEnd(text: String, from: Int): Int {
        var depth = 0
        var angle = false
        var quote: Char? = null
        var afterSpace = false
        var i = from
        while (i < text.length) {
            val c = text[i]
            when {
                c == '\n' -> return -1
                c == '\\' -> {
                    i += 2
                    afterSpace = false
                    continue
                }
                quote != null -> if (c == quote) quote = null
                angle -> angle = c != '>'
                c == '<' && text.substring(from, i).isBlank() -> angle = true
                (c == '"' || c == '\'') && afterSpace -> quote = c
                c == '(' -> depth++
                c == ')' -> if (depth == 0) return i else depth--
            }
            afterSpace = c.isWhitespace()
            i++
        }
        return -1
    }

    private fun findCloser(text: String, mark: String, from: Int): Int {
        var i = from
        while (i < text.length) {
            when {
                text[i] == '\\' -> i += 2
                text[i] == '`' -> {
                    var run = 0
                    while (i + run < text.length && text[i + run] == '`') run++
                    i = closingTicks(text, i + run, run) ?: (i + run)
                }
                text[i] == '[' -> {
                    // Skip over link targets so `*` or `_` inside URLs (e.g. `worktree_foo`) never closes outer emphasis.
                    val parsed = parseBracketedLink(text, i)
                    i = parsed?.nextIndex ?: (i + 1)
                }
                text.startsWith(mark, i) -> {
                    // For single `*` or `_`, skip double markers (`**` or `__`) so `*a **b** c*` closes at the trailing `*`.
                    if (mark.length == 1 && i + 1 < text.length && text[i + 1] == mark[0]) {
                        i += 2
                    } else if (mark.length == 2 && mark[0] == '*' && i + 2 < text.length && text[i + 2] == '*') {
                        // In `**a *b***`, let the first `*` close `*b*` and the remaining `**` close `**…**`.
                        return i + 1
                    } else {
                        return i
                    }
                }
                else -> i++
            }
        }
        return -1
    }

    private fun closingTicks(text: String, from: Int, run: Int): Int? {
        var i = from
        while (i < text.length) {
            if (text[i] != '`') {
                i++
                continue
            }
            var len = 0
            while (i + len < text.length && text[i + len] == '`') len++
            if (len == run) return i + len
            i += len
        }
        return null
    }

    private fun isLocalPicture(target: String): Boolean {
        val scheme = SCHEME.find(target)?.groupValues?.get(1)?.lowercase() ?: return true
        return scheme.length == 1 || scheme == "file"
    }

    private fun isAsciiPunctuation(c: Char): Boolean =
        c.code < 128 && !c.isLetterOrDigit() && !c.isWhitespace()

    private fun wraps(text: String, start: Int, end: Int): Boolean =
        !text[start].isWhitespace() && !text[end - 1].isWhitespace()

    private fun atWordEdges(text: String, open: Int, closeLast: Int): Boolean =
        (open == 0 || !isWord(text[open - 1])) &&
            (closeLast + 1 >= text.length || !isWord(text[closeLast + 1]))

    private fun isWord(c: Char): Boolean = c.isLetterOrDigit() || c == '_'
}
