import Foundation
import Observation
import SheprdRemoteCore

/// Quick questions asked from the bar above a phone's tabs.
@MainActor
@Observable
final class QuickAsk {
    /// What is typed and not yet asked, kept while the composer is closed.
    var draft = ""
    /// A question is on its way to a computer, whether or not the composer
    /// is still open: the next waits, so one never ends the other.
    fileprivate(set) var sending = false
    /// Why the last one did not go.
    fileprivate(set) var problem: String?
    /// Counts the questions a computer took, for the composer to close.
    fileprivate(set) var sent = 0
    /// The composer is open, and says itself why a question did not go.
    @ObservationIgnored var showing = false
    /// The chats that answer one asked on this phone since it opened: only
    /// their answers open a screen by themselves.
    @ObservationIgnored fileprivate(set) var chats: Set<PaneKey> = []
    /// The last answer of each whose link was followed, so coming back to
    /// the chat does not open it again.
    @ObservationIgnored fileprivate var followed: [PaneKey: EntryId] = [:]

    /// Puts back a question whose chat could not be made, unless another is
    /// being typed.
    func restore(_ question: String) {
        if draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { draft = question }
    }

    /// Lets go of `question`, which a computer took, unless the draft has
    /// become another.
    func took(_ question: String) {
        if draft.trimmingCharacters(in: .whitespacesAndNewlines) == question { draft = "" }
    }
}

extension AppModel {
    /// Asks what is typed, unless one is still on its way.
    func sendQuestion(on device: String, options: NewOptions, agent: AgentChoice, project: AskQuestion.Project?) {
        let question = quick.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !quick.sending, !question.isEmpty else { return }
        quick.sending = true
        quick.problem = nil
        Task {
            defer { quick.sending = false }
            do {
                quick.problem = try await ask(question, on: device, options: options, agent: agent, project: project)
            } catch {
                quick.problem = error.localizedDescription
            }
            if let problem = quick.problem {
                if !quick.showing { notice = "\(problem)\n\nYour question is still in Ask." }
                return
            }
            quick.took(question)
            quick.sent += 1
        }
    }

    /// Asks `question` on `device`: in `project` as a new worktree, else as
    /// a temporary chat in none. It opens once it is made, unless the person
    /// has moved on meanwhile. Returns why the computer cannot, if it cannot.
    private func ask(
        _ question: String, on device: String, options: NewOptions, agent choice: AgentChoice, project: AskQuestion.Project?
    ) async throws -> String? {
        let request = AskQuestion.request(
            question, options: options, agent: choice.id, start: startChoice(for: choice.name).start, project: project,
            branch: NewWorkspaceRequest.proposedBranch(), places: findPlaces()
        )
        guard let request else { return tooOldForNoProject(device) }
        try await startAsked(request, on: device, title: choice.name, moves: navigations, question: true)
        return nil
    }

    /// Notes that `created` answers a quick question, when `request` was one.
    func noteAsked(_ created: Created, of request: NewWorkspaceRequest, device: String) {
        guard request.find?.ask == true, let pane = created.pane else { return }
        quick.chats.insert(PaneKey(device: device, pane: pane))
    }

    /// Opens what the quick question's chat `key`, now on screen, found,
    /// when its whole answer is one link: once for each answer, and not
    /// over a message being typed. Names the agent read may have steered
    /// what it answers, so it opens only while the person lets that
    /// computer's agents open screens; otherwise the link waits for a tap.
    func followAnswer(in transcript: Transcript, of key: PaneKey) {
        guard quick.chats.contains(key), transcript.draft?.text.isEmpty != false,
              // This phone's own words and pictures, before they are shared.
              fleet.chatItems.first(where: { $0.key == key })?.drafted != true,
              let (entry, url) = AskQuestion.answer(in: transcript), quick.followed[key] != entry
        else { return }
        quick.followed[key] = entry
        guard let asked = fleet.machines.first(where: { $0.id == key.device })?.computer, agents.allows(asked),
              let screen = ScreenLink.screen(url),
              let device = ScreenLink.device(url, own: key.device, among: fleet.machines.map(\.computer))
        else { return }
        // One that is gone by now leaves its link to say so when tapped.
        _ = agents.open(screen, on: device, model: self)
    }
}
