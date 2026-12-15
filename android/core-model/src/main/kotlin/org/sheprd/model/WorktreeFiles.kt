package org.sheprd.model

import kotlinx.serialization.Serializable

@Serializable
data class FileQuery(
    val action: String,
    val branch: String,
    val checkout: String = "",
    val path: String = "",
    val query: String = "",
    val hidden: Boolean = false,
    val ignored: Boolean = false,
    val offset: Int = 0,
    val revision: String = "",
    val text: String = "",
    val destination: String = "",
    val crlf: Boolean = false,
    val bom: Boolean = false,
)

@Serializable
data class FileAnswer(
    val checkout: String,
    val root: String? = null,
    val cwd: String? = null,
    val entries: List<Entry>,
    val more: Boolean,
    val partial: Boolean,
    val document: WorktreeDocument? = null,
    val error: String? = null,
) {
    @Serializable
    data class Entry(val path: String, val directory: Boolean, val line: Int? = null, val snippet: String? = null)
}

@Serializable
data class WorktreeDocument(
    val path: String,
    val text: String,
    val revision: String,
    val editable: Boolean,
    val crlf: Boolean,
    val bom: Boolean,
) {
    companion object {
        fun excerpt(lines: List<String>, range: IntRange): String? {
            if (range.isEmpty() || range.first < 1 || range.last > lines.size || range.last - range.first >= 100) return null
            return lines.subList(range.first - 1, range.last).joinToString("\n").takeIf { it.toByteArray().size <= 8192 }
        }
    }
}
