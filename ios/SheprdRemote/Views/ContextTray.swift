import SheprdRemoteCore
import SwiftUI

struct ContextTray: View {
    let items: [DraftContext]
    let inspect: (DraftContext?) -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.Space.xs) {
            HStack {
                Text("Local context · \(items.count)").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Preview message") { inspect(nil) }.font(.subheadline)
            }
            LazyVGrid(columns: [GridItem(.flexible(), alignment: .leading), GridItem(.flexible(), alignment: .leading)],
                      spacing: 0) {
                ForEach(items.prefix(items.count > 4 ? 3 : 4)) { item in
                    Button { inspect(item) } label: {
                        Pill(text: item.title, color: .accentColor, look: .neutral)
                            .frame(minHeight: Tokens.Size.tapTargetIOS)
                    }
                    .accessibilityHint("Inspect or remove this item")
                }
                if items.count > 4 {
                    Menu("+\(items.count - 3) more") {
                        ForEach(items.dropFirst(3)) { item in
                            Button(item.title) { inspect(item) }
                        }
                    }.frame(minHeight: Tokens.Size.tapTargetIOS)
                }
            }
        }
    }
}

struct ContextPicker: Identifiable {
    enum Page {
        case list(DraftContext.Kind)
        case choice(ContextChoice)
        case inspect(DraftContext)
        case preview
    }
    let id = UUID()
    let page: Page
    let workspace: WorkspaceKey
    let epoch: String
    var trigger: ContextTrigger?
    var replacing: String?
}

struct ContextResults: View {
    let scope: ContextScope
    let kind: DraftContext.Kind?
    let query: String
    let choose: (ContextChoice) -> Void
    @State private var rows: [ContextResult] = []
    @State private var problem: String?
    @State private var loading = true
    @State private var loaded: String?
    private var request: String { "\(retry):\(scope.epoch):\(scope.key.workspace):\(kind?.rawValue ?? "all"):\(query)" }
    @State private var retry = 0
    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading) {
                if loading || loaded != request { ProgressView("Searching \(scope.origin)") }
                else if let problem {
                    Text(problem)
                    Button("Retry") { retry += 1 }
                } else if rows.isEmpty { Text("No matches on \(scope.origin)").foregroundStyle(.secondary) }
                else {
                    ForEach(rows.indices, id: \.self) { i in
                        let row = rows[i]
                        Button { choose(row.choice) } label: {
                            VStack(alignment: .leading) {
                                Text(row.title).lineLimit(1)
                                Text(row.detail).font(.caption).foregroundStyle(.secondary)
                            }.frame(maxWidth: .infinity, minHeight: Tokens.Size.tapTargetIOS, alignment: .leading)
                        }
                    }
                }
            }
        }
        .task(id: request) {
            loading = true
            problem = nil
            do {
                try await Task.sleep(for: .milliseconds(220))
                let results = try await scope.results(kind, query: query)
                try Task.checkCancellation()
                rows = results
            } catch {
                guard !Task.isCancelled else { return }
                problem = error.localizedDescription
            }
            loaded = request
            loading = false
        }
    }
}

struct ContextSheet: View {
    @Environment(\.dismiss) private var dismiss
    let scope: ContextScope
    let picker: ContextPicker
    let message: String
    let images: [UIImage]
    let save: (DraftContext) throws -> Void
    let remove: (String) -> Void
    @State private var choice: ContextChoice?
    @State private var query = ""
    @State private var busy = false
    @State private var error: String?
    @State private var candidate: DraftContext?
    @State private var rows: [String] = []
    @State private var confirmed = false
    @State private var comparison: String?
    @State private var fileTarget: SourceTarget?
    @State private var files: CheckoutFiles?
    @State private var action = UUID()

    var body: some View {
        NavigationStack {
            VStack {
                Text("\(scope.origin) → \(scope.owner.chat.title)").font(.caption).foregroundStyle(.secondary)
                if busy { ProgressView("Checking source on \(scope.owner.computer.name)") }
                if let error { Text(error).foregroundStyle(.red).padding(.horizontal) }
                if let files {
                    if let fileTarget {
                        SourceScreen(files: files, target: fileTarget, attach: attach)
                    } else { FilesScreen(files: files, attach: attach) }
                } else if let candidate {
                    if candidate.kind == .terminal {
                        TerminalQuote(rows: rows) { range, text in
                            var item = candidate
                            item.first = range.lowerBound
                            item.last = range.upperBound
                            item.text = text
                            commit(item)
                        }
                    } else {
                        Form {
                            Text(verbatim: candidate.label)
                            Text(verbatim: candidate.rendered)
                            Text("Reference only. No transcript or diff will be included.").font(.caption)
                            Button(picker.replacing == nil ? "Add to draft" : "Replace in draft") { commit(candidate) }
                        }
                    }
                } else if case .inspect = picker.page { content }
                else if !busy { content }
            }
            .navigationTitle("Draft context")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
            .task(id: action) {
                switch picker.page {
                case .inspect, .preview: break
                case .list, .choice:
                    busy = true
                    do {
                        try await scope.fleet.checkDestination(scope.owner.key, workspace: scope.key.workspace, epoch: scope.epoch)
                    } catch {
                        self.error = "Cannot verify chat. Reconnect or update Sheprd on the computer."
                        busy = false
                        return
                    }
                    busy = false
                }
                if let choice { await load(choice) }
                else {
                    switch picker.page {
                    case .choice(let value): await load(value)
                    case .list(.file):
                        busy = true
                        do { files = try await scope.files() } catch { self.error = error.localizedDescription }
                        busy = false
                    case .inspect(let item): await verify(item)
                    default: break
                    }
                }
            }
        }
    }

    @ViewBuilder private var content: some View {
        switch picker.page {
        case .preview:
            List {
                Section("To \(scope.owner.chat.title) · \(scope.owner.computer.name)") {
                    Text(verbatim: message).textSelection(.enabled)
                    ForEach(images.indices, id: \.self) { i in
                        Image(uiImage: images[i]).resizable().scaledToFit().frame(maxHeight: 160)
                    }
                }
                Text("References exclude chat history and PR diffs.").font(.caption)
            }
        case .list(let kind) where kind != .file:
            ContextResults(scope: scope, kind: kind, query: query, choose: select)
                .padding().searchable(text: $query, prompt: "Find context")
        case .inspect(let item):
            Form {
                Section(item.title) {
                    Text(verbatim: item.rendered).font(.callout.monospaced()).textSelection(.enabled)
                }
                if let comparison {
                    Section("Current lines on the computer") { Text(verbatim: comparison).font(.callout.monospaced()) }
                }
                if item.kind == .terminal {
                    Text("Frozen output. The captured rows stay available if the terminal closes.")
                    if let pane = item.pane, let tab = item.tab,
                       scope.owner.workspace.id == item.workspace,
                       scope.owner.workspace.terminals.contains(where: { $0.tab == tab && $0.panes.contains { $0.pane == pane } }) {
                        Button("Reopen visible output") { select(.terminal(pane, tab, item.label)) }
                    } else { Text("Terminal unavailable") }
                } else if item.kind == .file, let path = item.path, let branch = item.branch, let checkout = item.checkout {
                    Button("Reopen in Files") {
                        select(.files(CheckoutFiles(key: scope.key, branch: branch, checkout: checkout),
                                      SourceTarget(path: path, line: confirmed ? item.first : nil)))
                    }.disabled(scope.key.workspace != item.workspace)
                } else if item.kind == .pr, let number = item.number {
                    Button("Review latest head") { select(.pull(number)) }.disabled(scope.key.workspace != item.workspace)
                    if confirmed, let url = item.url.flatMap(URL.init(string:)) { Link("Open pull request", destination: url) }
                } else if item.kind == .chat, let pane = item.pane, confirmed {
                    NavigationLink("Open chat") {
                        ChatScreen(key: PaneKey(device: item.device, pane: pane), title: item.label)
                    }
                }
                if !confirmed && item.kind != .terminal { Button("Check again") { choice = nil; action = UUID() } }
                Button("Remove from draft", role: .destructive) { remove(item.id); dismiss() }
            }
        default:
            Button("Retry") { action = UUID() }
        }
    }

    private func verify(_ item: DraftContext) async {
        busy = true
        error = nil
        comparison = nil
        confirmed = false
        do {
            if item.kind == .file {
                let current = try await scope.fleet.contextFile(item)
                if current.revision != item.revision {
                    if let first = item.first, let last = item.last {
                        comparison = WorktreeDocument.excerpt(current.text.components(separatedBy: "\n"), first...last)
                    }
                    throw ContextIssue("File changed. Reopen in Files and select again.")
                }
            } else { try await scope.fleet.checkContext(item) }
            confirmed = true
        } catch { self.error = error.localizedDescription }
        busy = false
    }

    private func select(_ result: ContextChoice) {
        choice = result
        action = UUID()
    }

    private func load(_ result: ContextChoice) async {
        error = nil
        confirmed = false
        busy = true
        defer { busy = false }
        do {
            switch result {
            case .files(let route, let target):
                fileTarget = target
                files = route
            case .chat(let chat):
                let key = WorkspaceKey(device: chat.key.device, workspace: chat.workspace.id)
                guard let epoch = try await scope.fleet.contextAnswer(key, pane: chat.key.pane).epoch else {
                    throw ContextIssue("Chat unavailable")
                }
                candidate = DraftContext(device: key.device, workspace: key.workspace, destinationEpoch: scope.epoch,
                                         kind: .chat, label: chat.chat.title, origin: "\(chat.computer.name) · \(chat.workspace.label)",
                                         pane: chat.key.pane, epoch: epoch)
            case .terminal(let pane, let tab, let name):
                guard let output = try await scope.fleet.contextAnswer(scope.key, pane: pane, tab: tab).rows, !output.isEmpty else {
                    throw ContextIssue("No visible terminal output")
                }
                rows = output
                var item = scope.item(.terminal, name)
                item.pane = pane
                item.tab = tab
                item.capturedAt = Int64(Date.now.timeIntervalSince1970 * 1000)
                candidate = item
            case .pull(let number):
                let pr = try await scope.fleet.contextPull(scope.owner.workspace, number: number)
                var item = scope.item(.pr, "#\(number) \(pr.title)")
                item.url = pr.url
                item.number = number
                item.revision = pr.merge?.headOid
                candidate = item
            }
        } catch { self.error = error.localizedDescription }
    }

    private func attach(_ route: CheckoutFiles, _ doc: WorktreeDocument, _ range: ClosedRange<Int>?, _ text: String?) {
        var item = scope.item(.file, (doc.path as NSString).lastPathComponent)
        item.checkout = route.checkout
        item.branch = route.branch
        item.revision = doc.revision
        item.path = doc.path
        item.first = range?.lowerBound
        item.last = range?.upperBound
        item.text = text
        commit(item)
    }

    private func commit(_ item: DraftContext) {
        do { try save(item); dismiss() }
        catch { self.error = error.localizedDescription }
    }
}

private struct TerminalQuote: View {
    let rows: [String]
    let attach: (ClosedRange<Int>, String) -> Void
    @State private var selection: ClosedRange<Int>?
    @State private var anchor: Int?
    var body: some View {
        let excerpt = selection.flatMap { WorktreeDocument.excerpt(rows, $0) }
        Text("Frozen output · Tap the first and last row. Check for secrets.").font(.callout)
        List(rows.indices, id: \.self) { i in
            let n = i + 1
            let selected = selection?.contains(n) == true
            Button {
                if let anchor {
                    selection = min(n, anchor)...max(n, anchor)
                    self.anchor = nil
                } else { selection = n...n; anchor = n }
            } label: {
                HStack {
                    Text("\(n)").foregroundStyle(.secondary)
                    Text(verbatim: rows[i]).font(.callout.monospaced())
                    if selected { Image(systemName: "checkmark") }
                }
            }.accessibilityAddTraits(selected ? .isSelected : [])
        }
        if selection != nil && excerpt == nil { Text("Select up to 100 rows and 8 KiB.") }
        SourceSelection(count: rows.count, selection: $selection).onChange(of: selection) {
            if anchor != selection?.lowerBound || selection?.count != 1 { anchor = nil }
        }
        Button("Add to draft") { if let selection, let excerpt { attach(selection, excerpt) } }
            .buttonKind(.prominent).disabled(excerpt?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != false)
    }
}
