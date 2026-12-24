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
    // Past the contiguous reply budget, retain only prompts. Never join
    // these sparse entries to a reply or use them for "Show full chat".
    public private(set) var olderPrompts: [Entry] = []
    private var scannedBefore: EntryId?
    private static let maxOlderPrompts = 5_000
    private static let maxPromptBytes = 16 * 1024 * 1024
    private var promptBytes = 0
    private var promptPages = 0
    private var scanState = State.available
    public var promptState: State { state == .limit ? scanState : state }

    public struct PromptBoundary: Equatable, Sendable {
        let epoch: UUID
        let before: EntryId
        let sparse: Bool
    }

    public func promptBoundary(_ live: Transcript, epoch: UUID) -> PromptBoundary? {
        guard live.truncated, promptState == .available,
              let before = scannedBefore ?? entries.first?.id ?? live.entries.first?.id else { return nil }
        return PromptBoundary(epoch: epoch, before: before, sparse: state == .limit)
    }

    private var pending: Request?
    private var pages = 0
    private var imageBytes = 0
    private static let maxImageBytes = 24 * 1024 * 1024
    private static let maxPages = 32
    private static let maxEntries = 100 * maxPages

    private static func imageSize(_ entry: Entry) -> Int {
        switch entry.kind {
        case let .image(_, image, _):
            return image.data.utf8.count
        case let .tool(tool):
            return tool.content.reduce(0) { size, item in
                if case let .image(image) = item { return size + image.data.utf8.count }
                return size
            }
        default:
            return 0
        }
    }

    public init() {}

    public mutating func begin(_ live: Transcript, epoch: UUID, promptsOnly: Bool = false) -> Request? {
        switch promptsOnly ? promptState : state {
        case .available, .failed: break
        default: return nil
        }
        guard live.truncated, let before = scannedBefore ?? entries.first?.id ?? live.entries.first?.id else { return nil }
        return start(epoch: epoch, before: before)
    }

    private mutating func start(epoch: UUID, before: EntryId) -> Request {
        let request = Request(epoch: epoch, before: before)
        pending = request
        if state == .limit { scanState = .loading } else { state = .loading }
        return request
    }

    public mutating func fail(_ request: Request, message: String) {
        guard pending == request else { return }
        pending = nil
        if state == .limit { scanState = .failed(message) } else { state = .failed(message) }
    }

    /// A single tap can span several pages of steps in one long reply.
    /// Only a prompt in the newly accepted page satisfies this tap.
    public mutating func receiveUntilPrompt(_ page: Page, for request: Request) -> (accepted: Bool, next: Request?) {
        guard receive(page, for: request) else { return (false, nil) }
        guard state == .available, ChatTurns.promptCount(in: page.entries) == 0,
              let before = entries.first?.id else { return (true, nil) }
        return (true, start(epoch: request.epoch, before: before))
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
        if state == .limit {
            receivePrompts(page)
            return true
        }
        // Keep the newest entries that fit. Skipping just the oversized
        // entry would leave a gap between the page and the live window.
        var kept = 0
        for entry in page.entries.reversed() {
            let bytes = Self.imageSize(entry)
            guard entries.count + kept < Self.maxEntries, bytes <= Self.maxImageBytes - imageBytes else { break }
            imageBytes += bytes
            kept += 1
        }
        entries.insert(contentsOf: page.entries.suffix(kept), at: 0)
        pages += 1
        if kept < page.entries.count {
            state = .limit
        } else if !page.hasMore {
            state = page.trimmed ? .trimmed : .complete
        } else if pages >= Self.maxPages || entries.count >= Self.maxEntries || imageBytes >= Self.maxImageBytes {
            state = .limit
        } else {
            state = .available
        }
        return kept > 0
    }

    private mutating func receivePrompts(_ page: Page) {
        var prompts: [Entry] = []
        for entry in page.entries.reversed() {
            guard case let .user(text, _) = entry.kind else { continue }
            guard olderPrompts.count + prompts.count < Self.maxOlderPrompts,
                  text.utf8.count <= Self.maxPromptBytes - promptBytes else {
                scanState = .limit
                break
            }
            prompts.append(entry)
            promptBytes += text.utf8.count
        }
        olderPrompts.insert(contentsOf: prompts.reversed(), at: 0)
        scannedBefore = page.entries.first?.id
        promptPages += 1
        guard scanState != .limit else { return }
        if !page.hasMore {
            scanState = page.trimmed ? .trimmed : .complete
        } else {
            scanState = promptPages >= 512 ? .limit : .available
        }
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
            imageBytes += slid.reduce(0) { $0 + Self.imageSize($1) }
            entries.append(contentsOf: slid)
            if entries.count > Self.maxEntries || imageBytes > Self.maxImageBytes {
                guard state == .limit else { self = Self(); return }
                // Streaming must not restart a long scan on every new entry.
                // Move evicted prompts to the text list, preserving its cursor.
                scannedBefore = scannedBefore ?? entries.first?.id
                var drop = 0
                while entries.count - drop > Self.maxEntries || imageBytes > Self.maxImageBytes {
                    let entry = entries[drop]
                    drop += 1
                    imageBytes -= Self.imageSize(entry)
                    guard case let .user(text, _) = entry.kind else { continue }
                    guard olderPrompts.count < Self.maxOlderPrompts,
                          text.utf8.count <= Self.maxPromptBytes - promptBytes else {
                        scanState = .limit
                        pending = nil
                        continue
                    }
                    olderPrompts.append(entry)
                    promptBytes += text.utf8.count
                }
                entries.removeFirst(drop)
            }
        } else if let index = entries.firstIndex(where: { $0.id == first }) {
            imageBytes -= entries[index...].reduce(0) { $0 + Self.imageSize($1) }
            entries.removeSubrange(index...)
        } else {
            self = Self()
        }
    }
}
