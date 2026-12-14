import CryptoKit
import Foundation
import MoonKit
import Synchronization

/// For a self-contained main.luau whose view depends only on its source.
/// Run it once, before binding any user data. Store only the host's typed
/// layout, never bytecode, a VM, or a populated view. Stateful or provider-
/// driven screens must use a regular Workspace instead.
final class MoonTemplateCache<Layout: Codable & Sendable>: Sendable {
    private struct Record: Codable {
        let digest: Data
        let layout: Layout
    }

    let screen: String
    let folder: URL
    private let schema: Int
    private var key: String { "moonTemplate.\(screen)" }
    private let prepared = Mutex<Layout?>(nil)

    /// Bump schema when the host changes its interpretation of a node.
    init(screen: String, schema: Int) {
        self.screen = screen
        self.schema = schema
        folder = Bundle.main.bundleURL.appending(path: "Luau/\(screen)")
    }

    /// No lock is held while reading the file or decoding. If the first
    /// screen beats the prefetch, it can load the same immutable plan.
    func prefetch() {
        DispatchQueue.global(qos: .userInitiated).async { [self] in
            _ = read(defaults: .standard)
        }
    }

    var ready: Bool { prepared.withLock { $0 != nil } }

    func read(defaults: UserDefaults) -> Layout? {
        if let hit = prepared.withLock({ $0 }) { return hit }
        guard let data = defaults.data(forKey: key),
              let record = try? PropertyListDecoder().decode(Record.self, from: data),
              record.digest == Self.digest(folder, schema: schema) else { return nil }
        prepared.withLock { $0 = record.layout }
        return record.layout
    }

    func save(_ layout: Layout, defaults: UserDefaults) {
        prepared.withLock { $0 = layout }
        guard let digest = Self.digest(folder, schema: schema),
              let data = try? PropertyListEncoder().encode(Record(digest: digest, layout: layout)) else { return }
        defaults.set(data, forKey: key)
    }

    private static func digest(_ folder: URL, schema: Int) -> Data? {
        guard let source = try? Data(contentsOf: folder.appending(path: "main.luau")) else { return nil }
        var hash = SHA256()
        hash.update(data: Data("schema=\(schema)\n".utf8))
        hash.update(data: source)
        return Data(hash.finalize())
    }
}

@MainActor
final class MoonTemplate<Layout: Codable & Sendable> {
    private(set) var layout: Layout?
    private(set) var cacheHit = false
    #if DEBUG
    private let workspace: Workspace
    var onReload: () -> Void = {}
    #endif

    init(cache: MoonTemplateCache<Layout>, defaults: UserDefaults, compile: @escaping (Node) -> Layout?) {
        let folder = cache.folder
        #if DEBUG
        let screen = cache.screen
        let overlay = LuauLive.overlay(screen)
        workspace = Workspace(folders: Folders(builtin: folder, user: overlay, library: nil))
        LuauLive.shared.register(workspace, screen: screen) { [weak self] in
            guard let self else { return }
            self.cacheHit = false
            self.layout = Self.read(self.workspace, compile: compile)
            self.onReload()
        }
        if FileManager.default.fileExists(atPath: overlay.path) {
            workspace.reload()
            layout = Self.read(workspace, compile: compile)
            return
        }
        #endif
        if let cached = cache.read(defaults: defaults) {
            layout = cached
            cacheHit = true
            return
        }
        #if !DEBUG
        let workspace = Workspace(folders: Folders(builtin: folder, library: nil))
        #endif
        workspace.reload()
        layout = Self.read(workspace, compile: compile)
        if let layout { cache.save(layout, defaults: defaults) }
    }

    private static func read(_ workspace: Workspace, compile: (Node) -> Layout?) -> Layout? {
        guard workspace.problems.isEmpty, let root = workspace.drawing(of: Workspace.shell).tree,
              root.problems.isEmpty else { return nil }
        return compile(root)
    }
}

/// Parse a single named binding at compile time. A plain slot binds by
/// copying the String reference. Data containing slot syntax stays literal.
struct MoonText: Codable {
    private let prefix: String
    private let suffix: String
    private let bound: Bool

    init(_ pattern: String, slot: String) {
        if let range = pattern.range(of: "{\(slot)}") {
            prefix = String(pattern[..<range.lowerBound])
            suffix = String(pattern[range.upperBound...])
            bound = true
        } else {
            prefix = pattern
            suffix = ""
            bound = false
        }
    }

    var isIdentity: Bool { bound && prefix.isEmpty && suffix.isEmpty }

    func bind(_ value: String) -> String {
        guard bound else { return prefix }
        if prefix.isEmpty && suffix.isEmpty { return value }
        return prefix + value + suffix
    }
}
