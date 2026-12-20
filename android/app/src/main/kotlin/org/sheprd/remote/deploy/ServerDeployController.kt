package org.sheprd.remote.deploy

import android.content.Context
import android.net.Uri
import android.os.Build
import androidx.browser.customtabs.CustomTabsIntent
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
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
import org.sheprd.deploy.DigitalOceanCatalog
import org.sheprd.deploy.DigitalOceanOAuth
import org.sheprd.deploy.DigitalOceanPendingOAuth
import org.sheprd.deploy.DigitalOceanStoredAuth
import org.sheprd.deploy.DropletSize
import org.sheprd.deploy.DropletSizing
import org.sheprd.deploy.DropletSummary
import org.sheprd.deploy.ServerCloudInit
import org.sheprd.deploy.ServerDeployStep
import org.sheprd.deploy.ServerPreset
import org.sheprd.model.Computer
import org.sheprd.model.Fingerprint
import org.sheprd.model.RelayRecord
import org.sheprd.relay.SavedRelay
import org.sheprd.remote.SheprdApp
import org.sheprd.remote.vault.VaultAuthorizer
import org.sheprd.remote.vault.VaultDestination
import org.sheprd.remote.vault.VaultPhase
import org.sheprd.remote.vault.VaultResult
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.net.DeviceKey
import java.util.UUID

data class ServerDeployUiState(
    val token: String = "",
    val tokenSaved: Boolean = false,
    val signedInWithOAuth: Boolean = false,
    val signingIn: Boolean = false,
    val loadingCatalog: Boolean = false,
    val catalog: DigitalOceanCatalog = DigitalOceanCatalog(),
    val selectedSizeSlug: String = ServerPreset.FAST.slug,
    val region: String = "nyc3",
    val serverName: String = ServerCloudInit.defaultServerName("nyc3"),
    val customDomain: String = "",
    val selectedAgents: Set<CodingAgentChoice> = setOf(CodingAgentChoice.CLAUDE, CodingAgentChoice.CODEX),
    val addRelayToPhone: Boolean = true,
    val secrets: DeploySecrets = DeploySecrets(),
    val activeStep: ServerDeployStep? = null,
    val elapsedSeconds: Int = 0,
    val completedServerName: String? = null,
    val completedRelayUrl: String? = null,
    val errorMessage: String? = null,
    val destroyingIds: Set<Long> = emptySet(),
    /** The server being created, kept after a failure until dismissed. */
    val target: DeployTarget? = null,
    /** Why the deploy of [target] failed. */
    val failure: String? = null,
) {
    val isDeploying: Boolean
        get() = activeStep != null

    /** Whether Workspaces lists [target]: while it deploys, or after it failed. */
    val showsInWorkspaces: Boolean
        get() = target != null && (isDeploying || failure != null)

    val hasAccount: Boolean
        get() = tokenSaved || token.isNotBlank()

    val availableSizes: List<DropletSize>
        get() {
            val live = DropletSizing.sizesForRegion(catalog.sizes, region)
            return live.ifEmpty { ServerPreset.entries.map { it.fallbackSize() } }
        }

    val selectedSize: DropletSize?
        get() = availableSizes.firstOrNull { it.slug == selectedSizeSlug }
}

/** The droplet a deploy creates, named as Workspaces shows it before it pairs. */
data class DeployTarget(
    val name: String,
    val region: String,
    val sizeSlug: String,
)

/**
 * Coordinates one-tap DigitalOcean full Sheprd server + private relay deployment
 * on Android, using in-app Chrome Custom Tabs OAuth 2.0 PKCE + DCR (with PAT
 * fallback), keeping all private keys inside Android Keystore / RelayManager,
 * and registering the ready server directly into [FleetController].
 */
class ServerDeployController(
    context: Context,
    private val fleet: FleetController,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val tokenStore = DigitalOceanTokenStore(context.applicationContext)
    private val client = DigitalOceanClient()

    private val preferences = context.getSharedPreferences("vault.deploy", Context.MODE_PRIVATE)
    private val vault by lazy { SheprdApp.from(context).vault }
    private val _ui = MutableStateFlow(ServerDeployUiState(secrets = DeploySecrets.restore(preferences)))
    val ui: StateFlow<ServerDeployUiState> = _ui.asStateFlow()

    private var storedAuth: DigitalOceanStoredAuth? = null
    private var pendingOAuth: DigitalOceanPendingOAuth? = null
    private var signInJob: Job? = null
    private var signInGeneration = 0L
    private var customTabLaunched = false
    private var deployJob: Job? = null
    private var deployGeneration = 0L
    private var timerJob: Job? = null
    private var loadedInitial = false

    fun loadSavedTokenIfNeeded() {
        if (loadedInitial) return
        loadedInitial = true
        val auth = DigitalOceanStoredAuth.decodeStored(tokenStore.load()) ?: return
        storedAuth = auth
        _ui.update {
            it.copy(
                token = if (auth.isOAuth) "" else auth.bearer,
                tokenSaved = true,
                signedInWithOAuth = auth.isOAuth,
            )
        }
        refreshCatalog()
    }

    /** Starts in-app DigitalOcean OAuth 2.0 PKCE sign-in via Chrome Custom Tabs. */
    fun signInWithDigitalOcean(context: Context) {
        if (_ui.value.signingIn || _ui.value.isDeploying) return
        signInJob?.cancel()
        val gen = ++signInGeneration
        customTabLaunched = false
        _ui.update { it.copy(signingIn = true, errorMessage = null) }
        signInJob = scope.launch {
            runCatching {
                val clientId = client.registerPublicOAuthClient()
                val state = DigitalOceanOAuth.randomUrlSafe(16)
                val verifier = DigitalOceanOAuth.randomUrlSafe(32)
                val challenge = DigitalOceanOAuth.pkceChallenge(verifier)
                val authorizeUrl = DigitalOceanOAuth.buildAuthorizeUrl(
                    clientId = clientId,
                    state = state,
                    challenge = challenge,
                )
                DigitalOceanPendingOAuth(
                    clientId = clientId,
                    redirectUri = DigitalOceanOAuth.MOBILE_REDIRECT_URI,
                    state = state,
                    codeVerifier = verifier,
                    authorizeUrl = authorizeUrl,
                )
            }.onSuccess { pending ->
                if (signInGeneration != gen) return@launch
                pendingOAuth = pending
                customTabLaunched = true
                runCatching {
                    CustomTabsIntent.Builder().build().launchUrl(context, Uri.parse(pending.authorizeUrl))
                }.onFailure { err ->
                    if (signInGeneration != gen) return@launch
                    pendingOAuth = null
                    customTabLaunched = false
                    _ui.update {
                        it.copy(
                            signingIn = false,
                            errorMessage = err.message ?: "Could not open DigitalOcean sign-in.",
                        )
                    }
                    return@launch
                }
                // Safety timeout if the browser tab is abandoned without returning to this activity.
                delay(5 * 60_000L)
                if (signInGeneration == gen && pendingOAuth?.state == pending.state && _ui.value.signingIn) {
                    cancelSignIn()
                }
            }.onFailure { err ->
                if (err is CancellationException) throw err
                if (signInGeneration != gen) return@launch
                pendingOAuth = null
                customTabLaunched = false
                _ui.update {
                    it.copy(
                        signingIn = false,
                        errorMessage = err.message ?: "DigitalOcean sign-in failed.",
                    )
                }
            }
        }
    }

    /** Cancels an in-flight or abandoned DigitalOcean OAuth sign-in so the user can retry. */
    fun cancelSignIn() {
        signInGeneration += 1
        signInJob?.cancel()
        signInJob = null
        pendingOAuth = null
        customTabLaunched = false
        _ui.update { it.copy(signingIn = false, loadingCatalog = false) }
    }

    /**
     * Called from [org.sheprd.remote.MainActivity.onResume]. Because Android delivers
     * `onNewIntent` (which consumes [pendingOAuth] synchronously) before `onResume`,
     * reaching `onResume` with [customTabLaunched] and [pendingOAuth] still set means
     * the user dismissed the Custom Tab without finishing sign-in.
     */
    fun onActivityResumed() {
        if (customTabLaunched && pendingOAuth != null && _ui.value.signingIn) {
            cancelSignIn()
        }
    }

    /** Completes the PKCE code exchange when `sheprd://oauth/digitalocean` returns. */
    fun handleOAuthCallback(callbackUrl: String) {
        val pending = pendingOAuth ?: return
        pendingOAuth = null
        customTabLaunched = false
        signInJob?.cancel()
        val gen = ++signInGeneration
        val codeResult = DigitalOceanOAuth.parseCallback(callbackUrl, pending.state)
        val code = codeResult.getOrElse { err ->
            signInJob = null
            _ui.update { it.copy(signingIn = false, errorMessage = err.message ?: "Sign-in failed.") }
            return
        }
        _ui.update { it.copy(signingIn = true, loadingCatalog = true, errorMessage = null) }
        signInJob = scope.launch {
            val auth = runCatching {
                val tokens = client.exchangeOAuthCode(
                    clientId = pending.clientId,
                    code = code,
                    redirectUri = pending.redirectUri,
                    codeVerifier = pending.codeVerifier,
                )
                ensureActive()
                if (signInGeneration != gen) return@runCatching null
                val saved = DigitalOceanStoredAuth.OAuth(tokens)
                tokenStore.save(saved.encodeStored())
                saved
            }.getOrElse { err ->
                if (err is CancellationException) throw err
                if (signInGeneration == gen) {
                    signInJob = null
                    _ui.update {
                        it.copy(
                            signingIn = false,
                            loadingCatalog = false,
                            errorMessage = err.message ?: "DigitalOcean sign-in failed.",
                        )
                    }
                }
                return@launch
            } ?: return@launch

            if (signInGeneration != gen) return@launch
            storedAuth = auth
            _ui.update {
                it.copy(
                    token = "",
                    tokenSaved = true,
                    signingIn = false,
                    signedInWithOAuth = true,
                    errorMessage = null,
                )
            }

            runCatching {
                client.fetchCatalog(auth.tokens.accessToken)
            }.onSuccess { catalog ->
                if (signInGeneration != gen) return@launch
                signInJob = null
                applyCatalog(token = "", catalog = catalog, saved = true)
            }.onFailure { err ->
                if (err is CancellationException) throw err
                if (signInGeneration != gen) return@launch
                signInJob = null
                _ui.update {
                    it.copy(
                        loadingCatalog = false,
                        errorMessage = err.message ?: "Failed to load account.",
                    )
                }
            }
        }
    }

    private suspend fun resolveBearerToken(expectedGen: Long): String {
        if (signInGeneration != expectedGen) throw CancellationException("Account changed")
        val current = storedAuth
        if (current != null) {
            return when (current) {
                is DigitalOceanStoredAuth.PersonalToken -> client.cleanToken(current.token)
                is DigitalOceanStoredAuth.OAuth -> {
                    val refreshToken = current.tokens.refreshToken
                    if (current.tokens.isExpiring() && refreshToken != null) {
                        val refreshed = client.refreshOAuthToken(
                            current.tokens.clientId,
                            refreshToken,
                        )
                        if (signInGeneration != expectedGen) {
                            throw CancellationException("Account changed")
                        }
                        val updated = DigitalOceanStoredAuth.OAuth(refreshed)
                        tokenStore.save(updated.encodeStored())
                        storedAuth = updated
                        refreshed.accessToken
                    } else {
                        current.tokens.accessToken
                    }
                }
            }
        }
        val cleaned = client.cleanToken(_ui.value.token)
        if (signInGeneration != expectedGen) throw CancellationException("Account changed")
        val auth = DigitalOceanStoredAuth.PersonalToken(cleaned)
        tokenStore.save(auth.encodeStored())
        storedAuth = auth
        return cleaned
    }

    fun updateToken(value: String) {
        _ui.update { it.copy(token = value, errorMessage = null) }
    }

    fun updateServerName(value: String) {
        _ui.update { it.copy(serverName = value) }
    }

    fun updateCustomDomain(value: String) {
        _ui.update { it.copy(customDomain = value) }
    }

    fun toggleAddRelay(enabled: Boolean) {
        _ui.update { it.copy(addRelayToPhone = enabled) }
    }

    fun toggleAgent(agent: CodingAgentChoice) {
        _ui.update { cur ->
            val next = if (agent in cur.selectedAgents) cur.selectedAgents - agent else cur.selectedAgents + agent
            cur.copy(selectedAgents = next)
        }
    }

    fun selectSize(slug: String) {
        _ui.update { it.copy(selectedSizeSlug = slug) }
    }

    fun selectRegion(region: String) {
        _ui.update { cur ->
            val resolved = DropletSizing.resolveForRegion(cur.selectedSizeSlug, region, cur.catalog.sizes)
                ?: cur.selectedSizeSlug
            cur.copy(
                region = region,
                selectedSizeSlug = resolved,
                serverName = ServerCloudInit.defaultServerName(region),
            )
        }
    }

    fun saveTokenAndRefresh() {
        val raw = _ui.value.token.trim()
        if (raw.isEmpty()) {
            _ui.update { it.copy(errorMessage = "Enter a valid DigitalOcean API token.") }
            return
        }
        cancelSignIn()
        val gen = signInGeneration
        _ui.update { it.copy(loadingCatalog = true, errorMessage = null) }
        scope.launch {
            runCatching {
                val cleaned = client.cleanToken(raw)
                val catalog = client.fetchCatalog(cleaned)
                ensureActive()
                if (signInGeneration != gen) return@runCatching null
                val auth = DigitalOceanStoredAuth.PersonalToken(cleaned)
                tokenStore.save(auth.encodeStored())
                Triple(auth, cleaned, catalog)
            }.onSuccess { result ->
                val (auth, cleaned, catalog) = result ?: return@launch
                if (signInGeneration != gen) return@launch
                storedAuth = auth
                _ui.update { it.copy(signedInWithOAuth = false) }
                applyCatalog(cleaned, catalog, saved = true)
            }.onFailure { err ->
                if (err is CancellationException) throw err
                if (signInGeneration != gen) return@launch
                _ui.update { it.copy(loadingCatalog = false, errorMessage = err.message ?: "Failed to load account.") }
            }
        }
    }

    fun refreshCatalog() {
        if (!_ui.value.hasAccount) return
        val gen = signInGeneration
        _ui.update { it.copy(loadingCatalog = true, errorMessage = null) }
        scope.launch {
            runCatching {
                val bearer = resolveBearerToken(gen)
                client.fetchCatalog(bearer)
            }
                .onSuccess { catalog ->
                    if (signInGeneration != gen) return@launch
                    applyCatalog(_ui.value.token, catalog, saved = _ui.value.tokenSaved)
                }
                .onFailure { err ->
                    if (err is CancellationException) throw err
                    if (signInGeneration != gen) return@launch
                    _ui.update { it.copy(loadingCatalog = false, errorMessage = err.message ?: "Failed to load account.") }
                }
        }
    }

    fun forgetToken() {
        val old = storedAuth
        cancelSignIn()
        storedAuth = null
        tokenStore.clear()
        _ui.update {
            it.copy(
                token = "",
                tokenSaved = false,
                signedInWithOAuth = false,
                signingIn = false,
                catalog = DigitalOceanCatalog(),
                errorMessage = null,
            )
        }
        if (old is DigitalOceanStoredAuth.OAuth) {
            scope.launch { client.revokeOAuthToken(old.tokens.accessToken) }
        }
    }

    fun toggleSecret(id: String, checked: Boolean) {
        _ui.update { cur ->
            val ids = cur.secrets.selected
            cur.copy(secrets = cur.secrets.copy(selected = if (checked) ids + id else ids - id))
        }
    }

    fun clearDelivery() {
        _ui.update { cur ->
            if (cur.secrets.busy) cur else cur.copy(secrets = DeploySecrets(selected = cur.secrets.selected))
        }
        ui.value.secrets.persist(preferences)
    }

    fun retryDelivery() {
        _ui.update { it.copy(secrets = it.secrets.copy(automatic = true, attempt = it.secrets.attempt + 1)) }
    }

    internal suspend fun deliverSecrets(authorizer: VaultAuthorizer) {
        val batch = ui.value.secrets
        if (batch.busy || !batch.automatic || batch.remaining.isEmpty()) return
        _ui.update { it.copy(secrets = batch.copy(busy = true, automatic = false)) }
        val jobs = batch.remaining.map { VaultDestination(it, batch.device, batch.pin) }
        try {
            vault.runBatch(jobs, fleet, authorizer) { index, result ->
                _ui.update { cur ->
                    val results = cur.secrets.results + (jobs[index].id to result)
                    cur.copy(secrets = cur.secrets.copy(results = results))
                }
                if (result == VaultResult.WRITTEN) ui.value.secrets.persist(preferences)
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Unlock was cancelled or unavailable. Keep the pending IDs for Retry.
        } finally {
            _ui.update { cur ->
                cur.copy(secrets = cur.secrets.copy(
                    busy = false,
                    results = cur.secrets.results.filterValues { it != VaultResult.SENDING },
                ))
            }
        }
    }

    fun deploy() {
        val snap = _ui.value
        if (snap.isDeploying || snap.secrets.busy || snap.secrets.remaining.isNotEmpty()) return
        val state = vault.state.value
        val selected = if (state.phase == VaultPhase.Ready) {
            state.file.entries.filter { it.deployable && it.id in snap.secrets.selected }.map { it.id }.toSet()
        } else emptySet()
        preferences.edit().putStringSet("last", selected).apply()

        val gen = ++deployGeneration
        // Immediate synchronous feedback before any network call.
        _ui.update {
            it.copy(
                activeStep = ServerDeployStep.CreatingDroplet,
                elapsedSeconds = 0,
                completedServerName = null,
                completedRelayUrl = null,
                errorMessage = null,
                target = DeployTarget(
                    name = snap.serverName.trim().ifBlank { ServerCloudInit.defaultServerName(snap.region) },
                    region = snap.region,
                    sizeSlug = snap.selectedSizeSlug,
                ),
                failure = null,
            )
        }
        startTimer(gen)

        val accountGen = signInGeneration
        deployJob = scope.launch {
            var createdDroplet: DropletSummary? = null
            var bearerForCleanup: String? = null
            try {
                val token = resolveBearerToken(accountGen)
                bearerForCleanup = token
                _ui.update { it.copy(tokenSaved = true) }

                // Generate device & relay keys locally; private halves NEVER leave Android.
                val deviceKey = DeviceKey.create()
                val deviceId = UUID.randomUUID().toString().replace("-", "")
                val relayKeys = fleet.relayManager.createEphemeralKeys()
                val relayPub = relayKeys.wirePublic()

                val serverName = ServerCloudInit.normalizeServerName(
                    snap.serverName.ifBlank { ServerCloudInit.defaultServerName(snap.region) },
                )
                val customDomain = ServerCloudInit.normalizeDomain(snap.customDomain.ifBlank { null })
                val sizeSlug = DropletSizing.resolveForRegion(snap.selectedSizeSlug, snap.region, snap.catalog.sizes)
                    ?: throw DigitalOceanApiException("Selected droplet size is unavailable in ${snap.region}.")

                val bootstrapSecret = ServerCloudInit.randomSecret()
                val userData = ServerCloudInit.render(
                    ServerCloudInit.Params(
                        serverName = serverName,
                        customDomain = customDomain,
                        bootstrapSecret = bootstrapSecret,
                        phone = ServerCloudInit.PhoneEnrollment(
                            deviceId = deviceId,
                            name = Build.MODEL.ifBlank { "Android" },
                            publicKey = deviceKey.publicKeyBase64Url,
                            dial = relayPub.dial,
                            tunnel = relayPub.tunnel,
                        ),
                        agents = CodingAgentChoice.entries.filter { it in snap.selectedAgents },
                    ),
                )

                ensureActive()
                val created = client.createDroplet(
                    token = token,
                    name = serverName,
                    region = snap.region,
                    size = sizeSlug,
                    sshKeys = snap.catalog.sshKeys.map { it.id },
                    userData = userData,
                )
                createdDroplet = created
                upsertDroplet(created)
                ensureActive()

                if (deployGeneration == gen) {
                    _ui.update {
                        it.copy(
                            activeStep = ServerDeployStep.WaitingForIp(created.name),
                            target = DeployTarget(created.name, snap.region, sizeSlug),
                        )
                    }
                }
                val active = client.waitForPublicIp(token, created.id)
                createdDroplet = active
                upsertDroplet(active)
                val ip = active.ipv4 ?: throw DigitalOceanApiException("No public IP assigned.")
                val relayUrl = customDomain?.let { "https://$it" }
                    ?: "https://${ip.replace('.', '-')}.sslip.io"

                if (deployGeneration == gen) {
                    _ui.update { it.copy(activeStep = ServerDeployStep.BootingAndInstalling(ip, relayUrl)) }
                }
                val info = client.pollBootstrap(
                    relayUrl = relayUrl,
                    bootstrapSecret = bootstrapSecret,
                    expectedIp = if (customDomain == null) ip else null,
                    onRelayUp = {
                        if (deployGeneration == gen) {
                            _ui.update { cur ->
                                cur.copy(
                                    activeStep = ServerDeployStep.WaitingForServer(
                                        ip = ip,
                                        relayUrl = relayUrl,
                                        bootstrapStatus = cur.activeStep?.bootstrapStatus,
                                    ),
                                )
                            }
                        }
                    },
                    onStatus = { status ->
                        if (deployGeneration == gen) {
                            _ui.update { cur ->
                                val next = if (cur.activeStep is ServerDeployStep.WaitingForServer) {
                                    ServerDeployStep.WaitingForServer(ip, relayUrl, status)
                                } else {
                                    ServerDeployStep.BootingAndInstalling(ip, relayUrl, status)
                                }
                                cur.copy(activeStep = next)
                            }
                        }
                    },
                )

                ensureActive()
                if (deployGeneration == gen) {
                    _ui.update { it.copy(activeStep = ServerDeployStep.Connecting) }
                }
                val fingerprint = Fingerprint.parse(info.fingerprint)
                    ?: throw DigitalOceanApiException("Invalid server fingerprint.")
                val finalDeviceId = info.device ?: deviceId
                fleet.relayManager.saveKeys(finalDeviceId, relayKeys)
                val computer = Computer(
                    device = finalDeviceId,
                    name = info.computer,
                    origins = emptyList(),
                    fingerprint = fingerprint,
                    keyKind = deviceKey.kind,
                    keyRef = deviceKey.keyRef,
                    relay = RelayRecord(
                        route = info.route,
                        identity = info.identity,
                        relays = info.relays.ifEmpty { listOf(relayUrl) },
                    ),
                )
                fleet.addComputer(computer)

                if (snap.addRelayToPhone) {
                    fleet.repository.updateSettings { settings ->
                        if (settings.relays.any { it.endpoint.equals(relayUrl, ignoreCase = true) }) {
                            settings
                        } else {
                            settings.copy(
                                relays = settings.relays + SavedRelay(
                                    endpoint = relayUrl,
                                    name = info.computer,
                                    region = snap.region,
                                ),
                            )
                        }
                    }
                }

                upsertDroplet(active)
                if (deployGeneration == gen) {
                    _ui.update { cur ->
                        cur.copy(
                            secrets = DeploySecrets(selected, finalDeviceId, fingerprint.hex, selected.toList()),
                            completedServerName = info.computer,
                            completedRelayUrl = relayUrl,
                            target = null,
                            serverName = ServerCloudInit.defaultServerName(snap.region),
                        )
                    }
                    ui.value.secrets.persist(preferences)
                    finishDeploy(gen)
                }
            } catch (_: CancellationException) {
                val created = createdDroplet
                val bearer = bearerForCleanup
                if (created != null && bearer != null) {
                    withContext(NonCancellable) {
                        runCatching { client.destroyDroplet(bearer, created.id) }
                            .onSuccess {
                                _ui.update { cur ->
                                    cur.copy(
                                        catalog = cur.catalog.copy(
                                            droplets = cur.catalog.droplets.filterNot { it.id == created.id },
                                        ),
                                    )
                                }
                            }
                    }
                }
                finishDeploy(gen)
            } catch (err: Exception) {
                if (deployGeneration == gen) {
                    val message = err.message ?: "Deployment failed."
                    _ui.update { it.copy(errorMessage = message, failure = message) }
                    finishDeploy(gen)
                }
            }
        }
    }

    fun cancelDeploy() {
        deployGeneration += 1
        deployJob?.cancel()
        deployJob = null
        clearDeployUi()
        dismissFailedDeploy()
    }

    /** Drops a failed deploy from Workspaces. */
    fun dismissFailedDeploy() {
        _ui.update { it.copy(target = null, failure = null) }
    }

    fun destroyDroplet(droplet: DropletSummary) {
        if (droplet.id in _ui.value.destroyingIds) return
        if (!_ui.value.hasAccount) return
        val accountGen = signInGeneration
        _ui.update { it.copy(destroyingIds = it.destroyingIds + droplet.id, errorMessage = null) }
        scope.launch {
            runCatching {
                val bearer = resolveBearerToken(accountGen)
                client.destroyDroplet(bearer, droplet.id)
            }
                .onSuccess {
                    _ui.update { cur ->
                        val nextDroplets = if (signInGeneration == accountGen) {
                            cur.catalog.droplets.filterNot { it.id == droplet.id }
                        } else {
                            cur.catalog.droplets
                        }
                        cur.copy(
                            destroyingIds = cur.destroyingIds - droplet.id,
                            catalog = cur.catalog.copy(droplets = nextDroplets),
                        )
                    }
                }
                .onFailure { err ->
                    _ui.update { cur ->
                        cur.copy(
                            destroyingIds = cur.destroyingIds - droplet.id,
                            errorMessage = if (signInGeneration == accountGen && err !is CancellationException) {
                                err.message ?: "Failed to destroy droplet."
                            } else {
                                cur.errorMessage
                            },
                        )
                    }
                    if (err is CancellationException) throw err
                }
        }
    }

    private fun applyCatalog(token: String, catalog: DigitalOceanCatalog, saved: Boolean) {
        _ui.update { cur ->
            val nextRegion = if (catalog.regions.any { it.slug == cur.region }) {
                cur.region
            } else {
                catalog.regions.firstOrNull()?.slug ?: cur.region
            }
            val nextSize = DropletSizing.resolveForRegion(cur.selectedSizeSlug, nextRegion, catalog.sizes)
                ?: cur.selectedSizeSlug
            cur.copy(
                token = token,
                tokenSaved = saved,
                loadingCatalog = false,
                catalog = catalog,
                region = nextRegion,
                selectedSizeSlug = nextSize,
                errorMessage = null,
            )
        }
    }

    private fun upsertDroplet(droplet: DropletSummary) {
        _ui.update { cur ->
            val updated = if (cur.catalog.droplets.any { it.id == droplet.id }) {
                cur.catalog.droplets.map { if (it.id == droplet.id) droplet else it }
            } else {
                listOf(droplet) + cur.catalog.droplets
            }
            cur.copy(catalog = cur.catalog.copy(droplets = updated))
        }
    }

    private fun startTimer(generation: Long) {
        timerJob?.cancel()
        timerJob = scope.launch {
            while (isActive && deployGeneration == generation) {
                delay(1_000)
                if (deployGeneration == generation) {
                    _ui.update { it.copy(elapsedSeconds = it.elapsedSeconds + 1) }
                }
            }
        }
    }

    private fun finishDeploy(generation: Long) {
        if (deployGeneration != generation) return
        deployJob = null
        clearDeployUi()
    }

    private fun clearDeployUi() {
        timerJob?.cancel()
        timerJob = null
        _ui.update { it.copy(activeStep = null) }
    }
}
