#if DEBUG
import SheprdRemoteCore

/// Sample DigitalOcean account data for `-demoServerDeploy YES`: a few sizes
/// of each tier, the default regions, and one running server.
enum ServerDeployDemo {
    static let catalog = DigitalOceanCatalog(
        sizes: ServerPreset.allCases.map(\.fallbackSize) + [
            size("s-2vcpu-2gb", vcpus: 2, gb: 2, disk: 60, price: 18),
            size("s-8vcpu-16gb", vcpus: 8, gb: 16, disk: 320, price: 96),
            size("g-4vcpu-16gb", vcpus: 4, gb: 16, disk: 50, price: 126),
            size("g-16vcpu-64gb", vcpus: 16, gb: 64, disk: 200, price: 504),
            size("m-4vcpu-32gb", vcpus: 4, gb: 32, disk: 100, price: 168),
            size("m3-32vcpu-256gb", vcpus: 32, gb: 256, disk: 960, price: 2100),
        ],
        droplets: [
            DropletSummary(
                id: 1, name: "sheprd-ams3-91bc", status: "active", region: "ams3", sizeSlug: "c-8",
                vcpus: 8, memoryMB: 16384, ipv4: "203.0.113.7", createdAt: "2026-12-08T09:12:00Z"
            ),
        ]
    )

    static let bootstrapStatus = ServerBootstrapStatus(
        phase: "install",
        message: "Installing coding agents…",
        progress: 62,
        steps: [
            BootstrapStep(id: "relay", label: "Private relay with HTTPS", state: .done),
            BootstrapStep(id: "sheprd", label: "Sheprd and herdr-core", state: .done),
            BootstrapStep(id: "agents", label: "Claude Code and Codex", state: .running),
            BootstrapStep(id: "pair", label: "Pair this iPhone", state: .pending),
        ]
    )

    private static func size(_ slug: String, vcpus: Int, gb: Int, disk: Int, price: Double) -> DropletSize {
        DropletSize(
            slug: slug, memoryMB: gb * 1024, vcpus: vcpus, diskGB: disk, priceMonthly: price,
            priceHourly: price / 672, regions: [], available: true, description: ""
        )
    }
}
#endif
