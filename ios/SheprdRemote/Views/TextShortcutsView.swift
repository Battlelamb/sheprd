import SheprdRemoteCore
import SwiftUI

/// Settings for the composer's text shortcuts: add, edit, pin, sort, and
/// delete them. Pinned shortcuts stay at the top whatever the sort order.
struct TextShortcutsView: View {
    @Environment(AppModel.self) private var model
    @State private var editing: TextShortcut?

    var body: some View {
        let store = model.shortcuts
        let pinned = store.visible.filter(\.pinned)
        let unpinned = store.visible.filter { !$0.pinned }
        let sortBinding = Binding<ShortcutSort>(
            get: { store.sort },
            set: { store.setSort($0) }
        )
        List {
            if !store.visible.isEmpty {
                Section {
                    Picker("Order", selection: sortBinding) {
                        Text("Most Used").tag(ShortcutSort.mostUsed)
                        Text("Manual").tag(ShortcutSort.manual)
                    }
                    .pickerStyle(.segmented)
                } header: {
                    Text("Order")
                } footer: {
                    Text("Pinned shortcuts always stay at the top.")
                }
            }
            if !pinned.isEmpty {
                Section("Pinned") {
                    ForEach(pinned) { shortcut in
                        row(shortcut, store: store)
                    }
                    .onDelete { store.delete(pinned: true, at: $0) }
                    .onMove { store.move(pinned: true, from: $0, to: $1) }
                    .moveDisabled(store.sort != .manual)
                }
            }
            if !unpinned.isEmpty {
                Section {
                    ForEach(unpinned) { shortcut in
                        row(shortcut, store: store)
                    }
                    .onDelete { store.delete(pinned: false, at: $0) }
                    .onMove { store.move(pinned: false, from: $0, to: $1) }
                    .moveDisabled(store.sort != .manual)
                } header: {
                    if !pinned.isEmpty { Text("Shortcuts") }
                } footer: {
                    Text("Shortcuts appear under + in a chat. One sends at once when the message is empty, or is added to what you are writing. Swipe right to pin or unpin. Your computers keep the same list, so Sheprd and your other devices share it.")
                }
            } else if !pinned.isEmpty {
                Section {
                } footer: {
                    Text("Shortcuts appear under + in a chat. One sends at once when the message is empty, or is added to what you are writing. Swipe right to pin or unpin. Your computers keep the same list, so Sheprd and your other devices share it.")
                }
            }
            if !store.visible.isEmpty && store.missingDefaultsCount > 0 {
                Section {
                    Button {
                        store.addDefaults()
                    } label: {
                        Label("Add Defaults", systemImage: "sparkles")
                    }
                    .disabled(store.isFull)
                } footer: {
                    Text("Add \(store.missingDefaultsCount) built-in Sheprd prompts without changing your existing shortcuts.")
                }
            }
        }
        .overlay {
            if store.visible.isEmpty {
                ContentUnavailableView {
                    Label("No shortcuts", systemImage: "text.bubble")
                } description: {
                    Text("Add text you send often, such as asking the agent to carry on.")
                } actions: {
                    if store.missingDefaultsCount > 0 {
                        Button("Add Defaults") {
                            store.addDefaults()
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(store.isFull)
                    }
                }
            }
        }
        .navigationTitle("Text Shortcuts")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button("Add", systemImage: "plus") { editing = TextShortcut(title: "", text: "") }
                    .disabled(store.isFull)
            }
            if !store.visible.isEmpty {
                ToolbarItem(placement: .topBarTrailing) { EditButton() }
            }
        }
        .sheet(item: $editing) { shortcut in
            ShortcutEditor(shortcut: shortcut, isNew: !store.visible.contains { $0.id == shortcut.id }) { store.save($0) }
        }
    }

    @ViewBuilder
    private func row(_ shortcut: TextShortcut, store: ShortcutStore) -> some View {
        Button {
            editing = shortcut
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    if shortcut.pinned {
                        Image(systemName: "pin.fill")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    Text(shortcut.label).foregroundStyle(.primary)
                }
                Text(shortcut.text).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            }
        }
        .swipeActions(edge: .leading, allowsFullSwipe: true) {
            Button {
                store.togglePin(shortcut.id)
            } label: {
                Label(shortcut.pinned ? "Unpin" : "Pin", systemImage: shortcut.pinned ? "pin.slash" : "pin")
            }
            .tint(.orange)
        }
    }
}

/// One shortcut's title, text, and pin state.
private struct ShortcutEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State var shortcut: TextShortcut
    let isNew: Bool
    let save: (TextShortcut) -> Void

    var body: some View {
        NavigationStack {
            Form {
                Section("Title") {
                    TextField("Shown in the menu", text: $shortcut.title)
                }
                Section {
                    TextField("Sent to the agent", text: $shortcut.text, axis: .vertical)
                        .lineLimit(3...10)
                } header: {
                    Text("Text")
                } footer: {
                    // Shown near the limit, and why Save is off past it.
                    if shortcut.textLength > TextShortcut.maxText * 9 / 10 {
                        Text("\(shortcut.textLength) of \(TextShortcut.maxText) characters")
                            .foregroundStyle(shortcut.isTooLong ? .red : .secondary)
                    }
                }
                Section {
                    Toggle("Pin to top", isOn: $shortcut.pinned)
                } footer: {
                    Text("Pinned shortcuts stay at the top whatever the sort order.")
                }
            }
            .navigationTitle(isNew ? "New Shortcut" : "Edit Shortcut")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel", role: .cancel) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save", role: .confirm) {
                        save(shortcut)
                        dismiss()
                    }
                    .disabled(!shortcut.isUsable)
                }
            }
        }
        .presentationDetents([.medium, .large])
    }
}
