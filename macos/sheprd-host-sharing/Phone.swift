import Darwin
import Foundation

struct PairedPhone: Decodable, Identifiable {
    let id: String
    let name: String
}

/// One private child per sharing window. Its only source of commands is
/// the selected device's signed-in connection to the local Sheprd daemon.
struct PhoneLink {
    let device: String
    let epoch = UUID()
    let child: Process
    let input = Pipe()
    let output = Pipe()

    init(device: String, child: Process) throws {
        self.device = device
        self.child = child
        child.standardInput = input
        child.standardOutput = output
        try child.run()
    }

    func message(session: [String: Any]?, answer: [String: Any]?, ended: Bool) -> [String: Any] {
        var message: [String: Any] = ["device": device, "epoch": epoch.uuidString, "ended": ended]
        message["session"] = session
        message["answer"] = answer
        return message
    }

    // FileHandle.bytes may serialize reads behind the idle agent pipe.
    // Process this independent request/response pipe on a blocking queue.
    private func exchange(_ data: Data, ended: Bool) async throws -> Data? {
        try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    try input.fileHandleForWriting.write(contentsOf: data)
                    if ended { continuation.resume(returning: nil); return }
                    var line = Data()
                    while line.count < 4096 {
                        var chunk = [UInt8](repeating: 0, count: 4096 - line.count)
                        let count = Darwin.read(output.fileHandleForReading.fileDescriptor, &chunk, chunk.count)
                        if count < 0 && errno == EINTR { continue }
                        guard count > 0 else { break }
                        line.append(contentsOf: chunk.prefix(count))
                        if line.last == 10 {
                            continuation.resume(returning: line)
                            return
                        }
                    }
                    throw Refusal.failed("Invalid phone reply")
                } catch { continuation.resume(throwing: error) }
            }
        }
    }

    func run(_ model: Sharing) async {
        defer { try? input.fileHandleForWriting.close() }
        do {
            var message = message(session: nil, answer: nil, ended: false)
            while true {
                var data = try JSONSerialization.data(withJSONObject: message)
                data.append(10)
                guard let line = try await exchange(data, ended: message["ended"] as? Bool == true),
                      let request = try JSONSerialization.jsonObject(with: line) as? [String: Any]
                else { break }
                message = await model.phoneReply(self, request: request)
            }
        } catch { /* Never keep a grant running with a broken owner connection. */ }
        await model.phoneFailed(self)
    }
}
