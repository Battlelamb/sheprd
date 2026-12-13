import Foundation

/// The immutable review is owned by the origin. The phone only sends back
/// its id and one of the offered destinations, never paths or credentials.
struct MoveRequest: Encodable, Sendable {
    var action: String
    var pane: String?
    var source: String?
    var target: String?
    var job: String?
    var choice: Int?
    var clone: Bool?
}

struct MoveReply: Decodable, Sendable {
    struct Review: Decodable, Sendable {
        struct Snapshot: Decodable, Sendable {
            let origin, branch, head: String
            let commits, staged, unstaged, new_files: [String]
        }
        struct Place: Decodable, Sendable {
            let repository, branch: String
            let clone: Bool
        }
        let snapshot: Snapshot
        let places: [Place]
        let messages: [String]
        let bytes, total: Int
        let agent: String
    }
    let phase: String
    let member, target, job, destination, error: String?
    let review: Review?
    var running: Bool { ["checking", "copying", "cancelling", "verifying", "activating", "receiving"].contains(phase) }
    var canCancel: Bool { phase == "checking" || phase == "copying" }
    var progress: String {
        switch phase {
        case "checking": "Checking the chat and local changes…"
        case "copying": "Transferring commits and local changes…"
        case "cancelling": "Canceling the transfer…"
        case "verifying": "Preparing the new worktree and checking the agent…"
        case "activating": "Activating the destination chat…"
        default: "Waiting for the original computer…"
        }
    }
}
