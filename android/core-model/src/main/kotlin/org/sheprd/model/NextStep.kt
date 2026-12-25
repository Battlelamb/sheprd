package org.sheprd.model

import kotlinx.serialization.Serializable

/** Ranked by the computer from the current checkout and this chat's rail. */
@Serializable
data class Recommendations(val hints: List<Hint>, val passed: Boolean) {
    @Serializable
    data class Hint(val key: String, val label: String, val shortcut: String? = null)

    fun merge(agent: List<String>, hidden: Set<String>, shortcuts: TextShortcuts): List<String> {
        val result = mutableListOf<String>()
        for (hint in hints) {
            if (hint.key in hidden) continue
            val shortcut = hint.shortcut?.let { name ->
                shortcuts.shortcuts.firstOrNull { !it.isReserved && it.trigger.equals(name, ignoreCase = true) }
            }
            NextStep.offer(result, shortcut?.let { "shortcut:${it.id}" } ?: hint.label)
        }
        for (step in agent) {
            val chip = NextSuggestion.resolve(listOf(step), shortcuts).firstOrNull() ?: continue
            if (passed && chip.label.equals("Fix CI", ignoreCase = true)) continue
            if (hints.any { it.label.equals(chip.label, true) || it.shortcut.equals(chip.label, true) }) continue
            if (NextSuggestion.resolve(result, shortcuts).any { it.text == chip.text }) continue
            NextStep.offer(result, step)
        }
        return result
    }
}

/**
 * The agent's suggested next messages: hidden `::next Commit and open a PR` lines in its
 * reply, best first, which the chat shows as buttons above the composer that send them.
 */
data class NextStep(
    /** The agent message carrying the suggestions; a dismissal is remembered per entry. */
    val entry: Long,
    /** One to [MAX_SUGGESTIONS] distinct suggestions, in the order written; the first is the main one. */
    val suggestions: List<String>,
    /**
     * The reply suggests nothing and ends with a question, so the main suggestion is the
     * answer [YES], shown with a thumbs-up.
     */
    val asks: Boolean = false,
) {
    /** The main suggestion. */
    val text: String get() = suggestions.first()

    companion object {
        const val DIRECTIVE = "::next"

        /** What a reply offers when it suggests nothing itself and ends with a question (`next_step::YES`). */
        const val YES = "Yes"

        /** Closing marks that may follow a question's mark at a line's end. */
        private val CLOSERS = setOf('*', '_', ')', '"', '\'', '\u201D', '\u2019', '\u00BB')

        /**
         * How [line] of a reply, outside code, bears on whether the reply ends with a question
         * (`next_step::question` on the computer): true for prose whose last mark is `?` or `？`,
         * perhaps inside emphasis, parentheses or quotes, false for other prose, and null for a
         * blank line or a directive, which leave the answer to the lines before.
         */
        fun question(line: String): Boolean? {
            val text = line.trim()
            val unindented = line.trimStart(' ')
            if (text.isEmpty() || (line.length - unindented.length <= 3 && unindented.startsWith("::"))) return null
            val end = text.trimEnd { it.isWhitespace() || it in CLOSERS }
            return end.endsWith('?') || end.endsWith('\uFF1F')
        }

        /** Whether [text], an agent's reply, ends with a question: its last prose line outside code asks one. */
        fun asks(text: String): Boolean {
            if ('?' !in text && '\uFF1F' !in text) return false
            var fence: Pair<Char, Int>? = null
            var asks = false
            for (raw in text.split('\n')) {
                val line = raw.removeSuffix("\r")
                val open = fence
                if (open != null) {
                    if (MarkdownBlock.closesFence(line, open.first, open.second)) fence = null
                    continue
                }
                val opening = MarkdownBlock.parseFence(line)
                if (opening != null) {
                    fence = opening.first to opening.second
                    asks = false
                    continue
                }
                question(line)?.let { asks = it }
            }
            return asks
        }

        /** The most characters (Unicode code points) a suggestion may have; a longer one is dropped, not cut. */
        const val MAX_CHARS = 200

        /** The most suggestions a reply offers: its first distinct ones. */
        const val MAX_SUGGESTIONS = 3

        /**
         * Adds [suggestion] to [offered] when it is a valid suggestion (1 to [MAX_CHARS]
         * characters once trimmed), not already offered, and there is room left.
         */
        fun offer(offered: MutableList<String>, suggestion: String) {
            val text = suggestion.trim()
            if (text.isEmpty() || text.codePointCount(0, text.length) > MAX_CHARS) return
            if (offered.size < MAX_SUGGESTIONS && text !in offered) offered.add(text)
        }

        /** The valid, distinct [candidates] in order, at most [MAX_SUGGESTIONS]. */
        fun offered(candidates: List<String>): List<String> =
            mutableListOf<String>().also { list -> candidates.forEach { offer(list, it) } }

        /**
         * For a `::next` directive line, its suggestion: empty when the line has no text or
         * too long a text, as the line is still hidden. Null for any other line. Like every
         * directive, the line is indented by three spaces at most, and no tab.
         */
        fun fromLine(line: String): String? {
            val trimmed = directiveLine(line) ?: return null
            if (!trimmed.startsWith(DIRECTIVE)) return null
            val rest = trimmed.substring(DIRECTIVE.length)
            if (rest.isEmpty()) return ""
            if (rest[0] != ' ' && rest[0] != '\t') return null
            val text = rest.trim()
            return if (text.codePointCount(0, text.length) <= MAX_CHARS) text else ""
        }

        /**
         * The suggestions of the transcript's latest agent message, unless the person sent a
         * message after it. Tool calls, thoughts, notices, and turn ends after it do not count.
         */
        fun latest(entries: List<Entry>): NextStep? =
            lastReply(entries)?.takeIf { it.suggestions.isNotEmpty() }

        private fun lastReply(entries: List<Entry>): NextStep? {
            for (index in entries.indices.reversed()) {
                val entry = entries[index]
                when (val kind = entry.kind) {
                    is EntryKind.User -> return null
                    is EntryKind.Image -> if (kind.author == Author.USER) return null
                    is EntryKind.Agent -> {
                        val steps = AgentMessage.parse(kind.text).nextSteps
                        return NextStep(entry.id, steps, asks = steps.isEmpty() && asks(kind.text))
                    }
                    else -> Unit
                }
            }
            return null
        }

        /**
         * The suggestions the chat shows above its composer, or null: only when the turn ended
         * (idle, nothing asked, nothing queued), the chat takes prompts, the composer is empty
         * and not dictating, and the person has not dismissed this entry's suggestion. A reply
         * that suggests nothing and ends with a question offers [YES], ahead of [live]'s.
         */
        fun shown(
            transcript: Transcript?,
            composerEmpty: Boolean,
            dictating: Boolean = false,
            dismissedEntry: Long? = null,
            live: Recommendations? = null,
            hidden: Set<String> = emptySet(),
            shortcuts: TextShortcuts = TextShortcuts(),
        ): NextStep? {
            if (transcript == null || !composerEmpty || dictating) return null
            if (!transcript.isTurnEnded || transcript.readOnly) return null
            val reply = lastReply(transcript.entries) ?: return null
            val agent = if (reply.entry == dismissedEntry) emptyList() else reply.suggestions
            val asks = reply.asks && reply.entry != dismissedEntry
            val steps = mutableListOf<String>()
            if (asks) offer(steps, YES)
            (live?.merge(agent, hidden, shortcuts) ?: agent).forEach { offer(steps, it) }
            return if (steps.isEmpty()) null else NextStep(reply.entry, steps, asks)
        }

        /** The most characters a notification action's title shows before it would be cut. */
        const val ACTION_TITLE_CHARS = 40

        /** The most actions an Android notification shows. */
        const val MAX_NOTIFICATION_ACTIONS = 3

        /**
         * How many of [offered] suggestions a finished turn's notification gives an action,
         * beside [otherActions] such as Reply and Open PR: the main suggestion comes first,
         * the other actions next, and the other suggestions take whatever room is left.
         */
        fun notificationSuggestions(offered: Int, otherActions: Int): Int {
            if (offered <= 0) return 0
            val room = (MAX_NOTIFICATION_ACTIONS - 1 - otherActions).coerceAtLeast(0)
            return minOf(offered, 1 + room)
        }

        /**
         * A finished turn's notification text with the suggestions its actions send, whole:
         * an action's title may not show it all, and a tap sends every word. The main one
         * reads "Next: …", each other one "Or: …".
         */
        fun notificationBody(body: String, next: String?): String = notificationBody(body, listOfNotNull(next))

        fun notificationBody(body: String, suggestions: List<String>): String =
            if (suggestions.isEmpty()) {
                body
            } else {
                body + suggestions.mapIndexed { index, text -> if (index == 0) "\nNext: $text" else "\nOr: $text" }
                    .joinToString("")
            }

        /**
         * The notification action's title: "↑ Commit and open a PR" when the suggestion fits,
         * else "↑ Send next step" for the main one ([index] 0) and "↑ Send suggestion 2" for
         * another, never a cut-short text whose hidden rest a tap would send.
         */
        fun actionTitle(next: String, index: Int = 0): String {
            val text = next.replace(Regex("\\s+"), " ").trim()
            return when {
                text.codePointCount(0, text.length) <= ACTION_TITLE_CHARS -> "↑ $text"
                index == 0 -> "↑ Send next step"
                else -> "↑ Send suggestion ${index + 1}"
            }
        }

        private val Transcript.isTurnEnded: Boolean
            get() = status == TranscriptStatus.Idle && !answering && permissions.isEmpty() && queued.isEmpty()
    }
}
