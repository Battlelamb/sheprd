package org.sheprd.model

/**
 * A file destination parsed from a Markdown link in chat, such as
 * `file:///Users/penso/repo/src/home.rs#L234-L305`, `/repo/src/home.rs:234`,
 * or `src/home.rs#L10-L20`.
 *
 * Untrusted schemes (`http`, `javascript`, `sheprd`, etc.), remote hosts
 * (`file://other-host/...`), UNC shares, and control characters are rejected.
 */
data class FileLink(
    val path: String,
    val absolute: Boolean,
    val startLine: Int? = null,
    val endLine: Int? = null,
) {
    /** Display filename (last path segment). */
    val filename: String
        get() = path.substringAfterLast('/').ifEmpty { path }

    companion object {
        private const val MAX_LENGTH = 4096
        private val SCHEME = Regex("^([A-Za-z][A-Za-z0-9+.-]*):(.*)$")
        private val LINE_FRAGMENT = Regex("^L?(\\d+)(?:C\\d+)?(?:-L?(\\d+)(?:C\\d+)?)?$", RegexOption.IGNORE_CASE)
        private val COLON_RANGE = Regex("^(.*?):(\\d+)-(\\d+)$")
        private val COLON_LINE_COL = Regex("^(.*?):(\\d+)(?::\\d+)?$")

        fun parse(raw: String): FileLink? {
            val trimmed = raw.trim().removeSurrounding("<", ">")
            if (trimmed.isEmpty() || trimmed.length > MAX_LENGTH) return null
            if (trimmed.any { it.code < 0x20 || it.code == 0x7F }) return null
            if (trimmed.startsWith("#") || trimmed.startsWith("?")) return null
            if (trimmed.startsWith("//") || trimmed.startsWith("\\\\")) return null

            val hashIdx = trimmed.indexOf('#')
            val beforeHash = if (hashIdx >= 0) trimmed.substring(0, hashIdx) else trimmed
            val fragment = if (hashIdx >= 0) trimmed.substring(hashIdx + 1) else null
            val queryIdx = beforeHash.indexOf('?')
            val targetPart = if (queryIdx >= 0) beforeHash.substring(0, queryIdx) else beforeHash
            if (targetPart.isEmpty()) return null

            var startLine: Int? = null
            var endLine: Int? = null
            if (fragment != null) {
                parseLineFragment(fragment)?.let { (s, e) ->
                    startLine = s
                    endLine = e
                }
            }

            val isFileUrl = targetPart.startsWith("file:", ignoreCase = true)
            val rawPath: String
            if (isFileUrl) {
                val afterScheme = targetPart.substring(5)
                if (!afterScheme.startsWith("//")) return null
                val afterSlashes = afterScheme.substring(2)
                val slashIdx = afterSlashes.indexOf('/')
                if (slashIdx < 0) return null
                val host = afterSlashes.substring(0, slashIdx)
                if (host.isNotEmpty() && !host.equals("localhost", ignoreCase = true)) return null
                val encodedPath = afterSlashes.substring(slashIdx)
                val decoded = percentDecode(encodedPath) ?: return null
                if (decoded.any { it.code < 0x20 || it.code == 0x7F }) return null
                // `file:///C:/foo` -> `C:/foo`
                rawPath = if (decoded.length >= 3 && decoded[0] == '/' && decoded[1].isLetter() && decoded[2] == ':') {
                    decoded.substring(1)
                } else {
                    decoded
                }
            } else {
                // Reject non-file URI schemes, while allowing Windows drive paths (`C:/...`, `C:\...`)
                // and relative/absolute paths with `:line` suffixes (`foo.rs:12`).
                val schemeMatch = SCHEME.matchEntire(targetPart)
                if (schemeMatch != null) {
                    val prefix = schemeMatch.groupValues[1]
                    val rest = schemeMatch.groupValues[2]
                    val isWindowsDrive = prefix.length == 1 && (rest.startsWith("/") || rest.startsWith("\\"))
                    // Require `/` or `.` in the prefix so URI schemes like `tel:123` are never mistaken for `file:line`.
                    val isLineSuffix = ('/' in prefix || '.' in prefix) &&
                        rest.isNotEmpty() && rest[0].isDigit() &&
                        (COLON_RANGE.matches(targetPart) || COLON_LINE_COL.matches(targetPart))
                    if (!isWindowsDrive && !isLineSuffix) return null
                }
                // Reject Windows drive-relative paths like `C:foo\bar`
                if (targetPart.length >= 2 && targetPart[0].isLetter() && targetPart[1] == ':' &&
                    (targetPart.length == 2 || (targetPart[2] != '/' && targetPart[2] != '\\'))
                ) {
                    return null
                }
                val decoded = percentDecode(targetPart, strict = false) ?: return null
                if (decoded.any { it.code < 0x20 || it.code == 0x7F }) return null
                rawPath = decoded
            }

            var path = rawPath.replace('\\', '/')
            if (startLine == null) {
                val rangeMatch = COLON_RANGE.matchEntire(path)
                val lineMatch = if (rangeMatch == null) COLON_LINE_COL.matchEntire(path) else null
                if (rangeMatch != null && rangeMatch.groupValues[1].isNotEmpty()) {
                    val s = rangeMatch.groupValues[2].toIntOrNull()
                    val e = rangeMatch.groupValues[3].toIntOrNull()
                    if (s != null && s > 0 && e != null && e > 0) {
                        path = rangeMatch.groupValues[1]
                        startLine = minOf(s, e)
                        endLine = maxOf(s, e).takeIf { it > startLine!! }
                    }
                } else if (lineMatch != null && lineMatch.groupValues[1].isNotEmpty()) {
                    val s = lineMatch.groupValues[2].toIntOrNull()
                    if (s != null && s > 0) {
                        path = lineMatch.groupValues[1]
                        startLine = s
                    }
                }
            }

            val absolute = isAbsolutePath(path)
            val normalized = if (absolute) normalizeAbsolute(path) else normalizeRelative(path)
            if (normalized == null) return null
            return FileLink(
                path = normalized,
                absolute = absolute,
                startLine = startLine,
                endLine = endLine,
            )
        }

        /**
         * Resolves [link] against the computer's open workspaces, preferring [currentWorkspace]
         * and then the longest matching `cwd` among [workspaces].
         */
        fun resolve(
            link: FileLink,
            currentWorkspace: Home.Workspace?,
            workspaces: List<Home.Workspace>,
        ): ResolvedFileTarget? {
            if (!link.absolute) {
                val ws = currentWorkspace ?: return null
                return ResolvedFileTarget(
                    workspace = ws,
                    relativePath = link.path,
                    absolutePath = null,
                    startLine = link.startLine,
                    endLine = link.endLine,
                )
            }
            if (currentWorkspace != null) {
                relativeToRoot(link.path, currentWorkspace.cwd)?.let { rel ->
                    return ResolvedFileTarget(
                        workspace = currentWorkspace,
                        relativePath = rel,
                        absolutePath = link.path,
                        startLine = link.startLine,
                        endLine = link.endLine,
                    )
                }
            }
            var best: Pair<Home.Workspace, String>? = null
            var bestCwdLen = -1
            for (ws in workspaces) {
                val rel = relativeToRoot(link.path, ws.cwd) ?: continue
                val cwdLen = normalizeAbsolute(ws.cwd.replace('\\', '/'))?.length ?: ws.cwd.length
                if (cwdLen > bestCwdLen) {
                    best = ws to rel
                    bestCwdLen = cwdLen
                }
            }
            if (best != null) {
                return ResolvedFileTarget(
                    workspace = best.first,
                    relativePath = best.second,
                    absolutePath = link.path,
                    startLine = link.startLine,
                    endLine = link.endLine,
                )
            }
            // If the chat's workspace cwd is a subdirectory of the Git checkout root,
            // allow probing the workspace so the host's canonical `root` can resolve it.
            if (currentWorkspace != null && sharesWorktreeAncestor(link.path, currentWorkspace.cwd)) {
                return ResolvedFileTarget(
                    workspace = currentWorkspace,
                    relativePath = null,
                    absolutePath = link.path,
                    startLine = link.startLine,
                    endLine = link.endLine,
                )
            }
            return null
        }

        /**
         * Returns [absolutePath] relative to [root], or null if [absolutePath] is not
         * strictly inside [root]. Handles macOS `/private/var` and `/private/tmp` aliases.
         */
        fun relativeToRoot(absolutePath: String, root: String): String? {
            val normFile = normalizeAbsolute(absolutePath.replace('\\', '/')) ?: return null
            val normRoot = normalizeAbsolute(root.replace('\\', '/')) ?: return null
            for (fileCandidate in aliasVariants(normFile)) {
                for (rootCandidate in aliasVariants(normRoot)) {
                    val prefix = if (rootCandidate.endsWith("/")) rootCandidate else "$rootCandidate/"
                    if (fileCandidate.startsWith(prefix)) {
                        val rest = fileCandidate.substring(prefix.length)
                        return normalizeRelative(rest)
                    }
                }
            }
            return null
        }

        /**
         * Rebases a [relativePath] that was relative to [cwd] onto the Git checkout [root]
         * when [cwd] is a subdirectory of [root].
         */
        fun relativeFromCwd(relativePath: String, cwd: String, root: String): String? {
            val clean = normalizeRelative(relativePath) ?: return null
            val sub = relativeToRoot(cwd, root) ?: return clean
            return normalizeRelative("$sub/$clean")
        }

        /**
         * Resolves a file link's checkout-relative path using the daemon's canonical [probedRoot]
         * and [probedCwd]. Handles canonical paths, symlinked [workspaceCwd] prefixes, and
         * subdirectory workspaces, and returns null if the target is outside [probedRoot].
         */
        fun resolveProbed(
            absolutePath: String?,
            relativePath: String?,
            workspaceCwd: String?,
            probedRoot: String,
            probedCwd: String,
        ): String? {
            if (absolutePath != null) {
                relativeToRoot(absolutePath, probedRoot)?.let { return it }
                if (workspaceCwd != null) {
                    relativeToRoot(absolutePath, workspaceCwd)?.let { rel ->
                        return relativeFromCwd(rel, probedCwd, probedRoot)
                    }
                }
                return null
            }
            if (relativePath != null) {
                return relativeFromCwd(relativePath, probedCwd, probedRoot)
            }
            return null
        }

        private fun parseLineFragment(fragment: String): Pair<Int, Int?>? {
            val match = LINE_FRAGMENT.matchEntire(fragment.trim()) ?: return null
            val start = match.groupValues[1].toIntOrNull() ?: return null
            if (start <= 0) return null
            val endRaw = match.groupValues[2].takeIf { it.isNotEmpty() }?.toIntOrNull()
            if (endRaw != null && endRaw <= 0) return null
            return if (endRaw != null) {
                val lo = minOf(start, endRaw)
                val hi = maxOf(start, endRaw)
                lo to hi.takeIf { it > lo }
            } else {
                start to null
            }
        }

        private fun isAbsolutePath(path: String): Boolean =
            path.startsWith("/") || (path.length >= 3 && path[0].isLetter() && path[1] == ':' && path[2] == '/')

        private fun normalizeAbsolute(path: String): String? {
            val isWindows = path.length >= 3 && path[0].isLetter() && path[1] == ':' && path[2] == '/'
            val prefix = if (isWindows) "${path[0].uppercaseChar()}:/" else "/"
            val body = if (isWindows) path.substring(3) else path.substring(1)
            val segments = ArrayDeque<String>()
            for (part in body.split('/')) {
                when {
                    part.isEmpty() || part == "." -> continue
                    part == ".." -> if (segments.isNotEmpty()) segments.removeLast() else return null
                    else -> segments.addLast(part)
                }
            }
            if (segments.isEmpty()) return null
            return prefix + segments.joinToString("/")
        }

        private fun normalizeRelative(path: String): String? {
            val segments = ArrayDeque<String>()
            for (part in path.split('/')) {
                when {
                    part.isEmpty() || part == "." -> continue
                    part == ".." -> return null
                    else -> segments.addLast(part)
                }
            }
            if (segments.isEmpty()) return null
            return segments.joinToString("/")
        }

        private fun aliasVariants(path: String): List<String> = when {
            path.startsWith("/private/var/") -> listOf(path, path.removePrefix("/private"))
            path.startsWith("/var/") -> listOf(path, "/private$path")
            path.startsWith("/private/tmp/") -> listOf(path, path.removePrefix("/private"))
            path.startsWith("/tmp/") -> listOf(path, "/private$path")
            else -> listOf(path)
        }

        private fun sharesWorktreeAncestor(absolutePath: String, cwd: String): Boolean {
            val normFile = normalizeAbsolute(absolutePath.replace('\\', '/')) ?: return false
            val normCwd = normalizeAbsolute(cwd.replace('\\', '/')) ?: return false
            val fileParts = normFile.trimStart('/').split('/')
            val cwdParts = normCwd.trimStart('/').split('/')
            var shared = 0
            while (shared < fileParts.size && shared < cwdParts.size && fileParts[shared] == cwdParts[shared]) {
                shared++
            }
            val minShared = if (normFile.length >= 2 && normFile[1] == ':') 2 else 1
            return shared >= minShared
        }

        /**
         * Decodes `%XX` escapes on UTF-8 bytes so multi-byte characters and surrogate pairs
         * (such as emoji) stay intact. When [strict] is true (for `file:` URLs), malformed
         * `%` escapes are rejected; otherwise stray `%` literals are preserved. Always rejects
         * `%00` (NUL) and malformed UTF-8 sequences.
         */
        private fun percentDecode(input: String, strict: Boolean = true): String? {
            if ('%' !in input) return input
            val utf8 = input.toByteArray(Charsets.UTF_8)
            val out = ByteArray(utf8.size)
            var len = 0
            var i = 0
            while (i < utf8.size) {
                val b = utf8[i].toInt() and 0xFF
                if (b == '%'.code) {
                    val hi = if (i + 2 < utf8.size) hexByte(utf8[i + 1].toInt() and 0xFF) else -1
                    val lo = if (i + 2 < utf8.size) hexByte(utf8[i + 2].toInt() and 0xFF) else -1
                    if (hi >= 0 && lo >= 0) {
                        val decoded = (hi shl 4) or lo
                        if (decoded == 0) return null
                        out[len++] = decoded.toByte()
                        i += 3
                        continue
                    }
                    if (strict) return null
                }
                out[len++] = utf8[i]
                i++
            }
            return try {
                Charsets.UTF_8.newDecoder()
                    .onMalformedInput(java.nio.charset.CodingErrorAction.REPORT)
                    .onUnmappableCharacter(java.nio.charset.CodingErrorAction.REPORT)
                    .decode(java.nio.ByteBuffer.wrap(out, 0, len))
                    .toString()
            } catch (_: java.nio.charset.CharacterCodingException) {
                null
            }
        }

        private fun hexByte(b: Int): Int = when (b) {
            in '0'.code..'9'.code -> b - '0'.code
            in 'a'.code..'f'.code -> b - 'a'.code + 10
            in 'A'.code..'F'.code -> b - 'A'.code + 10
            else -> -1
        }
    }
}

/** A [FileLink] resolved to a paired computer's workspace. */
data class ResolvedFileTarget(
    val workspace: Home.Workspace,
    val relativePath: String?,
    val absolutePath: String?,
    val startLine: Int?,
    val endLine: Int?,
)
