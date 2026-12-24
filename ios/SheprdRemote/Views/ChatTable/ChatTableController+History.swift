import SheprdRemoteCore
import SwiftUI

extension ChatTableController {
    @ViewBuilder
    func historyButton(promptsOnly: Bool) -> some View {
        let state = promptsOnly ? store.history.promptState : store.history.state
        VStack {
            switch state {
            case .loading:
                ProgressView(promptsOnly ? "Loading older prompts…" : "Loading older messages…")
                    .font(.footnote)
            case .trimmed:
                Text("Older messages are no longer available.")
                    .font(.footnote).foregroundStyle(.secondary)
            case .limit:
                Text("Open this chat on the computer to read further back.")
                    .font(.footnote).foregroundStyle(.secondary)
            case .complete:
                EmptyView()
            case .available where promptsOnly:
                if store.stale || store.cursor == nil {
                    Text("Reconnect to load older prompts.").font(.footnote).foregroundStyle(.secondary)
                } else {
                    ProgressView("Loading older prompts…").font(.footnote)
                }
            case .available, .failed:
                if case let .failed(message) = state {
                    Text(message).font(.footnote).foregroundStyle(.red)
                }
                Button { [weak self] in
                    guard let self else { return }
                    store.loadHistory(using: model.fleet, reveal: promptsOnly ? nil : actions.loadEarlier)
                } label: {
                    Label(state == .available ? "Load earlier messages" : "Try again", systemImage: "arrow.up.circle")
                        .font(.subheadline.weight(.medium))
                }
                .buttonStyle(.glass)
                .disabled(store.cursor == nil)
            }
        }
        .frame(maxWidth: .infinity)
    }
}
