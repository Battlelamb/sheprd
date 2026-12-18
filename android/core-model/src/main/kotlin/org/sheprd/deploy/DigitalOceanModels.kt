package org.sheprd.deploy

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlin.math.abs

object DigitalOceanConstants {
    const val API_BASE = "https://api.digitalocean.com/v2"
    const val TOKENS_URL = "https://cloud.digitalocean.com/account/api/tokens"
    const val SERVER_TAG = "sheprd-server"
    const val RELAY_TAG = "sheprd-relay"
    const val DROPLET_IMAGE = "ubuntu-24-04-x64"
}

/**
 * Suggested sizes available before sign-in, complemented by the live
 * DigitalOcean `/v2/sizes` catalog up to the biggest droplets available.
 */
enum class ServerPreset(
    val slug: String,
    val title: String,
    val vcpus: Int,
    val memoryGb: Int,
    val diskGb: Int,
    val estMonthlyUsd: Int,
) {
    STARTER("s-1vcpu-2gb", "Starter", 1, 2, 50, 12),
    SMALL("s-2vcpu-4gb", "Small", 2, 4, 80, 24),
    STANDARD("s-4vcpu-8gb", "Standard", 4, 8, 160, 48),
    FAST("c-8", "Fast", 8, 16, 100, 168),
    HEAVY("c-16", "Heavy", 16, 32, 200, 336),
    MONSTER("c-32", "Monster", 32, 64, 400, 672),
    ULTRA("c-48", "Ultra", 48, 96, 600, 1008),
    MAX("c-60", "Max", 60, 120, 750, 1260),
    ;

    val summary: String
        get() = "$vcpus vCPU · $memoryGb GB · ~\$$estMonthlyUsd/mo"

    fun fallbackSize(): DropletSize = DropletSize(
        slug = slug,
        memoryMb = memoryGb * 1024,
        vcpus = vcpus,
        diskGb = diskGb,
        priceMonthly = estMonthlyUsd.toDouble(),
        priceHourly = estMonthlyUsd.toDouble() / 672.0,
        regions = emptyList(),
        available = true,
        description = if (slug.startsWith("s-")) "Basic" else "CPU-Optimized",
    )
}

@Serializable
data class DropletSize(
    val slug: String,
    @SerialName("memory") val memoryMb: Int,
    val vcpus: Int,
    @SerialName("disk") val diskGb: Int,
    @SerialName("price_monthly") val priceMonthly: Double,
    @SerialName("price_hourly") val priceHourly: Double,
    val regions: List<String> = emptyList(),
    val available: Boolean = true,
    val description: String = "",
) {
    val memoryGb: Int
        get() = (memoryMb + 512) / 1024

    fun availableIn(region: String): Boolean =
        available && (regions.isEmpty() || region in regions)

    val tier: String
        get() = when {
            slug.startsWith("c-") || slug.startsWith("c2-") -> "CPU-Optimized"
            slug.startsWith("g-") || slug.startsWith("gd-") -> "General Purpose"
            slug.startsWith("m-") || slug.startsWith("m3-") || slug.startsWith("m6-") -> "Memory-Optimized"
            slug.startsWith("so-") || slug.startsWith("so1_5-") -> "Storage-Optimized"
            slug.startsWith("gpu-") -> "GPU"
            else -> "Basic"
        }

    /** The named preset this size is, if it is one. */
    val preset: ServerPreset?
        get() = ServerPreset.entries.firstOrNull { it.slug == slug }

    val specs: String
        get() {
            val storage = if (slug.startsWith("s-")) "SSD" else "NVMe"
            return "$vcpus vCPU · $memoryGb GB · $diskGb GB $storage"
        }

    val monthlyPrice: String
        get() = String.format(java.util.Locale.US, "$%,.0f/mo", priceMonthly)

    companion object {
        const val MIN_MEMORY_MB = 2048
    }
}

object DropletSizing {
    fun sizesForRegion(sizes: List<DropletSize>, region: String): List<DropletSize> =
        sizes
            .filter { it.memoryMb >= DropletSize.MIN_MEMORY_MB && it.availableIn(region) }
            .sortedWith(
                compareBy<DropletSize>({ it.vcpus }, { it.memoryMb }, { it.priceMonthly }, { it.slug }),
            )

    /** The sizes matching what a person typed: a slug, a preset's name, a tier, or an amount of vCPU or GB. */
    fun search(sizes: List<DropletSize>, query: String): List<DropletSize> {
        val q = query.trim().lowercase()
        if (q.isEmpty()) return sizes
        return sizes.filter { size ->
            q in size.slug.lowercase() ||
                q in size.tier.lowercase() ||
                q in size.preset?.title.orEmpty().lowercase() ||
                q in "${size.vcpus} vcpu" ||
                q in "${size.memoryGb} gb"
        }
    }

    fun resolveForRegion(desiredSlug: String, region: String, liveSizes: List<DropletSize>): String? {
        if (liveSizes.isEmpty()) return desiredSlug
        val available = sizesForRegion(liveSizes, region)
        if (available.isEmpty()) return null
        if (available.any { it.slug == desiredSlug }) return desiredSlug
        val target = liveSizes.firstOrNull { it.slug == desiredSlug }?.let { it.vcpus to it.memoryMb }
            ?: ServerPreset.entries.firstOrNull { it.slug == desiredSlug }?.let { it.vcpus to (it.memoryGb * 1024) }
            ?: (8 to (16 * 1024))
        return available.minWithOrNull(
            compareBy<DropletSize>(
                { abs(it.vcpus - target.first) * 4 + abs(it.memoryMb - target.second) / 1024 },
                { it.priceMonthly },
            ),
        )?.slug
    }
}

@Serializable
data class DropletRegion(
    val slug: String,
    val name: String,
    val available: Boolean = true,
) {
    companion object {
        val defaults: List<DropletRegion> = listOf(
            DropletRegion("nyc3", "New York 3"),
            DropletRegion("sfo3", "San Francisco 3"),
            DropletRegion("nyc1", "New York 1"),
            DropletRegion("atl1", "Atlanta 1"),
            DropletRegion("tor1", "Toronto 1"),
            DropletRegion("lon1", "London 1"),
            DropletRegion("ams3", "Amsterdam 3"),
            DropletRegion("fra1", "Frankfurt 1"),
            DropletRegion("sgp1", "Singapore 1"),
            DropletRegion("blr1", "Bangalore 1"),
            DropletRegion("syd1", "Sydney 1"),
        )
    }
}

@Serializable
data class DigitalOceanSshKey(
    val id: Long,
    val name: String,
    val fingerprint: String = "",
)

data class DropletSummary(
    val id: Long,
    val name: String,
    val status: String,
    val region: String,
    val sizeSlug: String,
    val vcpus: Int,
    val memoryMb: Int,
    val ipv4: String?,
    val createdAt: String,
) {
    val memoryGb: Int
        get() = (memoryMb + 512) / 1024

    val relayUrl: String?
        get() = ipv4?.let { "https://${it.replace('.', '-')}.sslip.io" }
}

data class DigitalOceanCatalog(
    val sizes: List<DropletSize> = emptyList(),
    val regions: List<DropletRegion> = DropletRegion.defaults,
    val sshKeys: List<DigitalOceanSshKey> = emptyList(),
    val droplets: List<DropletSummary> = emptyList(),
)

enum class CodingAgentChoice(val key: String, val label: String) {
    CLAUDE("claude", "Claude Code"),
    CODEX("codex", "Codex"),
    OPENCODE("opencode", "OpenCode"),
    GEMINI("gemini", "Gemini CLI"),
    COPILOT("copilot", "Copilot"),
    PI("pi", "Pi"),
    KIMI("kimi", "Kimi Code"),
}

@Serializable
data class ServerBootstrapInfo(
    val computer: String,
    val relay: String,
    val fingerprint: String,
    val route: String,
    val identity: String,
    val relays: List<String> = emptyList(),
    val device: String? = null,
)

enum class BootstrapStepState {
    PENDING,
    RUNNING,
    DONE,
    FAILED,
    UNKNOWN;

    companion object {
        fun parse(raw: String): BootstrapStepState = when (raw) {
            "pending" -> PENDING
            "running" -> RUNNING
            "done" -> DONE
            "failed" -> FAILED
            else -> UNKNOWN
        }
    }
}

@Serializable
data class BootstrapStep(
    val id: String,
    val label: String,
    val state: String = "pending",
) {
    val parsedState: BootstrapStepState
        get() = BootstrapStepState.parse(state)
}

@Serializable
data class ServerBootstrapStatus(
    val phase: String,
    val message: String = "",
    val progress: Int = 0,
    val steps: List<BootstrapStep> = emptyList(),
    val error: String? = null,
)

sealed interface ServerDeployStep {
    val title: String
    val progress: Float
    val bootstrapStatus: ServerBootstrapStatus?
        get() = null

    data object CreatingDroplet : ServerDeployStep {
        override val title: String = "Creating DigitalOcean droplet…"
        override val progress: Float = 0.14f
    }

    data class WaitingForIp(val name: String) : ServerDeployStep {
        override val title: String = "Waiting for $name public IP…"
        override val progress: Float = 0.28f
    }

    data class BootingAndInstalling(
        val ip: String,
        val relayUrl: String,
        override val bootstrapStatus: ServerBootstrapStatus? = null,
    ) : ServerDeployStep {
        override val title: String
            get() = bootstrapStatus?.message?.trim()?.takeIf { it.isNotEmpty() }
                ?: "Installing Sheprd & relay on $ip…"
        override val progress: Float
            get() = bootstrapStatus?.let {
                0.30f + 0.62f * (it.progress.coerceIn(0, 100) / 100f)
            } ?: 0.42f
    }

    data class WaitingForServer(
        val ip: String,
        val relayUrl: String,
        override val bootstrapStatus: ServerBootstrapStatus? = null,
    ) : ServerDeployStep {
        override val title: String
            get() = bootstrapStatus?.message?.trim()?.takeIf { it.isNotEmpty() }
                ?: "Relay is online — finishing Sheprd startup…"
        override val progress: Float
            get() = bootstrapStatus?.let {
                maxOf(0.75f, 0.30f + 0.62f * (it.progress.coerceIn(0, 100) / 100f))
            } ?: 0.82f
    }

    data object Connecting : ServerDeployStep {
        override val title: String = "Saving encrypted tunnel & connecting…"
        override val progress: Float = 0.94f
    }
}
