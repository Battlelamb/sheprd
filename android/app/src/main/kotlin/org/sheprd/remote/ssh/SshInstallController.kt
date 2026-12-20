package org.sheprd.remote.ssh

import android.content.Context
import android.os.Build
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.sheprd.deploy.CodingAgentChoice
import org.sheprd.fleetlog.SshAuthMethod
import org.sheprd.fleetlog.SshEnrolledHost
import org.sheprd.fleetlog.SshHostKeyInfo
import org.sheprd.fleetlog.SshHostRelaySigning
import org.sheprd.fleetlog.SshInstallPhase
import org.sheprd.fleetlog.SshInstallRequest
import org.sheprd.fleetlog.SshInstallSnapshot
import org.sheprd.fleetlog.SshInstallerBridge
import org.sheprd.fleetlog.SshPhoneEnrollment
import org.sheprd.fleetlog.SshRelayConfigEntry
import org.sheprd.fleetlog.SshTarget
import org.sheprd.model.Computer
import org.sheprd.model.Fingerprint
import org.sheprd.model.RelayRecord
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.net.DeviceKey

enum class SshAuthChoice(val label: String) {
    PRIVATE_KEY("SSH Key"),
    PASSWORD("Password"),
}

data class PendingHostKeyTrust(
    val target: SshTarget,
    val hostKey: SshHostKeyInfo,
)

data class HostKeyMismatchAlert(
    val target: SshTarget,
    val previous: SshHostKeyInfo,
    val presented: SshHostKeyInfo,
)

data class SshInstallUiState(
    val targetText: String = "",
    val authChoice: SshAuthChoice = SshAuthChoice.PRIVATE_KEY,
    val pastedPrivateKey: String = "",
    val keyPassphrase: String = "",
    /** Kept strictly in memory; cleared immediately after auth or cancel. */
    val password: String = "",
    val enableRelays: Boolean = true,
    val selectedAgents: Set<CodingAgentChoice> = emptySet(),
    val savedKeyMeta: SavedSshKeyMeta? = null,
    val knownHosts: Map<String, SshHostKeyInfo> = emptyMap(),
    val recentHosts: List<String> = emptyList(),
    val probingHostKey: Boolean = false,
    val startingInstall: Boolean = false,
    val pendingTrust: PendingHostKeyTrust? = null,
    val hostKeyMismatch: HostKeyMismatchAlert? = null,
    val snapshot: SshInstallSnapshot? = null,
    val elapsedSeconds: Int = 0,
    val installingTarget: String? = null,
    val completedComputerName: String? = null,
    val completedUsedRelay: Boolean = false,
    val errorMessage: String? = null,
    val failure: String? = null,
) {
    val isInstalling: Boolean
        get() {
            if (probingHostKey || startingInstall) return true
            val phase = snapshot?.phase ?: return false
            return phase in setOf(
                SshInstallPhase.CONNECTING,
                SshInstallPhase.PREFLIGHT,
                SshInstallPhase.INSTALLING,
                SshInstallPhase.ENROLLING,
                SshInstallPhase.AWAITING_RELAY_SIGNATURE,
            )
        }

    val showsInWorkspaces: Boolean
        get() = installingTarget != null && (isInstalling || failure != null)

    val hasKeyMaterial: Boolean
        get() = savedKeyMeta != null || pastedPrivateKey.isNotBlank()

    val canStart: Boolean
        get() {
            if (isInstalling || pendingTrust != null || hostKeyMismatch != null) return false
            if (targetText.isBlank()) return false
            return when (authChoice) {
                SshAuthChoice.PRIVATE_KEY -> hasKeyMaterial
                SshAuthChoice.PASSWORD -> password.isNotEmpty()
            }
        }
}

/**
 * Coordinates native SSH host installation on Android via `crates/sheprd-ssh`
 * (`SshInstallerBridge` / JNI): Keystore-encrypted SSH key management, strict
 * TOFU host-key pinning, live step streaming, Keystore-signed `relay-enroll`,
 * and zero-touch registration into [FleetController].
 */
class SshInstallController(
    context: Context,
    private val fleet: FleetController,
    private val bridge: SshInstallerBridge = SshInstallerBridge(),
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val store = SshKeyStore(context.applicationContext)
    val discovery = SshHostDiscovery(context.applicationContext)

    private val _ui = MutableStateFlow(SshInstallUiState())
    val ui: StateFlow<SshInstallUiState> = _ui.asStateFlow()

    private var loaded = false
    private var activeJobId: String? = null
    private var activeJob: Job? = null
    private var timerJob: Job? = null
    private var generation = 0L

    fun loadSavedStateIfNeeded() {
        if (loaded) return
        loaded = true
        _ui.update {
            it.copy(
                savedKeyMeta = store.loadKeyMeta(),
                knownHosts = store.loadKnownHosts(),
                recentHosts = store.loadRecentHosts(),
            )
        }
    }

    fun updateTarget(value: String) = _ui.update { it.copy(targetText = value, errorMessage = null) }
    fun updateAuthChoice(choice: SshAuthChoice) = _ui.update { it.copy(authChoice = choice, errorMessage = null) }
    fun updatePastedPrivateKey(value: String) = _ui.update { it.copy(pastedPrivateKey = value, errorMessage = null) }
    fun updateKeyPassphrase(value: String) = _ui.update { it.copy(keyPassphrase = value, errorMessage = null) }
    fun updatePassword(value: String) = _ui.update { it.copy(password = value, errorMessage = null) }
    fun toggleRelays(enabled: Boolean) = _ui.update { it.copy(enableRelays = enabled) }

    fun toggleAgent(agent: CodingAgentChoice) {
        _ui.update { cur ->
            val next = if (agent in cur.selectedAgents) cur.selectedAgents - agent else cur.selectedAgents + agent
            cur.copy(selectedAgents = next)
        }
    }

    fun applyDiscoveredHost(host: DiscoveredSshHost) {
        _ui.update { cur ->
            val trimmed = cur.targetText.trim()
            val at = trimmed.lastIndexOf('@')
            val prefix = if (at >= 0) trimmed.substring(0, at + 1) else ""
            val hostPart = if (host.port != 22 && host.host.contains(':') && !host.host.startsWith('[')) {
                "[${host.host}]"
            } else {
                host.host
            }
            val formatted = if (host.port == 22) "$prefix$hostPart" else "$prefix$hostPart:${host.port}"
            cur.copy(targetText = formatted, errorMessage = null)
        }
    }

    fun generateSavedKey() {
        val comment = "sheprd-" + Build.MODEL.lowercase().replace(Regex("[^a-z0-9-]"), "-").take(24)
        scope.launch {
            runCatching {
                withContext(Dispatchers.IO) {
                    val pair = bridge.generateKey(comment)
                    val meta = SavedSshKeyMeta(
                        algorithm = pair.algorithm,
                        publicKeyOpenssh = pair.publicKeyOpenssh,
                        fingerprintSha256 = pair.fingerprintSha256,
                    )
                    store.savePrivateKey(pair.privateKeyOpenssh, meta)
                    meta
                }
            }.onSuccess { meta ->
                _ui.update {
                    it.copy(
                        savedKeyMeta = meta,
                        pastedPrivateKey = "",
                        keyPassphrase = "",
                        authChoice = SshAuthChoice.PRIVATE_KEY,
                        errorMessage = null,
                    )
                }
            }.onFailure { err ->
                _ui.update { it.copy(errorMessage = err.message ?: "Could not generate SSH key.") }
            }
        }
    }

    fun saveImportedKey(rawKey: String, passphrase: String? = null) {
        scope.launch {
            runCatching {
                withContext(Dispatchers.IO) {
                    val inspected = bridge.inspectKey(rawKey, passphrase?.ifEmpty { null })
                    val meta = SavedSshKeyMeta(
                        algorithm = inspected.algorithm,
                        publicKeyOpenssh = inspected.publicKeyOpenssh,
                        fingerprintSha256 = inspected.fingerprintSha256,
                    )
                    store.savePrivateKey(rawKey, meta)
                    meta
                }
            }.onSuccess { meta ->
                _ui.update {
                    it.copy(
                        savedKeyMeta = meta,
                        pastedPrivateKey = "",
                        authChoice = SshAuthChoice.PRIVATE_KEY,
                        errorMessage = null,
                    )
                }
            }.onFailure { err ->
                _ui.update { it.copy(errorMessage = err.message ?: "Invalid SSH private key.") }
            }
        }
    }

    fun forgetSavedKey() {
        store.clearSavedKey()
        _ui.update { it.copy(savedKeyMeta = null) }
    }

    fun forgetHostKey(hostId: String) {
        val next = _ui.value.knownHosts - hostId
        store.saveKnownHosts(next)
        _ui.update { it.copy(knownHosts = next) }
    }

    fun beginInstall() {
        val snap = _ui.value
        if (snap.isInstalling) return

        val target = try {
            SshTarget.parse(snap.targetText)
        } catch (err: Exception) {
            _ui.update { it.copy(errorMessage = err.message ?: "Invalid SSH target.") }
            return
        }

        val gen = ++generation
        // Immediate synchronous feedback before network probe.
        _ui.update {
            it.copy(
                probingHostKey = true,
                installingTarget = target.displaySpec,
                pendingTrust = null,
                hostKeyMismatch = null,
                completedComputerName = null,
                errorMessage = null,
                failure = null,
            )
        }

        activeJob = scope.launch {
            runCatching {
                withContext(Dispatchers.IO) { bridge.probeHostKey(target.host, target.port) }
            }.onSuccess { hostKey ->
                if (generation != gen) return@launch
                _ui.update { it.copy(probingHostKey = false) }
                val pinned = _ui.value.knownHosts[target.hostKeyId]
                when {
                    pinned == null -> {
                        _ui.update { it.copy(pendingTrust = PendingHostKeyTrust(target, hostKey)) }
                    }
                    pinned.fingerprintSha256 == hostKey.fingerprintSha256 -> {
                        startVerifiedInstall(target, hostKey)
                    }
                    else -> {
                        _ui.update { it.copy(hostKeyMismatch = HostKeyMismatchAlert(target, pinned, hostKey)) }
                    }
                }
            }.onFailure { err ->
                if (err is CancellationException) throw err
                if (generation == gen) {
                    _ui.update {
                        it.copy(
                            probingHostKey = false,
                            errorMessage = err.message ?: "Could not reach SSH host.",
                        )
                    }
                }
            }
        }
    }

    fun trustPendingHostKey() {
        val pending = _ui.value.pendingTrust ?: return
        val nextHosts = _ui.value.knownHosts + (pending.target.hostKeyId to pending.hostKey)
        store.saveKnownHosts(nextHosts)
        _ui.update { it.copy(pendingTrust = null, knownHosts = nextHosts) }
        startVerifiedInstall(pending.target, pending.hostKey)
    }

    fun replaceChangedHostKey() {
        val mismatch = _ui.value.hostKeyMismatch ?: return
        val nextHosts = _ui.value.knownHosts + (mismatch.target.hostKeyId to mismatch.presented)
        store.saveKnownHosts(nextHosts)
        _ui.update { it.copy(hostKeyMismatch = null, knownHosts = nextHosts) }
        startVerifiedInstall(mismatch.target, mismatch.presented)
    }

    fun dismissTrustPrompt() {
        _ui.update { it.copy(pendingTrust = null, hostKeyMismatch = null) }
    }

    fun cancelInstall() {
        generation += 1
        activeJob?.cancel()
        activeJob = null
        val jobId = activeJobId
        activeJobId = null
        if (jobId != null) {
            scope.launch(Dispatchers.IO) { runCatching { bridge.cancelInstall(jobId) } }
        }
        stopTimer()
        _ui.update {
            it.copy(
                password = "",
                keyPassphrase = "",
                probingHostKey = false,
                startingInstall = false,
                pendingTrust = null,
                hostKeyMismatch = null,
                snapshot = null,
                installingTarget = null,
                failure = null,
            )
        }
    }

    fun startAnother() {
        _ui.update {
            it.copy(
                completedComputerName = null,
                completedUsedRelay = false,
                snapshot = null,
                installingTarget = null,
                errorMessage = null,
                failure = null,
            )
        }
    }

    fun dismissFailedInstall() {
        _ui.update { it.copy(installingTarget = null, failure = null) }
    }

    private fun startVerifiedInstall(target: SshTarget, hostKey: SshHostKeyInfo) {
        val snap = _ui.value
        if (snap.isInstalling) return
        val auth: SshAuthMethod = when (snap.authChoice) {
            SshAuthChoice.PRIVATE_KEY -> {
                val pem = snap.pastedPrivateKey.trim().ifEmpty { store.loadPrivateKey().orEmpty() }
                if (pem.isEmpty()) {
                    _ui.update { it.copy(errorMessage = "Generate, import, or paste an SSH private key first.") }
                    return
                }
                SshAuthMethod.PrivateKey(pem, snap.keyPassphrase.ifEmpty { null })
            }
            SshAuthChoice.PASSWORD -> {
                if (snap.password.isEmpty()) {
                    _ui.update { it.copy(errorMessage = "Enter the SSH password.") }
                    return
                }
                SshAuthMethod.Password(snap.password)
            }
        }

        val gen = ++generation
        // Mark installing synchronously before launching async work so duplicate taps cannot overlap.
        val recent = (listOf(target.displaySpec) + snap.recentHosts.filterNot { it == target.displaySpec }).take(6)
        store.saveRecentHosts(recent)
        _ui.update {
            it.copy(
                password = "",
                keyPassphrase = "",
                startingInstall = true,
                snapshot = null,
                installingTarget = target.displaySpec,
                recentHosts = recent,
                elapsedSeconds = 0,
                completedComputerName = null,
                errorMessage = null,
                failure = null,
            )
        }
        startTimer(gen)

        val agents = CodingAgentChoice.entries.filter { it in snap.selectedAgents }.map { it.key }
        val wantRelays = snap.enableRelays
        val defaultPins = org.sheprd.remote.data.UserSettings.defaultRelays.associate {
            it.endpoint.trimEnd('/') to it.quicPin
        }
        val savedRelays = fleet.settings.value.relays
            .filter { it.enabled }
            .map { relay ->
                val normalized = relay.endpoint.trimEnd('/')
                val pin = relay.quicPin?.takeIf { it.isNotBlank() } ?: defaultPins[normalized]
                if (wantRelays && isPublicSheprdRelay(normalized) && pin.isNullOrBlank()) {
                    _ui.update {
                        it.copy(
                            startingInstall = false,
                            installingTarget = null,
                            errorMessage = "Could not verify a certificate pin for ${relay.endpoint}. Retry, or turn off Reach Over Relays.",
                        )
                    }
                    stopTimer()
                    return
                }
                SshRelayConfigEntry(
                    endpoint = relay.endpoint,
                    name = relay.name.ifBlank { null },
                    pin = pin,
                )
            }

        activeJob = scope.launch {
            try {
                val deviceKey = DeviceKey.create()
                val relayKeys = fleet.relayManager.createEphemeralKeys()
                val relayPub = relayKeys.wirePublic()

                val request = SshInstallRequest(
                    target = target,
                    auth = auth,
                    expectedHostKey = hostKey.fingerprintSha256,
                    phone = SshPhoneEnrollment(
                        name = Build.MODEL.ifBlank { "Android" },
                        publicKey = deviceKey.publicKeyBase64Url,
                    ),
                    agents = agents,
                    relays = savedRelays,
                    enableRelays = wantRelays && savedRelays.isNotEmpty(),
                )

                val jobId = withContext(Dispatchers.IO) { bridge.startInstall(request) }
                if (generation != gen) {
                    withContext(Dispatchers.IO) { runCatching { bridge.cancelInstall(jobId) } }
                    return@launch
                }
                activeJobId = jobId

                var submittedRelay = false
                while (isActive && generation == gen) {
                    ensureActive()
                    val current = withContext(Dispatchers.IO) { bridge.pollInstall(jobId) }
                    if (generation != gen) return@launch
                    _ui.update { it.copy(startingInstall = false, snapshot = current) }

                    val enrolledForRelay = current.enrolled
                    if (current.phase == SshInstallPhase.AWAITING_RELAY_SIGNATURE &&
                        !submittedRelay &&
                        enrolledForRelay != null
                    ) {
                        submittedRelay = true
                        val signedJson = buildSignedRelayRequest(
                            enrolled = enrolledForRelay,
                            deviceKey = deviceKey,
                            dial = relayPub.dial,
                            tunnel = relayPub.tunnel,
                        )
                        withContext(Dispatchers.IO) { bridge.submitRelayEnroll(jobId, signedJson) }
                    }

                    when (current.phase) {
                        SshInstallPhase.DONE -> {
                            val enrolled = current.enrolled
                                ?: error("Host completed without enrollment credentials.")
                            val fingerprint = Fingerprint.parse(enrolled.fingerprint)
                                ?: error("Host returned an invalid certificate fingerprint.")
                            val relayRecord = current.relayInfo?.let { info ->
                                fleet.relayManager.saveKeys(enrolled.device, relayKeys)
                                RelayRecord(
                                    route = info.route,
                                    identity = info.identity,
                                    relays = info.relays,
                                )
                            }
                            val computer = Computer(
                                device = enrolled.device,
                                name = enrolled.computer,
                                origins = enrolled.origins,
                                fingerprint = fingerprint,
                                keyKind = deviceKey.kind,
                                keyRef = deviceKey.keyRef,
                                relay = relayRecord,
                            )
                            fleet.addComputer(computer)
                            _ui.update {
                                it.copy(
                                    completedComputerName = enrolled.computer,
                                    completedUsedRelay = relayRecord != null,
                                    installingTarget = null,
                                )
                            }
                            finish(gen)
                            return@launch
                        }
                        SshInstallPhase.FAILED -> {
                            error(current.error ?: current.message)
                        }
                        SshInstallPhase.CANCELLED -> {
                            finish(gen)
                            return@launch
                        }
                        else -> delay(350L)
                    }
                }
            } catch (err: CancellationException) {
                throw err
            } catch (err: Exception) {
                if (generation == gen) {
                    val msg = err.message ?: "SSH installation failed."
                    _ui.update { it.copy(errorMessage = msg, failure = msg) }
                    finish(gen)
                }
            }
        }
    }

    private fun buildSignedRelayRequest(
        enrolled: SshEnrolledHost,
        deviceKey: DeviceKey,
        dial: String,
        tunnel: String,
    ): String? {
        val nowMs = System.currentTimeMillis()
        val msg = SshHostRelaySigning.message(
            fingerprintHex = enrolled.fingerprint,
            device = enrolled.device,
            dial = dial,
            tunnel = tunnel,
            signedMs = nowMs,
        ) ?: return null
        val sig = runCatching { deviceKey.signBase64Url(msg) }.getOrNull() ?: return null
        return SshHostRelaySigning.requestJson(
            fingerprint = enrolled.fingerprint,
            device = enrolled.device,
            dial = dial,
            tunnel = tunnel,
            signedMs = nowMs,
            signature = sig,
        )
    }

    private fun startTimer(gen: Long) {
        stopTimer()
        timerJob = scope.launch {
            while (isActive && generation == gen) {
                delay(1_000L)
                if (generation == gen) {
                    _ui.update { it.copy(elapsedSeconds = it.elapsedSeconds + 1) }
                }
            }
        }
    }

    private fun stopTimer() {
        timerJob?.cancel()
        timerJob = null
    }

    private fun finish(gen: Long) {
        if (generation != gen) return
        activeJob = null
        activeJobId = null
        _ui.update { it.copy(probingHostKey = false, startingInstall = false) }
        stopTimer()
    }

    private fun isPublicSheprdRelay(endpoint: String): Boolean {
        val host = runCatching { java.net.URI(endpoint).host?.lowercase().orEmpty() }.getOrDefault("")
        return host == "relay.sheprd.org" || host.endsWith(".relay.sheprd.org")
    }

    /** Populates deterministic preview state for debug emulator screenshots (`sshInstallStage`). */
    internal fun applyPreviewStage(stage: String) {
        loaded = true
        val baseKey = SavedSshKeyMeta(
            algorithm = "ssh-ed25519",
            publicKeyOpenssh = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockPreviewKeyForSheprdRemote sheprd-android",
            fingerprintSha256 = "SHA256:k9xP2vL8mQ4nR7tW1yZ3bC6dF9gH0jK2lM4nP6qR8sT",
        )
        val base = SshInstallUiState(
            targetText = "penso@studio-linux.local",
            authChoice = SshAuthChoice.PRIVATE_KEY,
            enableRelays = true,
            selectedAgents = setOf(CodingAgentChoice.CLAUDE, CodingAgentChoice.CODEX),
            savedKeyMeta = baseKey,
            recentHosts = listOf("penso@studio-linux.local", "deploy@prod-box.ts.net"),
        )
        _ui.value = when (stage) {
            "verify" -> base.copy(
                pendingTrust = PendingHostKeyTrust(
                    target = SshTarget(user = "penso", host = "studio-linux.local", port = 22),
                    hostKey = SshHostKeyInfo(
                        algorithm = "ssh-ed25519",
                        fingerprintSha256 = "SHA256:7fK3mN9pQ2rS5tU8vW1xY4zA6bC9dE2fG5hJ8kL1mN4",
                        publicKeyOpenssh = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHostKeyPreview",
                    ),
                ),
            )
            "progress" -> base.copy(
                installingTarget = "penso@studio-linux.local",
                elapsedSeconds = 18,
                snapshot = SshInstallSnapshot(
                    jobId = "preview-1",
                    phase = SshInstallPhase.INSTALLING,
                    message = "Installing sheprd-remote-control & sheprd-acp…",
                    steps = listOf(
                        org.sheprd.fleetlog.SshInstallStep("connect", "Connect over SSH", org.sheprd.fleetlog.SshStepState.DONE),
                        org.sheprd.fleetlog.SshInstallStep("preflight", "Inspect host", org.sheprd.fleetlog.SshStepState.DONE),
                        org.sheprd.fleetlog.SshInstallStep("core", "Install herdr-core", org.sheprd.fleetlog.SshStepState.DONE),
                        org.sheprd.fleetlog.SshInstallStep("sheprd", "Install Sheprd daemon", org.sheprd.fleetlog.SshStepState.RUNNING),
                        org.sheprd.fleetlog.SshInstallStep("agents", "Install coding agents", org.sheprd.fleetlog.SshStepState.PENDING),
                        org.sheprd.fleetlog.SshInstallStep("enroll", "Start & pair this phone", org.sheprd.fleetlog.SshStepState.PENDING),
                    ),
                    preflight = org.sheprd.fleetlog.SshPreflightInfo(
                        os = "linux",
                        arch = "x86_64",
                        osPretty = "Ubuntu 24.04.2 LTS",
                        hostname = "studio-linux",
                        user = "penso",
                    ),
                    logTail = listOf(
                        "[preflight] Linux x86_64 (Ubuntu 24.04.2 LTS)",
                        "[herdr-core] Verified SHA-256 and installed ~/.local/bin/herdr-core",
                        "[sheprd] Downloading latest verified sheprd-remote-control + sheprd-acp...",
                    ),
                ),
            )
            else -> base
        }
    }
}
