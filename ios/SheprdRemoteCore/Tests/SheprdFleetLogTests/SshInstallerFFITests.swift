import Foundation
import Testing
@testable import SheprdFleetLog

@Suite("SSH installer FFI")
struct SshInstallerFFITests {
    @Test("Parses standard, port, ssh://, and IPv6 targets")
    func parsesTargets() throws {
        let a = try SshTarget.parse("alice@devbox.local")
        #expect(a == SshTarget(user: "alice", host: "devbox.local", port: 22))
        #expect(a.hostKeyID == "devbox.local")

        let b = try SshTarget.parse("ssh://bob@10.0.0.4:2222/")
        #expect(b == SshTarget(user: "bob", host: "10.0.0.4", port: 2222))
        #expect(b.hostKeyID == "10.0.0.4:2222")

        let c = try SshTarget.parse("root@[::1]:2200")
        #expect(c == SshTarget(user: "root", host: "::1", port: 2200))
        #expect(c.displaySpec == "root@[::1]:2200")
    }

    @Test("Rejects missing user or shell metacharacters")
    func rejectsBadTargets() {
        #expect(throws: SshInstallerError.self) {
            _ = try SshTarget.parse("onlyhost")
        }
        #expect(throws: SshInstallerError.self) {
            _ = try SshTarget.parse("alice@host;whoami")
        }
    }

    @Test("Generates and inspects Ed25519 keypair through Rust FFI")
    func generatesAndInspectsKey() throws {
        let pair = try SshInstallerFFI.generateKey(comment: "iphone-test")
        #expect(pair.algorithm == "ssh-ed25519")
        #expect(pair.publicKeyOpenssh.hasPrefix("ssh-ed25519 "))
        #expect(pair.fingerprintSha256.hasPrefix("SHA256:"))

        let inspected = try SshInstallerFFI.inspectKey(privateKey: pair.privateKeyOpenssh)
        #expect(inspected.fingerprintSha256 == pair.fingerprintSha256)
    }
}
