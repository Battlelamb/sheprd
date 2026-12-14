import SheprdRemoteCore
import SwiftUI

struct ReviewCount: View {
    let session: ReviewSession
    let path: String
    let source: String
    var body: some View {
        let n = session.count(path, source: source)
        if n > 0 {
            Label("\(n)", systemImage: "text.bubble").foregroundStyle(Color.accentColor).font(.footnote)
        }
    }
}

struct ReviewFileHeader: View {
    let changes: ChangeList
    let title: String
    var body: some View {
        HStack {
            Text(title)
            Spacer()
            if changes.unlisted == 0, changes.files.allSatisfy({ $0.added != nil && $0.removed != nil }) {
                Text("+\(changes.files.reduce(0) { $0 + ($1.added ?? 0) })").foregroundStyle(.green)
                Text("−\(changes.files.reduce(0) { $0 + ($1.removed ?? 0) })").foregroundStyle(.red)
            }
        }.monospacedDigit()
    }
}

struct ReviewFilter: View {
    @Binding var hideTests: Bool
    let changes: ChangeList
    let count: (String) -> Int

    var body: some View {
        let tests = changes.files.filter(\.isTestFile)
        if !tests.isEmpty {
            Section {
                Toggle("Hide test files", isOn: $hideTests)
                if hideTests {
                    let pending = tests.reduce(0) { $0 + count($1.path) }
                    LabeledContent("\(tests.count) hidden · \(pending) pending") {
                        Button("Show all") { hideTests = false }
                    }
                    let visible = changes.files.filter { !$0.isTestFile }
                    if visible.isEmpty {
                        Text("All listed files are test files.").foregroundStyle(.secondary)
                    } else {
                        ReviewFileHeader(changes: ChangeList(files: visible, total: visible.count),
                                         title: "\(visible.count) of \(changes.total) files shown")
                        .font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
        }
    }
}

struct ReviewTurnFiles: View {
    @Bindable var session: ReviewSession
    var body: some View {
        if session.loading {
            ProgressView("Reading turn changes…")
        } else {
            if !session.turns.isEmpty {
                Section {
                    Menu {
                        Picker("Response", selection: $session.selected) {
                            ForEach(session.turns) { turn in
                                Text("\(session.label(turn.id)) · \(turn.title)").tag(turn.id)
                            }
                        }
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: Tokens.Space.s) {
                                Text(session.label).font(.caption)
                                Text(session.current?.title ?? "Choose a response").lineLimit(2).foregroundStyle(.primary)
                            }
                            Spacer()
                            Image(systemName: "chevron.up.chevron.down")
                        }
                    }
                    if let turn = session.current, let ended = turn.ended {
                        LabeledContent("Finished", value: ended.formatted(date: .abbreviated, time: .shortened))
                            .font(.subheadline).foregroundStyle(.secondary)
                    }
                } footer: {
                    if let turn = session.current, !turn.files.isEmpty { Text(turn.attribution) }
                }
            }
            if let turn = session.current, !turn.files.isEmpty {
                let source = session.label + (turn.reportedEdits ? " · Reported edits only" : "")
                ReviewFilter(hideTests: $session.hideTests, changes: turn.changes) { session.count($0, source: source) }
                let visible = turn.files.indices.filter { !session.hideTests || !turn.changes.files[$0].isTestFile }
                Section {
                    ForEach(visible, id: \.self) { index in
                        let file = turn.changes.files[index]
                        let diff = turn.files[index]
                        NavigationLink {
                            ReviewDiff(session: session, diff: diff, source: source)
                                .navigationTitle((file.path as NSString).lastPathComponent)
                                .navigationBarTitleDisplayMode(.inline)
                        } label: {
                            FileRow(file: file)
                            ReviewCount(session: session, path: file.path, source: source)
                        }
                    }
                } header: {
                    ReviewFileHeader(changes: turn.changes, title: "\(turn.files.count) changed \(turn.files.count == 1 ? "file" : "files")")
                }
            } else {
                ContentUnavailableView(session.current?.attribution ?? "Turn diff unavailable", systemImage: "doc.text",
                                       description: Text("Choose another response, Uncommitted or Branch."))
            }
        }
    }
}

struct ReviewDiff: View {
    let session: ReviewSession
    let diff: FileDiff
    let source: String
    @State private var start: Int?
    @State private var end: Int?
    @State private var editor: ReviewComment?
    @State private var pending: ReviewComment?
    @State private var quote: ReviewComment?
    @State private var width: CGFloat?
    @State private var problem: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.Space.m) {
            HStack {
                Text(diff.path).lineLimit(1).truncationMode(.head)
                Spacer()
                Text(source.capitalized)
            }.font(.caption).foregroundStyle(.secondary).padding(.horizontal)
            if let note = diff.note { Text(note).font(.footnote).padding(.horizontal) }
            ScrollView([.vertical, .horizontal]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(diff.lines.indices, id: \.self) { index in
                        let line = diff.lines[index]
                        if line.kind == .meta || line.kind == .hunk {
                            DiffLineRow(line: line)
                        } else {
                            Button { select(index) } label: {
                                DiffLineRow(line: line, selectable: true, selected: selected(index))
                                    .frame(minWidth: width, alignment: .leading)
                                    .overlay(alignment: .leading) { handle(index) }
                                    .contentShape(.rect)
                            }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("review-line-\(index)")
                            .accessibilityAddTraits(selected(index) ? .isSelected : [])
                            .accessibilityLabel("\(line.new ?? line.old ?? 0) \(line.mark) \(line.text)")
                        }
                    }
                }.frame(minWidth: width, alignment: .leading)
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            .defaultScrollAnchor(.topLeading)
        }
        .safeAreaInset(edge: .bottom) {
            VStack {
                if let problem { Text(problem).foregroundStyle(.red).font(.footnote) }
                if let note = selection {
                    Text(note.range).font(.subheadline)
                    HStack {
                        Button("Clear") { clear() }
                        Spacer()
                        Button("Quote") { quote = note }.disabled(!note.text.isEmpty || !note.images.isEmpty)
                        Spacer()
                        Button("Comment") { editor = note }.buttonKind(.prominent)
                    }
                } else if !diff.lines.isEmpty {
                    Text("Tap the first and last lines to select code.").font(.footnote)
                }
            }.padding().background(.bar)
        }
        .toolbar {
            if !session.comments.isEmpty {
                ToolbarItem(placement: .primaryAction) {
                    Button { session.preview = true } label: { Label("\(session.comments.count)", systemImage: "text.bubble") }
                    .labelStyle(.titleAndIcon)
                }
            }
        }
        .sheet(item: $quote) { note in
            QuotePreview(session: session, note: note) {
                quote = nil
                session.presented = false
            }
        }
        .sheet(item: $editor) { note in
            ReviewEditor(session: session, comment: note, adjust: { pending = $0 }, saved: clear)
        }
    }

    private var selection: ReviewComment? {
        guard let start, let end else { return nil }
        var note = ReviewComment(file: diff, source: source, start: start, end: end, text: pending?.text ?? "")
        note?.images = pending?.images ?? []
        return note
    }

    private func selected(_ index: Int) -> Bool {
        guard let start, let end else { return false }
        return (min(start, end)...max(start, end)).contains(index)
    }

    @ViewBuilder private func handle(_ index: Int) -> some View {
        if selected(index) {
            Rectangle().fill(Color.accentColor).frame(width: 3)
            if index == start || index == end {
                Circle().fill(Color.accentColor).frame(width: 12)
                    .gesture(DragGesture(coordinateSpace: .global).onEnded { drag in
                        let delta = Int((drag.translation.height / Tokens.Size.tapTargetIOS).rounded())
                        let target = max(0, min(diff.lines.count - 1, index + delta))
                        if index == start && start != end { swapEnds() }
                        select(target)
                    })
            }
        }
    }

    private func swapEnds() {
        let old = start
        start = end
        end = old
    }

    private func select(_ index: Int) {
        let anchor = start ?? index
        guard ReviewComment(file: diff, source: source, start: anchor, end: index) != nil else {
            problem = "Select up to 100 lines and 32 KB in one hunk."
            return
        }
        start = anchor
        end = index
        problem = nil
    }

    private func clear() {
        start = nil
        end = nil
        pending = nil
        problem = nil
    }
}

private struct QuotePreview: View {
    let session: ReviewSession
    let note: ReviewComment
    let appended: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var failure: String?

    var body: some View {
        let current = session.draft.text
        NavigationStack {
            Form {
                Section("Current draft · \(session.draft.photos) photos") {
                    Text(current.isEmpty ? "Empty draft" : current).lineLimit(4)
                }
                Section("Append · \(note.source)") {
                    Text("\(note.path) · \(note.range)").font(.footnote)
                    ScrollView([.horizontal, .vertical]) {
                        Text(note.code).font(.system(.footnote, design: .monospaced)).fixedSize()
                    }.frame(maxHeight: 180)
                }
                Section {
                    if let failure { Text(failure).foregroundStyle(.red) }
                    Button("Append to draft") {
                        guard session.canWrite, !session.draft.busy else {
                            failure = "The chat changed or the composer is busy. Reopen the review."
                            return
                        }
                        guard current == session.draft.text else {
                            failure = "Draft changed. Check it before appending."
                            return
                        }
                        guard let next = note.appendingQuote(to: current) else {
                            failure = "Shorten the draft or select fewer lines. Limit 256 KiB."
                            return
                        }
                        session.draft.text = next
                        appended()
                    }.buttonKind(.prominent)
                } header: {
                    Text("Only the selected code is added. Draft text may sync to your other devices.")
                } footer: {
                    Text("Nothing is sent to the agent. Photos and pending comments stay in place.")
                }
            }
            .navigationTitle("Quote to draft").navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }.presentationDetents([.medium, .large])
    }
}
