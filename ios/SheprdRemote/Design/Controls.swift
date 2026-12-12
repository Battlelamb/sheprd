import SheprdRemoteCore
import SwiftUI

/// What a button does in its view, which picks how it looks: one
/// `prominent` action per view at most, `secondary` beside it, `quiet` for
/// what can wait, `destructive` for what cannot be undone. Labels are verbs.
enum ButtonKind {
    case prominent
    case secondary
    case quiet
    case destructive
}

extension View {
    /// Draws a button as `kind` asks, over the system's glass styles.
    @ViewBuilder
    func buttonKind(_ kind: ButtonKind) -> some View {
        switch kind {
        case .prominent: buttonStyle(.glassProminent)
        case .secondary: buttonStyle(.glass)
        case .quiet: buttonStyle(.borderless)
        case .destructive: buttonStyle(.glassProminent).tint(Home.AgentStatus.blocked.color)
        }
    }
}

/// A round glass button holding one glyph, as the composer's attach, mic,
/// send, and stop are: `Tokens.Size.iconCircle` across, its glyph never
/// smaller than body text, and at least `Tokens.Size.tapTargetIOS` to tap.
struct IconCircleButton: View {
    let systemImage: String
    let label: String
    var prominent = false
    /// The prominent fill, such as red for stop; the accent otherwise.
    var tint: Color?
    /// A plain symbol with no circle, inside a field that draws the glass,
    /// such as the composer's capsule.
    var inline = false
    /// An inline symbol in the secondary colour, such as the mic.
    var muted = false
    let action: () -> Void

    var body: some View {
        if inline {
            Button(action: action) {
                Image(systemName: systemImage).font(.title3)
                    .frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS)
                    .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .foregroundStyle(muted ? .secondary : .primary)
            .accessibilityLabel(label)
        } else {
            circle
        }
    }

    private var circle: some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.body.bold())
                .frame(width: Tokens.Size.iconCircle, height: Tokens.Size.iconCircle)
        }
        .buttonKind(prominent ? .prominent : .secondary)
        .buttonBorderShape(.circle)
        .tint(tint)
        .frame(minWidth: Tokens.Size.tapTargetIOS, minHeight: Tokens.Size.tapTargetIOS)
        .contentShape(.circle)
        .accessibilityLabel(label)
    }
}

/// The composer's filled circle at the end of its capsule: voice, send,
/// stop. Ink on a solid disc, the label's colour by default so it reads
/// in light and dark, with the 44 pt capsule height to hit.
struct ComposerCircleStyle: ButtonStyle {
    var fill = Color(uiColor: .label)
    var ink = Color(uiColor: .systemBackground)
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.bold))
            .foregroundStyle(ink)
            .frame(width: Tokens.Size.iconCircle, height: Tokens.Size.iconCircle)
            .background(fill, in: .circle)
            .opacity(isEnabled ? (configuration.isPressed ? 0.7 : 1) : 0.35)
            .frame(width: Tokens.Size.tapTargetIOS, height: Tokens.Size.tapTargetIOS)
            .contentShape(.rect)
    }
}

/// A list section's header: a chevron that folds it, an optional mark of
/// what it holds, its title, and how many rows it has, all muted but the
/// title. Tapping anywhere on it folds or unfolds the section.
struct SectionHeader: View {
    enum Mark {
        /// The status's glyph, or the orbit while working.
        case status(Home.AgentStatus)
        case symbol(String, Color)
    }

    let title: String
    var mark: Mark?
    var count: Int?
    /// `nil` for a header that does not fold.
    var folded: Bool?
    var toggle: () -> Void = {}

    @ScaledMetric(relativeTo: .subheadline) private var glyph = Tokens.Icon.sm

    var body: some View {
        if folded == nil {
            label.accessibilityElement(children: .ignore)
                .accessibilityLabel(accessibilityTitle)
                .accessibilityAddTraits(.isHeader)
        } else {
            Button(action: toggle) { label }
                .buttonStyle(.plain)
                .animation(.snappy(duration: Tokens.Motion.quick), value: folded)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(accessibilityTitle)
                .accessibilityValue(folded == true ? "Folded" : "Unfolded")
                .accessibilityAddTraits([.isHeader, .isButton])
        }
    }

    private var accessibilityTitle: String {
        count.map { "\(title), \($0)" } ?? title
    }

    private var label: some View {
        HStack(spacing: Tokens.Space.s) {
            if let folded {
                Image(systemName: "chevron.right")
                    .font(.system(size: Tokens.Icon.xs, weight: .bold))
                    .foregroundStyle(.secondary)
                    .rotationEffect(.degrees(folded ? 0 : 90))
            }
            markView
            Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(.primary)
            if let count {
                Text("\(count)").font(.subheadline.monospacedDigit()).foregroundStyle(.tertiary)
            }
            Spacer(minLength: 0)
        }
        .frame(minHeight: Tokens.Size.tapTargetIOS)
        .contentShape(.rect)
    }

    @ViewBuilder
    private var markView: some View {
        switch mark {
        case let .status(status):
            if status == .working {
                WorkingOrbit().frame(width: glyph * 0.85, height: glyph * 0.85)
            } else {
                Image(systemName: status.railSymbol ?? "moon.circle.fill")
                    .font(.system(size: glyph, weight: .semibold))
                    .foregroundStyle(status.color)
            }
        case let .symbol(name, color):
            Image(systemName: name).font(.system(size: glyph, weight: .semibold)).foregroundStyle(color)
        case nil:
            EmptyView()
        }
    }
}
