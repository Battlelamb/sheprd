import CryptoKit
import Foundation

/// Draft anchors belong to both sides of the comparison. Never restore a verdict.
public struct ReviewDraft: Codable, Sendable, Equatable {
    public struct Orphan: Codable, Sendable, Hashable {
        public let note: HostedReview.Inline
        public let head: String
    }
    public var notes: [HostedReview.Inline] = []
    public var stale: [Orphan] = []
    public var revision: String?
    public var summary = ""
    public var uncertain = false
    public init() {}

    public mutating func reconcile(with review: HostedReview) {
        guard let revision, revision != review.revision else { return }
        let head = revision.components(separatedBy: "\0").last ?? ""
        stale += notes.map { Orphan(note: $0, head: head) }
        notes.removeAll()
        self.revision = review.revision
    }

    public mutating func attach(_ original: Orphan, to anchor: HostedReview.Inline, revision current: String) -> Bool {
        guard current == revision, let index = stale.firstIndex(of: original),
              !notes.contains(where: { $0.path == anchor.path && $0.side == anchor.side && $0.line == anchor.line }),
              anchor.line > 0, ["LEFT", "RIGHT"].contains(anchor.side) else { return false }
        notes.append(.init(path: anchor.path, line: anchor.line, side: anchor.side, body: original.note.body))
        stale.remove(at: index)
        return true
    }

    public var hasFeedback: Bool { !notes.isEmpty || !stale.isEmpty || !summary.isEmpty }
}

/// A lease can identify a reviewer without having read their phone archive.
/// Once restored, the live draft stays authoritative across credential changes.
public struct ReviewDraftSession: Sendable {
    public private(set) var owner: String?
    private var pullID: String?
    private var loaded = false
    public init() {}

    public func belongs(to review: HostedReview) -> Bool {
        owner == review.viewerID && pullID == review.id
    }

    public func needsRestore(for review: HostedReview) -> Bool {
        !loaded || !belongs(to: review)
    }

    public mutating func bind(
        _ review: HostedReview, current: ReviewDraft, persistent: Bool, restored: ReviewDraft?
    ) -> ReviewDraft {
        var next = belongs(to: review) ? current : ReviewDraft()
        if !belongs(to: review) { loaded = false }
        owner = review.viewerID
        pullID = review.id
        next.reconcile(with: review)
        next.revision = review.revision
        guard persistent, !loaded else { return next }
        loaded = true
        guard var saved = restored else { return next }
        saved.reconcile(with: review)
        next.uncertain = next.uncertain || saved.uncertain
        if !saved.summary.isEmpty, saved.summary != next.summary {
            next.summary = next.summary.isEmpty ? saved.summary : saved.summary + "\n\n" + next.summary
        }
        for old in saved.stale where !next.stale.contains(old) { next.stale.append(old) }
        for note in saved.notes where !next.notes.contains(note) {
            if next.notes.contains(where: { $0.path == note.path && $0.side == note.side && $0.line == note.line }) {
                // Two different comments cannot occupy the same anchor.
                let old = ReviewDraft.Orphan(note: note, head: review.head)
                if !next.stale.contains(old) { next.stale.append(old) }
            } else {
                next.notes.append(note)
            }
        }
        return next
    }
}

public struct ReviewSnapshot: Codable, Sendable {
    public let review: HostedReview
    public let files: PullRequestFiles?
    public let saved: Date
    public init(review: HostedReview, files: PullRequestFiles?, saved: Date = .now) {
        self.review = review
        self.files = files
        self.saved = saved
    }
}

/// Serialized, excluded from backup, and inaccessible while the phone is locked.
/// Draft files have a separate budget so patch eviction cannot discard feedback.
public actor ReviewArchive {
    public static let shared = ReviewArchive(directory: URL.applicationSupportDirectory.appending(path: "Review-v1"))
    private let directory: URL
    private let protection: Data.WritingOptions
    private var epoch = 0
    private let fm = FileManager.default
    init(directory: URL, protection: Data.WritingOptions = .completeFileProtection) {
        self.directory = directory
        self.protection = protection
    }

    private func file(_ target: PullRequestTarget, _ login: String, _ kind: String) -> URL {
        let key = [target.host.name, target.owner, target.repo, String(target.number), login].joined(separator: "/").lowercased()
        let name = SHA256.hash(data: Data(key.utf8)).map { String(format: "%02x", $0) }.joined()
        return directory.appendingPathComponent(name + "." + kind)
    }

    private struct Pending: Codable {
        let viewer, pull: String
        let draft: ReviewDraft
    }

    private func write<T: Encodable>(_ value: T, to url: URL, limit: Int) throws {
        var root = directory
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        var options = URLResourceValues()
        options.isExcludedFromBackup = true
        try root.setResourceValues(options)
        let data = try JSONEncoder().encode(value)
        guard data.count <= limit else { throw CocoaError(.fileWriteOutOfSpace) }
        let existing = try fm.contentsOfDirectory(at: root, includingPropertiesForKeys: [.contentModificationDateKey])
            .filter { $0.pathExtension == url.pathExtension && $0 != url }
        if url.pathExtension == "patch" {
            let sorted = try existing.map { ($0, try $0.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate ?? .distantPast) }
                .sorted { $0.1 > $1.1 }
            for (old, _) in sorted.dropFirst(7) { try fm.removeItem(at: old) }
        } else if existing.count >= 100 { throw CocoaError(.fileWriteOutOfSpace) }
        try data.write(to: url, options: [.atomic, protection])
    }

    private func read<T: Decodable>(_ type: T.Type, from url: URL, limit: Int) throws -> T? {
        guard fm.fileExists(atPath: url.path) else { return nil }
        guard let bytes = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize,
              bytes <= limit else { throw CocoaError(.fileReadTooLarge) }
        return try JSONDecoder().decode(type, from: Data(contentsOf: url))
    }

    public func remember(_ item: ReviewSnapshot, epoch: Int) throws {
        guard epoch == self.epoch else { return }
        let review = item.review
        try write(item, to: file(review.target, review.login, "patch"), limit: 4 * 1024 * 1024)
    }

    public func snapshot(_ target: PullRequestTarget, login: String, epoch: Int) throws -> ReviewSnapshot? {
        guard epoch == self.epoch,
              let item = try read(ReviewSnapshot.self, from: file(target, login, "patch"), limit: 4 * 1024 * 1024),
              item.review.target == target, item.review.login.lowercased() == login.lowercased() else { return nil }
        return item
    }

    public func save(_ draft: ReviewDraft, for review: HostedReview, epoch: Int) throws {
        guard epoch == self.epoch else { return }
        let url = file(review.target, review.login, "draft")
        if draft.hasFeedback || draft.uncertain {
            try write(Pending(viewer: review.viewerID, pull: review.id, draft: draft), to: url, limit: 512 * 1024)
        } else if fm.fileExists(atPath: url.path) { try fm.removeItem(at: url) }
    }

    public func load(_ review: HostedReview, epoch: Int) throws -> ReviewDraft? {
        guard epoch == self.epoch,
              let pending = try read(Pending.self, from: file(review.target, review.login, "draft"), limit: 512 * 1024),
              pending.viewer == review.viewerID, pending.pull == review.id else { return nil }
        return pending.draft
    }

    public func clear(epoch: Int) throws {
        guard epoch > self.epoch else { return }
        self.epoch = epoch
        if fm.fileExists(atPath: directory.path) { try fm.removeItem(at: directory) }
    }
}
