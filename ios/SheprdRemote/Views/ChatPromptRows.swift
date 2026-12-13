import SheprdRemoteCore
import SwiftUI
import UIKit

/// The latest prompt, three lines at most, over the top of the chat while
/// its heading is scrolled away; a tap scrolls back to it.
struct PinnedPrompt: View {
    static let anchor = "latest-prompt"
    let text: String
    let reveal: () -> Void

    var body: some View {
        Button(action: reveal) {
            HStack(alignment: .top, spacing: 10) {
                Rectangle().fill(.tint).frame(width: 3)
                Text(text).font(.subheadline.weight(.semibold)).lineLimit(3)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 14).padding(.vertical, 10)
            .chatBarGlass(.rect(cornerRadius: 16))
        }
        .buttonStyle(.plain)
        .frame(maxWidth: ChatDocument.readableWidth + 40)
        .padding(.horizontal, 14)
        .padding(.bottom, 2)
        .accessibilityIdentifier("chat-pinned-prompt")
        .accessibilityLabel("Your prompt: \(text)")
        .accessibilityHint("Scrolls to it")
    }
}

/// A prompt on its way, until the transcript shows it as a turn or queued.
struct OutgoingRow: View {
    let outgoing: Outgoing
    let computer: String
    let agent: String

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            VStack(alignment: .leading, spacing: 6) {
                if !outgoing.text.isEmpty { Text(outgoing.text).lineLimit(6) }
                let pictures = outgoing.uploads.count
                if pictures > 0 {
                    Label("\(pictures) picture\(pictures == 1 ? "" : "s")", systemImage: "photo")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 14).padding(.vertical, 10)
            .background(.tint.opacity(0.18), in: .rect(cornerRadius: 16))
            ThinProgress(value: outgoing.progress).frame(width: 140)
            Text(stageLine).font(.caption).foregroundStyle(.secondary).monospacedDigit()
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
        .transition(.move(edge: .bottom).combined(with: .opacity))
        .accessibilityElement(children: .combine)
    }

    private var stageLine: String {
        switch outgoing.stage {
        case .uploading:
            let pictures = outgoing.uploads.count == 1 ? "picture" : "pictures"
            return "Uploading \(pictures)… \(Int((outgoing.progress / 0.8 * 100).rounded()))%"
        case .toComputer: return "Sending to \(computer)…"
        case .toAgent: return "Sending to \(agent)…"
        }
    }
}
