import SheprdRemoteCore
import SwiftUI

/// Words on a capsule in a color: the tags, pull request numbers, counts,
/// and labels every list shows.
struct Pill: View {
    enum Look {
        /// The color at `Tokens.Opacity.tint` under words in the color.
        case tinted
        /// White words on the color, as a chosen filter is.
        case filled
        /// Secondary words on a plain fill; the color is ignored.
        case neutral
    }

    var text: String
    var color: Color = .accentColor
    /// The color's ink, for the words when tinted (`Tokens.*Ink`), so they
    /// reach 4.5:1; the color itself when nil.
    var ink: Color?
    /// The fill under white words when filled (`Tokens.*Solid`); the color
    /// itself when nil.
    var solid: Color?
    var look = Look.tinted
    /// A glyph before the words, such as a pull request's state.
    var symbol: String?
    /// A glyph after the words, for a pill that adds or removes something.
    var trailingSymbol: String?
    /// Numbers in fixed widths, so counts do not jitter.
    var monospacedDigits = false

    var body: some View {
        HStack(spacing: 3) {
            if let symbol { Image(systemName: symbol).font(.system(size: Tokens.Icon.xs, weight: .semibold)) }
            Text(verbatim: text).lineLimit(1)
            if let trailingSymbol { Image(systemName: trailingSymbol).font(.system(size: Tokens.Icon.xs, weight: .semibold)) }
        }
        .font(monospacedDigits ? .caption.weight(.semibold).monospacedDigit() : .caption.weight(.semibold))
        .foregroundStyle(words)
        .padding(.horizontal, Tokens.Space.m).padding(.vertical, 3)
        .background(fill, in: .capsule)
    }

    private var words: AnyShapeStyle {
        switch look {
        case .tinted: AnyShapeStyle(ink ?? color)
        case .filled: AnyShapeStyle(.white)
        case .neutral: AnyShapeStyle(.secondary)
        }
    }

    private var fill: AnyShapeStyle {
        switch look {
        case .tinted: AnyShapeStyle(color.opacity(Tokens.Opacity.tint))
        case .filled: AnyShapeStyle(solid ?? color)
        case .neutral: AnyShapeStyle(.fill.tertiary)
        }
    }
}

/// A tag on a capsule, in the color its name picks whatever its case.
struct TagPill: View {
    var tag: String
    /// Filled, as the filter's chosen tag is.
    var selected = false
    /// The mark after the name, for a pill that adds or removes the tag.
    var symbol: String?

    var body: some View {
        let name = tag.lowercased()
        Pill(
            text: tag, color: RepositoryAvatar.tint(name), ink: Tokens.repoInk(for: name), solid: Tokens.repoSolid(for: name),
            look: selected ? .filled : .tinted, trailingSymbol: symbol
        )
    }
}

/// Pills in rows, wrapping to the width on offer.
struct PillFlow: Layout {
    var spacing: CGFloat = Tokens.Space.s

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let frames = frames(subviews, width: proposal.width ?? .infinity)
        return CGSize(width: frames.map(\.maxX).max() ?? 0, height: frames.map(\.maxY).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (subview, frame) in zip(subviews, frames(subviews, width: bounds.width)) {
            subview.place(
                at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY),
                proposal: ProposedViewSize(frame.size)
            )
        }
    }

    private func frames(_ subviews: Subviews, width: CGFloat) -> [CGRect] {
        var origin = CGPoint.zero
        var rowHeight: CGFloat = 0
        return subviews.map { subview in
            var size = subview.sizeThatFits(.unspecified)
            size.width = min(size.width, width)
            if origin.x > 0, origin.x + size.width > width {
                origin = CGPoint(x: 0, y: origin.y + rowHeight + spacing)
                rowHeight = 0
            }
            defer {
                origin.x += size.width + spacing
                rowHeight = max(rowHeight, size.height)
            }
            return CGRect(origin: origin, size: size)
        }
    }
}

/// A pull request's number after its state's glyph, colored as Sheprd
/// colors its state.
struct PullRequestPill: View {
    var pullRequest: Home.PullRequest

    var body: some View {
        Pill(text: "#\(pullRequest.number)", color: pullRequest.tone.color, ink: pullRequest.tone.ink, symbol: pullRequest.tone.symbol, monospacedDigits: true)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Pull request \(pullRequest.number), \(pullRequest.tone.label)")
    }
}

/// Commits on a branch with no pull request yet, in the number's place and
/// the color Sheprd's sidebar gives it.
struct UnopenedPill: View {
    var commits: Int

    var body: some View {
        Pill(text: "+PR", color: Home.PullRequest.Tone.waiting.color, ink: Home.PullRequest.Tone.waiting.ink, monospacedDigits: true)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(commits == 1 ? "1 commit, no pull request" : "\(commits) commits, no pull request")
    }
}

/// Uncommitted changes in a checkout: the pencil in a gold square that
/// Sheprd's sidebar draws.
struct UncommittedMark: View {
    var size: CGFloat = Tokens.Size.agentIconSmall

    var body: some View {
        let color = Home.PullRequest.Tone.waiting.color
        let radius = size * Tokens.Ratio.tileRadius
        Image(systemName: "pencil").font(.system(size: max(Tokens.Icon.xs, size * 0.6), weight: .semibold))
            .foregroundStyle(color)
            .frame(width: size, height: size)
            .background(color.opacity(Tokens.Opacity.tint), in: .rect(cornerRadius: radius))
            .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(color.opacity(0.55), lineWidth: 1))
            .accessibilityLabel("Uncommitted changes")
    }
}

extension Home.PullRequest.Tone {
    /// The state's color on every platform (`Tokens.Tone`).
    var color: Color {
        switch self {
        case .attention: Tokens.Tone.attention
        case .held: Tokens.Tone.held
        case .merged: Tokens.Tone.merged
        case .queued: Tokens.Tone.queued
        case .ready: Tokens.Tone.ready
        case .waiting: Tokens.Tone.waiting
        case .other: Tokens.Tone.other
        }
    }

    /// The state's color for text (`Tokens.ToneInk`), at least 4.5:1.
    var ink: Color {
        switch self {
        case .attention: Tokens.ToneInk.attention
        case .held: Tokens.ToneInk.held
        case .merged: Tokens.ToneInk.merged
        case .queued: Tokens.ToneInk.queued
        case .ready: Tokens.ToneInk.ready
        case .waiting: Tokens.ToneInk.waiting
        case .other: Tokens.ToneInk.other
        }
    }

    /// The state as an icon; `label` says it to VoiceOver.
    var symbol: String {
        switch self {
        case .attention: "xmark.circle.fill"
        case .held: "exclamationmark.triangle.fill"
        case .merged: "arrow.triangle.merge"
        case .queued: "hourglass.circle.fill"
        case .ready: "checkmark.circle.fill"
        case .waiting: "clock.fill"
        case .other: "pencil.circle.fill"
        }
    }

    var label: String {
        switch self {
        case .attention: "needs attention"
        case .held: "blocked or behind"
        case .merged: "merged"
        case .queued: "queued to merge"
        case .ready: "ready to merge"
        case .waiting: "checks or review pending"
        case .other: "draft"
        }
    }
}

/// A label with separate rename and remove actions in the quick editor.
struct EditableLabelPill: View {
    let name: String
    let rename: () -> Void
    let remove: () -> Void

    var body: some View {
        HStack(spacing: 0) {
            Button(action: rename) {
                Text(verbatim: name).font(.subheadline.weight(.semibold)).lineLimit(1)
                    .padding(.leading, Tokens.Space.l).frame(minWidth: Tokens.Size.tapTargetIOS, minHeight: Tokens.Size.tapTargetIOS)
                    .contentShape(Rectangle())
            }.accessibilityLabel("Rename \(name)")
            Button(action: remove) {
                Image(systemName: "xmark").font(.caption.bold())
                    .frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS)
                    .contentShape(Rectangle())
            }.accessibilityLabel("Remove \(name)")
        }
        .buttonStyle(.plain)
        .foregroundStyle(Tokens.repoInk(for: name.lowercased()))
        .background {
            Capsule().fill(Tokens.repoTint(for: name.lowercased()).opacity(Tokens.Opacity.tint))
                .padding(.vertical, Tokens.Space.xs)
        }
    }
}
