package org.sheprd.model

import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.util.Locale

/**
 * Classification and bounded UTF-8 decoding for text files opened directly
 * inside Sheprd (from shared chat links or the Library).
 * Mirrors `ios/SheprdRemoteCore/Sources/SheprdRemoteCore/Chat/TextFile.swift`.
 */
object TextFile {
    /** Largest file decoded into memory for the in-app text viewer (2 MiB). */
    const val MAX_PREVIEW_BYTES: Int = 2 * 1024 * 1024

    /** Largest UTF-8 text copied to Android's Binder clipboard (safely under the 1 MiB transaction cap). */
    const val MAX_CLIPBOARD_BYTES: Int = 256 * 1024

    sealed interface Decoded {
        data class Ready(val text: String) : Decoded
        data object TooLarge : Decoded
        data object Binary : Decoded
    }

    private val proseExtensions = setOf(
        "markdown", "md", "rst", "text", "txt",
    )

    private val structuredExtensions = setOf(
        "cfg", "conf", "csv", "diff", "env", "ini", "json", "jsonc", "jsonl",
        "log", "ndjson", "patch", "properties", "toml", "tsv", "xml", "yaml", "yml",
    )

    private val codeExtensions = setOf(
        "bash", "bat", "c", "cc", "cjs", "cmake", "cpp", "cs", "css", "cxx",
        "dart", "erl", "ex", "exs", "fish", "ftl", "go", "gradle", "groovy",
        "h", "hh", "hpp", "hs", "java", "js", "jsx", "kt", "kts", "less",
        "lock", "lua", "luau", "mjs", "ml", "mli", "nix", "php", "pl", "proto",
        "ps1", "py", "r", "rb", "ron", "rs", "scala", "scss", "sh", "sql",
        "svelte", "swift", "tex", "ts", "tsx", "vue", "zig", "zsh",
    )

    private val proseNames = setOf(
        "authors", "changelog", "changes", "contributing", "licence", "license", "readme",
    )

    private val codeNames = setOf(
        "brewfile", "cmakelists", "dockerfile", "gemfile", "justfile",
        "makefile", "podfile", "procfile", "rakefile", "vagrantfile",
    )

    private val dotfiles = setOf(
        ".bashrc", ".dockerignore", ".editorconfig", ".env", ".eslintrc",
        ".gitattributes", ".gitignore", ".npmrc", ".prettierrc", ".profile", ".zshrc",
    )

    private fun baseName(path: String): String =
        path.substringAfterLast('/').substringAfterLast('\\').lowercase(Locale.ROOT)

    private fun extension(base: String): String? {
        val dot = base.lastIndexOf('.')
        return if (dot > 0 && dot < base.lastIndex) base.substring(dot + 1) else null
    }

    /** True when [filename] names a plain-text, structured-text, or source file. */
    fun isTextFile(filename: String): Boolean {
        val base = baseName(filename)
        if (base.isEmpty()) return false
        if (base in dotfiles) return true
        val ext = extension(base)
        return if (ext != null) {
            ext in proseExtensions || ext in structuredExtensions || ext in codeExtensions
        } else {
            base in proseNames || base in codeNames
        }
    }

    /** True when [filename] is prose (soft-wrapped body text) rather than code or logs. */
    fun isProse(filename: String): Boolean {
        val base = baseName(filename)
        val ext = extension(base)
        return if (ext != null) ext in proseExtensions else base in proseNames
    }

    /** True when [text] fits safely inside Android's Binder clipboard limit. */
    fun fitsClipboard(text: String, maxBytes: Int = MAX_CLIPBOARD_BYTES): Boolean =
        text.length <= maxBytes && text.toByteArray(Charsets.UTF_8).size <= maxBytes

    /**
     * Strictly decodes UTF-8 text up to [maxBytes], rejecting NUL bytes and
     * malformed sequences so binary files fall back to external handling.
     */
    fun decode(bytes: ByteArray, maxBytes: Int = MAX_PREVIEW_BYTES): Decoded {
        if (bytes.size > maxBytes) return Decoded.TooLarge
        if (bytes.any { it == 0.toByte() }) return Decoded.Binary
        val text = try {
            Charsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(bytes))
                .toString()
        } catch (_: CharacterCodingException) {
            return Decoded.Binary
        }
        val clean = text.removePrefix("\uFEFF")
            .replace("\r\n", "\n")
            .replace('\r', '\n')
        return Decoded.Ready(clean)
    }
}
