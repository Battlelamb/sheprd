import SwiftUI
import UIKit

extension UIViewController {
    /// Present on the list's own window, including an iPad sidebar.
    func manageLabels(_ key: PaneKey, model: AppModel) {
        guard let machine = model.fleet.machines.first(where: { $0.id == key.device }),
              let home = machine.home,
              let draft = AgentLabelDraft(key: key, host: machine.computer.name, home: home) else { return }
        let controller = UIHostingController(rootView: LabelEditor(draft: draft, fleet: model.fleet))
        if let sheet = controller.sheetPresentationController {
            let height: CGFloat = draft.canShare ? 540 : 340
            sheet.detents = [.custom { min(height, $0.maximumDetentValue) }, .large()]
            sheet.prefersGrabberVisible = true
        }
        present(controller, animated: true)
    }
}

struct LabelEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State var draft: AgentLabelDraft
    let fleet: Fleet
    @State private var picker: AgentLabelDraft.Scope?
    @State private var saving = false
    @State private var error: String?
    @State private var renaming = false
    @State private var rename: (AgentLabelDraft.Scope, String)?
    @State private var name = ""

    var body: some View {
        VStack(spacing: Tokens.Space.m) {
            HStack {
                Text("Manage labels").font(.title2.bold())
                Spacer()
                if error != nil { Button("Cancel", role: .cancel) { dismiss() } }
                if saving { ProgressView().accessibilityLabel("Saving labels") }
                Button("Done", action: save).buttonStyle(.borderedProminent).fontWeight(.semibold)
            }.padding(.horizontal, Tokens.Space.xxl).padding(.top, Tokens.Space.xxxl)
            if let error {
                Text(error).font(.footnote).foregroundStyle(.red).padding(.horizontal, Tokens.Space.xl)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: Tokens.Space.l) {
                    group(.agent, detail: draft.title)
                    if draft.canShare {
                        group(.worktree, detail: "\(draft.workspace.label) · \(draft.host) · \(draft.count) " +
                            (draft.count == 1 ? String(localized: "agent") : String(localized: "agents")))
                    }
                    Text(draft.canShare
                         ? String(localized: "Tap a label to rename it. Worktree changes apply to every agent in this checkout.")
                         : String(localized: "Tap a label to rename it."))
                        .font(.footnote).foregroundStyle(.secondary).padding(.horizontal, Tokens.Space.m)
                }.padding(Tokens.Space.xl)
            }
        }
        .background(Color(uiColor: .systemGroupedBackground).ignoresSafeArea())
        .disabled(saving)
        .interactiveDismissDisabled(saving)
        .sheet(item: $picker) { scope in
            LabelPicker(draft: $draft, scope: scope)
        }
        .alert("Rename label", isPresented: $renaming) {
            TextField("Label name", text: $name)
            Button("Cancel", role: .cancel) {}
            Button("Rename") {
                if let (scope, old) = rename, let index = draft[scope].firstIndex(of: old), let value = replacement {
                    draft[scope][index] = value
                }
            }.disabled(replacement == nil)
        } message: { Text("Choose a unique name up to 24 characters.") }
    }

    private var replacement: String? {
        guard let (scope, old) = rename, let value = AgentLabelDraft.clean(name), value != old,
              !draft[scope].contains(where: { $0 != old && $0.lowercased() == value.lowercased() }) else { return nil }
        return value
    }

    private func group(_ scope: AgentLabelDraft.Scope, detail: String) -> some View {
        let agent = scope == .agent
        return VStack(alignment: .leading, spacing: Tokens.Space.m) {
            HStack(spacing: Tokens.Space.l) {
                Image(systemName: agent ? "bubble.left" : "folder").foregroundStyle(.tint)
                    .frame(width: Tokens.Size.agentIconLarge, height: Tokens.Size.agentIconLarge)
                    .background(Color.accentColor.opacity(Tokens.Opacity.tint), in: Circle())
                VStack(alignment: .leading) {
                    Text(agent ? "This agent" : "Worktree").font(.headline)
                    Text(verbatim: detail).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                }
                Spacer()
                Text("\(draft[scope].count) / \(AgentLabelDraft.limit)").font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary).fixedSize()
            }
            if !draft[scope].isEmpty {
                PillFlow {
                    ForEach(draft[scope], id: \.self) { tag in
                        EditableLabelPill(name: tag, rename: {
                            name = tag
                            rename = (scope, tag)
                            renaming = true
                        }, remove: { draft[scope].removeAll { $0 == tag } })
                    }
                }
            }
            Divider()
            Button { picker = scope } label: {
                Label(agent ? "Add agent label" : "Add worktree label", systemImage: "plus.circle.fill")
                    .frame(maxWidth: .infinity, minHeight: Tokens.Size.tapTargetIOS, alignment: .leading).contentShape(Rectangle())
            }.disabled(draft[scope].count >= AgentLabelDraft.limit)
        }
        .padding(.horizontal, Tokens.Space.xl).padding(.top, Tokens.Space.xl).padding(.bottom, Tokens.Space.xs)
        .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: Tokens.Radius.lg))
    }

    private func save() {
        guard draft.edit != nil else { dismiss(); return }
        error = nil
        saving = true
        Task {
            defer { saving = false }
            do {
                try await fleet.saveLabels(draft)
                dismiss()
            } catch { self.error = error.localizedDescription }
        }
    }
}

private struct LabelPicker: View {
    @Environment(\.dismiss) private var dismiss
    @Binding var draft: AgentLabelDraft
    let scope: AgentLabelDraft.Scope
    @State private var query = ""
    @State private var picked = Set<String>()

    var body: some View {
        let options = draft.suggestions(for: scope, matching: query)
        let count = draft[scope].count + picked.count
        let full = count >= AgentLabelDraft.limit
        NavigationStack {
            List {
                Section {
                    if let name = AgentLabelDraft.clean(query) {
                        if draft[scope].contains(where: { $0.lowercased() == name.lowercased() }) {
                            Text("Already added").foregroundStyle(.secondary)
                        } else if !options.contains(where: { $0.lowercased() == name.lowercased() }) {
                            Button { commit([name]) } label: {
                                Label("Create “\(name)”", systemImage: "plus.circle.fill")
                            }.disabled(full)
                        }
                    } else if !query.isEmpty {
                        Text("Use 1–24 printable characters.").foregroundStyle(.secondary)
                    }
                } header: {
                    Text("\(count) of \(AgentLabelDraft.limit) · \(scope == .agent ? draft.title : draft.workspace.label)")
                }
                Section("Other labels on \(draft.host)") {
                    if options.isEmpty {
                        Text(query.isEmpty ? "Type a name to create a label." : "No matching labels.").foregroundStyle(.secondary)
                    }
                    ForEach(options, id: \.self) { tag in
                        let selected = picked.contains(tag)
                        Button {
                            if selected { picked.remove(tag) } else { picked.insert(tag) }
                        } label: {
                            HStack(spacing: Tokens.Space.l) {
                                Image(systemName: selected ? "checkmark.circle.fill" : "circle").font(.title2)
                                    .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                                TagPill(tag: tag)
                            }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                        }.disabled(full && !selected).accessibilityAddTraits(selected ? .isSelected : [])
                    }
                }
            }
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Find or create a label")
            .navigationTitle(scope == .agent ? "Add agent label" : "Add worktree label")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Add (\(picked.count))") { commit([]) }.disabled(picked.isEmpty)
                }
            }
        }
    }

    private func commit(_ extra: [String]) {
        draft[scope] += draft.suggestions(for: scope, matching: "").filter(picked.contains) + extra
        dismiss()
    }
}
