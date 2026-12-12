package org.sheprd.model

/** Keep the file even if Git supplies no ---/+++ pair or selectable lines. */
internal class ReviewPatchHeader(var path: String? = null) {
    var oldPath: String? = null
    var status = "modified"
    var shown = DiffShown.TEXT

    fun read(line: String) {
        when {
            line.startsWith("diff --git ") -> path = destination(line.removePrefix("diff --git "))
            line.startsWith("new file mode ") -> status = "added"
            line.startsWith("deleted file mode ") -> status = "deleted"
            line.startsWith("rename from ") -> oldPath = decode(line.removePrefix("rename from "))
            line.startsWith("rename to ") -> {
                path = decode(line.removePrefix("rename to "))
                status = "renamed"
            }
            line.startsWith("copy to ") -> {
                path = decode(line.removePrefix("copy to "))
                status = "added"
            }
            line == "GIT binary patch" || (line.startsWith("Binary files ") && line.endsWith(" differ")) ->
                shown = DiffShown.BINARY
            line.startsWith("--- ") || line.startsWith("+++ ") -> {
                val before = line.startsWith("--- ")
                val raw = line.drop(4).substringBefore('\t')
                if (raw == "/dev/null") status = if (before) "added" else "deleted"
                else path = decode(raw)?.removePrefix(if (before) "a/" else "b/")
            }
        }
    }

    // Unquoted paths can contain spaces and even " b/". Both names match for
    // metadata-only changes. Renames and copies supply explicit names later.
    private fun destination(pair: String): String? {
        val mid = pair.length / 2
        if (pair.length % 2 != 1 || pair[mid] != ' ') return null
        val a = decode(pair.take(mid)) ?: return null
        val b = decode(pair.drop(mid + 1)) ?: return null
        if (a == b) return b
        return b.drop(2).takeIf { a.startsWith("a/") && b.startsWith("b/") && a.drop(2) == it }
    }

    // Git C-quotes bytes. Decode octal sequences before interpreting UTF-8.
    private fun decode(raw: String): String? {
        if (!raw.startsWith('"')) return raw
        if (raw.length < 2 || !raw.endsWith('"')) return null
        val bytes = raw.substring(1, raw.lastIndex).encodeToByteArray()
        var i = 0
        var size = 0
        while (i < bytes.size) {
            val byte = bytes[i++]
            if (byte != '\\'.code.toByte()) {
                bytes[size++] = byte
                continue
            }
            if (i == bytes.size) return null
            bytes[size++] = when (val escaped = bytes[i++].toInt().toChar()) {
                '"', '\\' -> escaped.code
                'a' -> 7
                'b' -> 8
                't' -> 9
                'n' -> 10
                'v' -> 11
                'f' -> 12
                'r' -> 13
                in '0'..'3' -> {
                    if (i + 2 > bytes.size) return null
                    val b = bytes[i++].toInt() - '0'.code
                    val c = bytes[i++].toInt() - '0'.code
                    if (b !in 0..7 || c !in 0..7) return null
                    (escaped - '0') * 64 + b * 8 + c
                }
                else -> return null
            }.toByte()
        }
        return try {
            bytes.decodeToString(endIndex = size, throwOnInvalidSequence = true)
        } catch (_: java.nio.charset.CharacterCodingException) {
            null
        }
    }
}
