import SheprdRemoteCore
import SwiftUI
import UIKit

/// Compact one-line sticky prompt bar pinned at the top of the chat once the
/// active response's prompt scrolls out of view; a tap jumps back to it.
struct PinnedPrompt: View {
    static let anchor = "latest-prompt"
    let text: String
    let reveal: () -> Void

    /// Collapses line breaks and repeated spaces so a prompt reads cleanly on one line.
    nonisolated static func oneLine(_ text: String) -> String {
        text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    var body: some View {
        let line = Self.oneLine(text)
        Button(action: reveal) {
            HStack(alignment: .center, spacing: Tokens.Space.m) {
                Capsule().fill(.tint).frame(width: 3, height: 18)
                Text(line)
                    .font(.subheadline.weight(.semibold))
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "arrow.up")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .frame(minHeight: Tokens.Size.tapTargetIOS)
            .contentShape(.rect)
            .chatBarGlass(.rect(cornerRadius: Tokens.Radius.md))
        }
        .buttonStyle(.plain)
        .frame(maxWidth: ChatDocument.readableWidth + 40)
        .padding(.horizontal, 14)
        .padding(.bottom, 2)
        .accessibilityIdentifier("chat-pinned-prompt")
        .accessibilityLabel("Your prompt: \(line)")
        .accessibilityHint("Scrolls to the start of this response")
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
