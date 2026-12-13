package org.sheprd.model

import java.util.UUID
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Local v1 attachment. Only the rendered prompt goes on the chat wire. */
@Serializable
data class DraftContext(
    val device: String,
    val workspace: String,
    val destinationEpoch: String,
    val kind: Kind,
    val label: String,
    val origin: String,
    val pane: String? = null,
    val tab: String? = null,
    val epoch: String? = null,
    val branch: String? = null,
    val checkout: String? = null,
    val path: String? = null,
    val revision: String? = null,
    val url: String? = null,
    val number: Long? = null,
    val capturedAt: Long? = null,
    val first: Int? = null,
    val last: Int? = null,
    val text: String? = null,
    @kotlinx.serialization.Required val version: Int = 1,
    val id: String = UUID.randomUUID().toString(),
) {
    @Serializable
    enum class Kind(val title: String) {
        @SerialName("file") FILE("Files"),
        @SerialName("chat") CHAT("Chat"),
        @SerialName("pr") PR("Pull request"),
        @SerialName("terminal") TERMINAL("Terminal output"),
    }

    val title: String get() = if (first == null) label else "$label · $first–$last"

    fun rendered(): String {
        val ref = when (kind) {
            Kind.FILE -> "File · $origin · $branch · $path"
            Kind.TERMINAL -> "Terminal · $origin · $label · captured $capturedAt ms UTC · visible rows"
            Kind.CHAT -> "Chat reference only · $origin · $label ($pane)"
            Kind.PR -> "PR · $url" + (revision?.let { " · head $it" } ?: "")
        }.replace(Regex("\\R"), " ")
        if (first == null || last == null || text == null) return ref
        return "$ref $first–$last\n> " + text.replace("\n", "\n> ")
    }

    companion object {
        fun message(draft: String, items: List<DraftContext>): String =
            (listOf(draft).filter { it.isNotEmpty() } + items.map { it.rendered() }).joinToString("\n\n")

        fun validate(items: List<DraftContext>, device: String, epoch: String) {
            require(epoch.isNotEmpty() && items.all { it.version == 1 && it.device == device && it.destinationEpoch == epoch }) {
                "Chat changed. Remove the old context and select it again."
            }
            val sizes = items.map { it.text?.toByteArray()?.size ?: 0 }
            require(items.size <= 8 && sizes.all { it <= 8192 } && sizes.sum() <= 32768) {
                "Use up to 8 items, 8 KiB per excerpt and 32 KiB in total."
            }
        }
    }
}

data class ContextTrigger(val start: Int, val token: String) {
    val query get() = token.drop(1)
    val pull get() = token.startsWith("#")

    fun removing(text: String): String? =
        if (detect(text, start + token.length) == this) text.removeRange(start, start + token.length) else null

    companion object {
        fun detect(text: String, cursor: Int): ContextTrigger? {
            if (cursor !in 1..text.length || cursor < text.length && !text[cursor].isWhitespace()) return null
            val prefix = text.substring(0, cursor)
            val word = prefix.takeLast(130).takeLastWhile { !it.isWhitespace() }
            if (word.length > 129 || word.firstOrNull() !in listOf('@', '#') ||
                '`' in word || '@' in word.drop(1) || prefix.split("```").size % 2 == 0 ||
                prefix.split("~~~").size % 2 == 0 || prefix.substringAfterLast('\n').count { it == '`' } % 2 != 0
            ) return null
            return ContextTrigger(cursor - word.length, word)
        }
    }
}

@Serializable
data class ContextAnswer(val epoch: String? = null, val rows: List<String>? = null)
