import Foundation

/// A file destination parsed from a Markdown link in chat, such as
/// `file:///Users/penso/repo/src/home.rs#L234-L305`, `/repo/src/home.rs:234`,
/// or `src/home.rs#L10-L20`.
///
/// Untrusted schemes (`http`, `javascript`, `sheprd`, etc.), remote hosts
/// (`file://other-host/...`), UNC shares, and control characters are rejected.
public struct FileLink: Hashable, Sendable {
    public let path: String
    public let absolute: Bool
    public let startLine: Int?
    public let endLine: Int?

    public init(path: String, absolute: Bool, startLine: Int? = nil, endLine: Int? = nil) {
        self.path = path
        self.absolute = absolute
        self.startLine = startLine
        self.endLine = endLine
    }

    /// Display filename (last path segment).
    public var filename: String {
        if let slash = path.lastIndex(of: "/") {
            let tail = path[path.index(after: slash)...]
            return tail.isEmpty ? path : String(tail)
        }
        return path
    }

    private static let maxLength = 4096

    public static func parse(_ url: URL) -> FileLink? {
        parse(url.absoluteString)
    }

    public static func parse(_ raw: String) -> FileLink? {
        var trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("<"), trimmed.hasSuffix(">"), trimmed.count >= 2 {
            trimmed = String(trimmed.dropFirst().dropLast())
        }
        guard !trimmed.isEmpty, trimmed.utf8.count <= maxLength else { return nil }
        guard !trimmed.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7F }) else { return nil }
        guard !trimmed.hasPrefix("#"), !trimmed.hasPrefix("?"),
              !trimmed.hasPrefix("//"), !trimmed.hasPrefix("\\\\") else { return nil }

        let beforeHash: String
        let fragment: String?
        if let hash = trimmed.firstIndex(of: "#") {
            beforeHash = String(trimmed[..<hash])
            fragment = String(trimmed[trimmed.index(after: hash)...])
        } else {
            beforeHash = trimmed
            fragment = nil
        }

        let targetPart: String
        if let query = beforeHash.firstIndex(of: "?") {
            targetPart = String(beforeHash[..<query])
        } else {
            targetPart = beforeHash
        }
        guard !targetPart.isEmpty else { return nil }

        var startLine: Int?
        var endLine: Int?
        if let fragment, let parsed = parseLineFragment(fragment) {
            startLine = parsed.0
            endLine = parsed.1
        }

        let rawPath: String
        if targetPart.lowercased().hasPrefix("file:") {
            let afterScheme = targetPart.dropFirst(5)
            guard afterScheme.hasPrefix("//") else { return nil }
            let afterSlashes = afterScheme.dropFirst(2)
            guard let slash = afterSlashes.firstIndex(of: "/") else { return nil }
            let host = String(afterSlashes[..<slash])
            guard host.isEmpty || host.lowercased() == "localhost" else { return nil }
            let encodedPath = String(afterSlashes[slash...])
            guard !containsPercentZero(encodedPath),
                  let decoded = encodedPath.removingPercentEncoding else { return nil }
            guard !decoded.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7F }) else { return nil }
            // `file:///C:/foo` -> `C:/foo`
            if decoded.count >= 3 {
                let i0 = decoded.startIndex
                let i1 = decoded.index(after: i0)
                let i2 = decoded.index(after: i1)
                if decoded[i0] == "/", decoded[i1].isASCII && decoded[i1].isLetter, decoded[i2] == ":" {
                    rawPath = String(decoded[i1...])
                } else {
                    rawPath = decoded
                }
            } else {
                rawPath = decoded
            }
        } else {
            if let (prefix, rest) = splitScheme(targetPart) {
                let isWindowsDrive = prefix.count == 1 && (rest.hasPrefix("/") || rest.hasPrefix("\\"))
                // Require `/` or `.` in the prefix so URI schemes like `tel:123` are never mistaken for `file:line`.
                let isLineSuffix = (prefix.contains("/") || prefix.contains("."))
                    && rest.first?.isNumber == true
                    && parseColonLine(targetPart) != nil
                guard isWindowsDrive || isLineSuffix else { return nil }
            }
            if isWindowsDriveRelative(targetPart) { return nil }
            guard let decoded = percentDecodeWorkspace(targetPart),
                  !decoded.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7F }) else { return nil }
            rawPath = decoded
        }

        var path = rawPath.replacingOccurrences(of: "\\", with: "/")
        if startLine == nil, let (stripped, s, e) = parseColonLine(path) {
            path = stripped
            startLine = s
            endLine = e
        }

        let absolute = isAbsolutePath(path)
        guard let normalized = absolute ? normalizeAbsolute(path) : normalizeRelative(path) else { return nil }
        return FileLink(path: normalized, absolute: absolute, startLine: startLine, endLine: endLine)
    }

    /// Resolves `link` against the computer's open workspaces, preferring `currentWorkspace`
    /// and then the longest matching `cwd` among `workspaces`.
    public static func resolve(
        _ link: FileLink,
        currentWorkspace: Home.Workspace?,
        workspaces: [Home.Workspace]
    ) -> ResolvedFileTarget? {
        if !link.absolute {
            guard let workspace = currentWorkspace else { return nil }
            return ResolvedFileTarget(
                workspace: workspace,
                relativePath: link.path,
                absolutePath: nil,
                startLine: link.startLine,
                endLine: link.endLine
            )
        }
        if let current = currentWorkspace,
           let relative = relativeToRoot(link.path, root: current.cwd) {
            return ResolvedFileTarget(
                workspace: current,
                relativePath: relative,
                absolutePath: link.path,
                startLine: link.startLine,
                endLine: link.endLine
            )
        }
        var best: (Home.Workspace, String, Int)?
        for workspace in workspaces {
            guard let relative = relativeToRoot(link.path, root: workspace.cwd) else { continue }
            let cwdLen = normalizeAbsolute(workspace.cwd.replacingOccurrences(of: "\\", with: "/"))?.count ?? workspace.cwd.count
            if best == nil || cwdLen > best!.2 {
                best = (workspace, relative, cwdLen)
            }
        }
        if let best {
            return ResolvedFileTarget(
                workspace: best.0,
                relativePath: best.1,
                absolutePath: link.path,
                startLine: link.startLine,
                endLine: link.endLine
            )
        }
        if let current = currentWorkspace, sharesWorktreeAncestor(link.path, cwd: current.cwd) {
            return ResolvedFileTarget(
                workspace: current,
                relativePath: nil,
                absolutePath: link.path,
                startLine: link.startLine,
                endLine: link.endLine
            )
        }
        return nil
    }

    /// Returns `absolutePath` relative to `root`, or `nil` if `absolutePath` is not
    /// strictly inside `root`. Handles macOS `/private/var` and `/private/tmp` aliases.
    public static func relativeToRoot(_ absolutePath: String, root: String) -> String? {
        guard let normFile = normalizeAbsolute(absolutePath.replacingOccurrences(of: "\\", with: "/")),
              let normRoot = normalizeAbsolute(root.replacingOccurrences(of: "\\", with: "/")) else { return nil }
        for fileCandidate in aliasVariants(normFile) {
            for rootCandidate in aliasVariants(normRoot) {
                let prefix = rootCandidate.hasSuffix("/") ? rootCandidate : rootCandidate + "/"
                if fileCandidate.hasPrefix(prefix) {
                    let rest = String(fileCandidate.dropFirst(prefix.count))
                    return normalizeRelative(rest)
                }
            }
        }
        return nil
    }

    /// Rebases a `relativePath` that was relative to `cwd` onto the Git checkout `root`
    /// when `cwd` is a subdirectory of `root`.
    public static func relativeFromCwd(_ relativePath: String, cwd: String, root: String) -> String? {
        guard let clean = normalizeRelative(relativePath) else { return nil }
        guard let sub = relativeToRoot(cwd, root: root) else { return clean }
        return normalizeRelative("\(sub)/\(clean)")
    }

    /// Resolves a file link's checkout-relative path using the daemon's canonical `probedRoot`
    /// and `probedCwd`. Handles canonical paths, symlinked `workspaceCwd` prefixes, and
    /// subdirectory workspaces, and returns `nil` if the target is outside `probedRoot`.
    public static func resolveProbed(
        absolutePath: String?,
        relativePath: String?,
        workspaceCwd: String?,
        probedRoot: String,
        probedCwd: String
    ) -> String? {
        if let absolutePath {
            if let direct = relativeToRoot(absolutePath, root: probedRoot) {
                return direct
            }
            if let workspaceCwd, let rel = relativeToRoot(absolutePath, root: workspaceCwd) {
                return relativeFromCwd(rel, cwd: probedCwd, root: probedRoot)
            }
            return nil
        }
        if let relativePath {
            return relativeFromCwd(relativePath, cwd: probedCwd, root: probedRoot)
        }
        return nil
    }

    private static func containsPercentZero(_ s: String) -> Bool {
        var i = s.startIndex
        while i < s.endIndex {
            if s[i] == "%" {
                let n1 = s.index(after: i)
                guard n1 < s.endIndex else { return true }
                let n2 = s.index(after: n1)
                guard n2 < s.endIndex else { return true }
                if s[n1] == "0" && s[n2] == "0" { return true }
                i = s.index(after: n2)
            } else {
                i = s.index(after: i)
            }
        }
        return false
    }

    private static func splitScheme(_ text: String) -> (String, String)? {
        guard let colon = text.firstIndex(of: ":") else { return nil }
        let prefix = text[..<colon]
        guard let first = prefix.first, first.isASCII && first.isLetter else { return nil }
        guard prefix.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "+" || $0 == "." || $0 == "-") }) else {
            return nil
        }
        return (String(prefix), String(text[text.index(after: colon)...]))
    }

    private static func isWindowsDriveRelative(_ text: String) -> Bool {
        guard text.count >= 2 else { return false }
        let i0 = text.startIndex
        let i1 = text.index(after: i0)
        guard text[i0].isASCII && text[i0].isLetter, text[i1] == ":" else { return false }
        let i2 = text.index(after: i1)
        if i2 == text.endIndex { return true }
        return text[i2] != "/" && text[i2] != "\\"
    }

    private static func parseLineFragment(_ fragment: String) -> (Int, Int?)? {
        let trimmed = fragment.trimmingCharacters(in: .whitespaces)
        guard let match = trimmed.wholeMatch(of: #/^[Ll]?(\d+)(?:[Cc]\d+)?(?:-[Ll]?(\d+)(?:[Cc]\d+)?)?$/#) else {
            return nil
        }
        guard let start = Int(match.1), start > 0 else { return nil }
        if let endSub = match.2 {
            guard let end = Int(endSub), end > 0 else { return nil }
            let lo = min(start, end)
            let hi = max(start, end)
            return (lo, hi > lo ? hi : nil)
        }
        return (start, nil)
    }

    private static func parseColonLine(_ path: String) -> (String, Int, Int?)? {
        if let match = path.wholeMatch(of: #/^(.+?):(\d+)-(\d+)$/#),
           let s = Int(match.2), s > 0, let e = Int(match.3), e > 0 {
            let lo = min(s, e)
            let hi = max(s, e)
            return (String(match.1), lo, hi > lo ? hi : nil)
        }
        if let match = path.wholeMatch(of: #/^(.+?):(\d+)(?::\d+)?$/#),
           let s = Int(match.2), s > 0 {
            return (String(match.1), s, nil)
        }
        return nil
    }

    private static func isAbsolutePath(_ path: String) -> Bool {
        if path.hasPrefix("/") { return true }
        guard path.count >= 3 else { return false }
        let i0 = path.startIndex
        let i1 = path.index(after: i0)
        let i2 = path.index(after: i1)
        return path[i0].isASCII && path[i0].isLetter && path[i1] == ":" && path[i2] == "/"
    }

    private static func normalizeAbsolute(_ path: String) -> String? {
        let prefix: String
        let body: Substring
        if path.hasPrefix("/") {
            prefix = "/"
            body = path.dropFirst()
        } else if isAbsolutePath(path) {
            let drive = String(path.prefix(1)).uppercased()
            prefix = "\(drive):/"
            body = path.dropFirst(3)
        } else {
            return nil
        }
        var segments: [Substring] = []
        for part in body.split(separator: "/", omittingEmptySubsequences: true) {
            if part == "." { continue }
            if part == ".." {
                guard !segments.isEmpty else { return nil }
                segments.removeLast()
            } else {
                segments.append(part)
            }
        }
        guard !segments.isEmpty else { return nil }
        return prefix + segments.joined(separator: "/")
    }

    private static func normalizeRelative(_ path: String) -> String? {
        var segments: [Substring] = []
        for part in path.split(separator: "/", omittingEmptySubsequences: true) {
            if part == "." { continue }
            if part == ".." { return nil }
            segments.append(part)
        }
        guard !segments.isEmpty else { return nil }
        return segments.joined(separator: "/")
    }

    private static func aliasVariants(_ path: String) -> [String] {
        if path.hasPrefix("/private/var/") {
            return [path, String(path.dropFirst("/private".count))]
        }
        if path.hasPrefix("/var/") {
            return [path, "/private" + path]
        }
        if path.hasPrefix("/private/tmp/") {
            return [path, String(path.dropFirst("/private".count))]
        }
        if path.hasPrefix("/tmp/") {
            return [path, "/private" + path]
        }
        return [path]
    }

    private static func sharesWorktreeAncestor(_ absolutePath: String, cwd: String) -> Bool {
        guard let normFile = normalizeAbsolute(absolutePath.replacingOccurrences(of: "\\", with: "/")),
              let normCwd = normalizeAbsolute(cwd.replacingOccurrences(of: "\\", with: "/")) else { return false }
        let fileParts = normFile.drop { $0 == "/" }.split(separator: "/")
        let cwdParts = normCwd.drop { $0 == "/" }.split(separator: "/")
        var shared = 0
        while shared < fileParts.count, shared < cwdParts.count, fileParts[shared] == cwdParts[shared] {
            shared += 1
        }
        let isWindows = normFile.count >= 2 && normFile[normFile.index(after: normFile.startIndex)] == ":"
        return shared >= (isWindows ? 2 : 1)
    }

    /// Decodes valid `%XX` escapes in workspace paths (such as `docs/My%20Notes.md`)
    /// while preserving stray `%` literals and rejecting `%00` (NUL).
    private static func percentDecodeWorkspace(_ input: String) -> String? {
        guard input.contains("%") else { return input }
        let utf8 = Array(input.utf8)
        var bytes: [UInt8] = []
        bytes.reserveCapacity(utf8.count)
        var i = 0
        while i < utf8.count {
            if utf8[i] == 0x25, i + 2 < utf8.count,
               let hi = hexValue(utf8[i + 1]), let lo = hexValue(utf8[i + 2]) {
                let value = (hi << 4) | lo
                if value == 0 { return nil }
                bytes.append(value)
                i += 3
            } else {
                bytes.append(utf8[i])
                i += 1
            }
        }
        return String(bytes: bytes, encoding: .utf8)
    }

    private static func hexValue(_ byte: UInt8) -> UInt8? {
        switch byte {
        case 48...57: byte - 48
        case 65...70: byte - 55
        case 97...102: byte - 87
        default: nil
        }
    }
}

/// A `FileLink` resolved to a paired computer's workspace.
public struct ResolvedFileTarget: Hashable, Sendable {
    public let workspace: Home.Workspace
    public let relativePath: String?
    public let absolutePath: String?
    public let startLine: Int?
    public let endLine: Int?

    public init(
        workspace: Home.Workspace,
        relativePath: String?,
        absolutePath: String?,
        startLine: Int?,
        endLine: Int?
    ) {
        self.workspace = workspace
        self.relativePath = relativePath
        self.absolutePath = absolutePath
        self.startLine = startLine
        self.endLine = endLine
    }
}
