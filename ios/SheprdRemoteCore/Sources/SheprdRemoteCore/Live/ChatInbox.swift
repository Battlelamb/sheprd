import Foundation

public struct ChatInbox: Codable, Hashable, Sendable {
    public let pushEnabled: Bool?
    public let session: UUID
    public let revision: UInt64
    public let settled, limited, scheduled, changed, attempted, expired: Bool
    public let untilMs, resetMs: UInt64?

    enum CodingKeys: String, CodingKey {
        case session, revision, settled, limited, scheduled, changed, attempted, expired
        case pushEnabled = "push_enabled"
        case untilMs = "until_ms"
        case resetMs = "reset_ms"
    }

    public enum Folder: String, Identifiable, CaseIterable, Sendable {
        case active = "Select chats"
        case snoozed = "Snoozed"
        case settled = "Settled"
        public var id: Self { self }
    }

    public var folder: Folder { settled ? .settled : untilMs == nil ? .active : .snoozed }

    public enum Action: String, Sendable, Encodable {
        case snooze, settle, wake, undo, resume, cancel
        case mutePush = "mute_push"
        case unmutePush = "unmute_push"
        case resumeNow = "resume_now"
        case untilReset = "until_reset"
    }

    public struct Edit: Encodable, Sendable {
        public let session: UUID
        public let revision: UInt64
        let action: Action
        let until_ms: UInt64?
    }

    public func edit(_ action: Action, date: Date? = nil) -> Edit {
        Edit(session: session, revision: revision, action: action,
             until_ms: date.map { UInt64(max(0, $0.timeIntervalSince1970 * 1000)) } ?? resetMs)
    }
}
