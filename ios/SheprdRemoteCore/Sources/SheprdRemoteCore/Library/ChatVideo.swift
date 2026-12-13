import Foundation

/// Direct movies share the same filename rules in Files, chat and the Library.
public enum VideoSource {
    public static func isFile(_ path: String) -> Bool {
        guard let dot = path.lastIndex(of: ".") else { return false }
        return ["mp4", "mov", "m4v", "webm"].contains(path[path.index(after: dot)...].lowercased())
    }

    public static func isStream(_ url: URL) -> Bool {
        guard url.scheme?.lowercased() == "https", url.host()?.isEmpty == false,
              url.user() == nil, url.password() == nil else { return false }
        return isFile(url.lastPathComponent) || url.pathExtension.lowercased() == "m3u8"
    }
}

/// A desktop file card. The path only identifies a Library item. It is
/// never opened as a URL or used to request a file from the host.
public struct ChatVideo: Hashable, Sendable {
    let path: String
    public let name: String

    public init?(_ block: MarkdownBlock) {
        guard case let .paragraph(text) = block, text.first == "[", text.last == ")",
              text.utf8.count <= 8192, let split = text.firstIndex(of: "]"),
              text[split...].hasPrefix("]("), !text.contains("\n") else { return nil }
        var target = text[split...].dropFirst(2).dropLast()
        if target.first == "<", target.last == ">" {
            target = target.dropFirst().dropLast()
        } else if target.contains(where: \.isWhitespace) || target.contains("](") {
            return nil
        }
        guard target.first == "/", !target.hasPrefix("//"), !target.contains("<"), !target.contains(">"),
              let filename = target.split(separator: "/", omittingEmptySubsequences: false).last,
              VideoSource.isFile(String(filename))
        else { return nil }
        path = String(target)
        name = String(filename)
    }

    public var query: LibraryQuery { LibraryQuery(kind: .media, author: .agent, words: name) }

    public func item(in page: LibraryListing, entry: EntryId) -> LibrarySentItem? {
        guard let host = page.here else { return nil }
        let matches = page.items.filter {
            $0.host.id == host.id && $0.kind == .media && $0.author == .agent && $0.isVideo
                && $0.path == path && $0.entry == entry && $0.name == name
        }
        return matches.count == 1 ? matches.first : nil
    }
}
