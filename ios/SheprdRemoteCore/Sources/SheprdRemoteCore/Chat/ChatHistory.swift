import Foundation

/// A display-only prefix. The socket reducer, cached cursor, notifications
/// and message effects always see just the computer's live window.
public struct ChatHistory: Sendable {
    public struct Page: Decodable, Sendable {
        let entries: [Entry]
        let hasMore: Bool
        let trimmed: Bool

        enum CodingKeys: String, CodingKey {
            case entries, trimmed
            case hasMore = "has_more"
        }
    }

    public struct Request: Equatable, Sendable {
        let id = UUID()
        public let epoch: UUID
        public let before: EntryId
    }

    public enum State: Hashable, Sendable {
        case available, loading, complete, trimmed, limit
        case failed(String)
    }

    public private(set) var state = State.available
    public private(set) var entries: [Entry] = []
    private var pending: Request?
    private var pages = 0
    private var imageBytes = 0
    private static let maxImageBytes = 24 * 1024 * 1024
    private static let maxPages = 32
    private static let maxEntries = 100 * maxPages

    private static func imageSize(_ entries: some Sequence<Entry>) -> Int {
        entries.reduce(0) { size, entry in
            if case let .image(_, image, _) = entry.kind { return size + image.data.utf8.count }
            return size
        }
    }

    public init() {}

    public mutating func begin(_ live: Transcript, epoch: UUID) -> Request? {
        switch state {
        case .available, .failed: break
        default: return nil
        }
        guard live.truncated, let before = entries.first?.id ?? live.entries.first?.id else { return nil }
        let request = Request(epoch: epoch, before: before)
        pending = request
        state = .loading
        return request
    }

    public mutating func fail(_ request: Request, message: String) {
        guard pending == request else { return }
        pending = nil
        state = .failed(message)
    }

    @discardableResult
    public mutating func receive(_ page: Page, for request: Request) -> Bool {
        guard pending == request else { return false }
        var boundary = request.before
        for entry in page.entries.reversed() {
            guard entry.id < boundary else {
                fail(request, message: "Older messages arrived out of order.")
                return false
            }
            boundary = entry.id
        }
        guard !page.entries.isEmpty || !page.hasMore else {
            fail(request, message: "Couldn’t load the next page.")
            return false
        }
        pending = nil
        entries.insert(contentsOf: page.entries, at: 0)
        pages += 1
        imageBytes += Self.imageSize(page.entries)
        if !page.hasMore {
            state = page.trimmed ? .trimmed : .complete
        } else if pages >= Self.maxPages || entries.count >= Self.maxEntries || imageBytes >= Self.maxImageBytes {
            state = .limit
        } else {
            state = .available
        }
        return !page.entries.isEmpty
    }

    /// Keep the join contiguous as the live window slides forward or a
    /// reconnect replaces it. A new run may reuse all the same entry IDs.
    public mutating func update(from old: Transcript?, epoch: UUID?, to live: Transcript, epoch next: UUID?) {
        guard pending != nil || !entries.isEmpty || state != .available else { return }
        guard let old, epoch != nil, epoch == next, live.truncated, let first = live.entries.first?.id else {
            self = Self()
            return
        }
        guard first != old.entries.first?.id else { return }
        if let index = old.entries.firstIndex(where: { $0.id == first }) {
            let slid = old.entries.prefix(index)
            imageBytes += Self.imageSize(slid)
            guard entries.count + index <= Self.maxEntries, imageBytes <= Self.maxImageBytes else {
                self = Self()
                return
            }
            entries.append(contentsOf: slid)
        } else if let index = entries.firstIndex(where: { $0.id == first }) {
            imageBytes -= Self.imageSize(entries[index...])
            entries.removeSubrange(index...)
        } else {
            self = Self()
        }
    }
}
