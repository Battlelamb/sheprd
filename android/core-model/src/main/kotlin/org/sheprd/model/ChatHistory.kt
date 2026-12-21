package org.sheprd.model

import kotlinx.coroutines.CancellationException
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class ChatHistoryPage(
    val entries: List<Entry>,
    @SerialName("has_more") val hasMore: Boolean,
    val trimmed: Boolean,
)

/** Display-only prefix of one live window. Never add these entries to the socket reducer or cache. */
data class ChatHistory(
    val entries: List<Entry> = emptyList(),
    val end: End? = null,
    val failure: String? = null,
    private val pages: Int = 0,
    private val imageBytes: Long = 0,
) {
    enum class End { COMPLETE, TRIMMED, LIMIT }

    /** Keep accepted pages on failure so retry starts at the last successful boundary. */
    suspend fun loadToPrompt(firstLive: Long, fetch: suspend (Long) -> ChatHistoryPage): ChatHistory {
        var history = this
        while (history.end == null) {
            val before = history.entries.firstOrNull()?.id ?: firstLive
            try {
                val page = fetch(before)
                history = history.prepend(before, page)
                if (page.entries.any { it.kind is EntryKind.User }) break
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                return history.copy(failure = error.message ?: "Could not load earlier messages.")
            }
        }
        return history
    }

    /** Move the join without gaps when streaming drops entries or a reconnect restores them. */
    fun aligned(previous: List<Entry>, first: Long): ChatHistory? {
        if (previous.firstOrNull()?.id == first) return this
        val slid = previous.indexOfFirst { it.id == first }
        if (slid >= 0) {
            if (entries.size + slid > MAX_ENTRIES) return null
            val moved = previous.take(slid)
            val bytes = imageBytes + moved.sumOf(::imageSize)
            if (bytes > MAX_IMAGE_BYTES) return null
            return copy(entries = entries + moved, imageBytes = bytes)
        }
        val overlap = entries.indexOfFirst { it.id == first }
        if (overlap < 0) return null
        val prefix = entries.take(overlap)
        return copy(entries = prefix, imageBytes = prefix.sumOf(::imageSize))
    }

    private fun imageSize(entry: Entry): Long = when (val kind = entry.kind) {
        is EntryKind.Image -> kind.image.data.length.toLong()
        is EntryKind.ToolEntry -> kind.content.sumOf {
            (it as? ToolContent.Image)?.image?.data?.length?.toLong() ?: 0L
        }
        else -> 0L
    }

    private fun prepend(before: Long, page: ChatHistoryPage): ChatHistory {
        require(page.entries.isNotEmpty() || !page.hasMore) { "Could not load the next page." }
        var boundary = before
        var bytes = imageBytes
        var kept = 0
        for (entry in page.entries.asReversed()) {
            require(entry.id < boundary) { "Older messages arrived out of order." }
            boundary = entry.id
            val size = imageSize(entry)
            if (entries.size + kept >= MAX_ENTRIES || bytes + size > MAX_IMAGE_BYTES) break
            bytes += size
            kept++
        }
        val prefix = page.entries.takeLast(kept) + entries
        val stop = when {
            kept < page.entries.size -> End.LIMIT
            !page.hasMore -> if (page.trimmed) End.TRIMMED else End.COMPLETE
            pages + 1 >= MAX_PAGES || prefix.size >= MAX_ENTRIES || bytes >= MAX_IMAGE_BYTES -> End.LIMIT
            else -> null
        }
        return ChatHistory(prefix, stop, pages = pages + 1, imageBytes = bytes)
    }

    private companion object {
        const val MAX_PAGES = 32
        const val MAX_ENTRIES = 100 * MAX_PAGES
        const val MAX_IMAGE_BYTES = 24L * 1024 * 1024
    }
}
