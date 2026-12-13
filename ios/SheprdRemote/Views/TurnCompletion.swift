import SheprdRemoteCore
import SwiftUI

/// A check means the response finished. CI and review status belong to Changes.
struct TurnCompletion: View {
    let summary: TurnSummary
    let tools: [Tool]
    var review: (() -> Void)?
    var reveal: () -> Void = {}
    @State private var expanded = false
    @State private var showingSteps = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var appearance: (symbol: String, color: Color) {
        switch summary.end {
        case .done: ("checkmark.circle.fill", Tokens.StatusInk.done)
        case .failed, .refused: ("xmark.circle.fill", Tokens.StatusInk.blocked)
        case .cancelled, .limit: ("pause.circle.fill", Tokens.StatusInk.working)
        case .other: ("minus.circle.fill", Tokens.StatusInk.unknown)
        }
    }

    private var hasDetails: Bool {
        summary.interval != nil || summary.tokens != nil || !tools.isEmpty || review != nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if hasDetails {
                Button {
                    withAnimation(reduceMotion ? nil : .snappy, completionCriteria: .removed) {
                        expanded.toggle()
                    } completion: {
                        if expanded { reveal() }
                    }
                } label: {
                    heading.frame(maxWidth: .infinity, minHeight: Tokens.Size.tapTargetIOS, alignment: .leading)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("turn-completion")
                .accessibilityValue(expanded ? "Expanded" : "Collapsed")
                .accessibilityHint(expanded ? "Hides turn details" : "Shows turn details")
            } else {
                heading
            }
            if expanded && hasDetails {
                VStack(alignment: .leading, spacing: Tokens.Space.xs) {
                    if let times = ChatTurns.timesLine(summary) {
                        Text(times).accessibilityIdentifier("turn-times")
                    }
                    if let tokens = summary.tokens {
                        Text("\(tokens.total.formatted()) tokens")
                    }
                    if !tools.isEmpty {
                        action(tools.count == 1 ? "View 1 step" : "View \(tools.count) steps", icon: "list.bullet.rectangle") {
                            showingSteps = true
                        }
                        .accessibilityIdentifier("turn-steps")
                    }
                    if let review {
                        action("Review changes", icon: "doc.on.doc.fill", perform: review)
                            .accessibilityIdentifier("review-changes")
                    }
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                .padding(.leading, Tokens.Space.l)
                .overlay(alignment: .leading) { Rectangle().fill(Color(uiColor: .separator)).frame(width: 0.5) }
                .padding(.leading, Tokens.Space.xl + Tokens.Space.m)
            }
        }
        .font(.subheadline.monospacedDigit())
        .sheet(isPresented: $showingSteps) {
            NavigationStack {
                List(tools.indices, id: \.self) { index in ToolRow(tool: tools[index]) }
                    .navigationTitle("Turn steps")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("Done") { showingSteps = false }
                        }
                    }
            }
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
    }

    private var heading: some View {
        HStack(spacing: Tokens.Space.s) {
            Image(systemName: appearance.symbol).foregroundStyle(appearance.color).accessibilityHidden(true)
            Text(ChatTurns.completionLine(summary)).fontWeight(.semibold).foregroundStyle(appearance.color)
            if !expanded, let end = summary.interval?.end {
                Text("· \(end.formatted(date: .omitted, time: .shortened))").foregroundStyle(.secondary)
            }
            if hasDetails {
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .rotationEffect(.degrees(expanded ? 90 : 0))
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
            }
        }
    }

    private func action(_ title: String, icon: String, perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            HStack(spacing: Tokens.Space.s) {
                Image(systemName: icon)
                Text(title)
                Image(systemName: "chevron.right").font(.caption2.weight(.semibold))
            }
            .foregroundStyle(Color.accentColor)
            .frame(minHeight: Tokens.Size.tapTargetIOS)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}
