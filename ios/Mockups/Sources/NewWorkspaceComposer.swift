import SwiftUI

// The new workspace form with the chat's own composer for the first
// prompt, pictures included. A: the composer inside the form, under the
// project. B: the composer pinned at the bottom, as in a chat, the
// settings above it. C: the sheet as a new chat, the settings as chips.
// State 0 is empty; 1 has words and two screenshots.

struct NewWorkspaceComposer: View {
    var variant: String
    var state: Int

    private var filled: Bool { state == 1 }

    var body: some View {
        NavigationStack {
            Group {
                switch variant {
                case "B": pinned
                case "C": chatFirst
                default: inForm
                }
            }
            .navigationTitle("New Workspace")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") {} }
                if variant == "A" {
                    ToolbarItem(placement: .confirmationAction) { Button("Create") {}.fontWeight(.semibold) }
                }
            }
        }
    }

    // MARK: A — composer in the form

    private var inForm: some View {
        Form {
            computerSection
            projectSection
            Section("First prompt") {
                VStack(alignment: .leading, spacing: 8) {
                    if filled { PictureStrip() }
                    PromptComposer(filled: filled, send: false)
                }
                .padding(.vertical, 6)
            }
            Section("Agent") { AgentRow() }
        }
    }

    // MARK: B — composer pinned at the bottom

    private var pinned: some View {
        Form {
            computerSection
            projectSection
            Section("Agent") { AgentRow() }
        }
        .safeAreaInset(edge: .bottom) {
            VStack(alignment: .leading, spacing: 8) {
                if filled { PictureStrip().padding(.horizontal, 16) }
                Text("First prompt · sent once Claude starts")
                    .font(.caption).foregroundStyle(.secondary)
                    .padding(.horizontal, 20)
                PromptComposer(filled: filled, send: true)
                    .padding(.horizontal, 16)
            }
            .padding(.top, 10).padding(.bottom, 6)
            .background(.bar)
        }
    }

    // MARK: C — the sheet as a new chat

    private var chatFirst: some View {
        VStack(spacing: 0) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    Chip(symbol: "desktopcomputer", text: "Studio")
                    Chip(symbol: "folder", text: "forecast")
                    Chip(symbol: "arrow.triangle.branch", text: "New branch")
                    Chip(symbol: "sparkle", text: "Claude", tint: Agent.claude.tint)
                    Chip(symbol: "bolt.shield", text: "Bypass")
                }
                .padding(.horizontal, 16).padding(.vertical, 10)
            }
            Divider()
            Spacer()
            VStack(spacing: 10) {
                AgentBadge(size: 56)
                Text("New Claude chat").font(.title3.weight(.semibold))
                Text("in forecast, on a new branch, on Studio")
                    .font(.subheadline).foregroundStyle(.secondary)
            }
            Spacer()
            VStack(alignment: .leading, spacing: 8) {
                if filled { PictureStrip().padding(.horizontal, 16) }
                PromptComposer(filled: filled, send: true, placeholder: "What should Claude do first?")
                    .padding(.horizontal, 16)
            }
            .padding(.bottom, 6)
        }
        .background(Color(.systemGroupedBackground))
    }

    // MARK: Shared form sections

    private var computerSection: some View {
        Section("Computer") {
            LabeledContent("Computer") {
                HStack(spacing: 4) { Text("Studio"); Image(systemName: "chevron.up.chevron.down").font(.caption) }
                    .foregroundStyle(.tint)
            }
        }
    }

    private var projectSection: some View {
        Section("Project") {
            NavigationLink {} label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("forecast").font(.headline)
                    Text("/Users/demo/forecast").font(.caption.monospaced()).foregroundStyle(.secondary)
                }
            }
            HStack {
                Text("Start from")
                Spacer()
                HStack(spacing: 4) {
                    Image(systemName: "plus")
                    Text("New branch")
                    Image(systemName: "chevron.up.chevron.down").font(.caption)
                }
                .foregroundStyle(.tint)
            }
            Text("fix/forecast-chart").font(.body.monospaced())
        }
    }
}

/// The chat composer: attach, the field, then dictate or send.
private struct PromptComposer: View {
    var filled: Bool
    /// The arrow creates the workspace; otherwise Create is in the toolbar.
    var send: Bool
    var placeholder = "What should it do first? (optional)"

    var body: some View {
        HStack(alignment: .bottom, spacing: 10) {
            Button {} label: { Image(systemName: "plus").font(.title3.weight(.medium)).frame(width: 36, height: 36) }
                .buttonStyle(.glass)
                .buttonBorderShape(.circle)
            Group {
                if filled {
                    Text("The chart's legend overlaps the axis on small screens, see the screenshots. Fix it and add a snapshot test.")
                } else {
                    Text(placeholder).foregroundStyle(.tertiary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16).padding(.vertical, 11)
            .glassEffect(.regular, in: .rect(cornerRadius: 22))
            if filled && send {
                Button {} label: {
                    Image(systemName: "arrow.up").font(.body.weight(.bold)).frame(width: 36, height: 36)
                }
                .buttonStyle(.glassProminent)
                .buttonBorderShape(.circle)
            } else if !filled {
                Button {} label: { Image(systemName: "mic.fill").font(.body.bold()).frame(width: 36, height: 36) }
                    .buttonStyle(.glass)
                    .buttonBorderShape(.circle)
            }
        }
    }
}

/// Two screenshots attached, as the chat composer shows them.
private struct PictureStrip: View {
    var body: some View {
        HStack(spacing: 8) {
            shot(colors: [.blue, .teal], symbol: "chart.xyaxis.line")
            shot(colors: [.orange, .pink], symbol: "iphone")
        }
        .padding(.top, 6).padding(.horizontal, 2)
    }

    private func shot(colors: [Color], symbol: String) -> some View {
        LinearGradient(colors: colors, startPoint: .topLeading, endPoint: .bottomTrailing)
            .overlay { Image(systemName: symbol).font(.title2).foregroundStyle(.white) }
            .frame(width: 56, height: 56).clipShape(.rect(cornerRadius: 10))
            .overlay(alignment: .topTrailing) {
                Image(systemName: "xmark.circle.fill").symbolRenderingMode(.palette)
                    .foregroundStyle(.white, .black.opacity(0.6))
                    .offset(x: 6, y: -6)
            }
    }
}

/// The agent picked, as a compact row instead of the full grid.
private struct AgentRow: View {
    var body: some View {
        HStack(spacing: 12) {
            AgentBadge(size: 32)
            VStack(alignment: .leading, spacing: 2) {
                Text("Claude").font(.headline)
                Text("Bypass Permissions · Auto-accept").font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Image(systemName: "chevron.up.chevron.down").font(.caption).foregroundStyle(.secondary)
        }
    }
}

private struct AgentBadge: View {
    var size: CGFloat

    var body: some View {
        Image(systemName: "sparkle")
            .font(.system(size: size * 0.5, weight: .semibold))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(Agent.claude.tint, in: .rect(cornerRadius: size * 0.25))
    }
}

private struct Chip: View {
    var symbol: String
    var text: String
    var tint: Color = .secondary

    var body: some View {
        HStack(spacing: 5) {
            Image(systemName: symbol).foregroundStyle(tint)
            Text(text)
            Image(systemName: "chevron.down").font(.caption2).foregroundStyle(.secondary)
        }
        .font(.subheadline)
        .padding(.horizontal, 12).padding(.vertical, 7)
        .glassEffect(.regular, in: .capsule)
    }
}
