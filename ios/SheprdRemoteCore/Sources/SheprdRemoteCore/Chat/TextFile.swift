import Foundation

/// Classification and bounded UTF-8 decoding for text files opened directly
/// inside Sheprd (from shared chat links or the Library).
/// Mirrors `android/core-model/src/main/kotlin/org/sheprd/model/TextFile.kt`.
public enum TextFile {
    /// Largest file decoded into memory for the in-app text viewer (2 MiB).
    public static let maxPreviewBytes = 2 * 1024 * 1024

    public enum Decoded: Equatable, Sendable {
        case ready(String)
        case tooLarge
        case binary
    }

    private static let proseExtensions: Set<String> = [
        "markdown", "md", "rst", "text", "txt",
    ]

    private static let structuredExtensions: Set<String> = [
        "cfg", "conf", "csv", "diff", "env", "ini", "json", "jsonc", "jsonl",
        "log", "ndjson", "patch", "properties", "toml", "tsv", "xml", "yaml", "yml",
    ]

    private static let codeExtensions: Set<String> = [
        "bash", "bat", "c", "cc", "cjs", "cmake", "cpp", "cs", "css", "cxx",
        "dart", "erl", "ex", "exs", "fish", "ftl", "go", "gradle", "groovy",
        "h", "hh", "hpp", "hs", "java", "js", "jsx", "kt", "kts", "less",
        "lock", "lua", "luau", "mjs", "ml", "mli", "nix", "php", "pl", "proto",
        "ps1", "py", "r", "rb", "ron", "rs", "scala", "scss", "sh", "sql",
        "svelte", "swift", "tex", "ts", "tsx", "vue", "zig", "zsh",
    ]

    private static let proseNames: Set<String> = [
        "authors", "changelog", "changes", "contributing", "licence", "license", "readme",
    ]

    private static let codeNames: Set<String> = [
        "brewfile", "cmakelists", "dockerfile", "gemfile", "justfile",
        "makefile", "podfile", "procfile", "rakefile", "vagrantfile",
    ]

    private static let dotfiles: Set<String> = [
        ".bashrc", ".dockerignore", ".editorconfig", ".env", ".eslintrc",
        ".gitattributes", ".gitignore", ".npmrc", ".prettierrc", ".profile", ".zshrc",
    ]

    private static func baseName(_ path: String) -> String {
        let afterSlash = path.split(separator: "/", omittingEmptySubsequences: false).last.map(String.init) ?? path
        let afterBackslash = afterSlash.split(separator: "\\", omittingEmptySubsequences: false).last.map(String.init) ?? afterSlash
        return afterBackslash.lowercased()
    }

    private static func fileExtension(_ base: String) -> String? {
        guard let dot = base.lastIndex(of: "."), dot > base.startIndex else { return nil }
        let after = base.index(after: dot)
        guard after < base.endIndex else { return nil }
        return String(base[after...])
    }

    /// True when `filename` names a plain-text, structured-text, or source file.
    public static func isTextFile(_ filename: String) -> Bool {
        let base = baseName(filename)
        guard !base.isEmpty else { return false }
        if dotfiles.contains(base) { return true }
        if let ext = fileExtension(base) {
            return proseExtensions.contains(ext) || structuredExtensions.contains(ext) || codeExtensions.contains(ext)
        }
        return proseNames.contains(base) || codeNames.contains(base)
    }

    /// True when `filename` is prose (soft-wrapped body text) rather than code or logs.
    public static func isProse(_ filename: String) -> Bool {
        let base = baseName(filename)
        if let ext = fileExtension(base) {
            return proseExtensions.contains(ext)
        }
        return proseNames.contains(base)
    }

    /// Strictly decodes UTF-8 text up to `maxBytes`, rejecting NUL bytes and
    /// malformed sequences so binary files fall back to Quick Look or Share.
    public static func decode(_ data: Data, maxBytes: Int = maxPreviewBytes) -> Decoded {
        if data.count > maxBytes { return .tooLarge }
        if data.contains(0) { return .binary }
        guard var text = String(bytes: data, encoding: .utf8) else { return .binary }
        if text.hasPrefix("\u{FEFF}") {
            text.removeFirst()
        }
        text = text.replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        return .ready(text)
    }
}
