import Foundation

/// Constants shared across DigitalOcean full Sheprd server + relay deploys.
public enum DigitalOceanConstants {
    public static let apiBase = "https://api.digitalocean.com/v2"
    public static let tokensURL = URL(string: "https://cloud.digitalocean.com/account/api/tokens")!
    public static let serverTag = "sheprd-server"
    public static let relayTag = "sheprd-relay"
    public static let dropletImage = "ubuntu-24-04-x64"
}

/// Suggested sizes available before sign-in, complemented by the
/// full live DigitalOcean `/v2/sizes` catalog up to the biggest droplets.
public enum ServerPreset: String, CaseIterable, Identifiable, Codable, Sendable {
    case starter
    case small
    case standard
    case fast
    case heavy
    case monster
    case ultra
    case max

    public var id: String { rawValue }

    public var slug: String {
        switch self {
        case .starter: "s-1vcpu-2gb"
        case .small: "s-2vcpu-4gb"
        case .standard: "s-4vcpu-8gb"
        case .fast: "c-8"
        case .heavy: "c-16"
        case .monster: "c-32"
        case .ultra: "c-48"
        case .max: "c-60"
        }
    }

    public var title: String {
        switch self {
        case .starter: "Starter"
        case .small: "Small"
        case .standard: "Standard"
        case .fast: "Fast"
        case .heavy: "Heavy"
        case .monster: "Monster"
        case .ultra: "Ultra"
        case .max: "Max"
        }
    }

    public var vcpus: Int {
        switch self {
        case .starter: 1
        case .small: 2
        case .standard: 4
        case .fast: 8
        case .heavy: 16
        case .monster: 32
        case .ultra: 48
        case .max: 60
        }
    }

    public var memoryGB: Int {
        switch self {
        case .starter: 2
        case .small: 4
        case .standard: 8
        case .fast: 16
        case .heavy: 32
        case .monster: 64
        case .ultra: 96
        case .max: 120
        }
    }

    public var diskGB: Int {
        switch self {
        case .starter: 50
        case .small: 80
        case .standard: 160
        case .fast: 100
        case .heavy: 200
        case .monster: 400
        case .ultra: 600
        case .max: 750
        }
    }

    public var estMonthlyUSD: Int {
        switch self {
        case .starter: 12
        case .small: 24
        case .standard: 48
        case .fast: 168
        case .heavy: 336
        case .monster: 672
        case .ultra: 1008
        case .max: 1260
        }
    }

    public var summary: String {
        "\(vcpus) vCPU · \(memoryGB) GB · ~$\(estMonthlyUSD)/mo"
    }

    public var fallbackSize: DropletSize {
        DropletSize(
            slug: slug,
            memoryMB: memoryGB * 1024,
            vcpus: vcpus,
            diskGB: diskGB,
            priceMonthly: Double(estMonthlyUSD),
            priceHourly: Double(estMonthlyUSD) / 672.0,
            regions: [],
            available: true,
            description: slug.hasPrefix("s-") ? "Basic" : "CPU-Optimized"
        )
    }
}

/// One DigitalOcean droplet SKU from `GET /v2/sizes`.
public struct DropletSize: Codable, Equatable, Identifiable, Sendable {
    public static let minMemoryMB = 2048

    public let slug: String
    public let memoryMB: Int
    public let vcpus: Int
    public let diskGB: Int
    public let priceMonthly: Double
    public let priceHourly: Double
    public let regions: [String]
    public let available: Bool
    public let description: String

    public var id: String { slug }
    public var memoryGB: Int { (memoryMB + 512) / 1024 }

    enum CodingKeys: String, CodingKey {
        case slug, vcpus, regions, available, description
        case memoryMB = "memory"
        case diskGB = "disk"
        case priceMonthly = "price_monthly"
        case priceHourly = "price_hourly"
    }

    public init(
        slug: String,
        memoryMB: Int,
        vcpus: Int,
        diskGB: Int,
        priceMonthly: Double,
        priceHourly: Double,
        regions: [String],
        available: Bool,
        description: String
    ) {
        self.slug = slug
        self.memoryMB = memoryMB
        self.vcpus = vcpus
        self.diskGB = diskGB
        self.priceMonthly = priceMonthly
        self.priceHourly = priceHourly
        self.regions = regions
        self.available = available
        self.description = description
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        slug = try c.decode(String.self, forKey: .slug)
        memoryMB = try c.decode(Int.self, forKey: .memoryMB)
        vcpus = try c.decode(Int.self, forKey: .vcpus)
        diskGB = try c.decode(Int.self, forKey: .diskGB)
        priceMonthly = try c.decode(Double.self, forKey: .priceMonthly)
        priceHourly = try c.decode(Double.self, forKey: .priceHourly)
        regions = try c.decodeIfPresent([String].self, forKey: .regions) ?? []
        available = try c.decodeIfPresent(Bool.self, forKey: .available) ?? true
        description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
    }

    public func available(in region: String) -> Bool {
        available && (regions.isEmpty || regions.contains(region))
    }

    public var tier: String {
        if slug.hasPrefix("c-") || slug.hasPrefix("c2-") { return "CPU-Optimized" }
        if slug.hasPrefix("g-") || slug.hasPrefix("gd-") { return "General Purpose" }
        if slug.hasPrefix("m-") || slug.hasPrefix("m3-") || slug.hasPrefix("m6-") { return "Memory-Optimized" }
        if slug.hasPrefix("so-") || slug.hasPrefix("so1_5-") { return "Storage-Optimized" }
        if slug.hasPrefix("gpu-") { return "GPU" }
        return "Basic"
    }

    /// The named preset this size is, if it is one.
    public var preset: ServerPreset? {
        ServerPreset.allCases.first { $0.slug == slug }
    }

    /// "8 vCPU · 16 GB · 100 GB NVMe".
    public var specs: String {
        let storage = slug.hasPrefix("s-") ? "SSD" : "NVMe"
        return "\(vcpus) vCPU · \(memoryGB) GB · \(diskGB) GB \(storage)"
    }

    /// "$1,008/mo", in dollars as DigitalOcean bills, whatever the phone's locale.
    public var monthlyPrice: String {
        let dollars = priceMonthly.formatted(
            .currency(code: "USD").precision(.fractionLength(0)).locale(Locale(identifier: "en_US"))
        )
        return "\(dollars)/mo"
    }
}

/// Filters and sorts available sizes in `region`, keeping 2 GB+ droplets all the
/// way up to the biggest 60-vCPU / 256+ GB SKUs.
public enum DropletSizing {
    public static func sizes(in region: String, from live: [DropletSize]) -> [DropletSize] {
        live.filter { $0.memoryMB >= DropletSize.minMemoryMB && $0.available(in: region) }
            .sorted { a, b in
                if a.vcpus != b.vcpus { return a.vcpus < b.vcpus }
                if a.memoryMB != b.memoryMB { return a.memoryMB < b.memoryMB }
                if a.priceMonthly != b.priceMonthly { return a.priceMonthly < b.priceMonthly }
                return a.slug < b.slug
            }
    }

    /// The sizes matching what a person typed: a slug, a preset's name, a
    /// tier, or an amount of vCPU or GB.
    public static func search(_ sizes: [DropletSize], query: String) -> [DropletSize] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return sizes }
        return sizes.filter { size in
            size.slug.lowercased().contains(q)
                || size.tier.lowercased().contains(q)
                || (size.preset?.title.lowercased().contains(q) ?? false)
                || "\(size.vcpus) vcpu".contains(q)
                || "\(size.memoryGB) gb".contains(q)
        }
    }

    public static func resolve(desiredSlug: String, in region: String, from live: [DropletSize]) -> String? {
        if live.isEmpty { return desiredSlug }
        let available = sizes(in: region, from: live)
        guard !available.isEmpty else { return nil }
        if available.contains(where: { $0.slug == desiredSlug }) {
            return desiredSlug
        }
        let target: (Int, Int)
        if let exact = live.first(where: { $0.slug == desiredSlug }) {
            target = (exact.vcpus, exact.memoryMB)
        } else if let preset = ServerPreset.allCases.first(where: { $0.slug == desiredSlug }) {
            target = (preset.vcpus, preset.memoryGB * 1024)
        } else {
            target = (8, 16 * 1024)
        }
        return available.min { a, b in
            let scoreA = abs(a.vcpus - target.0) * 4 + abs(a.memoryMB - target.1) / 1024
            let scoreB = abs(b.vcpus - target.0) * 4 + abs(b.memoryMB - target.1) / 1024
            if scoreA != scoreB { return scoreA < scoreB }
            return a.priceMonthly < b.priceMonthly
        }?.slug
    }
}

/// One DigitalOcean region.
public struct DropletRegion: Codable, Equatable, Identifiable, Sendable {
    public let slug: String
    public let name: String
    public let available: Bool

    public var id: String { slug }

    public init(slug: String, name: String, available: Bool = true) {
        self.slug = slug
        self.name = name
        self.available = available
    }

    public static let defaults: [DropletRegion] = [
        .init(slug: "nyc3", name: "New York 3"),
        .init(slug: "sfo3", name: "San Francisco 3"),
        .init(slug: "nyc1", name: "New York 1"),
        .init(slug: "atl1", name: "Atlanta 1"),
        .init(slug: "tor1", name: "Toronto 1"),
        .init(slug: "lon1", name: "London 1"),
        .init(slug: "ams3", name: "Amsterdam 3"),
        .init(slug: "fra1", name: "Frankfurt 1"),
        .init(slug: "sgp1", name: "Singapore 1"),
        .init(slug: "blr1", name: "Bangalore 1"),
        .init(slug: "syd1", name: "Sydney 1"),
    ]
}

/// SSH key on the user's DigitalOcean account.
public struct DigitalOceanSSHKey: Codable, Equatable, Identifiable, Sendable {
    public let id: Int
    public let name: String
    public let fingerprint: String

    public init(id: Int, name: String, fingerprint: String = "") {
        self.id = id
        self.name = name
        self.fingerprint = fingerprint
    }
}

/// Existing `sheprd-server` droplet on the user's DigitalOcean account.
public struct DropletSummary: Equatable, Identifiable, Sendable {
    public let id: Int
    public let name: String
    public let status: String
    public let region: String
    public let sizeSlug: String
    public let vcpus: Int
    public let memoryMB: Int
    public let ipv4: String?
    public let createdAt: String

    public var memoryGB: Int { (memoryMB + 512) / 1024 }

    public var relayURL: String? {
        guard let ipv4 else { return nil }
        return "https://\(ipv4.replacingOccurrences(of: ".", with: "-")).sslip.io"
    }

    public init(
        id: Int,
        name: String,
        status: String,
        region: String,
        sizeSlug: String,
        vcpus: Int,
        memoryMB: Int,
        ipv4: String?,
        createdAt: String
    ) {
        self.id = id
        self.name = name
        self.status = status
        self.region = region
        self.sizeSlug = sizeSlug
        self.vcpus = vcpus
        self.memoryMB = memoryMB
        self.ipv4 = ipv4
        self.createdAt = createdAt
    }
}

/// Account resources fetched from DigitalOcean once a token is saved.
public struct DigitalOceanCatalog: Equatable, Sendable {
    public var sizes: [DropletSize]
    public var regions: [DropletRegion]
    public var sshKeys: [DigitalOceanSSHKey]
    public var droplets: [DropletSummary]

    public init(
        sizes: [DropletSize] = [],
        regions: [DropletRegion] = DropletRegion.defaults,
        sshKeys: [DigitalOceanSSHKey] = [],
        droplets: [DropletSummary] = []
    ) {
        self.sizes = sizes
        self.regions = regions
        self.sshKeys = sshKeys
        self.droplets = droplets
    }
}

/// ACP coding agents installed automatically on the droplet.
public enum CodingAgentChoice: String, CaseIterable, Identifiable, Codable, Sendable {
    case claude
    case codex
    case opencode
    case gemini
    case copilot
    case pi
    case kimi

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .claude: "Claude Code"
        case .codex: "Codex"
        case .opencode: "OpenCode"
        case .gemini: "Gemini CLI"
        case .copilot: "Copilot"
        case .pi: "Pi"
        case .kimi: "Kimi Code"
        }
    }
}

/// Public server bootstrap metadata returned once over Let's Encrypt HTTPS.
public struct ServerBootstrapInfo: Codable, Equatable, Sendable {
    public let computer: String
    public let relay: String
    public let fingerprint: String
    public let route: String
    public let identity: String
    public let relays: [String]
    public let device: String?

    public init(
        computer: String,
        relay: String,
        fingerprint: String,
        route: String,
        identity: String,
        relays: [String],
        device: String?
    ) {
        self.computer = computer
        self.relay = relay
        self.fingerprint = fingerprint
        self.route = route
        self.identity = identity
        self.relays = relays
        self.device = device
    }
}

/// Execution state of one server-side bootstrap step reported by `/bootstrap/status`.
public enum BootstrapStepState: String, Codable, Equatable, Sendable {
    case pending
    case running
    case done
    case failed
    case unknown

    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .unknown
    }
}

/// One server-side setup step reported directly by the droplet's cloud-init.
public struct BootstrapStep: Codable, Equatable, Identifiable, Sendable {
    public let id: String
    public let label: String
    public let state: BootstrapStepState

    public init(id: String, label: String, state: BootstrapStepState) {
        self.id = id
        self.label = label
        self.state = state
    }
}

/// Provider-agnostic live provisioning status fetched from
/// `GET https://<domain>/bootstrap/status` with `Authorization: Bearer <secret>`.
public struct ServerBootstrapStatus: Codable, Equatable, Sendable {
    public let phase: String
    public let message: String
    public let progress: Int
    public let steps: [BootstrapStep]
    public let error: String?

    public init(
        phase: String,
        message: String = "",
        progress: Int = 0,
        steps: [BootstrapStep] = [],
        error: String? = nil
    ) {
        self.phase = phase
        self.message = message
        self.progress = progress
        self.steps = steps
        self.error = error
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.phase = try container.decode(String.self, forKey: .phase)
        self.message = try container.decodeIfPresent(String.self, forKey: .message) ?? ""
        self.progress = try container.decodeIfPresent(Int.self, forKey: .progress) ?? 0
        self.steps = try container.decodeIfPresent([BootstrapStep].self, forKey: .steps) ?? []
        self.error = try container.decodeIfPresent(String.self, forKey: .error)
    }
}

/// Named step shown while deploying a Sheprd server.
public enum ServerDeployStep: Equatable, Sendable {
    case creatingDroplet
    case waitingForIP(name: String)
    case bootingAndInstalling(ip: String, relayURL: String, status: ServerBootstrapStatus? = nil)
    case waitingForServer(ip: String, relayURL: String, status: ServerBootstrapStatus? = nil)
    case connecting

    public var bootstrapStatus: ServerBootstrapStatus? {
        switch self {
        case let .bootingAndInstalling(_, _, status), let .waitingForServer(_, _, status):
            status
        default:
            nil
        }
    }

    public var title: String {
        if let msg = bootstrapStatus?.message.trimmingCharacters(in: .whitespacesAndNewlines), !msg.isEmpty {
            return msg
        }
        switch self {
        case .creatingDroplet:
            return "Creating DigitalOcean droplet…"
        case let .waitingForIP(name):
            return "Waiting for \(name) public IP…"
        case let .bootingAndInstalling(ip, _, _):
            return "Installing Sheprd & relay on \(ip)…"
        case .waitingForServer:
            return "Relay is online — finishing Sheprd startup…"
        case .connecting:
            return "Saving encrypted tunnel & connecting…"
        }
    }

    public var progress: Double {
        switch self {
        case .creatingDroplet:
            return 0.14
        case .waitingForIP:
            return 0.28
        case let .bootingAndInstalling(_, _, status):
            if let status {
                return 0.30 + 0.62 * (Double(min(max(status.progress, 0), 100)) / 100.0)
            }
            return 0.42
        case let .waitingForServer(_, _, status):
            if let status {
                return max(0.75, 0.30 + 0.62 * (Double(min(max(status.progress, 0), 100)) / 100.0))
            }
            return 0.82
        case .connecting:
            return 0.94
        }
    }
}
