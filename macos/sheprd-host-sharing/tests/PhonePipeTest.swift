// Exercise the real phone pipe while the child stays open for the next
// request. No desktop permissions, pairing, or network connection needed.
import Foundation

enum Refusal: Error { case failed(String) }

@MainActor
final class Sharing {
    var received = false

    func phoneFailed(_ link: PhoneLink) {
        precondition(received)
    }

    func phoneReply(_ link: PhoneLink, request: [String: Any]) -> [String: Any] {
        precondition(!received && request["ask"] is NSNull)
        received = true
        return link.message(session: nil, answer: nil, ended: true)
    }
}

@main struct PhonePipeTest {
    @MainActor static func main() async throws {
        alarm(5)
        let child = Process()
        child.executableURL = URL(fileURLWithPath: "/bin/sh")
        child.arguments = ["-c", #"""
        read -r initial || exit 1
        printf '{"ask":'
        sleep 0.05
        printf 'null}\n'
        read -r last || exit 1
        case "$last" in *'"ended":true'*) exit 0 ;; *) exit 1 ;; esac
        """#]
        let model = Sharing()
        let link = try PhoneLink(device: "fixture", child: child)
        await link.run(model)
        child.waitUntilExit()
        precondition(child.terminationStatus == 0 && model.received)
        print("Short, split replies complete while the phone pipe stays open.")
    }
}
