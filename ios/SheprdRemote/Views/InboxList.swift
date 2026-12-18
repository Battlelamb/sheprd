import SheprdRemoteCore
import SwiftUI

fileprivate struct Selection: Hashable {
    let key: PaneKey
    let state: ChatInbox?
    let lastReply: UInt64?
}

extension ChatItem {
    fileprivate var selection: Selection { Selection(key: key, state: chat.summary?.inbox, lastReply: chat.summary?.lastTurnEndedMs) }
    var inboxFolder: ChatInbox.Folder { needsYou ? .active : chat.summary?.inbox?.folder ?? .active }

    func allows(_ action: InboxAction) -> Bool {
        let state = chat.summary?.inbox
        switch action {
        case .mutePush: return state?.pushEnabled == true
        case .unmutePush: return state?.pushEnabled == false
        case .favorite: return chat.favorite != true
        case .unfavorite: return chat.favorite == true
        case .read: return unread
        case .unread: return !unread
        case .wake: return inboxFolder != .active
        case .undo: return state != nil
        case .snooze, .settle:
            guard let state, !needsYou, !state.scheduled, inboxFolder == .active,
                  let standing = chat.summary?.standing, standing == .idle || standing == .working else { return false }
            return action == .snooze || (!working && !drafted && !state.limited)
        }
    }
}

extension Fleet {
    func updateInbox(_ key: PaneKey, edit: ChatInbox.Edit) async throws -> ChatInbox {
        try await call(key.device) { client, token in
            try await client.send("POST", "/api/v2/chat/\(RemoteClient.segment(key.pane))/inbox", body: edit, bearer: token)
        }
    }
}

struct InboxSheet: Identifiable {
    let id = UUID()
    let folder: ChatInbox.Folder
    var first: PaneKey?
}

private enum InboxError: LocalizedError {
    case changed
    var errorDescription: String? { "Chat changed. Select it again." }
}

private struct InboxJob {
    let item: ChatItem
    let action: InboxAction
    var edit: ChatInbox.Edit?
    var reversing = false
}

struct InboxList: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let request: InboxSheet
    let sort: AgentSort
    let unreadOnly: Bool
    @State private var selected: Set<Selection> = []
    @State private var picking = false
    @State private var failed: [InboxJob] = []
    @State private var undo: [InboxJob] = []
    @State private var messages: [String] = []
    @State private var progress: String?
    @State private var outcome: String?
    @State private var search = ""

    private var sections: [AgentSort.Section<HomeRow>] {
        let listed = model.agentListFilter()
        let chats = model.fleet.chatItems.filter {
            $0.inboxFolder == request.folder && listed($0.computer, $0.workspace, $0.chat.labels)
                && (request.folder != .active || !unreadOnly || $0.unread)
                && (search.isEmpty || [$0.chat.title, $0.workspace.label, $0.computer.name].contains { $0.localizedCaseInsensitiveContains(search) })
        }
        return HomeRow.sections(sort, chats: chats, agents: []).filter {
            request.folder != .active || !model.collapsed.home.devices.contains(ChatList.key($0, sort: sort))
        }
    }

    var body: some View {
        let groups = sections
        let visible = groups.flatMap(\.items).compactMap { row -> ChatItem? in
            if case let .chat(item) = row, !item.needsYou { return item }
            return nil
        }
        let chosen = visible.filter { selected.contains($0.selection) }
        NavigationStack {
            List {
                if !messages.isEmpty {
                    Section("Review changes") {
                        ForEach(messages.indices, id: \.self) { Text(messages[$0]) }
                        Button("Retry failed only (\(failed.count))") { run(failed, retry: true) }
                    }
                }
                ForEach(groups) { group in
                    Section(group.title) {
                        ForEach(group.items) { row in
                            if case let .chat(item) = row { itemRow(item) }
                        }
                    }
                }
                if groups.isEmpty { Text("No matching chats").foregroundStyle(.secondary) }
            }
            .searchable(text: $search)
            .navigationTitle(chosen.isEmpty ? request.folder.rawValue : "\(chosen.count) selected")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Done") { dismiss() } }
                ToolbarItem(placement: .primaryAction) {
                    Button(!chosen.isEmpty && chosen.count == visible.count ? "Deselect" : "Select visible") {
                        selected = chosen.count == visible.count ? [] : Set(visible.map(\.selection))
                    }
                }
            }
            .safeAreaInset(edge: .bottom) {
                VStack {
                    if let progress { ToastCapsule(lead: .progress, title: progress, compact: true) }
                    else if let outcome {
                        ToastCapsule(
                            lead: .symbol(
                                messages.isEmpty ? "checkmark" : "exclamationmark.triangle",
                                messages.isEmpty ? Tokens.Status.idle : Tokens.Tone.held
                            ),
                            title: outcome,
                            compact: undo.isEmpty,
                            action: undo.isEmpty ? nil : SurfaceAction(label: "Undo") { run(undo) },
                            tap: { self.outcome = nil }
                        )
                    }
                    if !chosen.isEmpty {
                        InboxSelectionBar(snooze: chosen.count { $0.allows(.snooze) }, settle: chosen.count { $0.allows(.settle) },
                                          read: chosen.count { $0.unread }, wake: chosen.count { $0.allows(.wake) },
                                          reopen: request.folder == .settled,
                                          mute: chosen.count { $0.allows(.mutePush) },
                                          unmute: chosen.count { $0.allows(.unmutePush) }) { action in
                            if action == .snooze { picking = true } else { submit(action, chosen) }
                        }
                    }
                }
            }
            .disabled(progress != nil)
            .interactiveDismissDisabled(progress != nil)
            .sheet(isPresented: $picking) {
                SnoozeTime { date in submit(.snooze, chosen, date: date) }
            }
            .onAppear {
                if let first = visible.first(where: { $0.key == request.first }) { selected.insert(first.selection) }
            }
        }
    }

    private func itemRow(_ item: ChatItem) -> some View {
        Button {
            if item.needsYou {
                dismiss()
                model.pendingRoute = .chat(item.key, title: item.chat.title)
            } else if !selected.insert(item.selection).inserted { selected.remove(item.selection) }
        } label: {
            HStack {
                VStack(alignment: .leading) {
                    ChatRowLabel(item: item)
                    if item.chat.summary?.inbox?.pushEnabled == false {
                        Label("Push notifications muted", systemImage: "bell.slash").font(.caption).foregroundStyle(.secondary)
                    }
                    if let ms = item.chat.summary?.inbox?.untilMs {
                        Text(Date(timeIntervalSince1970: Double(ms) / 1000), style: .date).font(.caption)
                        Text(Date(timeIntervalSince1970: Double(ms) / 1000), style: .time).font(.caption)
                    }
                }
                Spacer()
                Image(systemName: item.needsYou ? "chevron.right" : selected.contains(item.selection) ? "checkmark.circle.fill" : "circle")
                    .foregroundStyle(Color.accentColor)
            }.contentShape(.rect)
        }.buttonStyle(.plain)
        .accessibilityAddTraits(selected.contains(item.selection) ? .isSelected : [])
    }

    private func submit(_ action: InboxAction, _ items: [ChatItem], date: Date? = nil) {
        let jobs = items.filter { $0.allows(action) }.map { item in
            InboxJob(item: item, action: action, edit: ChatInbox.Action(rawValue: action.rawValue).flatMap { item.chat.summary?.inbox?.edit($0, date: date) })
        }
        run(jobs)
    }

    private func run(_ jobs: [InboxJob], retry: Bool = false) {
        guard progress == nil else { return }
        progress = "Updating \(jobs.count) chats"
        failed = []
        messages = []
        if !retry { undo = [] }
        Task {
            defer { progress = nil }
            for (index, job) in jobs.enumerated() {
                let item = job.item
                let key = item.key
                progress = "\(item.computer.name) · \(index + 1) of \(jobs.count)"
                do {
                    let fleet = model.fleet
                    guard let current = fleet.chatItems.first(where: { $0.key == key }),
                          current.chat.summary?.inbox?.session == item.chat.summary?.inbox?.session else {
                        throw InboxError.changed
                    }
                    guard job.edit != nil || (current.selection == item.selection && !current.needsYou && current.allows(job.action)) else {
                        throw InboxError.changed
                    }
                    if let edit = job.edit {
                        let result = try await fleet.updateInbox(key, edit: edit)
                        if job.action != .undo, result.session == edit.session, result.revision == edit.revision + 1 {
                            let inverse: ChatInbox.Action = switch job.action {
                            case .mutePush: .unmutePush
                            case .unmutePush: .mutePush
                            default: .undo
                            }
                            undo.append(InboxJob(item: item, action: .undo, edit: result.edit(inverse)))
                        }
                    } else if job.action == .read || job.action == .unread {
                        try await fleet.setRead(job.action == .read, for: [key])
                        if !job.reversing {
                            undo.append(InboxJob(item: item, action: job.action == .read ? .unread : .read, reversing: true))
                        }
                    } else {
                        try await fleet.setFavorite(job.action == .favorite, for: key)
                        if !job.reversing {
                            undo.append(InboxJob(item: item, action: job.action == .favorite ? .unfavorite : .favorite, reversing: true))
                        }
                    }
                    selected = selected.filter { $0.key != key }
                } catch {
                    failed.append(job)
                    messages.append("\(item.computer.name) · \(item.chat.title) — \(error.localizedDescription)")
                }
            }
            outcome = jobs.isEmpty ? "No eligible chats" : "\(jobs.count - failed.count) of \(jobs.count) updated"
        }
    }
}

private struct SnoozeTime: View {
    @Environment(\.dismiss) private var dismiss
    @State private var date = Date.now.addingTimeInterval(3600)
    @State private var duration = false
    @State private var minutes = 60
    let apply: (Date) -> Void

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Button("In one hour") { duration = false; date = .now.addingTimeInterval(3600) }
                    Button("This afternoon") { duration = false; date = Calendar.current.date(bySettingHour: 14, minute: 0, second: 0, of: .now) ?? date }
                        .disabled(Calendar.current.component(.hour, from: .now) >= 14)
                    Button("Tomorrow at 9 AM") {
                        duration = false
                        date = Calendar.current.nextDate(after: .now, matching: DateComponents(hour: 9), matchingPolicy: .nextTime) ?? date
                        if Calendar.current.isDateInToday(date) { date = Calendar.current.date(byAdding: .day, value: 1, to: date) ?? date }
                    }
                    Toggle("Custom duration", isOn: $duration)
                    if duration { Stepper("\(minutes) minutes", value: $minutes, in: 1...525600) }
                    else { DatePicker("Custom date", selection: $date, in: Date.now...) }
                } footer: {
                    Text("Work continues. An approval, question, error or new message brings the chat back early.")
                }
                let end = duration ? Date.now.addingTimeInterval(Double(minutes * 60)) : date
                Button("Snooze until \(end.formatted()) \(TimeZone.current.abbreviation() ?? "")") { dismiss(); apply(end) }
                    .disabled(end <= .now)
            }
            .navigationTitle("Snooze")
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}
