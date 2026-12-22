import SheprdRemoteCore
import SheprdTerminal
import SwiftUI

/// The arrow joystick of the terminal's key rows: a round key dragged to
/// send arrows, faster the further. The key itself shows the direction;
/// nothing pops up over the terminal.
struct TermJoystickKey: View {
    /// What it is sending; nil at rest and while paused.
    var direction: TermJoystick.Direction?
    /// The finger is on it.
    var held = false

    var body: some View {
        Image(systemName: symbol)
            .font(.callout.weight(.medium))
            .foregroundStyle(direction == nil ? AnyShapeStyle(.primary) : AnyShapeStyle(.white))
            .frame(minWidth: Tokens.Size.iconCircle)
            .termKeyFace(held: direction != nil, in: .capsule)
            .overlay { if held { Capsule().strokeBorder(.tint, lineWidth: Tokens.Space.xxs) } }
    }

    private var symbol: String {
        switch direction {
        case nil: "arrow.up.and.down.and.arrow.left.and.right"
        case .up?: "arrow.up"
        case .down?: "arrow.down"
        case .left?: "arrow.left"
        case .right?: "arrow.right"
        }
    }
}

/// What a pinch makes of the terminal, over its top: `52 × 38 · 12 pt`.
struct TermSizePill: View {
    let columns: Int
    let rows: Int
    let points: Int

    var body: some View {
        Text("\(columns) × \(rows) · \(points) pt")
            .font(.footnote.weight(.semibold).monospacedDigit())
            .padding(.horizontal, Tokens.Space.l).padding(.vertical, Tokens.Space.s)
            // Regular, so it reads over a light theme and a dark one.
            .background(.regularMaterial, in: .capsule)
            .accessibilityLabel("\(columns) columns, \(rows) rows, \(points) points")
    }
}

/// Which of a tab's panes shows, near the terminal's bottom while swiping.
struct TermPaneDots: View {
    let count: Int
    let index: Int

    var body: some View {
        HStack(spacing: Tokens.Space.s) {
            ForEach(0..<count, id: \.self) { dot in
                Circle().fill(dot == index ? AnyShapeStyle(.primary) : AnyShapeStyle(.tertiary))
                    .frame(width: Tokens.Size.unreadDot, height: Tokens.Size.unreadDot)
            }
        }
        .padding(.horizontal, Tokens.Space.m).padding(.vertical, Tokens.Space.s)
        .background(.regularMaterial, in: .capsule)
        // The chips over the terminal name the panes.
        .accessibilityHidden(true)
    }
}

/// A terminal theme to pick: its name and two lines in its own colors.
struct TermThemeCard: View {
    let theme: TermTheme
    var font = TermFont()
    var selected = false

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.Space.xs) {
            HStack(spacing: Tokens.Space.xs) {
                Text(verbatim: theme.name).font(.footnote.weight(.semibold))
                Spacer(minLength: 0)
                // Marked too, not by the outline's color alone.
                if selected { Image(systemName: "checkmark.circle.fill").font(.system(size: Tokens.Icon.sm)) }
            }
            .frame(minHeight: Tokens.Icon.md)
            Group {
                HStack(spacing: Tokens.Space.s) {
                    Text(verbatim: "~/app").foregroundStyle(ansi(2))
                    Text(verbatim: "main").foregroundStyle(ansi(4))
                }
                Text(verbatim: "$ cargo test")
            }
            .font(Font(font.font(Tokens.Icon.xs)))
            // The app's own would take this font's place.
            .fontDesign(nil)
        }
        .lineLimit(1)
        .foregroundStyle(Tokens.rgb(theme.foreground))
        .padding(Tokens.Space.l)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Tokens.rgb(theme.background), in: shape)
        .overlay { shape.strokeBorder(selected ? AnyShapeStyle(.tint) : AnyShapeStyle(.separator), lineWidth: selected ? 3 : 1) }
        .contentShape(shape)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(theme.name)
        .accessibilityValue(theme.light ? Text("Light") : Text("Dark"))
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    private var shape: RoundedRectangle { RoundedRectangle(cornerRadius: Tokens.Radius.sm, style: .continuous) }

    private func ansi(_ index: Int) -> Color { Tokens.rgb(theme.palette[index]) }
}
