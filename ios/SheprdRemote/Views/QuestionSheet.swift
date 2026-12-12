import SwiftUI
import SheprdRemoteCore

/// Questions A + B: a bottom sheet in thumb reach, as tall as the question,
/// that scrolls, so a long question is never cut short, and grows to full
/// screen when scrolled up.
/// A question the agent asked with choices shows each option's
/// description, takes several picks when the agent allows them, and takes
/// the person's own words; other requests keep their plain options, the
/// "always" ones set apart (`PermissionRequest`).
struct QuestionSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let key: PaneKey
    let permission: Permission
    @State private var chosen: Set<String> = []
    @State private var own = ""
    @FocusState private var typing: Bool
    @State private var fit = SheetFit()
    @State private var file = QuestionFile()
    @State private var choosingFile = false

    var body: some View {
        if let question = permission.question {
            questionBody(question)
                .disabled(file.busy || file.uncertain)
                .interactiveDismissDisabled(file.busy)
                .fileImporter(isPresented: $choosingFile, allowedContentTypes: [.data]) { result in
                    guard let token = question.fileToken else { return }
                    switch result {
                    case let .success(url):
                        chosen.removeAll()
                        stage(url, token: token)
                    case let .failure(error): file.problem = error.localizedDescription
                    }
                }
        } else {
            PermissionRequest(permission: permission, answer: answer)
        }
    }

    private func questionBody(_ question: AskedQuestion) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if let header = question.header {
                    Text(header.uppercased()).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                }
                Text(question.text)
                    .font(.title3.weight(.semibold))
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                choices(question)
            }
            .padding(.horizontal, 24).padding(.top, 28).padding(.bottom, 12)
            .measuring($fit.content)
        }
        .scrollBounceBehavior(.basedOnSize)
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom) { sendBar(question).measuring($fit.bar) }
        .presentationDetents([fit.detent, .large])
        .presentationContentInteraction(.resizes)
        .presentationDragIndicator(.visible)
    }

    // MARK: A question with choices

    @ViewBuilder
    private func choices(_ question: AskedQuestion) -> some View {
        if question.multiple {
            Label("Choose any", systemImage: "checklist").font(.subheadline).foregroundStyle(.secondary)
        }
        ForEach(question.options) { option in
            let on = chosen.contains(option.label) && (question.multiple || ownWords.isEmpty)
            Button { pick(option.label, in: question) } label: {
                HStack(alignment: .top, spacing: 12) {
                    Image(systemName: mark(on: on, multiple: question.multiple)).font(.title3)
                        .foregroundStyle(on ? AnyShapeStyle(.tint) : AnyShapeStyle(.tertiary))
                    VStack(alignment: .leading, spacing: 3) {
                        Text(option.label).font(.body.weight(.medium))
                        if let description = option.description {
                            Text(description).font(.subheadline).foregroundStyle(.secondary)
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                }
                .multilineTextAlignment(.leading)
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(.rect)
                .glassEffect(on ? .regular.tint(.accentColor.opacity(0.25)) : .regular, in: .rect(cornerRadius: 20))
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(on ? .isSelected : [])
        }
        TextField(question.multiple ? "Add your own answer" : "Or answer in your own words", text: $own, axis: .vertical)
            .lineLimit(1...5)
            .focused($typing)
            .padding(14)
            .glassEffect(.regular, in: .rect(cornerRadius: 20))
        if let token = question.fileToken {
            if let url = file.url {
                QuestionFileRow(name: url.lastPathComponent, status: file.status) { file = QuestionFile() }
            }
            if let problem = file.problem { Text(problem).foregroundStyle(Tokens.StatusInk.blocked) }
            HStack {
                Button(file.url == nil ? "Attach file" : "Replace file") { choosingFile = true }
                    .buttonKind(.secondary)
                if file.upload == nil, let url = file.url, !file.busy {
                    Button("Retry upload") { stage(url, token: token) }.buttonKind(.quiet)
                }
            }
            Text("Uploads to this computer for this answer only. Up to 16 MiB.")
                .font(.footnote).foregroundStyle(.secondary)
        }
        if let chat = permission.options.first(where: { $0.kind == .rejectOnce }) {
            Button("Answer in the chat instead") { answer(chat) }
                .font(.subheadline)
                .frame(maxWidth: .infinity)
        }
    }

    private func sendBar(_ question: AskedQuestion) -> some View {
        let answers = question.answers(chosen: chosen, own: own)
        let title = question.multiple && answers.count > 1 ? "Send \(answers.count) answers" : "Send"
        return Button {
            if let token = question.fileToken, let upload = file.upload {
                submitFile(upload, token: token)
            } else if file.url == nil {
                send(answers)
            }
        } label: { Text(title).frame(maxWidth: .infinity) }
            .buttonStyle(.glassProminent).controlSize(.large)
            .tint(Home.AgentStatus.blocked.color)
            .disabled(file.url == nil ? answers.isEmpty : file.upload == nil)
            .padding(.horizontal, 24).padding(.bottom, 8)
    }

    private var ownWords: String { own.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func mark(on: Bool, multiple: Bool) -> String {
        multiple ? (on ? "checkmark.square.fill" : "square") : (on ? "largecircle.fill.circle" : "circle")
    }

    /// One choice replaces the other, and the typed answer, when the
    /// question takes only one.
    private func pick(_ label: String, in question: AskedQuestion) {
        Feedback.shared.touch(.select)
        // A fixed option never inherits the custom answer's file.
        file = QuestionFile()
        if question.multiple {
            if chosen.remove(label) == nil { chosen.insert(label) }
        } else {
            chosen = [label]
            own = ""
            typing = false
        }
    }

    private func stage(_ url: URL, token: UUID) {
        file = QuestionFile(url: url, busy: true)
        Task {
            defer { file.busy = false }
            do {
                let picked = try await TermFile.read(url)
                guard !picked.data.isEmpty else { throw TermFile.Failure.unreadable(picked.name) }
                let pane = key.pane
                let id = permission.id
                file.upload = try await model.fleet.call(key.device) { client, bearer in
                    try await client.uploadAnswerFile(picked.data, name: picked.name, pane: pane,
                                                      permission: id, token: token, bearer: bearer)
                }
            } catch {
                file.problem = "Upload failed. \(error.localizedDescription)"
            }
        }
    }

    private func submitFile(_ upload: String, token: UUID) {
        guard !file.busy, !file.uncertain else { return }
        file.busy = true
        file.problem = nil
        let pane = key.pane
        let command = ChatCommand.answerWithFile(permission: permission.id, token: token, text: ownWords, upload: upload)
        Task {
            defer { file.busy = false }
            do {
                file.problem = try await model.fleet.call(key.device) { client, bearer in
                    try await client.command(command, pane: pane, bearer: bearer)
                }
                if file.problem == nil { dismiss() }
            } catch RemoteError.status(400, _) {
                file.upload = nil
                file.problem = "File unavailable. Retry the upload or replace the file."
            } catch {
                file.uncertain = true
                file.problem = "Answer unconfirmed. Check the chat before answering again."
            }
        }
    }

    private func send(_ answers: [String]) {
        let fleet = model.fleet
        let command = ChatCommand.answerQuestion(permission: permission.id, answers: answers)
        Feedback.shared.touch(.send)
        Task { _ = await fleet.send(command, to: key) }
        dismiss()
    }

    /// The sheet leaves once the answer is allowed; a refused answer
    /// brings the question back, and the sync bar says why.
    private func answer(_ option: PermissionOption) {
        Task {
            guard await OwnerCheck.allows(option) else { return }
            Feedback.shared.touch(.send)
            let fleet = model.fleet
            Task { _ = await fleet.send(.answer(permission: permission.id, option: option.id), to: key) }
            dismiss()
        }
    }
}

private struct QuestionFile {
    var url: URL?
    var busy = false
    var upload: String?
    var problem: String?
    var uncertain = false
    var status: String {
        if busy { return upload == nil ? "Uploading…" : "Sending…" }
        return upload == nil ? "Not uploaded" : "Ready on computer"
    }
}

struct QuestionFileRow: View {
    let name: String
    let status: String
    let remove: () -> Void

    var body: some View {
        HStack(spacing: Tokens.Space.m) {
            Image(systemName: "doc")
            VStack(alignment: .leading) {
                Text(name).lineLimit(2)
                Text(status).font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Button("Remove", action: remove).buttonKind(.quiet)
                .frame(minHeight: Tokens.Size.tapTargetIOS)
        }
    }
}
