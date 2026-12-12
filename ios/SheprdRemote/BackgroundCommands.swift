import Foundation
import SheprdRemoteCore

/// Sends a chat command while the app is not in front: from a
/// notification's action or a Live Activity's button. Live links are
/// closed then, so it signs in afresh at whichever of the computer's
/// addresses answers first.
enum BackgroundCommands {
    enum Failure: Error, LocalizedError {
        case unknownComputer
        case rejected(String)
        case notWaiting

        var errorDescription: String? {
            switch self {
            case .unknownComputer: "This phone is not paired with that computer."
            case let .rejected(reason): reason
            case .notWaiting: "That question is no longer waiting on this chat."
            }
        }
    }

    /// `computer` is the CA fingerprint of the computer whose key opened
    /// the notification.
    static func send(_ command: ChatCommand, computer fingerprint: String, pane: String) async throws {
        let session = try await signIn(fingerprint)
        if let rejected = try await session.client.command(command, pane: pane, bearer: session.token) {
            throw Failure.rejected(rejected)
        }
    }

    /// An answer from a Live Activity's button. Any paired computer can
    /// start an activity naming another computer's chat, so the answer goes
    /// only when that chat still waits on the question the activity showed.
    static func answerFromActivity(
        computer fingerprint: String,
        pane: String,
        permission: PermissionId,
        option: ChatActivityState.Option,
        question: String
    ) async throws {
        let session = try await signIn(fingerprint)
        let chat = try await session.client.chat(pane, bearer: session.token)
        guard ActivityAnswer.matches(question: question, permission: permission, option: option, in: chat.transcript) else {
            throw Failure.notWaiting
        }
        let command = ChatCommand.answer(permission: permission, option: option.id)
        if let rejected = try await session.client.command(command, pane: pane, bearer: session.token) {
            throw Failure.rejected(rejected)
        }
    }

    /// A prompt with pictures, from the share extension: each picture is
    /// uploaded first, then the prompt names them.
    static func sendPrompt(_ text: String, pictures: [Data], computer fingerprint: String, pane: String) async throws {
        let session = try await signIn(fingerprint)
        var ids: [String] = []
        for picture in pictures {
            ids.append(try await session.client.upload(picture, pane: pane, bearer: session.token))
        }
        let command = ChatCommand.prompt(text: text, attachments: ids)
        if let rejected = try await session.client.command(command, pane: pane, bearer: session.token) {
            throw Failure.rejected(rejected)
        }
    }

    /// Starts a workspace from `build`, which reads what the computer
    /// offers: from Siri or Shortcuts, with the app's links closed.
    static func createWorkspace(computer fingerprint: String, _ build: @Sendable (NewOptions) throws -> NewWorkspaceRequest) async throws -> Created {
        let session = try await signIn(fingerprint)
        let options = try await session.client.newOptions(bearer: session.token)
        return try await session.client.createWorkspace(build(options), bearer: session.token)
    }

    /// Fetches `GET /api/v2/new` for a paired computer while the app is not in front
    /// (used by the Share Extension to list projects, providers, models, and modes).
    static func newOptions(computer fingerprint: String) async throws -> NewOptions {
        let session = try await signIn(fingerprint)
        return try await session.client.newOptions(bearer: session.token)
    }

    static func newSources(computer fingerprint: String, cwd: String) async throws -> NewSources? {
        let session = try await signIn(fingerprint)
        return try await session.client.newSources(cwd: cwd, bearer: session.token)
    }

    /// Fetches `GET /api/v2/home` for a paired computer while the app is not in front
    /// (used by the Share Extension to list existing worktrees and PR numbers).
    static func home(computer fingerprint: String) async throws -> Home {
        let session = try await signIn(fingerprint)
        return try await session.client.home(bearer: session.token)
    }

    /// Uploads shared screenshots via `POST /api/v2/uploads` and starts a new
    /// ACP chat inside an existing worktree (`POST /api/v2/workspaces/{id}/chats`).
    static func startChatInWorktreeFromShare(
        _ request: NewChatRequest,
        workspace: String,
        pictures: [Data],
        computer fingerprint: String
    ) async throws {
        let session = try await signIn(fingerprint)
        var uploadIds: [String] = []
        for picture in pictures {
            uploadIds.append(try await session.client.uploadImage(picture, bearer: session.token))
        }
        var built = request
        if !uploadIds.isEmpty {
            built.attachments = uploadIds
        }
        let expectsPrompt = !built.prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !uploadIds.isEmpty
        let created = try await session.client.startChat(built, workspace: workspace, bearer: session.token)
        if expectsPrompt && !created.prompted {
            throw Failure.rejected(
                "Chat opened in the worktree, but the agent did not receive the prompt or settings. Open it in Sheprd to retry."
            )
        }
    }

    /// Uploads shared screenshots via `POST /api/v2/uploads`, starts a new
    /// worktree + ACP chat (`POST /api/v2/creations`, falling back to
    /// `POST /api/v2/workspaces` on older computers), and waits until creation
    /// finishes and the initial prompt/attachments are actually delivered.
    static func startWorktreeFromShare(
        _ request: NewWorkspaceRequest,
        choices: RecentWorkspace.Made,
        pictures: [Data],
        computer fingerprint: String,
        onStep: (@Sendable (CreationStep) -> Void)? = nil
    ) async throws {
        let session = try await signIn(fingerprint)
        var uploadIds: [String] = []
        for picture in pictures {
            uploadIds.append(try await session.client.uploadImage(picture, bearer: session.token))
        }
        var built = request
        if !uploadIds.isEmpty {
            built.attachments = uploadIds
        }
        let expectsPrompt = !built.prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !uploadIds.isEmpty
        let created: Created
        do {
            let accepted = try await session.client.startCreation(built, bearer: session.token)
            onStep?(accepted.step)
            created = try await awaitCreation(
                id: accepted.id,
                timeout: built.shareCreationTimeout,
                client: session.client,
                bearer: session.token,
                onStep: onStep
            )
        } catch RemoteError.status(404, _) {
            created = try await session.client.createWorkspace(built, bearer: session.token)
        }
        // Creation succeeded even if first-prompt delivery failed. A failure
        // to sync preferences must never invite a duplicate worktree.
        var made = choices
        made.workspace.updatedMs = UInt64(max(Date.now.timeIntervalSince1970, 0) * 1000)
        ShareOptionsCache.recentWorkspace = made
        if let kept = try? await session.client.madeWorkspace(made.workspace, bearer: session.token),
           ShareOptionsCache.recentWorkspace == made {
            made.workspace.updatedMs = kept.updatedMs
            ShareOptionsCache.recentWorkspace = made
        }
        if expectsPrompt && !created.prompted {
            throw Failure.rejected(
                "Worktree was created, but the agent did not receive the prompt or settings. Open it in Sheprd to retry."
            )
        }
    }

    private static func awaitCreation(
        id: String,
        timeout: Duration,
        client: RemoteClient,
        bearer: String,
        onStep: (@Sendable (CreationStep) -> Void)?
    ) async throws -> Created {
        let deadline = ContinuousClock.now + timeout
        var lastStep: CreationStep?
        while ContinuousClock.now < deadline {
            try Task.checkCancellation()
            let status = try await client.creation(id, bearer: bearer)
            if status.step != lastStep {
                lastStep = status.step
                onStep?(status.step)
            }
            switch status.step {
            case .done:
                guard let created = status.created else {
                    throw Failure.rejected("Worktree creation finished without returning workspace details.")
                }
                return created
            case .failed:
                throw Failure.rejected(status.error ?? "Worktree creation failed.")
            case .fetching, .checkingOut, .opening, .startingChat, .working:
                try await Task.sleep(for: .milliseconds(500))
            }
        }
        throw Failure.rejected("Timed out waiting for the worktree and agent to start.")
    }

    private static func signIn(_ fingerprint: String) async throws -> (client: RemoteClient, token: String) {
        let computers = try ComputerStore.load()
        guard let wanted = Fingerprint(fingerprint),
              let computer = computers.first(where: { $0.fingerprint == wanted })
        else { throw Failure.unknownComputer }
        return try await Sessions().session(for: computer)
    }
}
