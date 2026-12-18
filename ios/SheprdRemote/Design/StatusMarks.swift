import SheprdRemoteCore
import SwiftUI

/// Sheprd's working orbit: a faint ring with an arc turning on it once
/// every `period`. Every orbit reads the same clock, so all working
/// agents turn in step, as on the desktop. Held still under Reduce Motion.
struct WorkingOrbit: View {
    var color: Color = Home.AgentStatus.working.color
    var lineWidth: CGFloat = Tokens.Size.orbitStroke
    @Environment(\.accessibilityReduceMotion) private var still

    /// One turn, as the desktop's spinner takes.
    static let period = Tokens.Motion.orbitPeriod

    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30, paused: still)) { context in
            let turn = still ? 0 : context.date.timeIntervalSinceReferenceDate
                .truncatingRemainder(dividingBy: Self.period) / Self.period
            ZStack {
                Circle().stroke(color.opacity(Tokens.Opacity.orbitTrack), lineWidth: lineWidth)
                // A quarter of the way round, as `status-orbit.svg` draws it.
                Circle().trim(from: 0, to: 0.25)
                    .stroke(color, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
                    .rotationEffect(.degrees(-90 + 360 * turn))
            }
        }
        .accessibilityLabel("Working")
    }
}

extension Home.AgentStatus {
    /// The color Sheprd gives this status on every platform
    /// (`Tokens.Status`): red for blocked, amber for working, teal for
    /// done, green for idle.
    var color: Color {
        switch self {
        case .blocked: Tokens.Status.blocked
        case .working: Tokens.Status.working
        case .done: Tokens.Status.done
        case .idle: Tokens.Status.idle
        case .unknown: Tokens.Status.unknown
        }
    }

    /// The status's color for text (`Tokens.StatusInk`), at least 4.5:1,
    /// such as "Needs you" or a working timer.
    var ink: Color {
        switch self {
        case .blocked: Tokens.StatusInk.blocked
        case .working: Tokens.StatusInk.working
        case .done: Tokens.StatusInk.done
        case .idle: Tokens.StatusInk.idle
        case .unknown: Tokens.StatusInk.unknown
        }
    }

    /// Presence means unread. Use the finished color when there is no active status.
    func unreadRail(unread: Bool) -> Self? {
        guard unread else { return nil }
        switch self {
        case .blocked, .working, .done: return self
        case .idle, .unknown: return .done
        }
    }

    /// The shape used alongside or in place of color when Differentiate
    /// Without Color is enabled: none while idle or unknown.
    var railSymbol: String? {
        switch self {
        case .blocked: "exclamationmark.circle.fill"
        case .working: "ellipsis.circle.fill"
        case .done: "checkmark.circle.fill"
        case .idle, .unknown: nil
        }
    }

    /// The glyph on an agent icon's status badge: none while idle or unknown.
    var badgeSymbol: String? {
        switch self {
        case .blocked: "exclamationmark"
        case .working: "ellipsis"
        case .done: "checkmark"
        case .idle, .unknown: nil
        }
    }
}

/// A slim leading status rail on an agent row: red when it needs you,
/// amber while working, teal when done, and hidden while idle or unknown.
/// Dashed when the turn ended and only background work goes on.
/// When Differentiate Without Color is enabled, draws a distinct SF Symbol
/// instead of a bare colored capsule so status does not rely on color alone.
struct StatusRail: View {
    @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiateWithoutColor
    var status: Home.AgentStatus
    var dashed = false
    /// Draws the glyph whatever the setting, as the catalog shows it;
    /// `nil` follows Differentiate Without Color.
    var glyph: Bool?

    /// The symbol in place of a dashed rail: the ring and dot its row's
    /// `StatusGlyph` shows.
    static let dashedSymbol = "smallcircle.filled.circle"
    /// A dashed rail's dashes and the gaps between them.
    static let dash: CGFloat = 5

    private var label: String { dashed ? String(localized: "Still running") : status.label }

    var body: some View {
        if let symbol = dashed ? Self.dashedSymbol : status.railSymbol {
            if glyph ?? differentiateWithoutColor {
                Image(systemName: symbol)
                    .font(.system(size: Tokens.Icon.xs, weight: .semibold))
                    .foregroundStyle(status.color)
                    .frame(width: Tokens.Icon.xs, height: Tokens.Icon.xs)
                    .accessibilityLabel(label)
            } else if dashed {
                RailLine()
                    .stroke(status.color, style: StrokeStyle(lineWidth: Tokens.Size.statusRail, dash: [Self.dash, Self.dash]))
                    .frame(width: Tokens.Size.statusRail)
                    .clipShape(.capsule)
                    .accessibilityElement()
                    .accessibilityLabel(label)
            } else {
                Capsule()
                    .fill(status.color)
                    .frame(width: Tokens.Size.statusRail)
                    .accessibilityLabel(label)
            }
        }
    }
}

/// A line down the middle of its frame, which a dashed `StatusRail` strokes.
private struct RailLine: Shape {
    func path(in rect: CGRect) -> Path {
        Path { path in
            path.move(to: CGPoint(x: rect.midX, y: rect.minY))
            path.addLine(to: CGPoint(x: rect.midX, y: rect.maxY))
        }
    }
}

/// Places a row's leading `StatusRail` in the leading margin, stepping out
/// slightly further for the glyph when Differentiate Without Color is on.
private struct LeadingStatusRailModifier: ViewModifier {
    @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiateWithoutColor
    var status: Home.AgentStatus?
    var dashed: Bool

    func body(content: Content) -> some View {
        content.overlay(alignment: differentiateWithoutColor ? .topLeading : .leading) {
            if let status {
                StatusRail(status: status, dashed: dashed)
                    .accessibilityLabel("Unread")
                    .padding(.vertical, differentiateWithoutColor ? 4 : 2)
                    .offset(x: differentiateWithoutColor ? -16 : -11)
            }
        }
    }
}

extension View {
    /// The row announces its status separately from the unread marker.
    func leadingStatusRail(status: Home.AgentStatus, unread: Bool, dashed: Bool = false) -> some View {
        modifier(LeadingStatusRailModifier(status: status.unreadRail(unread: unread), dashed: dashed))
    }
}

/// A workspace's most pressing agent, as the desktop's sidebar marks it:
/// in its colors (`Home.AgentStatus.color`): a dot when it needs you or
/// finished, an orbit while it works, a ring when idle.
struct WorkspaceMark: View {
    var workspace: Home.Workspace

    var body: some View {
        StatusMark(status: workspace.status, asking: workspace.asking)
    }
}

/// A status as a small mark: a dot when it needs you or finished, an orbit
/// while working, a ring when idle, a faint ring when unknown. Section
/// headers draw it larger.
struct StatusMark: View {
    var status: Home.AgentStatus?
    var asking = false
    var size: CGFloat = Tokens.Size.workspaceMark

    var body: some View {
        Group {
            switch asking ? .blocked : status {
            case .blocked:
                Circle().fill(Home.AgentStatus.blocked.color).accessibilityLabel("Needs you")
            case .working:
                WorkingOrbit(lineWidth: max(Tokens.Size.orbitStroke, size / 7))
            case .done:
                Circle().fill(Home.AgentStatus.done.color).accessibilityLabel("Done")
            case .idle:
                Circle().strokeBorder(Home.AgentStatus.idle.color, lineWidth: 1.5).accessibilityLabel("Idle")
            case .unknown, nil:
                Circle().strokeBorder(.tertiary, lineWidth: 1.5).accessibilityHidden(true)
            }
        }
        .frame(width: size, height: size)
    }
}
