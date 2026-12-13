import SheprdRemoteCore
import SwiftUI

/// An agent's reply: its Markdown, the bubbles it wraps in effects, its
/// rows of action buttons, and,
/// for a reply that asked for a screen effect, the link that plays it
/// again. The open chat's `ChatEffectsModel` says what plays now; without
/// one, every effect shows at rest.
struct AgentMessageView: View {
    let id: EntryId
    let text: String
    /// Pre-parsed message from `ChatRowCache` when available, avoiding a
    /// second `AgentMessage.parse` pass.
    var parsed: AgentMessage?
    @Environment(\.chatEffects) private var effects
    @Environment(\.interactionReplies) private var replies

    @Environment(\.chatPane) private var pane
    @Environment(AppModel.self) private var model
    @State private var finding: ChatVideo?
    @State private var opened: LibraryOpening?

    var body: some View {
        let message = parsed ?? AgentMessage.parse(text)
        let bubbles = bubbleOrders(message)
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(message.parts.enumerated()), id: \.offset) { index, part in
                switch part {
                case let .markdown(blocks):
                    ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                        if let video = ChatVideo(block), pane != nil {
                            Button {
                                finding = video
                            } label: {
                                if finding == video {
                                    ProgressView("Finding video…")
                                } else {
                                    Label("Play \(video.name)", systemImage: "play.fill")
                                }
                            }
                            .buttonStyle(ActionPillStyle(primary: true))
                            .disabled(finding != nil)
                        } else {
                            BlockView(block: block)
                        }
                    }
                case let .bubble(effect, blocks):
                    let key = ChatEffects.BubbleKey(entry: id, order: bubbles[index] ?? 0)
                    BubbleEffectView(
                        effect: effect,
                        since: effects?.ledger.bubbleSince(key),
                        replay: effects.map { effects in { effects.replayBubble(key, effect: effect) } }
                    ) {
                        MarkdownView(blocks: blocks)
                    }
                case let .interaction(interaction):
                    AgentInteractionCard(interaction: interaction, reply: replies[id])
                case let .buttons(row):
                    ActionButtonRow(buttons: row)
                case .cue:
                    EmptyView()
                }
            }
            if let screen = message.screen, let effects {
                ReplayLink(label: screen.label) {
                    effects.replayScreen(Entry(id: id, kind: .agent(text: text)))
                }
            }
        }
        .opensLibrary($opened)
        .task(id: finding) {
            guard let video = finding, let device = pane?.device else { return }
            defer { finding = nil }
            do {
                let page = try await model.fleet.library(device, query: video.query)
                try Task.checkCancellation()
                guard let item = video.item(in: page, entry: id) else {
                    model.message = "Couldn’t find this video in the computer’s Library."
                    return
                }
                opened = LibraryOpening(entry: LibraryEntry(item: item, sources: [device], owner: device))
            } catch {
                if !Task.isCancelled { model.message = error.localizedDescription }
            }
        }
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(ChatEffectsModel.space)) } action: { frame in
            effects?.frames[id] = frame
        }
    }

    /// Each bubble part's order among the message's bubbles, by its index
    /// among the parts.
    private func bubbleOrders(_ message: AgentMessage) -> [Int: Int] {
        var orders: [Int: Int] = [:]
        for (index, part) in message.parts.enumerated() {
            if case .bubble = part { orders[index] = orders.count }
        }
        return orders
    }
}
