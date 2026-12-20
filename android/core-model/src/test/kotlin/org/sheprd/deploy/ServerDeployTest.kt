package org.sheprd.deploy

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.SheprdJson
import org.sheprd.vault.VaultEntry
import org.sheprd.vault.VaultScope
import java.util.Base64

class ServerDeployTest {
    private val sampleSizes = listOf(
        DropletSize("s-1vcpu-1gb", 1024, 1, 25, 6.0, 0.009, listOf("nyc3"), true, "Basic"),
        DropletSize("c-8", 16384, 8, 100, 168.0, 0.25, listOf("nyc3"), true, "CPU-Optimized"),
        DropletSize("c-60", 122880, 60, 750, 1260.0, 1.875, listOf("nyc3", "fra1"), true, "CPU-Optimized"),
        DropletSize("m3-32vcpu-256gb", 262144, 32, 960, 2100.0, 3.125, listOf("nyc3", "fra1"), true, "Memory-Optimized"),
    )

    @Test
    fun filtersTinyAndIncludesBiggestDroplets() {
        val nyc = DropletSizing.sizesForRegion(sampleSizes, "nyc3")
        assertEquals(listOf("c-8", "m3-32vcpu-256gb", "c-60"), nyc.map { it.slug })
        assertEquals("CPU-Optimized", nyc.last().tier)
        assertEquals("Memory-Optimized", nyc[1].tier)
    }

    @Test
    fun resolvesFallbackWhenRegionLacksSlug() {
        assertEquals("c-8", DropletSizing.resolveForRegion("c-8", "nyc3", sampleSizes))
        assertEquals("c-60", DropletSizing.resolveForRegion("c-8", "fra1", sampleSizes))
        assertNull(DropletSizing.resolveForRegion("c-8", "missing", sampleSizes))
    }

    @Test
    fun validatesNameAndDomain() {
        assertEquals("my-server-1", ServerCloudInit.normalizeServerName("My-Server-1"))
        assertEquals("box.example.org", ServerCloudInit.normalizeDomain(" box.example.org. "))
        assertNull(ServerCloudInit.normalizeDomain("   "))
    }

    @Test(expected = IllegalArgumentException::class)
    fun rejectsUnsafeServerName() {
        ServerCloudInit.normalizeServerName("bad;rm -rf /")
    }

    @Test
    fun rendersParallelCloudInitWithPreEnrolledPhone() {
        val rendered = ServerCloudInit.render(
            ServerCloudInit.Params(
                serverName = "sheprd-nyc3-1234",
                bootstrapSecret = "sec_xyz",
                phone = ServerCloudInit.PhoneEnrollment(
                    deviceId = "dev-android-1",
                    name = "Pixel",
                    publicKey = "PublicKeyB64",
                    dial = "DialPub",
                    tunnel = "TunnelPub",
                ),
                agents = listOf(CodingAgentChoice.CLAUDE, CodingAgentChoice.CODEX, CodingAgentChoice.OPENCODE, CodingAgentChoice.KIMI),
            ),
        )
        val entry = VaultEntry(
            id = "vault-canary-id", name = "VAULT_CANARY_KEY", scope = VaultScope(anyComputer = true),
            created = 1, updated = 1, sealed = "vault-canary-sealed",
        )
        assertTrue(entry.deployable)
        val files = rendered.lines().map(String::trim).filter { it.startsWith("content: ") }.mapNotNull {
            runCatching { Base64.getDecoder().decode(it.removePrefix("content: ")).decodeToString() }.getOrNull()
        }
        assertTrue(files.isNotEmpty())
        for (part in files + rendered) {
            for (marker in listOf(entry.name, entry.id, entry.sealed, "/api/v2/vault/", "vault.deploy")) {
                assertFalse(part.contains(marker))
            }
        }
        assertTrue(rendered.startsWith("#cloud-config\n"))
        assertTrue(rendered.contains("ssh_pwauth: false"))
        assertTrue(rendered.contains("ssh_pwauth: false\n"))
        assertTrue(rendered.contains("/opt/sheprd-relay/compose.yml"))
        assertTrue(rendered.contains("/opt/sheprd-server/setup.sh"))

        val setupB64 = rendered
            .substringAfter("path: /opt/sheprd-server/setup.sh\n")
            .lines()
            .first { it.trim().startsWith("content: ") }
            .trim()
            .removePrefix("content: ")
        val decoded = String(Base64.getDecoder().decode(setupB64), Charsets.UTF_8)
        assertTrue(decoded.contains("install_sheprd &"))
        assertTrue(decoded.contains("install_relay &"))
        assertTrue(decoded.contains("sheprd-bootstrap-shred"))
        assertTrue(decoded.contains("LISTEN_TOKEN=\$(openssl rand -hex 24)"))
        assertTrue(decoded.contains("sheprd-block-imds.service"))
        assertTrue(decoded.contains("sec_xyz"))
        assertTrue(decoded.contains("ensure_cosign"))
        assertTrue(decoded.contains("\"\$COSIGN\" verify-blob"))
        assertTrue(decoded.contains("chmod 700 /opt/sheprd-relay/bootstrap"))
        assertTrue(decoded.contains("chmod -R go-rwx /var/lib/cloud/instance"))
        assertTrue(decoded.contains("rm -f /var/lib/cloud/instance/user-data*"))
        assertTrue(decoded.contains("0o600"))
        assertTrue(!decoded.contains("0o644"))

        val agentsB64 = rendered
            .substringAfter("path: /opt/sheprd-server/install-agents.sh\n")
            .lines()
            .first { it.trim().startsWith("content: ") }
            .trim()
            .removePrefix("content: ")
        val agentsScript = String(Base64.getDecoder().decode(agentsB64), Charsets.UTF_8)
        assertTrue(!agentsScript.contains("| bash"))
        assertTrue(!agentsScript.contains("claude.ai/install.sh"))
        assertTrue(!agentsScript.contains("opencode.ai/install"))
        assertTrue(!agentsScript.contains("astral.sh/uv/install.sh"))
        assertTrue(agentsScript.contains("fetch_verified"))
        assertTrue(agentsScript.contains("@agentclientprotocol/claude-agent-acp@"))
        assertTrue(agentsScript.contains("kimi-cli==1.52.0"))
        assertTrue(agentsScript.contains("npm install --ignore-scripts -g --prefix \"\$HOME/.local\""))

        val caddyB64 = rendered
            .substringAfter("path: /opt/sheprd-relay/Caddyfile\n")
            .lines()
            .first { it.trim().startsWith("content: ") }
            .trim()
            .removePrefix("content: ")
        val caddy = String(Base64.getDecoder().decode(caddyB64), Charsets.UTF_8)
        assertTrue(caddy.contains("route /bootstrap* {"))
        assertTrue(caddy.contains("/bootstrap/info"))
        assertTrue(caddy.contains("/bootstrap/status"))
        assertTrue(!caddy.contains("handle /bootstrap*"))
    }

    @Test
    fun decodesBootstrapInfo() {
        val json = """{"computer":"sheprd-nyc3-1234","relay":"https://203-0-113-10.sslip.io","fingerprint":"AA:BB","route":"r1","identity":"i1","relays":["https://203-0-113-10.sslip.io"],"device":"dev-android-1"}"""
        val info = SheprdJson.decodeFromString<ServerBootstrapInfo>(json)
        assertEquals("sheprd-nyc3-1234", info.computer)
        assertEquals("dev-android-1", info.device)
        assertEquals(listOf("https://203-0-113-10.sslip.io"), info.relays)
    }

    @Test
    fun oauthPkceAndCallbackValidation() {
        val challenge = DigitalOceanOAuth.pkceChallenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")
        assertEquals("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM", challenge)

        val code = DigitalOceanOAuth.parseCallback(
            "sheprd://oauth/digitalocean?code=abc123&state=st42",
            expectedState = "st42",
        ).getOrThrow()
        assertEquals("abc123", code)

        val stored = DigitalOceanStoredAuth.OAuth(
            DigitalOceanOAuthTokens(
                clientId = "cid-1",
                accessToken = "doo_v1_tok",
                refreshToken = "dor_v1_ref",
                expiresAtUnix = 9_999_999_999L,
            ),
        )
        assertEquals(stored, DigitalOceanStoredAuth.decodeStored(stored.encodeStored()))
        assertEquals(
            DigitalOceanStoredAuth.PersonalToken("dop_v1_legacy"),
            DigitalOceanStoredAuth.decodeStored("dop_v1_legacy"),
        )
    }

    @Test
    fun bootstrapStatusDecodesAndAdvancesProgress() {
        val raw = """
            {"phase":"installing","message":"Verifying private relay...","progress":60,"steps":[{"id":"firewall","label":"Configure firewall & network","state":"done"},{"id":"relay","label":"Verify & start private relay","state":"running"},{"id":"future","label":"Future step","state":"custom_state"}]}
        """.trimIndent()
        val status = SheprdJson.decodeFromString<ServerBootstrapStatus>(raw)
        assertEquals("installing", status.phase)
        assertEquals(60, status.progress)
        assertEquals(3, status.steps.size)
        assertEquals(BootstrapStepState.DONE, status.steps[0].parsedState)
        assertEquals(BootstrapStepState.RUNNING, status.steps[1].parsedState)
        assertEquals(BootstrapStepState.UNKNOWN, status.steps[2].parsedState)

        val step = ServerDeployStep.BootingAndInstalling("1.2.3.4", "https://1-2-3-4.sslip.io", status)
        assertEquals("Verifying private relay...", step.title)
        assertTrue(step.progress > 0.65f && step.progress < 0.70f)
    }

    @Test
    fun sizeSearchMatchesPresetNamesSlugsAndAmounts() {
        val sizes = ServerPreset.entries.map { it.fallbackSize() }
        assertEquals(sizes, DropletSizing.search(sizes, "  "))
        assertEquals(listOf("c-8"), DropletSizing.search(sizes, "Fast").map { it.slug })
        assertEquals(listOf("c-60"), DropletSizing.search(sizes, "120 GB").map { it.slug })
        assertEquals(
            listOf("s-1vcpu-2gb", "s-2vcpu-4gb", "s-4vcpu-8gb"),
            DropletSizing.search(sizes, "basic").map { it.slug },
        )
        assertEquals(emptyList<DropletSize>(), DropletSizing.search(sizes, "nothing"))
    }

    @Test
    fun smallerPresetsAreAvailableBeforeSignInAndMatchRegionalSizes() {
        val sizes = ServerPreset.entries.map { it.fallbackSize() }
        val regional = DropletSizing.sizesForRegion(sizes, "nyc3")
        assertEquals(sizes.take(2), regional.take(2))
        val starter = DropletSizing.search(regional, "Starter").single()
        assertEquals("1 vCPU · 2 GB · 50 GB SSD", starter.specs)
        assertEquals("$12/mo", starter.monthlyPrice)
        val small = DropletSizing.search(regional, "Small").single()
        assertEquals("2 vCPU · 4 GB · 80 GB SSD", small.specs)
        assertEquals("$24/mo", small.monthlyPrice)
    }

    @Test
    fun sizeNamesItsPresetSpecsAndMonthlyPrice() {
        val ultra = ServerPreset.ULTRA.fallbackSize()
        assertEquals(ServerPreset.ULTRA, ultra.preset)
        assertEquals("48 vCPU · 96 GB · 600 GB NVMe", ultra.specs)
        assertEquals("$1,008/mo", ultra.monthlyPrice)
        assertEquals(null, ultra.copy(slug = "c-60-intel").preset)
    }
}
