import SwiftUI
import SheprdRemoteCore

struct SourceSelection: View {
    let count: Int
    @Binding var selection: ClosedRange<Int>?
    @State private var start = ""
    @State private var end = ""
    @State private var showing = false

    var body: some View {
        Button {
            start = selection.map { String($0.lowerBound) } ?? ""
            end = selection.map { String($0.upperBound) } ?? ""
            showing = true
        } label: {
            if let selection { Text("Lines \(selection.lowerBound)–\(selection.upperBound)") }
            else { Text("Select lines") }
        }
        .alert("Go to line or select a range", isPresented: $showing) {
            TextField("First line", text: $start).keyboardType(.numberPad)
            TextField("Last line (optional)", text: $end).keyboardType(.numberPad)
            Button("Show") { selection = valid }.disabled(valid == nil)
            Button("Cancel", role: .cancel) {}
        } message: { Text("Choose lines between 1 and \(count).") }
    }

    private var valid: ClosedRange<Int>? {
        guard let lower = Int(start), let upper = Int(end.isEmpty ? start : end),
              lower > 0, lower <= upper, upper <= count else { return nil }
        return lower...upper
    }
}

struct EditorKeys: View {
    let perform: (String) -> Void
    var body: some View {
        HStack {
            ForEach(["Undo", "Redo", "Tab", "←", "→", "Hide"], id: \.self) { key in
                Button(key) { perform(key) }
                    .frame(minWidth: Tokens.Size.tapTargetIOS, minHeight: Tokens.Size.tapTargetIOS)
            }
        }.font(.callout)
    }
}

private struct CodeEditor: UIViewRepresentable {
    @Binding var draft: String
    let view: UITextView

    func makeUIView(context: Context) -> UITextView {
        view.font = .monospacedSystemFont(ofSize: UIFont.preferredFont(forTextStyle: .body).pointSize, weight: .regular)
        view.adjustsFontForContentSizeCategory = true
        view.autocorrectionType = .no
        view.autocapitalizationType = .none
        view.smartDashesType = .no
        view.smartQuotesType = .no
        view.smartInsertDeleteType = .no
        view.spellCheckingType = .no
        view.delegate = context.coordinator
        view.text = draft
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        if view.markedTextRange == nil && !view.text.utf8.elementsEqual(draft.utf8) { view.text = draft }
    }

    func makeCoordinator() -> Coordinator { Coordinator($draft) }
    final class Coordinator: NSObject, UITextViewDelegate {
        let draft: Binding<String>
        init(_ draft: Binding<String>) { self.draft = draft }
        func textViewDidChange(_ textView: UITextView) { draft.wrappedValue = textView.text }
    }
}

struct SourceScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    let files: CheckoutFiles
    let target: SourceTarget
    var attach: AttachSource? = nil
    @State private var recovery = WorktreeRecovery()
    private var doc: WorktreeDocument? { recovery.document }
    private var path: String { recovery.path ?? target.path }
    private var latest: WorktreeDocument? { recovery.latest }
    @State private var lines: [String] = []
    @State private var selection: ClosedRange<Int>?
    @State private var anchor: Int?
    @State private var asking = false
    @State private var editing = false
    @State private var draft = ""
    @State private var previous: String?
    @State private var showPrevious = false
    @State private var comparing = false
    @State private var deleted = false
    @State private var naming = false
    @State private var copyName = ""
    @State private var discarding = false
    @State private var message: String?
    @State private var progress: String?
    @State private var editor = UITextView()
    @State private var pending: Task<Void, Never>?
    @State private var persistenceError: String?

    private var excerpt: String? {
        selection.flatMap { WorktreeDocument.excerpt(lines, $0) }
    }

    var body: some View {
        VStack(spacing: Tokens.Space.s) {
            Text("\(files.branch) · \(path)").font(.caption).foregroundStyle(.secondary)
            if let progress { ProgressView(progress) }
            if let message { Text(message).font(.callout) }
            if let persistenceError { Text(persistenceError).foregroundStyle(.red) }
            if recovery.offered != nil && progress == nil {
                HStack {
                    Button("Resume draft") { resume() }
                    Button("Discard draft", role: .destructive) { discarding = true }
                }
            }
            if let doc {
                if editing {
                    if latest != nil { Button("Compare versions") { comparing = true } }
                    if latest != nil || deleted { Button("Save a copy") { naming = true } }
                    if previous != nil {
                        Button("View previous draft") { showPrevious = true }
                    }
                    Text(dirty ? "Unsaved draft" : "Unchanged").font(.caption)
                    CodeEditor(draft: $draft, view: editor)
                        .id(ObjectIdentifier(editor))
                        .disabled(progress != nil)
                    EditorKeys(perform: key).disabled(progress != nil)
                } else {
                    reader
                    HStack {
                        SourceSelection(count: lines.count, selection: $selection)
                        Spacer()
                        if selection != nil {
                            Button("Clear") { selection = nil; anchor = nil }
                            Button("Ask agent") { asking = true }.buttonKind(.prominent).disabled(excerpt == nil)
                        }
                    }.padding(.horizontal)
                    if let attach {
                        HStack {
                            Button("Add path") { attach(files, doc, nil, nil) }
                            if let selection, let excerpt {
                                Button("Add lines to draft") { attach(files, doc, selection, excerpt) }.buttonKind(.prominent)
                            }
                        }
                    }
                    if selection != nil && excerpt == nil { Text("Select up to 100 lines and 8 KiB.").font(.caption) }
                }
                Text("UTF-8\(doc.bom ? " BOM" : "") · \(doc.crlf ? "CRLF" : "LF")\(doc.editable ? "" : " · Read only")")
                    .font(.caption).foregroundStyle(.secondary)
            } else if progress == nil {
                Button("Retry") { Task { await load() } }
                Spacer()
            }
        }
        .navigationTitle((path as NSString).lastPathComponent)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if editing {
                Button("Save") { save() }.keyboardShortcut("s").disabled(progress != nil || deleted || latest != nil || !dirty)
                Menu("Draft", systemImage: "ellipsis") {
                    Button("Save a copy") { naming = true }
                    Button("Discard draft", role: .destructive) { discarding = true }
                }.disabled(progress != nil)
            } else if doc?.editable == true && recovery.offered == nil && progress == nil {
                Button("Edit") { draft = doc?.text ?? ""; editing = true }
            }
        }
        .task { if doc == nil { await load() } }
        .onChange(of: draft) { if editing && progress == nil { persist() } }
        .onChange(of: phase) { if $1 != .active && editing && progress == nil { persist(now: true) } }
        .onDisappear { if editing && progress == nil { persist(now: true) } }
        .sheet(isPresented: $asking) {
            if let doc, let selection, let excerpt {
                AskAboutSource(files: files, doc: doc, range: selection, excerpt: excerpt)
            }
        }
        .sheet(isPresented: $showPrevious) {
            NavigationStack {
                ScrollView {
                    Text(previous ?? "").font(.callout.monospaced()).textSelection(.enabled).padding()
                }
                .navigationTitle("Previous draft")
                .toolbar { Button("Done") { showPrevious = false } }
            }
        }
        .sheet(isPresented: $comparing) { comparison }
        .alert("Save a separate file", isPresented: $naming) {
            TextField("New filename", text: $copyName).textInputAutocapitalization(.never).autocorrectionDisabled()
            Button("Save copy") { save(copy: copyName) }.disabled(copyName.isEmpty)
            Button("Cancel", role: .cancel) {}
        }
        .alert("Discard local draft?", isPresented: $discarding) {
            Button("Discard draft", role: .destructive) {
                guard progress == nil else { return }
                progress = "Discarding draft"
                let discarded = path
                pending?.cancel()
                Task {
                    await pending?.value
                    do {
                        try await FileDraftStore.shared.update(files.key, files.checkout, path: discarded, draft: nil)
                        editing = false
                        previous = nil
                        persistenceError = nil
                        editor = UITextView()
                        progress = nil
                        await load()
                    } catch {
                        progress = nil
                        message = error.localizedDescription
                    }
                }
            }
        }
    }

    private var reader: some View {
        ScrollViewReader { proxy in
            ScrollView([.vertical, .horizontal]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(lines.indices, id: \.self) { i in
                        let n = i + 1
                        Button {
                            if let anchor {
                                selection = min(n, anchor)...max(n, anchor)
                                self.anchor = nil
                            } else { selection = n...n; anchor = n }
                        } label: {
                            HStack {
                                Text(String(n)).foregroundStyle(.secondary).frame(minWidth: 44, alignment: .trailing)
                                Text(highlight(lines[i])).fixedSize()
                            }
                            .font(.system(.callout, design: .monospaced))
                            .padding(.vertical, Tokens.Space.xs)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(selection?.contains(n) == true ? Color.accentColor.opacity(0.18) : .clear)
                        }
                        .buttonStyle(.plain).id(n)
                        .accessibilityAddTraits(selection?.contains(n) == true ? .isSelected : [])
                    }
                }
            }
            .defaultScrollAnchor(.topLeading)
            .onAppear { if let n = selection?.lowerBound { proxy.scrollTo(n, anchor: .leading) } }
            .onChange(of: selection) { _, range in
                if let n = range?.lowerBound { proxy.scrollTo(n, anchor: .leading) }
            }
        }
    }

    private func highlight(_ text: String) -> AttributedString {
        var value = AttributedString(text)
        guard text.utf8.count < 4096 else { return value }
        for token in text.matches(of: #/\/\/.*|".*?"|\b(func|fun|fn|let|class|struct|if|else|return|var|const|import|export|function|def|pub|type|true|false|async|await)\b|\b[0-9]+\b/#) {
            if let range = Range(token.range, in: value) {
                value[range].foregroundColor = token.1 == nil ? Color.teal : Color.purple
            }
        }
        return value
    }

    private var comparison: some View {
        NavigationStack {
            List {
                Section("Original") { Text(doc?.text ?? "") }
                Section("Computer now") { Text(latest?.text ?? "") }
                Section("Your draft") { Text(draft) }
                Button("Reapply manually to latest") {
                    if let latest {
                        previous = draft
                        draft = latest.text
                        editor = UITextView()
                        recovery.install(latest)
                        comparing = false
                        message = "Latest version loaded. Reapply the edits you want to keep."
                        persist(now: true)
                    }
                }.disabled(latest?.editable != true)
                Button("Save a copy") { comparing = false; naming = true }
                Button("Keep editing") { comparing = false }
            }.font(.caption.monospaced()).textSelection(.enabled).navigationTitle("Compare versions")
        }
    }

    private func key(_ action: String) {
        switch action {
        case "Undo": editor.undoManager?.undo()
        case "Redo": editor.undoManager?.redo()
        case "Tab": editor.insertText("\t")
        case "Hide": editor.resignFirstResponder()
        default:
            if let pos = editor.selectedTextRange?.start,
               let next = editor.position(from: pos, in: action == "←" ? .left : .right, offset: 1) {
                editor.selectedTextRange = editor.textRange(from: next, to: next)
            }
        }
    }

    private func install(_ file: WorktreeDocument, saved: WorktreeDraft? = nil) async {
        let rows = await Task.detached { file.text.components(separatedBy: "\n") }.value
        recovery.install(file, saved: saved)
        lines = rows
        selection = nil
        anchor = nil
        if file.path == target.path, let n = target.line, n > 0, n <= rows.count {
            if target.expected == nil || target.expected == rows[n - 1] {
                let end = target.endLine.map { min(max($0, n), rows.count) } ?? n
                selection = n...end
                anchor = end == n ? n : nil
            } else { message = "Source changed. Select the current lines." }
        }
    }

    private func load() async {
        guard progress == nil, !editing else { return }
        let requested = path
        recovery.beginRead(requested)
        progress = "Opening file"
        message = nil
        deleted = false
        var saved: WorktreeDraft?
        defer { progress = nil }
        do {
            saved = try await FileDraftStore.shared.load(files.key, files.checkout)[requested]
            let result = try await model.fleet.worktreeFiles(files.key, files.query(.read, requested))
            guard let current = result.document else { throw FileIssue.io }
            await install(current, saved: saved)
        } catch {
            recovery.install(nil, saved: saved)
            deleted = error as? FileIssue == .deleted
            message = error.localizedDescription
        }
    }

    private func resume() {
        guard progress == nil, let saved = recovery.resume() else { return }
        previous = saved.previous
        draft = saved.text
        editing = true
    }

    private var dirty: Bool {
        guard let doc else { return false }
        return !draft.utf8.elementsEqual(doc.text.utf8)
    }

    private func persist(now: Bool = false) {
        guard let doc else { return }
        pending?.cancel()
        let item = !dirty && previous == nil ? nil : WorktreeDraft(base: doc, text: draft, previous: previous)
        pending = Task {
            do {
                if !now { try await Task.sleep(for: .milliseconds(300)) }
                try Task.checkCancellation()
                try await FileDraftStore.shared.update(files.key, files.checkout, path: doc.path, draft: item)
                persistenceError = nil
            } catch is CancellationError {} catch { persistenceError = "Couldn’t protect draft. Keep this screen open." }
        }
    }

    private func save(copy: String? = nil) {
        guard let doc, progress == nil else { return }
        progress = "Checking and saving"
        message = nil
        persist(now: true)
        var request = files.query(copy == nil ? .save : .copy, doc.path)
        request.revision = doc.revision
        request.text = draft
        request.crlf = doc.crlf
        request.bom = doc.bom
        request.destination = copy ?? ""
        Task {
            defer { progress = nil }
            do {
                let result = try await model.fleet.worktreeFiles(files.key, request)
                guard let saved = result.document else { throw FileIssue.io }
                await pending?.value
                editing = false
                previous = nil
                editor = UITextView()
                deleted = false
                await install(saved)
                message = "Saved on the computer"
                try await FileDraftStore.shared.update(files.key, files.checkout, path: doc.path, draft: nil)
            } catch {
                message = error.localizedDescription
                deleted = error as? FileIssue == .deleted
                if error as? FileIssue == .conflict {
                    recovery.latest = try? await model.fleet.worktreeFiles(files.key, files.query(.read, doc.path)).document
                    comparing = latest != nil
                }
            }
        }
    }
}
