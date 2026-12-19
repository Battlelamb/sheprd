import Foundation

/// Where a `:::secret` card's answer stands, from the tap to the receipt
/// (`docs/mobile-secret-vault-plan.md`, Answering an agent). The card
/// moves to `unlocking` or `sending` on the tap itself, before any prompt
/// or request, and every step after a pending one ends in a receipt or an
/// error.
public enum VaultAnswerStep: Equatable, Sendable {
    case idle
    /// Waiting on the biometric prompt that opens the entry `name`.
    case unlocking(name: String)
    /// Sent; waiting on the computer's receipt.
    case sending(computer: String)
    case written(dest: String)
    case refused(VaultRefusal, dest: String)
    /// The request did not reach the computer, or the prompt failed.
    case failed(String)
}

public struct VaultAnswer: Equatable, Sendable {
    public private(set) var step = VaultAnswerStep.idle

    public init() {}

    public var pending: Bool {
        switch step {
        case .unlocking, .sending: true
        default: false
        }
    }

    public var written: Bool {
        if case .written = step { true } else { false }
    }

    /// Starts an answer: `unlocking` when a vault entry must open first,
    /// else `sending`. Refused, and nothing changes, while one is pending
    /// or once one was written, so a second tap sends nothing.
    public mutating func start(unlocking name: String?, computer: String) -> Bool {
        guard !pending, !written else { return false }
        step = name.map { VaultAnswerStep.unlocking(name: $0) } ?? .sending(computer: computer)
        return true
    }

    /// The value is open; the request goes out.
    public mutating func send(to computer: String) {
        step = .sending(computer: computer)
    }

    /// The computer's receipt for the one item sent.
    public mutating func finish(_ receipt: VaultDeliverReceipt?, dest: String) {
        guard let receipt else {
            step = .failed("The computer answered without a receipt.")
            return
        }
        switch receipt.status {
        case .written: step = .written(dest: dest)
        case .refused: step = .refused(receipt.reason ?? .other("refused"), dest: dest)
        case let .other(word): step = .refused(.other(word), dest: dest)
        }
    }

    public mutating func fail(_ message: String) {
        step = .failed(message)
    }

    /// The person closed the biometric prompt: back to the choices.
    public mutating func cancel() {
        step = .idle
    }
}

/// How the card names a destination (`dest_prefixes` of the wire).
public enum VaultDestination {
    /// `env-file:.env.local` and `file:` as their path, `keychain:` by
    /// its item, `env` as the agents' environment.
    public static func place(_ dest: String) -> String {
        if let path = dest.stripping("env-file:") ?? dest.stripping("file:") { return path }
        if let item = dest.stripping("keychain:") { return "the keychain item \(item)" }
        if dest == "env" { return "the environment of agents started on this computer" }
        return dest
    }

    /// The card's words once the computer wrote the value.
    public static func written(_ dest: String) -> String {
        dest == "env" ? "Saved for agents started on this computer" : "Written to \(place(dest))"
    }
}

extension VaultRefusal {
    /// The refusal in words, for the card.
    public func words(dest: String) -> String {
        let place = VaultDestination.place(dest)
        return switch self {
        case .unknownRequest: "The request was already answered or withdrawn."
        case .requestMismatch: "The request on the computer names another key or destination."
        case .invalidName: "The computer refused the key's name."
        case .invalidDestination: "The computer refused the destination \(dest)."
        case .tooLarge: "The value is too large for the computer to take."
        case .noWorkspace: "The chat's workspace is no longer on the computer."
        case .outsideRoot: "\(place) is outside the worktree, so nothing was written."
        case .notIgnored: "Git would track \(place): it is not ignored, so nothing was written."
        case .superseded: "The copy at \(place) changed, so nothing was written."
        case .writeFailed: "The computer could not write \(place)."
        case let .other(word): "The computer refused it (\(word))."
        }
    }
}

private extension String {
    func stripping(_ prefix: String) -> String? {
        hasPrefix(prefix) ? String(dropFirst(prefix.count)) : nil
    }
}
