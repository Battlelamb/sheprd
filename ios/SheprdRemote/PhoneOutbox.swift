import CryptoKit
import Foundation
import Observation
import SheprdRemoteCore
import UIKit

struct PhonePrompt: Codable, Identifiable, Sendable {
    struct Target: Codable, Equatable, Sendable {
        let epoch: UUID
        let agent: String
        let model: String?
        let autoAccept: Bool
        var seq: UInt64?
        enum CodingKeys: String, CodingKey {
            case epoch, agent, model, seq
            case autoAccept = "auto_accept"
        }

        init(_ chat: Transcript, _ cursor: Cursor) {
            epoch = cursor.epoch
            agent = chat.agent
            model = ChatCreditTrigger(chat).model
            autoAccept = chat.autoAccept
        }

        var label: String {
            [agent, model, autoAccept ? "Auto-accept on" : "Auto-accept off"].compactMap { $0 }.joined(separator: " · ")
        }
    }

    var id = UUID()
    let key: PaneKey
    let fingerprint: Fingerprint
    var created = Date()
    let cursor: Cursor
    var target: Target
    var text: String
    var pictures: [Data]
    // Persist before the first byte of the POST can leave. Only a receipt
    // or an explicit decision by the person releases an uncertain head.
    var draftEditor: UUID?
    var uncertain = false
    var refusal: String?
    var stale: Bool { Date().timeIntervalSince(created) >= 86400 }
    var expired: Bool { Date().timeIntervalSince(created) >= 7 * 86400 }
    var size: Int { text.utf8.count + pictures.reduce(0) { $0 + $1.count } }

    // The view separately requires an uninterrupted foreground visit and a
    // fresh Send from its own composer. Never infer eligibility on reload.
    func mayResume(chat: Transcript, live: Cursor, secondsOffline: TimeInterval) -> Bool {
        (0...30).contains(secondsOffline) && (0...30).contains(Date().timeIntervalSince(created)) &&
            !uncertain && refusal == nil && pictures.isEmpty &&
            cursor == live && target == Target(chat, live) && !target.autoAccept &&
            chat.promptDelivery && !chat.readOnly && chat.auth == nil && chat.permissions.isEmpty &&
            chat.status == .idle && chat.queued.isEmpty && !text.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("/")
    }

    func revised(text: String, pictures: [Data], duplicate: Bool = false) -> Self? {
        guard !uncertain || duplicate else { return nil }
        var result = self
        result.id = UUID()
        result.text = text
        result.pictures = pictures
        result.draftEditor = nil
        result.uncertain = false
        result.refusal = nil
        return result
    }

    static func valid(_ rows: [Self]) -> Bool {
        rows.count <= 50 && rows.reduce(0) { $0 + $1.size } <= 32 * 1024 * 1024 &&
            Dictionary(grouping: rows, by: \.key).values.allSatisfy { $0.count <= 10 } &&
            rows.allSatisfy {
                Draft.fits($0.text) && $0.pictures.count <= 4 && $0.pictures.allSatisfy { !$0.isEmpty && $0.count <= 3_500_000 }
            }
    }
}

/// No app group, backup, shared draft, library entry or cached upload id.
private actor OutboxDisk {
    private let account = "private-prompt-outbox-v1"

    private func file() throws -> URL {
        var folder = URL.applicationSupportDirectory.appending(path: "PhoneOutbox", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
        return folder.appending(path: "messages")
    }

    private func secret(create: Bool) throws -> SymmetricKey {
        if let data = try Keychain.read(account, group: nil) { return SymmetricKey(data: data) }
        guard create else { throw CocoaError(.fileReadNoPermission) }
        let key = SymmetricKey(size: .bits256)
        try Keychain.write(key.withUnsafeBytes { Data($0) }, account: account, group: nil)
        return key
    }

    func read() throws -> [PhonePrompt] {
        let url = try file()
        guard FileManager.default.fileExists(atPath: url.path) else { return [] }
        let box = try AES.GCM.SealedBox(combined: Data(contentsOf: url))
        let data = try AES.GCM.open(box, using: secret(create: false))
        return try PropertyListDecoder().decode([PhonePrompt].self, from: data)
    }

    func save(_ rows: [PhonePrompt]) throws {
        let url = try file()
        if rows.isEmpty {
            if FileManager.default.fileExists(atPath: url.path) { try FileManager.default.removeItem(at: url) }
            try Keychain.delete(account, group: nil)
            return
        }
        let data = try PropertyListEncoder().encode(rows)
        guard let encrypted = try AES.GCM.seal(data, using: secret(create: true)).combined else {
            throw CocoaError(.fileWriteUnknown)
        }
        try encrypted.write(to: url, options: [.atomic, .completeFileProtection])
    }
}

@MainActor @Observable
final class PhoneOutbox {
    private let disk = OutboxDisk()
    private var rows: [PhonePrompt] = []
    private(set) var loaded = false
    private(set) var progress: [PaneKey: String] = [:]
    // An upload alone has not submitted a prompt. Stop before the durable
    // uncertain marker, even if the transfer already reached the computer.
    private(set) var uploading: Set<PaneKey> = []
    func stopUpload(_ key: PaneKey) {
        if uploading.remove(key) != nil { progress[key] = "Stopping send…" }
    }
    var problem: String?
    @ObservationIgnored private var tail: Task<Bool, Never>?
    private var forgotten: Set<String> = []

    func items(_ key: PaneKey, _ pin: Fingerprint) -> [PhonePrompt] {
        guard !forgotten.contains(key.device) else { return [] }
        return rows.filter { $0.key == key && $0.fingerprint == pin && !$0.expired }
    }

    func destinations(_ computer: Computer) -> [PaneKey] {
        guard !forgotten.contains(computer.device) else { return [] }
        return Set(rows.filter { $0.key.device == computer.device && $0.fingerprint == computer.fingerprint && !$0.expired }
            .map(\.key)).sorted { $0.pane < $1.pane }
    }

    func load() async {
        guard !loaded || rows.contains(where: \.expired) else { return }
        _ = await change { _ in }
    }

    func forget(_ device: String) {
        forgotten.insert(device)
        Task { _ = await change { $0.removeAll { $0.key.device == device } } }
    }

    // Serialize read-modify-write, including the suspension while saving.
    // Other chats can still upload or wait for their receipts concurrently.
    private func change(_ edit: @escaping @MainActor (inout [PhonePrompt]) -> Void) async -> Bool {
        let previous = tail
        let write = Task { @MainActor in
            _ = await previous?.value
            do {
                if !loaded { rows = try await disk.read(); loaded = true }
                var copy = rows
                edit(&copy)
                copy.removeAll { $0.expired || forgotten.contains($0.key.device) }
                guard PhonePrompt.valid(copy) else {
                    problem = "Outbox full or picture too large. Your draft was kept."
                    return false
                }
                if !rows.isEmpty || !copy.isEmpty { try await disk.save(copy) }
                rows = copy
                problem = nil
                return true
            } catch {
                problem = "Couldn’t access the private outbox. Unlock the phone or check free space."
                return false
            }
        }
        tail = write
        return await write.value
    }

    func enqueue(_ row: PhonePrompt) async -> Bool {
        guard !forgotten.contains(row.key.device) else { return false }
        let result = await change { $0.append(row) }
        return result && !forgotten.contains(row.key.device)
    }

    @discardableResult
    func update(_ item: PhonePrompt, remove: Bool = false, duplicate: Bool = false) async -> Bool {
        guard progress[item.key] == nil, !item.expired else { return false }
        var applied = false
        let saved = await change { rows in
            guard let i = rows.firstIndex(where: { $0.id == item.id }) else { return }
            if remove {
                rows.remove(at: i)
            } else {
                guard let revised = rows[i].revised(text: item.text, pictures: item.pictures, duplicate: duplicate) else { return }
                rows[i] = revised
            }
            applied = true
        }
        return saved && applied && !forgotten.contains(item.key.device)
    }

    struct Answer: Decodable, Sendable {
        let status: String
        let reason: String?
    }
    struct Body: Encodable, Sendable {
        let target: PhonePrompt.Target
        let draft_editor: UUID?
        let prompt: ChatCommand
    }

    func deliver(_ batch: [PhonePrompt], store: ChatStore, fleet: Fleet, target: PhonePrompt.Target,
                 shortcuts: [ShortcutHint], check: Bool = false, automatic: Bool = false) async {
        let key = store.key
        guard progress[key] == nil else { return }
        progress[key] = "Checking delivery…"
        defer { uploading.remove(key); progress[key] = nil }
        for row in batch {
            guard !Task.isCancelled, !LockState.shared.hidesNames, UIApplication.shared.applicationState == .active,
                  items(key, row.fingerprint).first?.id == row.id, !row.expired,
                  row.uncertain == check else { return }
            let path = "/api/chat/\(RemoteClient.segment(key.pane))/deliveries/\(row.id.uuidString)"
            do {
                let answer: Answer
                if check {
                    answer = try await fleet.call(key.device) { client, token in
                        guard client.fingerprint == row.fingerprint else { throw CancellationError() }
                        return try await client.send("GET", path, bearer: token)
                    }
                } else {
                    guard let cursor = store.cursor, let chat = store.transcript, !store.stale, store.connected,
                          chat.promptDelivery, row.target.epoch == cursor.epoch,
                          PhonePrompt.Target(chat, cursor) == target else { return }
                    var ids: [String] = []
                    for picture in row.pictures {
                        uploading.insert(key)
                        progress[key] = "Uploading picture \(ids.count + 1) of \(row.pictures.count)…"
                        let id: String = try await fleet.call(key.device) { client, token in
                            guard client.fingerprint == row.fingerprint else { throw CancellationError() }
                            return try await client.upload(picture, pane: key.pane, bearer: token) { _ in }
                        }
                        guard uploading.remove(key) != nil, !Task.isCancelled,
                              !LockState.shared.hidesNames, UIApplication.shared.applicationState == .active,
                              items(key, row.fingerprint).first?.id == row.id else { return }
                        ids.append(id)
                    }
                    progress[key] = "Sending to \(target.agent)…"
                    guard await change({ rows in
                        if let i = rows.firstIndex(where: { $0.id == row.id }) {
                            rows[i].uncertain = true
                            rows[i].target = target
                        }
                    }), items(key, row.fingerprint).first?.id == row.id,
                    UIApplication.shared.applicationState == .active, !Task.isCancelled else { return }
                    var guarded = target
                    if automatic { guarded.seq = row.cursor.seq }
                    let body = Body(target: guarded, draft_editor: row.draftEditor, prompt: .prompt(text: row.text, attachments: ids, shortcuts: shortcuts))
                    answer = try await fleet.call(key.device) { client, token in
                        guard client.fingerprint == row.fingerprint else { throw CancellationError() }
                        return try await client.send("POST", path, body: body, bearer: token)
                    }
                }
                switch answer.status {
                case "accepted":
                    guard await change({ $0.removeAll { $0.id == row.id } }) else { return }
                case "rejected", "full", "unsupported", "gone":
                    _ = await change { rows in
                        guard let i = rows.firstIndex(where: { $0.id == row.id }) else { return }
                        rows[i].uncertain = false
                        rows[i].refusal = answer.reason ?? answer.status
                        rows[i].id = UUID()
                    }
                    return
                default:
                    problem = "No confirmed receipt. Check the chat before sending another copy."
                    return
                }
            } catch {
                problem = items(key, row.fingerprint).first?.uncertain == true
                    ? "Connection interrupted. Check delivery before retrying."
                    : "Upload interrupted. Review the saved message and try again."
                return
            }
            if check { return }
        }
    }
}
