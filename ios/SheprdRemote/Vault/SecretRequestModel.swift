import Foundation
import SheprdRemoteCore

/// One `:::secret` card's request and answer
/// (`docs/mobile-secret-vault-plan.md`, Answering an agent). The card shows
/// what the daemon parsed, not the agent's text, and answers with one
/// delivery whose value lives only in memory: from the vault, opened with
/// one biometric prompt, or typed once.
@MainActor
@Observable
final class SecretRequestModel {
    enum Lookup: Equatable {
        case loading
        case found(VaultRequest)
        /// No pending request for the card: answered elsewhere, on the
        /// desktop or another phone, or withdrawn.
        case answered
        /// The computer's Sheprd predates the vault's routes.
        case unsupported
        case offline(String)
        case failed(String)
    }

    let key: String
    let dest: String
    /// The command's request the card is for; `nil` for a `:::secret` block.
    let requestID: String?
    private(set) var lookup = Lookup.loading
    private(set) var answer = VaultAnswer()
    /// After a written "Enter once" with "Save to vault" on: saving, saved,
    /// or why it was not.
    private(set) var saveNote: String?
    /// The item last sent, value included, kept in memory only while the
    /// card can send it again: after a failed request, or a `not_ignored`
    /// refusal that "Write anyway" resends. Gone once written, refused for
    /// good, or the card leaves the screen.
    private var lastSent: VaultDeliverItem?
    private var lastSaveAs: VaultDraft?

    init(key: String, dest: String, requestID: String? = nil) {
        self.key = key
        self.dest = dest
        self.requestID = requestID
    }

    var canRetry: Bool {
        guard lastSent != nil else { return false }
        if case .failed = answer.step { return true }
        return false
    }

    var canWriteAnyway: Bool {
        guard lastSent != nil else { return false }
        if case .refused(.notIgnored, _) = answer.step { return true }
        return false
    }

    /// Fetches the pending requests of the chat's computer and finds the
    /// card's own. Waits while an answer is pending, so the card never
    /// turns "Answered" under its own delivery.
    func refresh(pane: PaneKey, app: AppModel) async {
        guard !answer.pending else { return }
        if case .found = lookup {} else { lookup = .loading }
        do {
            let requests = try await app.fleet.call(pane.device) { client, token in
                try await client.vaultRequests(bearer: token)
            }
            guard !answer.pending else { return }
            lookup = VaultRequest.pending(in: requests, pane: pane.pane, key: key, dest: dest, id: requestID).map(Lookup.found) ?? .answered
        } catch {
            lookup = Self.lookup(for: error)
        }
    }

    /// "Fill from vault", or an entry picked in "Choose from vault": one
    /// biometric prompt, then the delivery. The step changes on the tap.
    func fill(from entry: VaultEntry, pane: PaneKey, app: AppModel) {
        guard case let .found(request) = lookup, answer.start(unlocking: entry.name, computer: request.computer) else { return }
        saveNote = nil
        Task {
            do {
                let value = try await app.vault.openForDelivery(entry.id, to: request.computer)
                await deliver(VaultDeliverItem(answering: request, value: value), computer: request.computer, saveAs: nil, pane: pane, app: app)
            } catch VaultKeys.Failure.cancelled {
                answer.cancel()
            } catch {
                answer.fail(error.localizedDescription)
            }
        }
    }

    /// "Enter once": sends the typed value, and saves it to the vault under
    /// the key's name once written, when `save` is on.
    func enterOnce(_ value: VaultSecret, save: Bool, pane: PaneKey, app: AppModel) {
        guard case let .found(request) = lookup, answer.start(unlocking: nil, computer: request.computer) else { return }
        saveNote = nil
        let draft = save ? Self.draft(for: request, device: pane.device) : nil
        Task {
            await deliver(VaultDeliverItem(answering: request, value: value), computer: request.computer, saveAs: draft, pane: pane, app: app)
        }
    }

    /// "Write anyway" after `not_ignored`, or "Try Again" after a failure:
    /// the same item, from memory, with no new prompt.
    func resend(allowTracked: Bool, pane: PaneKey, app: AppModel) {
        guard var item = lastSent, case let .found(request) = lookup,
              answer.start(unlocking: nil, computer: request.computer)
        else { return }
        if allowTracked { item.allowTracked = true }
        let draft = lastSaveAs
        Task { await deliver(item, computer: request.computer, saveAs: draft, pane: pane, app: app) }
    }

    /// Drops any value held for a resend; the card left the screen.
    func forget() {
        lastSent = nil
        lastSaveAs = nil
    }

    private func deliver(_ item: VaultDeliverItem, computer: String, saveAs draft: VaultDraft?, pane: PaneKey, app: AppModel) async {
        answer.send(to: computer)
        lastSent = item
        lastSaveAs = draft
        do {
            let receipts = try await app.fleet.call(pane.device) { client, token in
                try await client.vaultDeliver(VaultDeliverRequest(items: [item]), bearer: token)
            }
            answer.finish(receipts.first, dest: item.dest)
        } catch {
            let lookup = Self.lookup(for: error)
            if lookup == .unsupported { self.lookup = .unsupported }
            answer.fail(Self.words(for: lookup) ?? error.localizedDescription)
            return
        }
        switch answer.step {
        case .written:
            forget()
            if let draft { await save(item.value, as: draft, app: app) }
        case .refused(.notIgnored, _):
            break
        case .refused(.unknownRequest, _):
            forget()
            await refresh(pane: pane, app: app)
        default:
            forget()
        }
    }

    private func save(_ value: VaultSecret, as draft: VaultDraft, app: AppModel) async {
        saveNote = String(localized: "Saving \(draft.name) to the vault…")
        do {
            try await app.vault.save(nil, draft: draft, value: value)
            saveNote = String(localized: "Saved \(draft.name) to the vault.")
        } catch VaultKeys.Failure.cancelled {
            saveNote = String(localized: "Not saved to the vault.")
        } catch {
            saveNote = String(localized: "Not saved to the vault: \(error.localizedDescription)")
        }
    }

    /// A typed value saved after delivery: named as the key, offered again
    /// to this computer, and to this repository when the request has one.
    static func draft(for request: VaultRequest, device: String) -> VaultDraft {
        VaultDraft(
            name: request.key,
            scope: VaultScope(computers: [device], repositories: request.repository.map { [$0] } ?? [])
        )
    }

    private static func lookup(for error: Error) -> Lookup {
        switch error {
        case RemoteError.status(404, _): .unsupported
        case let FleetError.offline(name): .offline(name)
        default: .failed(error.localizedDescription)
        }
    }

    private static func words(for lookup: Lookup) -> String? {
        switch lookup {
        case .unsupported: String(localized: "This computer can't take secrets from the phone yet; update Sheprd there.")
        case let .offline(name): String(localized: "\(name) is offline.")
        default: nil
        }
    }
}
