import SwiftUI

enum InboxAction: String, Sendable {
    case mutePush = "mute_push"
    case unmutePush = "unmute_push"
    case snooze, settle, wake, undo, favorite, unfavorite, read, unread
}

struct InboxSelectionBar: View {
    let snooze, settle, read, wake: Int
    let reopen: Bool
    var mute = 0
    var unmute = 0
    let perform: (InboxAction) -> Void

    var body: some View {
        HStack(spacing: Tokens.Space.xs) {
            if wake > 0 {
                action(reopen ? "Reopen" : "Wake", "clock.arrow.circlepath", wake, .wake)
            } else {
                action("Snooze", "clock", snooze, .snooze)
                action("Settle", "tray", settle, .settle)
            }
            action("Read", "envelope.open", read, .read)
            Menu {
                if mute > 0 { Button("Mute push notifications (\(mute))") { perform(.mutePush) } }
                if unmute > 0 { Button("Unmute push notifications (\(unmute))") { perform(.unmutePush) } }
                Button("Mark unread") { perform(.unread) }
                Button("Favorite") { perform(.favorite) }
                Button("Unfavorite") { perform(.unfavorite) }
            } label: { Image(systemName: "ellipsis.circle").frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS) }
            .accessibilityLabel("More actions")
        }
        .padding(Tokens.Space.m)
        .background(.regularMaterial)
    }

    private func action(_ title: String, _ symbol: String, _ count: Int, _ kind: InboxAction) -> some View {
        Button { perform(kind) } label: {
            VStack(spacing: Tokens.Space.xs) {
                Image(systemName: symbol)
                Text("\(title) \(count)").font(.caption)
            }
            .frame(maxWidth: .infinity, minHeight: Tokens.Size.tapTargetIOS)
        }
        .disabled(count == 0)
    }
}
