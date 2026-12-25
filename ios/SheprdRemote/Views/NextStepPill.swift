import SheprdRemoteCore
import SwiftUI

/// The agent's suggested next message (`::next`, `NextStep`), offered just
/// above the composer row: tapping it or its ↑ sends it as the send button
/// would, a long press offers it for editing first, and ✕ puts it away.
/// One naming a text shortcut (`shortcut`) shows the shortcut's label and
/// sends its whole text.
struct NextStepPill: View {
    let text: String
    var shortcut = false
    /// It answers the reply's question: Yes, with a thumbs-up.
    var answer = false
    let send: () -> Void
    let edit: () -> Void
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Button(action: send) {
                VStack(alignment: .leading, spacing: 1) {
                    // Yes answers the reply's question: it needs no "Next".
                    if !answer {
                        Text("Next").font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    }
                    SuggestionText(text: text, shortcut: shortcut, answer: answer)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(SuggestionText.accessibilityLabel(text, shortcut: shortcut))
            .simultaneousGesture(LongPressGesture().onEnded { _ in edit() })
            .accessibilityAction(named: "Add to draft", edit)
            .accessibilityAction(named: "Dismiss", dismiss)
            Button(action: dismiss) {
                Image(systemName: "xmark").font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
                    .frame(width: 28, height: 28)
                    .contentShape(.circle)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss suggestion")
            Button(action: send) {
                Image(systemName: "arrow.up").font(.body.bold()).frame(width: 32, height: 32)
            }
            .buttonStyle(.glassProminent).buttonBorderShape(.circle)
            .simultaneousGesture(LongPressGesture().onEnded { _ in edit() })
            // The text's button already says it, with Add to draft and Dismiss.
            .accessibilityHidden(true)
        }
        .padding(.leading, 16).padding(.trailing, 6).padding(.vertical, 6)
        .glassEffect(.regular.interactive(), in: .rect(cornerRadius: 22))
    }
}

/// The agent's suggested next messages above the composer row: one pill,
/// for a single suggestion, or for several one card
/// with a "Next" header whose ✕ puts them all away, and a row each, best
/// first. Hold to start a draft and tap the remaining rows to add them.
struct NextStepCard: View {
    let suggestions: [NextStep.Suggestion]
    /// The first suggestion answers the reply's question (`Offer.asks`).
    var asks = false
    var adding = false
    let send: (NextStep.Suggestion) -> Void
    let edit: ([NextStep.Suggestion]) -> Void
    let dismiss: () -> Void

    var body: some View {
        if !adding, suggestions.count == 1, let one = suggestions.first {
            NextStepPill(
                text: one.label, shortcut: one.shortcut != nil, answer: asks,
                send: { send(one) }, edit: { edit([one]) }, dismiss: dismiss
            )
        } else {
            card
        }
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                // Yes answers the reply's question and needs no "Next".
                if adding || !asks {
                    Text(adding ? "Add to draft" : "Next · Hold to combine")
                        .font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                }
                Spacer()
                if suggestions.count > 1 {
                    Button("Add all") { edit(suggestions) }.font(.subheadline.weight(.medium))
                }
                Button(action: dismiss) {
                    Image(systemName: "xmark").font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
                        .frame(width: 28, height: 28)
                        .contentShape(.circle)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Dismiss suggestions")
            }
            .padding(.leading, 16).padding(.trailing, 8)
            ForEach(Array(suggestions.enumerated()), id: \.element.id) { index, suggestion in
                if index > 0 { Divider().padding(.leading, 16) }
                row(suggestion, main: !adding && index == 0, answer: asks && index == 0)
            }
        }
        .padding(.top, 2).padding(.bottom, 6)
        .glassEffect(.regular, in: .rect(cornerRadius: 22))
    }

    private func row(_ text: NextStep.Suggestion, main: Bool, answer: Bool) -> some View {
        let activate = { if adding { edit([text]) } else { send(text) } }
        let hold = LongPressGesture().onEnded { _ in edit([text]) }
        return HStack(spacing: 8) {
            Button(action: activate) {
                SuggestionText(text: text.label, shortcut: text.shortcut != nil, answer: answer)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .simultaneousGesture(hold)
            .accessibilityLabel(adding ? "Add to draft: \(text.label)" : SuggestionText.accessibilityLabel(text.label, shortcut: text.shortcut != nil))
            .accessibilityAction(named: "Add to draft") { edit([text]) }
            .accessibilityAction(named: "Dismiss suggestions", dismiss)
            actionButton(main: main, action: activate)
                .simultaneousGesture(hold)
                .accessibilityHidden(true)
        }
        .padding(.leading, 16).padding(.trailing, 6).padding(.vertical, 4)
    }

    @ViewBuilder
    private func actionButton(main: Bool, action: @escaping () -> Void) -> some View {
        let arrow = Image(systemName: adding ? "plus" : "arrow.up").font(.body.bold()).frame(width: 32, height: 32)
        if main {
            Button(action: action) { arrow }
                .buttonStyle(.glassProminent).buttonBorderShape(.circle)
        } else {
            Button(action: action) {
                arrow.foregroundStyle(.tint).background(.tint.opacity(0.15), in: .circle)
            }
            .buttonStyle(.plain)
        }
    }
}

/// A suggestion's words, whole and never truncated: a tap sends every word,
/// so every word shows. One naming a text shortcut shows the shortcut's
/// label, and VoiceOver says it is a shortcut. The answer to the reply's
/// question wears a thumbs-up.
private struct SuggestionText: View {
    let text: String
    let shortcut: Bool
    var answer = false

    var body: some View {
        (answer ? Text("\(Image(systemName: "hand.thumbsup")) \(text)") : Text(text)).font(.subheadline).fixedSize(horizontal: false, vertical: true)
            .multilineTextAlignment(.leading)
    }

    static func accessibilityLabel(_ text: String, shortcut: Bool) -> String {
        shortcut ? "Send suggested shortcut: \(text)" : "Send suggested next message: \(text)"
    }
}
