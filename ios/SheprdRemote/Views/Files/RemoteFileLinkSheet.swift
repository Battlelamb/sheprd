import SheprdRemoteCore
import SwiftUI

/// A remote file link tapped in chat, opened immediately in a sheet while
/// the worktree checkout is probed and the file is fetched from the paired computer.
struct RemoteFileLinkRequest: Identifiable, Hashable, Sendable {
    let id = UUID()
    let key: WorkspaceKey
    let branch: String
    let cwd: String
    let relativePath: String?
    let absolutePath: String?
    let startLine: Int?
    let endLine: Int?

    var filename: String {
        let raw = relativePath ?? absolutePath ?? "File"
        return (raw as NSString).lastPathComponent
    }
}

struct RemoteFileLinkSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let request: RemoteFileLinkRequest

    @State private var resolved: (files: CheckoutFiles, path: String)?
    @State private var problem: String?
    @State private var attempt = 0

    var body: some View {
        Group {
            if let resolved, VideoSource.isFile(resolved.path) {
                SharedFileViewer(source: .workspace(resolved.files, resolved.path))
            } else {
                NavigationStack {
                    Group {
                        if let resolved {
                            SourceScreen(
                                files: resolved.files,
                                target: SourceTarget(
                                    path: resolved.path,
                                    line: request.startLine,
                                    expected: nil,
                                    endLine: request.endLine
                                )
                            )
                        } else if let problem {
                            ContentUnavailableView {
                                Label("Couldn’t Open File", systemImage: "doc")
                            } description: {
                                Text(problem)
                            } actions: {
                                Button("Try Again") { attempt += 1 }
                            }
                        } else {
                            ProgressView("Opening file")
                        }
                    }
                    .navigationTitle(request.filename)
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button("Done") { dismiss() }
                        }
                    }
                }
            }
        }
        .task(id: attempt) { await probe() }
    }

    private func probe() async {
        problem = nil
        do {
            let answer = try await model.fleet.worktreeFiles(
                request.key,
                FileQuery(action: .probe, branch: request.branch)
            )
            try Task.checkCancellation()
            let path: String?
            if let abs = request.absolutePath, let root = answer.root {
                path = FileLink.relativeToRoot(abs, root: root)
            } else if let rel = request.relativePath, let root = answer.root {
                path = FileLink.relativeFromCwd(rel, cwd: request.cwd, root: root) ?? rel
            } else {
                path = request.relativePath
            }
            guard let path else { throw FileIssue.denied }
            let files = CheckoutFiles(key: request.key, branch: request.branch, checkout: answer.checkout)
            resolved = (files, path)
        } catch is CancellationError {
        } catch {
            problem = error.localizedDescription
        }
    }
}
