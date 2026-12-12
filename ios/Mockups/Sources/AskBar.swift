import SwiftUI

// A quick question to an agent, in no project, from Home. Each variant
// answers what becomes of New Workspace, which holds the bar above the
// tabs today. A: the ask field takes that bar and New Workspace becomes a +
// at its end; typing lifts it into a composer over Home. B: a card at the
// top of Home that opens in place, the bar left as it is. C: one New bar
// for both, its sheet asking first and the project a choice under it, No
// project unless one is picked.
// State 0 is at rest; state 1 has a question typed.

private let question = "Which ffmpeg flags turn a screen recording into a small GIF?"

struct AskBar: View {
    var variant: String
    var state: Int

    var body: some View {
        switch (variant, state) {
        case ("A", 0): AskTabs { AskHome() } bar: { AskAccessory() }
        case ("A", _): AskLifted()
        case ("B", 0): AskTabs { AskHome(card: .closed) } bar: { NewBar(title: "New Workspace") }
        case ("B", _): NavigationStack { AskHome(card: .open) }
        case ("C", 0): AskTabs { AskHome() } bar: { NewBar(title: "New") }
        default: AskUnified()
        }
    }
}

// MARK: Home around them

/// The phone's tabs as they ship, with `bar` in the bar above them.
private struct AskTabs<Content: View, Bar: View>: View {
    @ViewBuilder var content: Content
    @ViewBuilder var bar: Bar

    var body: some View {
        TabView {
            Tab("Home", systemImage: "house") { NavigationStack { content } }.badge(1)
            Tab("Workspaces", systemImage: "square.stack.3d.up") { Color.clear }
            Tab("GitHub", systemImage: "arrow.triangle.pull") { Color.clear }
            Tab(role: .search) { Color.clear }
        }
        .tabViewBottomAccessory { bar }
    }
}

private struct AskRow: Identifiable {
    let id = UUID()
    var agent: Agent
    var title: String
    var status: String
    var symbol: String
    var tint: Color
    var place: String
    var time: String
}

private let sections: [(title: String, rows: [AskRow])] = [
    ("Needs you", [
        AskRow(agent: .codex, title: "Fix mise discovery on SSH", status: "Asks to run git push", symbol: "exclamationmark.circle.fill",
               tint: .red, place: "laptop · sheprd", time: "1m"),
    ]),
    ("Working", [
        AskRow(agent: .claude, title: "Equalize splits command", status: "Working for 4 min", symbol: "circle.dotted",
               tint: .orange, place: "laptop · sheprd", time: "4m"),
        AskRow(agent: .codex, title: "Lighthouse pass", status: "Working for 1 min", symbol: "circle.dotted",
               tint: .orange, place: "studio · site", time: "1m"),
    ]),
    ("Done", [
        AskRow(agent: .claude, title: "Voice pipeline latency", status: "Finished", symbol: "checkmark.circle.fill",
               tint: .teal, place: "laptop · moltis", time: "12m"),
        AskRow(agent: .claude, title: "Windows installer", status: "Finished", symbol: "checkmark.circle.fill",
               tint: .teal, place: "build-01 · release", time: "1h"),
        AskRow(agent: .gemini, title: "GraphQL schema cleanup", status: "Finished", symbol: "checkmark.circle.fill",
               tint: .teal, place: "laptop · moltis", time: "3h"),
    ]),
]

private struct AskHome: View {
    enum Card { case none, closed, open }
    var card = Card.none

    var body: some View {
        List {
            if card != .none {
                Section {
                    AskCard(open: card == .open)
                        .listRowInsets(EdgeInsets(top: 12, leading: 16, bottom: 12, trailing: 12))
                }
            }
            ForEach(sections, id: \.title) { section in
                Section {
                    ForEach(section.rows) { row($0) }
                } header: {
                    HStack(spacing: 6) {
                        Image(systemName: "chevron.down").font(.caption.bold())
                        Text(section.title)
                        Text("\(section.rows.count)").foregroundStyle(.tertiary)
                    }
                    .font(.headline).foregroundStyle(.secondary).textCase(nil)
                }
                .opacity(card == .open ? 0.4 : 1)
            }
        }
        .listSectionSpacing(.compact)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarLeading) { Button("Sort", systemImage: "arrow.up.arrow.down") {} }
            ToolbarItem(placement: .topBarLeading) { Button("Filter", systemImage: "line.3.horizontal.decrease") {} }
            ToolbarItem(placement: .topBarTrailing) { Button("Talk", systemImage: "waveform") {} }
            ToolbarItem(placement: .topBarTrailing) { Button("Account", systemImage: "person.crop.circle") {} }
        }
    }

    private func row(_ row: AskRow) -> some View {
        HStack(alignment: .top, spacing: 12) {
            AskAgentTile(agent: row.agent, size: 28)
            VStack(alignment: .leading, spacing: 3) {
                HStack {
                    Text(row.title).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                    Text(row.time).font(.footnote.monospacedDigit()).foregroundStyle(.secondary)
                }
                Label { Text(row.status) } icon: { Image(systemName: row.symbol).font(.system(size: 13)) }
                    .labelIconToTitleSpacing(5)
                    .font(.subheadline).foregroundStyle(row.tint)
                Text(row.place).font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}

// MARK: Shared pieces

private struct AskAgentTile: View {
    var agent: Agent
    var size: CGFloat

    var body: some View {
        Image(systemName: agent == .claude ? "asterisk" : agent.symbol)
            .font(.system(size: size * 0.55, weight: .heavy))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(agent.tint, in: .rect(cornerRadius: size * 0.28))
    }
}

/// A choice under the field, set to what was used last.
private struct AskChip<Icon: View>: View {
    var title: String
    @ViewBuilder var icon: Icon

    var body: some View {
        HStack(spacing: 6) {
            icon
            Text(title).lineLimit(1)
            Image(systemName: "chevron.down").font(.caption2.bold()).foregroundStyle(.secondary)
        }
        .font(.subheadline)
        .padding(.horizontal, 11).frame(height: 34)
        .background(.fill.tertiary, in: .capsule)
        .fixedSize()
    }
}

private struct AgentChip: View {
    var body: some View { AskChip(title: "Claude") { AskAgentTile(agent: .claude, size: 18) } }
}

private struct ComputerChip: View {
    var body: some View { AskChip(title: "studio") { Image(systemName: "macstudio").foregroundStyle(.secondary) } }
}

private struct SendDisc: View {
    var body: some View {
        Image(systemName: "arrow.up").font(.body.bold()).foregroundStyle(.white)
            .frame(width: 36, height: 36).background(.tint, in: .circle)
    }
}

/// The field with the question typed and the keyboard up.
private struct AskField: View {
    @State private var text = question
    @FocusState private var focused: Bool

    var body: some View {
        TextField("Ask anything…", text: $text, axis: .vertical)
            .lineLimit(1...6)
            .focused($focused)
            .autocorrectionDisabled()
            .task {
                try? await Task.sleep(for: .milliseconds(500))
                focused = true
            }
    }
}

private struct NewBar: View {
    var title: String

    var body: some View {
        Label(title, systemImage: "plus").labelStyle(.titleAndIcon)
            .font(.body.weight(.semibold)).foregroundStyle(.tint)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

// MARK: A

/// The ask field in the bar above the tabs, New Workspace a + at its end.
private struct AskAccessory: View {
    var body: some View {
        HStack(spacing: 10) {
            AskAgentTile(agent: .claude, size: 24)
            Text("Ask anything…").foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: "mic").font(.system(size: 18)).foregroundStyle(.secondary)
                .frame(width: 32)
            Divider().frame(height: 22)
            Image(systemName: "plus").font(.system(size: 19, weight: .semibold)).foregroundStyle(.tint)
                .frame(width: 32)
        }
        .padding(.leading, 14).padding(.trailing, 10)
        .frame(maxHeight: .infinity)
    }
}

/// Typing lifts the bar over the keyboard, with Home dimmed behind it.
private struct AskLifted: View {
    var body: some View {
        NavigationStack {
            AskHome().overlay { Color.black.opacity(0.45).ignoresSafeArea() }
        }
        .safeAreaInset(edge: .bottom) {
            VStack(alignment: .leading, spacing: 14) {
                AskField().padding(.horizontal, 4)
                HStack(spacing: 8) {
                    AgentChip()
                    ComputerChip()
                    Spacer()
                    Image(systemName: "paperclip").font(.system(size: 18)).foregroundStyle(.secondary).frame(width: 32)
                    SendDisc()
                }
            }
            .padding(14)
            .glassEffect(.regular, in: .rect(cornerRadius: 26))
            .padding(.horizontal, 12).padding(.bottom, 8)
        }
    }
}

// MARK: B

/// A card that leads Home and opens where it stands.
private struct AskCard: View {
    var open: Bool

    var body: some View {
        if open {
            VStack(alignment: .leading, spacing: 14) {
                AskField()
                HStack(spacing: 8) {
                    AgentChip()
                    ComputerChip()
                    Spacer()
                    SendDisc()
                }
            }
        } else {
            HStack(spacing: 12) {
                AskAgentTile(agent: .claude, size: 28)
                Text("Ask anything…").foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "mic").font(.system(size: 18)).foregroundStyle(.secondary)
                    .frame(width: 36, height: 32)
            }
        }
    }
}

// MARK: C

/// One sheet for a question and for work: the words first, then where.
private struct AskUnified: View {
    @State private var shown = true

    var body: some View {
        AskTabs { AskHome() } bar: { NewBar(title: "New") }
            .sheet(isPresented: $shown) { sheet.presentationDetents([.height(292)]).presentationDragIndicator(.visible) }
    }

    private var sheet: some View {
        VStack(alignment: .leading, spacing: 16) {
            AskField().font(.title3).frame(maxHeight: .infinity, alignment: .top).padding(.horizontal, 20)
            VStack(alignment: .leading, spacing: 8) {
                Text("Where").font(.subheadline).foregroundStyle(.secondary).padding(.horizontal, 20)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        place("No project", "bubble.left", chosen: true)
                        place("sheprd", "folder")
                        place("moltis", "folder")
                        place("site", "folder")
                        place("More", "ellipsis")
                    }
                    .padding(.horizontal, 20)
                }
            }
            HStack(spacing: 8) {
                AgentChip()
                ComputerChip()
                Spacer()
                SendDisc()
            }
            .padding(.horizontal, 20)
        }
        .padding(.top, 30).padding(.bottom, 14)
    }

    private func place(_ title: String, _ symbol: String, chosen: Bool = false) -> some View {
        Label(title, systemImage: symbol).labelIconToTitleSpacing(6)
            .font(.subheadline.weight(chosen ? .semibold : .regular))
            .foregroundStyle(chosen ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
            .padding(.horizontal, 13).frame(height: 36)
            .background(chosen ? AnyShapeStyle(.tint) : AnyShapeStyle(.fill.tertiary), in: .capsule)
    }
}
