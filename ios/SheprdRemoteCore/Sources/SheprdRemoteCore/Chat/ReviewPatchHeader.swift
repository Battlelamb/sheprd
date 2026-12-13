import Foundation

/// Keep one pending file until the next section. A Git patch can describe a
/// whole change without a ---/+++ pair or any selectable lines.
struct ReviewPatchHeader {
    var path: String?
    var oldPath: String?
    var status: ChangedFile.Status = .modified
    var shown: DiffShown = .text

    mutating func read(_ line: String) {
        if line.hasPrefix("diff --git ") {
            path = Self.destination(String(line.dropFirst(11)))
        } else if line.hasPrefix("new file mode ") {
            status = .added
        } else if line.hasPrefix("deleted file mode ") {
            status = .deleted
        } else if line.hasPrefix("rename from ") {
            oldPath = Self.decode(String(line.dropFirst(12)))
        } else if line.hasPrefix("rename to ") {
            path = Self.decode(String(line.dropFirst(10)))
            status = .renamed
        } else if line.hasPrefix("copy to ") {
            path = Self.decode(String(line.dropFirst(8)))
            status = .added
        } else if line == "GIT binary patch" || (line.hasPrefix("Binary files ") && line.hasSuffix(" differ")) {
            shown = .binary
        } else if line.hasPrefix("--- ") || line.hasPrefix("+++ ") {
            let before = line.hasPrefix("--- ")
            let raw = String(line.dropFirst(4).prefix { $0 != "\t" })
            if raw == "/dev/null" {
                status = before ? .added : .deleted
            } else {
                path = Self.decode(raw).map { name in
                    name.hasPrefix(before ? "a/" : "b/") ? String(name.dropFirst(2)) : name
                }
            }
        }
    }

    /// Unquoted paths can contain spaces and even " b/". For metadata-only
    /// changes both names match. Renames and copies supply explicit names later.
    private static func destination(_ pair: String) -> String? {
        let bytes = Array(pair.utf8)
        let mid = bytes.count / 2
        guard bytes.count % 2 == 1, bytes[mid] == 32,
              let a = decode(String(decoding: bytes[..<mid], as: UTF8.self)),
              let b = decode(String(decoding: bytes[(mid + 1)...], as: UTF8.self)) else { return nil }
        if a == b { return b }
        guard a.hasPrefix("a/"), b.hasPrefix("b/"), a.dropFirst(2) == b.dropFirst(2) else { return nil }
        return String(b.dropFirst(2))
    }

    /// Git C-quotes bytes. Decode octal sequences before interpreting UTF-8.
    private static func decode(_ raw: String) -> String? {
        guard raw.first == "\"" else { return raw }
        guard raw.utf8.count >= 2, raw.last == "\"" else { return nil }
        var bytes = raw.utf8.dropFirst().dropLast().makeIterator()
        var result: [UInt8] = []
        while let byte = bytes.next() {
            guard byte == 92 else { result.append(byte); continue }
            guard let escaped = bytes.next() else { return nil }
            switch escaped {
            case 34, 92: result.append(escaped)
            case 97: result.append(7)
            case 98: result.append(8)
            case 116: result.append(9)
            case 110: result.append(10)
            case 118: result.append(11)
            case 102: result.append(12)
            case 114: result.append(13)
            case 48...51:
                guard let b = bytes.next(), let c = bytes.next(),
                      (48...55).contains(b), (48...55).contains(c) else { return nil }
                result.append((escaped - 48) * 64 + (b - 48) * 8 + (c - 48))
            default: return nil
            }
        }
        return String(bytes: result, encoding: .utf8)
    }
}
