import SheprdGitHub
import SheprdRemoteCore
import SwiftUI

/// The person's GitHub picture, GitHub's mark while it loads, their
/// initial when it fails or the account has no picture (GitHub
/// Enterprise), or a portrait with no GitHub connection; with a dot for
/// their computers (`AccountLink`). Decorative: `AccountButton` speaks
/// for it.
struct AccountAvatar: View {
    var face: AccountFace
    var link: AccountLink?
    var size: CGFloat = 30

    var body: some View {
        picture
            .frame(width: size, height: size)
            .clipShape(.circle)
            .overlay(alignment: .bottomTrailing) {
                if let link { AccountDot(link: link, size: size) }
            }
            .accessibilityHidden(true)
    }

    @ViewBuilder
    private var picture: some View {
        switch face {
        case .nobody:
            Image(systemName: "person.fill")
                .font(.system(size: size * 0.5, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: size, height: size)
                .background(Color.accentColor.gradient)
        case .unnamed:
            mark
        case let .person(_, url?):
            AsyncImage(url: url, transaction: Transaction(animation: .easeOut(duration: 0.2))) { phase in
                switch phase {
                case let .success(image): image.resizable().scaledToFill()
                case .failure: initial
                default: mark
                }
            }
        case .person:
            initial
        }
    }

    private var mark: some View {
        Image("GitHubMark")
            .resizable()
            .renderingMode(.template)
            .scaledToFit()
            .foregroundStyle(.primary)
            .frame(width: size * Tokens.Ratio.tileGlyph, height: size * Tokens.Ratio.tileGlyph)
            .frame(width: size, height: size)
            .background(.fill.tertiary)
    }

    private var initial: some View {
        Text(face.initial ?? "?")
            .font(.system(size: size * 0.45, weight: .semibold, design: .rounded))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(Color.accentColor.gradient)
    }
}

/// The avatar's dot: green when the computers within reach are connected,
/// gray while one connects or when none is reachable, and orange with an exclamation mark when one needs a
/// look, so the one that asks for something is not told by color alone.
private struct AccountDot: View {
    var link: AccountLink
    var size: CGFloat

    var body: some View {
        let side = max(size * 0.34, 9)
        ZStack {
            Circle().fill(color)
            if link == .attention {
                Image(systemName: "exclamationmark")
                    .font(.system(size: side * 0.62, weight: .black))
                    .foregroundStyle(.white)
            }
        }
        .frame(width: side, height: side)
        .padding(1.5)
        .background(.background, in: .circle)
        .offset(x: 2, y: 2)
    }

    private var color: Color {
        switch link {
        case .connected: Tokens.Status.idle
        case .connecting, .offline: Tokens.Status.unknown
        case .attention: Tokens.Tone.held
        }
    }
}

/// The avatar at the trailing end of each phone tab's bar, which opens the
/// account sheet and Settings with it.
struct AccountButton: View {
    @Environment(AppModel.self) private var model
    @Environment(AccountState.self) private var account: AccountState?
    @Environment(WindowState.self) private var window: WindowState?

    var body: some View {
        let link = AccountLink(model.fleet.signals.connections.map { .init(status: $0.presentedStatus, needsUpdate: $0.needsUpdate) })
        Button {
            window?.account = true
        } label: {
            AccountAvatar(face: account?.face ?? .unnamed, link: link)
                .frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Account and Settings")
        .accessibilityValue(link?.label ?? "")
        .accessibilityIdentifier("account")
    }
}

/// The avatar as the last item of a phone tab's bar; nothing elsewhere,
/// such as in the iPad's sidebar. Each tab's toolbar lists it last.
struct AccountToolbarItem: ToolbarContent {
    @Environment(\.accountInBar) private var shown

    var body: some ToolbarContent {
        if shown {
            ToolbarItem(placement: .topBarTrailing) { AccountButton() }
                .sharedBackgroundVisibility(.hidden)
        }
    }
}

/// One tap on something done often, two to a row in the account sheet. A
/// toggle fills while on; its value line always says where it stands.
struct QuickTile: View {
    var title: String
    var value: String
    var symbol: String
    /// A toggle's state; nil for an action.
    var on: Bool?
    var busy = false
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: Tokens.Space.l) {
                ZStack {
                    if busy {
                        ProgressView()
                    } else {
                        Image(systemName: symbol).font(.body.weight(.semibold))
                    }
                }
                .frame(width: 24)
                .foregroundStyle(on == true ? Color.accentColor : .primary)
                VStack(alignment: .leading, spacing: 1) {
                    Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(.primary)
                    Text(value).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, Tokens.Space.l)
            .padding(.vertical, Tokens.Space.l)
            .frame(maxWidth: .infinity, minHeight: 56, alignment: .leading)
            .background(on == true ? AnyShapeStyle(Color.accentColor.opacity(0.15)) : AnyShapeStyle(Color(.secondarySystemGroupedBackground)),
                        in: .rect(cornerRadius: Tokens.Radius.md, style: .continuous))
            .contentShape(.rect(cornerRadius: Tokens.Radius.md))
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(title)
        .accessibilityValue(value)
        .accessibilityAddTraits(on == nil ? .isButton : [.isButton, .isToggle])
    }
}
