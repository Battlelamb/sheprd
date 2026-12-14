import Foundation

/// Local v1 attachment. Only rendered text crosses the chat protocol.
/// UI labels never serve as lookup keys.
struct DraftContext: Codable, Identifiable, Equatable {
    enum Kind: String, Codable { case file, chat, pr, terminal }
    var version = 1
    var id = UUID().uuidString
    let device: String
    let workspace: String
    let destinationEpoch: String
    let kind: Kind
    let label: String
    let origin: String
    var pane: String?
    var tab: String?
    var epoch: String?
    var branch: String?
    var checkout: String?
    var path: String?
    var revision: String?
    var url: String?
    var number: UInt64?
    var capturedAt: Int64?
    var first: Int?
    var last: Int?
    var text: String?

    var title: String {
        guard let first, let last else { return label }
        return "\(label) · \(first)–\(last)"
    }

    var rendered: String {
        let ref: String
        switch kind {
        case .file: ref = "File · \(origin) · \(branch ?? "") · \(path ?? "")"
        case .terminal:
            ref = "Terminal · \(origin) · \(label) · captured \(capturedAt ?? 0) ms UTC · visible rows"
        case .chat: ref = "Chat reference only · \(origin) · \(label) (\(pane ?? ""))"
        case .pr: ref = "PR · \(url ?? "")" + (revision.map { " · head \($0)" } ?? "")
        }
        let header = ref.components(separatedBy: .newlines).joined(separator: " ")
        guard let first, let last, let text else { return header }
        return header + " \(first)–\(last)\n> " + text.replacingOccurrences(of: "\n", with: "\n> ")
    }

    static func message(_ draft: String, _ items: [Self]) -> String {
        ([draft].filter { !$0.isEmpty } + items.map(\.rendered)).joined(separator: "\n\n")
    }

    static func check(_ items: [Self], device: String, epoch: String) throws {
        guard !epoch.isEmpty, items.allSatisfy({ $0.version == 1 && $0.device == device && $0.destinationEpoch == epoch }) else {
            throw ContextIssue("Chat changed. Remove the old context and select it again.")
        }
        guard items.count <= 8, items.allSatisfy({ ($0.text?.utf8.count ?? 0) <= 8192 }),
              items.reduce(0, { $0 + ($1.text?.utf8.count ?? 0) }) <= 32768 else {
            throw ContextIssue("Use up to 8 items, 8 KiB per excerpt and 32 KiB in total.")
        }
    }
}

struct ContextIssue: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

/// UTF-16 offsets match UITextView and Compose. Only consume an unchanged
/// trigger. A cancelled picker never needs to undo a draft edit.
struct ContextTrigger: Equatable, Hashable {
    let start: Int
    let token: String
    var query: String { String(token.dropFirst()) }
    var pull: Bool { token.first == "#" }

    static func detect(_ text: String, cursor: Int) -> Self? {
        let ns = text as NSString
        guard cursor > 0, cursor <= ns.length,
              cursor == ns.length || ns.substring(from: cursor).first?.isWhitespace == true else { return nil }
        let prefix = ns.substring(to: cursor)
        let token = String(prefix.suffix(130).reversed().prefix { !$0.isWhitespace }.reversed())
        guard token.first == "@" || token.first == "#", token.utf16.count <= 129,
              !token.contains("`"), !token.dropFirst().contains("@"),
              prefix.components(separatedBy: "```").count % 2 == 1,
              prefix.components(separatedBy: "~~~").count % 2 == 1,
              (prefix.components(separatedBy: "\n").last ?? "").filter({ $0 == "`" }).count % 2 == 0
        else { return nil }
        return Self(start: cursor - token.utf16.count, token: token)
    }

    func removing(from text: String) -> String? {
        guard Self.detect(text, cursor: start + token.utf16.count) == self else { return nil }
        return (text as NSString).replacingCharacters(in: NSRange(location: start, length: token.utf16.count), with: "")
    }
}
