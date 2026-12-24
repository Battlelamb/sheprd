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
    val olderPrompts: List<Entry> = emptyList(),
    private val scannedBefore: Long? = null,
    private val promptPages: Int = 0,
    private val promptBytes: Int = 0,
    private val scanEnd: End? = null,
) {
    enum class End { COMPLETE, TRIMMED, LIMIT }

    fun endFor(promptsOnly: Boolean): End? = if (promptsOnly && end == End.LIMIT) scanEnd else end

    /** Keep accepted pages on failure so retry starts at the last successful boundary. */
    suspend fun loadToPrompt(firstLive: Long, fetch: suspend (Long) -> ChatHistoryPage): ChatHistory {
        var history = this
        while (history.end == null) {
            val next = history.loadPage(firstLive, fetch)
            val added = next.entries.subList(0, next.entries.size - history.entries.size)
            if (next.failure != null || added.any { it.kind is EntryKind.User }) {
                return next
            }
            history = next
        }
        return history
    }

    /** One page at a time so the filter can publish progress and stop between requests. */
    suspend fun loadPage(firstLive: Long, fetch: suspend (Long) -> ChatHistoryPage): ChatHistory {
        if (endFor(promptsOnly = true) != null) return this
        val before = scannedBefore ?: entries.firstOrNull()?.id ?: firstLive
        return try {
            val page = fetch(before)
            require(page.entries.isNotEmpty() || !page.hasMore) { "Could not load the next page." }
            var boundary = before
            for (entry in page.entries.asReversed()) {
                require(entry.id < boundary) { "Older messages arrived out of order." }
                boundary = entry.id
            }
            if (end == End.LIMIT) prependPrompts(page) else prepend(page)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            copy(failure = error.message ?: "Could not load earlier messages.")
        }
    }

    // Beyond the reply budget keep only prompt text, never a discontinuous transcript.
    private fun prependPrompts(page: ChatHistoryPage): ChatHistory {
        val prompts = mutableListOf<Entry>()
        var bytes = promptBytes
        var stop = when {
            !page.hasMore -> if (page.trimmed) End.TRIMMED else End.COMPLETE
            promptPages + 1 >= 512 -> End.LIMIT
            else -> null
        }
        for (entry in page.entries.asReversed()) {
            val user = entry.kind as? EntryKind.User ?: continue
            val size = user.text.encodeToByteArray().size
            if (olderPrompts.size + prompts.size >= MAX_OLDER_PROMPTS || size > MAX_PROMPT_BYTES - bytes) {
                stop = End.LIMIT
                break
            }
            bytes += size
            prompts.add(entry)
        }
        return copy(
            failure = null, olderPrompts = prompts.asReversed() + olderPrompts,
            scannedBefore = page.entries.firstOrNull()?.id, scanEnd = stop,
            promptPages = promptPages + 1, promptBytes = bytes,
        )
    }

    /** Move the join without gaps when streaming drops entries or a reconnect restores them. */
    fun aligned(previous: List<Entry>, first: Long): ChatHistory? {
        if (previous.firstOrNull()?.id == first) return this
        val slid = previous.indexOfFirst { it.id == first }
        if (slid >= 0) {
            val moved = previous.take(slid)
            val joined = entries + moved
            var bytes = imageBytes + moved.sumOf(::imageSize)
            if (joined.size <= MAX_ENTRIES && bytes <= MAX_IMAGE_BYTES) {
                return copy(entries = joined, imageBytes = bytes)
            }
            if (end != End.LIMIT) return null
            // Keep the scan cursor when streaming evicts the oldest full entries.
            var drop = 0
            var textBytes = promptBytes
            val prompts = mutableListOf<Entry>()
            var stop = scanEnd
            while (joined.size - drop > MAX_ENTRIES || bytes > MAX_IMAGE_BYTES) {
                val entry = joined[drop++]
                bytes -= imageSize(entry)
                val user = entry.kind as? EntryKind.User ?: continue
                val size = user.text.encodeToByteArray().size
                if (olderPrompts.size + prompts.size >= MAX_OLDER_PROMPTS || size > MAX_PROMPT_BYTES - textBytes) {
                    stop = End.LIMIT
                    continue
                }
                prompts.add(entry)
                textBytes += size
            }
            return copy(
                entries = joined.drop(drop), imageBytes = bytes, olderPrompts = olderPrompts + prompts,
                promptBytes = textBytes, scannedBefore = scannedBefore ?: joined.first().id, scanEnd = stop,
            )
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

    private fun prepend(page: ChatHistoryPage): ChatHistory {
        var bytes = imageBytes
        var kept = 0
        for (entry in page.entries.asReversed()) {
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
        const val MAX_OLDER_PROMPTS = 5_000
        const val MAX_PROMPT_BYTES = 16 * 1024 * 1024
        const val MAX_PAGES = 32
        const val MAX_ENTRIES = 100 * MAX_PAGES
        const val MAX_IMAGE_BYTES = 24L * 1024 * 1024
    }
}
