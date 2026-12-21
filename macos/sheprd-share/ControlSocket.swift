import AppKit
import Darwin
import Foundation

/// Talks to the running Sheprd app over `~/.local/state/sheprd/app/control.sock`
/// and falls back to the cached `share-catalog.json` / `share-inbox/` when
/// Sheprd is not currently open.
enum SheprdBridge {
    enum Failure: Error, LocalizedError {
        case noStateDir
        case notRunning
        case socket(String)
        case refused(String)
        case imageEncode
        case malformed

        var errorDescription: String? {
            switch self {
            case .noStateDir: "Could not locate Sheprd's state directory."
            case .notRunning: "Sheprd is not running."
            case let .socket(msg): msg
            case let .refused(msg): msg
            case .imageEncode: "Could not encode shared screenshot."
            case .malformed: "Unexpected response from Sheprd."
            }
        }
    }

    /// Real user home directory (outside the App Extension sandbox container).
    static func realHomeDirectory() -> URL? {
        guard let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir else {
            return nil
        }
        return URL(fileURLWithPath: String(cString: dir), isDirectory: true)
    }

    static func stateDirectory() -> URL? {
        guard let root = realHomeDirectory()?.appendingPathComponent(".local/state", isDirectory: true)
        else { return nil }
        // The old folder holds the state until Sheprd has moved it. The
        // sandbox allows looking at the catalog, not at the folder.
        let current = root.appendingPathComponent("sheprd/app", isDirectory: true)
        let legacy = root.appendingPathComponent("herdr/gpui", isDirectory: true)
        let moved = FileManager.default.fileExists(
            atPath: current.appendingPathComponent("share-catalog.json").path
        )
        let waiting = FileManager.default.fileExists(
            atPath: legacy.appendingPathComponent("share-catalog.json").path
        )
        return !moved && waiting ? legacy : current
    }

    /// Loads the last cached catalog written by Sheprd (<5ms, works offline).
    static func loadCachedCatalog() -> ShareCatalog? {
        guard let url = stateDirectory()?.appendingPathComponent("share-catalog.json"),
              let data = try? Data(contentsOf: url)
        else { return nil }
        return try? JSONDecoder().decode(ShareCatalog.self, from: data)
    }

    /// Fetches the live catalog from the running Sheprd over `control.sock`.
    static func fetchLiveCatalog() async throws -> ShareCatalog {
        try await Task.detached(priority: .userInitiated) {
            let payload = ControlCall(method: "share", caller: ControlCaller(), op: CatalogOp(op: "catalog"))
            let data = try send(payload, timeoutSeconds: 5)
            let response = try JSONDecoder().decode(ControlResponse.self, from: data)
            if response.status == "error" {
                throw Failure.refused(response.message ?? "Sheprd refused the request.")
            }
            guard response.status == "share", let catalog = response.reply?.catalog else {
                throw Failure.malformed
            }
            return catalog
        }.value
    }

    /// Writes `images` as bounded PNG/JPEG files into `~/.local/state/sheprd/app/share-uploads/` (0600)
    /// off the main thread and returns their absolute paths.
    static func stageImages(_ images: [NSImage]) async throws -> [String] {
        guard !images.isEmpty else { return [] }
        // Snapshot raw TIFF representations before hopping off the main actor.
        let tiffs: [Data] = images.prefix(4).compactMap(\.tiffRepresentation)
        if tiffs.isEmpty {
            throw Failure.imageEncode
        }
        return try await Task.detached(priority: .userInitiated) {
            guard let stateDir = stateDirectory() else { throw Failure.noStateDir }
            let uploadsDir = stateDir.appendingPathComponent("share-uploads", isDirectory: true)
            try FileManager.default.createDirectory(
                at: uploadsDir,
                withIntermediateDirectories: true,
                attributes: [.posixPermissions: 0o700]
            )
            var paths: [String] = []
            for tiff in tiffs {
                guard let encoded = encodeBoundedImage(fromTIFF: tiff) else { continue }
                let fileURL = uploadsDir.appendingPathComponent("\(UUID().uuidString.lowercased()).\(encoded.ext)")
                try encoded.data.write(to: fileURL, options: .atomic)
                try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: fileURL.path)
                paths.append(fileURL.path)
            }
            if paths.isEmpty {
                throw Failure.imageEncode
            }
            return paths
        }.value
    }

    /// Dispatches `request` directly to the running Sheprd, or stages it into
    /// `share-inbox/` and launches Sheprd when it is closed.
    static func dispatch(_ request: DispatchRequest) async throws -> String {
        try await Task.detached(priority: .userInitiated) {
            let op = DispatchOp(op: "dispatch", request: request)
            let payload = ControlCall(method: "share", caller: ControlCaller(), op: op)
            do {
                let data = try send(payload, timeoutSeconds: 125)
                let response = try JSONDecoder().decode(ControlResponse.self, from: data)
                if response.status == "error" {
                    throw Failure.refused(response.message ?? "Sheprd refused the request.")
                }
                return response.reply?.message ?? "Dispatched to Sheprd"
            } catch Failure.notRunning {
                try stageOfflineInbox(request)
                launchHostApp()
                return "Queued for Sheprd and launching app…"
            }
        }.value
    }

    private static func stageOfflineInbox(_ request: DispatchRequest) throws {
        guard let stateDir = stateDirectory() else { throw Failure.noStateDir }
        let inboxDir = stateDir.appendingPathComponent("share-inbox", isDirectory: true)
        try FileManager.default.createDirectory(
            at: inboxDir,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        let data = try JSONEncoder().encode(request)
        let fileURL = inboxDir.appendingPathComponent("\(UUID().uuidString.lowercased()).json")
        try data.write(to: fileURL, options: .atomic)
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: fileURL.path)
    }

    private static func launchHostApp() {
        // Locate enclosing Sheprd.app (Contents/PlugIns/SheprdShare.appex -> ../../..)
        let appURL = Bundle.main.bundleURL
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        if appURL.pathExtension == "app" {
            let config = NSWorkspace.OpenConfiguration()
            config.activates = true
            NSWorkspace.shared.openApplication(at: appURL, configuration: config)
        }
    }

    /// Encodes a screenshot under the desktop server's 16 MiB cap: lossless PNG
    /// when it fits, falling back to high-quality JPEG for very large Retina captures.
    private static func encodeBoundedImage(fromTIFF tiff: Data) -> (data: Data, ext: String)? {
        let maxBytes = 15 * 1024 * 1024
        guard let bitmap = NSBitmapImageRep(data: tiff) else { return nil }
        if let png = bitmap.representation(using: .png, properties: [:]), png.count <= maxBytes {
            return (png, "png")
        }
        for quality in [0.9, 0.78, 0.65, 0.5] {
            if let jpeg = bitmap.representation(using: .jpeg, properties: [.compressionFactor: quality]),
               jpeg.count <= maxBytes {
                return (jpeg, "jpg")
            }
        }
        return nil
    }

    // MARK: - Unix Domain Socket Transport

    private static func send<T: Encodable>(_ payload: T, timeoutSeconds: Int) throws -> Data {
        guard let socketURL = stateDirectory()?.appendingPathComponent("control.sock") else {
            throw Failure.noStateDir
        }
        let path = socketURL.path
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw Failure.socket("Could not open Unix socket.")
        }
        defer { Darwin.close(fd) }

        var tv = timeval(tv_sec: timeoutSeconds, tv_usec: 0)
        _ = withUnsafePointer(to: &tv) { ptr in
            setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, ptr, socklen_t(MemoryLayout<timeval>.size))
        }
        var writeTv = timeval(tv_sec: 5, tv_usec: 0)
        _ = withUnsafePointer(to: &writeTv) { ptr in
            setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, ptr, socklen_t(MemoryLayout<timeval>.size))
        }

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(path.utf8CString)
        let capacity = MemoryLayout.size(ofValue: addr.sun_path)
        guard pathBytes.count <= capacity else {
            throw Failure.socket("Control socket path too long.")
        }
        withUnsafeMutableBytes(of: &addr.sun_path) { raw in
            for (index, byte) in pathBytes.enumerated() {
                raw[index] = UInt8(bitPattern: byte)
            }
        }

        let connected = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                Darwin.connect(fd, sockPtr, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connected == 0 else {
            if errno == ENOENT || errno == ECONNREFUSED {
                throw Failure.notRunning
            }
            throw Failure.socket("Could not connect to Sheprd (errno \(errno)).")
        }

        var encoded = try JSONEncoder().encode(payload)
        encoded.append(0x0A) // newline-delimited JSON
        try encoded.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            var sent = 0
            while sent < raw.count {
                let n = Darwin.write(fd, base.advanced(by: sent), raw.count - sent)
                if n < 0 {
                    if errno == EINTR { continue }
                    throw Failure.socket("Failed sending request to Sheprd.")
                }
                if n == 0 {
                    throw Failure.socket("Connection closed while sending to Sheprd.")
                }
                sent += n
            }
        }

        var response = Data()
        var buffer = [UInt8](repeating: 0, count: 8192)
        let maxResponseBytes = 4 * 1024 * 1024
        while response.count < maxResponseBytes {
            let n = Darwin.read(fd, &buffer, buffer.count)
            if n < 0 {
                if errno == EINTR { continue }
                throw Failure.socket("Timed out waiting for Sheprd.")
            }
            if n == 0 { break }
            response.append(buffer, count: n)
            if response.contains(0x0A) { break }
        }
        if let newline = response.firstIndex(of: 0x0A) {
            response = response[..<newline]
        }
        guard !response.isEmpty else {
            throw Failure.malformed
        }
        return response
    }
}

// MARK: - Wire Envelopes

private struct ControlCaller: Encodable {
    let pane_id: String? = nil
    let workspace_id: String? = nil
    let daemon_socket: String? = nil
}

private struct ControlCall<Op: Encodable>: Encodable {
    let method: String
    let caller: ControlCaller
    let op: Op
}

private struct CatalogOp: Encodable {
    let op: String
}

private struct DispatchOp: Encodable {
    let op: String
    let request: DispatchRequest

    enum CodingKeys: String, CodingKey {
        case op, target, prompt, attachments, focus
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(op, forKey: .op)
        try c.encode(request.target, forKey: .target)
        try c.encode(request.prompt, forKey: .prompt)
        try c.encode(request.attachments, forKey: .attachments)
        try c.encode(request.focus, forKey: .focus)
    }
}

private struct ControlResponse: Decodable {
    let status: String
    let message: String?
    let reply: ShareReply?
}

private struct ShareReply: Decodable {
    let kind: String
    let catalog: ShareCatalog?
    let message: String?
}
