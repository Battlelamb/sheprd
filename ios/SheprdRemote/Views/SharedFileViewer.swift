import AVKit
import Combine
import QuickLook
import SheprdRemoteCore
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Own the downloaded copy for exactly as long as the viewer needs it.
final class PreviewFile: Sendable {
    let url: URL

    init(temporary: URL, filename: String) throws {
        let fs = FileManager.default
        let dir = fs.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try fs.createDirectory(at: dir, withIntermediateDirectories: false)
        url = dir.appendingPathComponent(filename)
        do {
            try fs.moveItem(at: temporary, to: url)
        } catch {
            try? fs.removeItem(at: dir)
            throw error
        }
    }

    deinit { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
}

struct SharedFileViewer: View {
    enum Source: Sendable {
        case shared(SharedFileLink, String)
        case workspace(CheckoutFiles, String)
        case web(URL)

        var title: Text {
            #if APP_INSTALL
            if installsApp { return Text("Install App") }
            #endif
            return Text(verbatim: filename)
        }

        #if APP_INSTALL
        /// Whether this is an app to install rather than a file to preview.
        var installsApp: Bool {
            if case let .shared(file, _) = self { file.isApp } else { false }
        }
        #endif

        var filename: String {
            switch self {
            case let .shared(file, _): file.filename
            case let .workspace(_, path): (path as NSString).lastPathComponent
            case let .web(url): url.lastPathComponent
            }
        }
    }

    let source: Source
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var download: PreviewFile?
    @State private var textPreview: TextFile.Decoded?
    @State private var copied = false
    @State private var problem: String?
    @State private var attempt = 0

    var body: some View {
        NavigationStack {
            Group {
                #if APP_INSTALL
                if case let .shared(file, device) = source, source.installsApp {
                    AppInstallView(file: file, device: device)
                } else {
                    preview
                }
                #else
                preview
                #endif
            }
            .navigationTitle(source.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Done") { dismiss() } }
                if case let .web(url) = source {
                    ToolbarItem(placement: .primaryAction) { ShareLink(item: url) }
                } else if let download {
                    if case let .ready(text) = textPreview {
                        ToolbarItem(placement: .primaryAction) {
                            Button(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc") {
                                UIPasteboard.general.string = text
                                copied = true
                                Feedback.shared.touch(.tap)
                                Task {
                                    try? await Task.sleep(for: .seconds(2))
                                    copied = false
                                }
                            }
                        }
                    }
                    ToolbarItem(placement: .primaryAction) { ShareLink(item: download.url) }
                }
            }
        }
        .task(id: attempt) {
            problem = nil
            textPreview = nil
            do {
                let copy: PreviewFile
                switch source {
                case .web: return
                case let .shared(file, device):
                    #if APP_INSTALL
                    guard !source.installsApp else { return }
                    #endif
                    copy = try await model.fleet.call(device) { client, token in
                        let url = try await client.download(file, bearer: token)
                        defer { try? FileManager.default.removeItem(at: url) }
                        return try PreviewFile(temporary: url, filename: file.filename)
                    }
                case let .workspace(files, path):
                    let name = source.filename
                    copy = try await model.fleet.call(files.key.device) { client, token in
                        let url = try await client.workspaceVideo(files.key.workspace, query: files.query(.video, path), bearer: token)
                        defer { try? FileManager.default.removeItem(at: url) }
                        return try PreviewFile(temporary: url, filename: name)
                    }
                }
                let decoded = TextFile.isTextFile(source.filename) ? await TextFilePreview.load(copy.url) : nil
                try Task.checkCancellation()
                textPreview = decoded
                download = copy
            } catch {
                if !Task.isCancelled { problem = error.localizedDescription }
            }
        }
    }

    @ViewBuilder private var preview: some View {
        if case let .web(url) = source {
            MoviePreview(url: url)
        } else if let download {
            if VideoSource.isFile(source.filename) || UTType(filenameExtension: download.url.pathExtension)?.conforms(to: .movie) == true {
                MoviePreview(url: download.url)
            } else if case let .ready(text) = textPreview {
                TextFilePreview(text: text, filename: source.filename)
            } else if FilePreview.canShow(download) {
                FilePreview(file: download)
            } else {
                ContentUnavailableView("Preview Unavailable", systemImage: "doc",
                                       description: Text("Use Share to save or open this file."))
            }
        } else if let problem {
            ContentUnavailableView {
                Label("Couldn’t Open File", systemImage: "doc")
            } description: {
                Text(problem)
            } actions: {
                Button("Try Again") { attempt += 1 }
            }
        } else {
            ProgressView("Downloading file…")
        }
    }
}

struct MoviePreview: View {
    let url: URL
    @State private var item: AVPlayerItem?
    @State private var status = AVPlayerItem.Status.unknown
    @State private var browser = false

    var body: some View {
        Group {
            if status == .failed {
                ContentUnavailableView {
                    Label("Couldn’t Play Video", systemImage: "film")
                } description: {
                    Text(item?.error?.localizedDescription ?? "This video may use an unsupported format.")
                } actions: {
                    if url.isFileURL {
                        ShareLink(item: url)
                    } else {
                        Button("Open in Browser") { browser = true }
                    }
                }
            } else if let item {
                MovieController(item: item)
                    .id(ObjectIdentifier(item))
                    .onReceive(item.publisher(for: \.status).receive(on: RunLoop.main)) { status = $0 }
                    .overlay {
                        if status == .unknown { ProgressView("Loading video…").tint(.white).foregroundStyle(.white) }
                    }
            } else {
                ProgressView("Loading video…")
            }
        }
        .sheet(isPresented: $browser) { LinkBrowser(url: url) }
        .task(id: url) {
            guard (item?.asset as? AVURLAsset)?.url != url else { return }
            status = .unknown
            item = AVPlayerItem(url: url)
        }
    }
}

private struct MovieController: UIViewControllerRepresentable {
    let item: AVPlayerItem

    func makeUIViewController(context: Context) -> AVPlayerViewController {
        let controller = AVPlayerViewController()
        controller.player = AVPlayer(playerItem: item)
        controller.player?.play()
        return controller
    }

    func updateUIViewController(_ controller: AVPlayerViewController, context: Context) {}

    static func dismantleUIViewController(_ controller: AVPlayerViewController, coordinator: ()) {
        controller.player?.pause()
        controller.player?.replaceCurrentItem(with: nil)
        controller.player = nil
    }
}

struct FilePreview: UIViewControllerRepresentable {
    let file: PreviewFile

    static func canShow(_ file: PreviewFile) -> Bool { QLPreviewController.canPreview(file.url as NSURL) }

    func makeCoordinator() -> Source { Source(file: file) }
    func makeUIViewController(context: Context) -> QLPreviewController {
        let controller = QLPreviewController()
        controller.dataSource = context.coordinator
        return controller
    }
    func updateUIViewController(_ controller: QLPreviewController, context: Context) {}

    final class Source: NSObject, QLPreviewControllerDataSource {
        let file: PreviewFile
        init(file: PreviewFile) { self.file = file }
        func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }
        func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> any QLPreviewItem {
            file.url as NSURL
        }
    }
}
