import Foundation
import Testing
@testable import SheprdRemoteCore

@Suite("ServerDeploy")
struct ServerDeployTests {
    private let sampleSizes: [DropletSize] = [
        .init(slug: "s-1vcpu-1gb", memoryMB: 1024, vcpus: 1, diskGB: 25, priceMonthly: 6, priceHourly: 0.009, regions: ["nyc3"], available: true, description: "Basic"),
        .init(slug: "c-8", memoryMB: 16384, vcpus: 8, diskGB: 100, priceMonthly: 168, priceHourly: 0.25, regions: ["nyc3"], available: true, description: "CPU-Optimized"),
        .init(slug: "c-60", memoryMB: 122880, vcpus: 60, diskGB: 750, priceMonthly: 1260, priceHourly: 1.875, regions: ["nyc3", "fra1"], available: true, description: "CPU-Optimized"),
        .init(slug: "m3-32vcpu-256gb", memoryMB: 262144, vcpus: 32, diskGB: 960, priceMonthly: 2100, priceHourly: 3.125, regions: ["nyc3", "fra1"], available: true, description: "Memory-Optimized"),
    ]

    @Test func filtersTinyAndIncludesBiggestDroplets() {
        let nyc = DropletSizing.sizes(in: "nyc3", from: sampleSizes)
        #expect(nyc.map(\.slug) == ["c-8", "m3-32vcpu-256gb", "c-60"])
        #expect(nyc.last?.tier == "CPU-Optimized")
        #expect(nyc[1].tier == "Memory-Optimized")
    }

    @Test func resolvesFallbackWhenRegionLacksSlug() {
        #expect(DropletSizing.resolve(desiredSlug: "c-8", in: "nyc3", from: sampleSizes) == "c-8")
        #expect(DropletSizing.resolve(desiredSlug: "c-8", in: "fra1", from: sampleSizes) == "c-60")
        #expect(DropletSizing.resolve(desiredSlug: "c-8", in: "missing", from: sampleSizes) == nil)
    }

    @Test func sizeSearchMatchesPresetNamesSlugsAndAmounts() {
        let sizes = ServerPreset.allCases.map(\.fallbackSize)
        #expect(DropletSizing.search(sizes, query: "  ") == sizes)
        #expect(DropletSizing.search(sizes, query: "Fast").map(\.slug) == ["c-8"])
        #expect(DropletSizing.search(sizes, query: "120 GB").map(\.slug) == ["c-60"])
        #expect(DropletSizing.search(sizes, query: "basic").map(\.slug) == ["s-1vcpu-2gb", "s-2vcpu-4gb", "s-4vcpu-8gb"])
        #expect(DropletSizing.search(sizes, query: "c-4").map(\.slug) == ["c-48"])
        #expect(DropletSizing.search(sizes, query: "nothing").isEmpty)
    }

    @Test func smallerPresetsAreAvailableBeforeSignInAndMatchRegionalSizes() {
        let sizes = ServerPreset.allCases.map(\.fallbackSize)
        let regional = DropletSizing.sizes(in: "nyc3", from: sizes)
        #expect(sizes.prefix(2) == regional.prefix(2))
        let starter = DropletSizing.search(regional, query: "Starter").first
        #expect(starter?.specs == "1 vCPU · 2 GB · 50 GB SSD")
        #expect(starter?.monthlyPrice == "$12/mo")
        let small = DropletSizing.search(regional, query: "Small").first
        #expect(small?.specs == "2 vCPU · 4 GB · 80 GB SSD")
        #expect(small?.monthlyPrice == "$24/mo")
    }

    @Test func sizeNamesItsPresetSpecsAndMonthlyPrice() {
        let ultra = ServerPreset.ultra.fallbackSize
        #expect(ultra.preset == .ultra)
        #expect(ultra.specs == "48 vCPU · 96 GB · 600 GB NVMe")
        #expect(ultra.monthlyPrice == "$1,008/mo")
        #expect(ServerPreset.standard.fallbackSize.monthlyPrice == "$48/mo")
        #expect(sampleSizes[3].preset == nil)
    }

    @Test func validatesNameAndDomain() throws {
        #expect(try ServerCloudInit.normalizeServerName("My-Server-1") == "my-server-1")
        #expect(throws: ServerCloudInit.ValidationError.self) {
            try ServerCloudInit.normalizeServerName("bad;name")
        }
        #expect(try ServerCloudInit.normalizeDomain(" box.example.org. ") == "box.example.org")
        #expect(try ServerCloudInit.normalizeDomain("  ") == nil)
        #expect(throws: ServerCloudInit.ValidationError.self) {
            try ServerCloudInit.normalizeDomain("singlelabel")
        }
    }

    @Test func rendersParallelCloudInitWithPreEnrolledPhone() throws {
        let rendered = try ServerCloudInit.render(.init(
            serverName: "sheprd-nyc3-1234",
            bootstrapSecret: "sec_xyz",
            phone: .init(
                deviceID: "dev-phone-1",
                name: "iPhone",
                publicKey: "PublicKeyB64",
                dial: "DialPub",
                tunnel: "TunnelPub"
            ),
            agents: [.claude, .opencode, .kimi]
        ))
        #expect(rendered.hasPrefix("#cloud-config\n"))
        #expect(rendered.contains("ssh_pwauth: false"))
        #expect(rendered.contains("ssh_pwauth: false\n"))
        #expect(rendered.contains("/opt/sheprd-relay/compose.yml"))
        #expect(rendered.contains("/opt/sheprd-server/setup.sh"))

        let setupLine = try #require(
            rendered
                .components(separatedBy: "path: /opt/sheprd-server/setup.sh\n")
                .dropFirst()
                .first?
                .components(separatedBy: "\n")
                .first(where: { $0.trimmingCharacters(in: .whitespaces).hasPrefix("content: ") })
        )
        let b64 = setupLine.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "content: ", with: "")
        let decoded = try #require(Data(base64Encoded: b64).flatMap { String(data: $0, encoding: .utf8) })
        #expect(decoded.contains("install_sheprd &"))
        #expect(decoded.contains("install_relay &"))
        #expect(decoded.contains("sheprd-bootstrap-shred"))
        #expect(decoded.contains("LISTEN_TOKEN=$(openssl rand -hex 24)"))
        #expect(decoded.contains("sheprd-block-imds.service"))
        #expect(decoded.contains("sec_xyz"))
        #expect(decoded.contains("ensure_cosign"))
        #expect(decoded.contains("\"$COSIGN\" verify-blob"))
        #expect(decoded.contains("chmod 700 /opt/sheprd-relay/bootstrap"))
        #expect(decoded.contains("chmod -R go-rwx /var/lib/cloud/instance"))
        #expect(decoded.contains("rm -f /var/lib/cloud/instance/user-data*"))
        #expect(decoded.contains("0o600"))
        #expect(!decoded.contains("0o644"))

        let agentsLine = try #require(
            rendered
                .components(separatedBy: "path: /opt/sheprd-server/install-agents.sh\n")
                .dropFirst()
                .first?
                .components(separatedBy: "\n")
                .first(where: { $0.trimmingCharacters(in: .whitespaces).hasPrefix("content: ") })
        )
        let agentsB64 = agentsLine.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "content: ", with: "")
        let agentsDecoded = try #require(Data(base64Encoded: agentsB64).flatMap { String(data: $0, encoding: .utf8) })
        #expect(!agentsDecoded.contains("| bash"))
        #expect(!agentsDecoded.contains("claude.ai/install.sh"))
        #expect(!agentsDecoded.contains("opencode.ai/install"))
        #expect(!agentsDecoded.contains("astral.sh/uv/install.sh"))
        #expect(agentsDecoded.contains("fetch_verified"))
        #expect(agentsDecoded.contains("@agentclientprotocol/claude-agent-acp@"))
        #expect(agentsDecoded.contains("kimi-cli==1.52.0"))
        #expect(agentsDecoded.contains("npm install --ignore-scripts -g --prefix \"$HOME/.local\""))

        try DigitalOceanClient.verifyResolvedIPs(host: "203-0-113-10.sslip.io", expectedIP: "203.0.113.10", resolved: ["203.0.113.10"])
        #expect(throws: DigitalOceanClient.Failure.self) {
            try DigitalOceanClient.verifyResolvedIPs(
                host: "203-0-113-10.sslip.io",
                expectedIP: "203.0.113.10",
                resolved: ["203.0.113.10", "198.51.100.99"]
            )
        }

        let caddyLine = try #require(
            rendered
                .components(separatedBy: "path: /opt/sheprd-relay/Caddyfile\n")
                .dropFirst()
                .first?
                .components(separatedBy: "\n")
                .first(where: { $0.trimmingCharacters(in: .whitespaces).hasPrefix("content: ") })
        )
        let caddyB64 = caddyLine.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "content: ", with: "")
        let caddy = try #require(Data(base64Encoded: caddyB64).flatMap { String(data: $0, encoding: .utf8) })
        #expect(caddy.contains("route /bootstrap* {"))
        #expect(caddy.contains("/bootstrap/info"))
        #expect(caddy.contains("/bootstrap/status"))
        #expect(!caddy.contains("handle /bootstrap*"))
    }

    @Test func decodesBootstrapInfo() throws {
        let json = """
        {"computer":"sheprd-nyc3-1234","relay":"https://203-0-113-10.sslip.io","fingerprint":"AA:BB","route":"r1","identity":"i1","relays":["https://203-0-113-10.sslip.io"],"device":"dev-phone-1"}
        """
        let info = try JSONDecoder().decode(ServerBootstrapInfo.self, from: Data(json.utf8))
        #expect(info.computer == "sheprd-nyc3-1234")
        #expect(info.device == "dev-phone-1")
        #expect(info.relays == ["https://203-0-113-10.sslip.io"])
    }

    @Test func oauthPKCEAndCallbackValidation() throws {
        let challenge = DigitalOceanOAuth.pkceChallenge(verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")
        #expect(challenge == "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")

        let callback = URL(string: "sheprd://oauth/digitalocean?code=abc123&state=st42")!
        let code = try DigitalOceanOAuth.parseCallback(url: callback, expectedState: "st42")
        #expect(code == "abc123")

        let stored = DigitalOceanStoredAuth.oauth(DigitalOceanOAuthTokens(
            clientID: "cid-1",
            accessToken: "doo_v1_tok",
            refreshToken: "dor_v1_ref",
            expiresAtUnix: 9_999_999_999
        ))
        let encoded = try #require(stored.encodeStored())
        #expect(DigitalOceanStoredAuth.decodeStored(encoded) == stored)
        #expect(DigitalOceanStoredAuth.decodeStored("dop_v1_legacy") == .personalToken("dop_v1_legacy"))
    }

    @Test func authPromptAndCommandsRoundTrip() throws {
        let json = """
        {"change":"auth","auth":{"agent":"codex","agent_name":"Codex","methods":[{"id":"device_auth","name":"Sign in with ChatGPT","kind":"device_code"}],"state":{"phase":"in_progress","method_id":"device_auth","url":"https://auth.openai.com/codex/device","user_code":"WDJB-MJHT","instructions":"Enter code","expects_code":false}}}
        """
        let change = try JSONDecoder().decode(Change.self, from: Data(json.utf8))
        var transcript = Transcript(agent: "Codex")
        try transcript.apply(change)
        #expect(transcript.auth?.agent == "codex")
        if case let .inProgress(_, url, userCode, _, _, _) = transcript.auth?.state {
            #expect(url == "https://auth.openai.com/codex/device")
            #expect(userCode == "WDJB-MJHT")
        } else {
            Issue.record("Expected inProgress auth state")
        }

        let startData = try JSONEncoder().encode(ChatCommand.startAuth(methodID: "device_auth"))
        let startObj = try JSONDecoder().decode([String: String].self, from: startData)
        #expect(startObj == ["command": "start_auth", "method_id": "device_auth"])
    }

    @Test func bootstrapStatusDecodesAndAdvancesProgress() throws {
        let json = """
        {"phase":"installing","message":"Verifying private relay...","progress":60,"steps":[{"id":"firewall","label":"Configure firewall & network","state":"done"},{"id":"relay","label":"Verify & start private relay","state":"running"},{"id":"future","label":"Future step","state":"custom_future_state"}]}
        """
        let status = try JSONDecoder().decode(ServerBootstrapStatus.self, from: Data(json.utf8))
        #expect(status.phase == "installing")
        #expect(status.progress == 60)
        #expect(status.steps.count == 3)
        #expect(status.steps[0].state == .done)
        #expect(status.steps[1].state == .running)
        #expect(status.steps[2].state == .unknown)

        let step = ServerDeployStep.bootingAndInstalling(ip: "1.2.3.4", relayURL: "https://1-2-3-4.sslip.io", status: status)
        #expect(step.title == "Verifying private relay...")
        #expect(step.progress > 0.65 && step.progress < 0.70)
    }
}
