import AuthenticationServices
import Foundation
import SheprdRemoteCore
import UIKit

/// A DigitalOcean server currently being created/installed, shown live in
/// Workspaces until cloud-init completes and the paired `Computer` takes over.
struct PendingServerDeploy: Equatable, Identifiable {
    let id: String
    let name: String
    let region: String
    let sizeSlug: String
    let step: ServerDeployStep
    let elapsedSeconds: Int
}

/// A DigitalOcean server deployment that failed after starting, kept visible in
/// Workspaces until dismissed or retried so hidden deploys never vanish silently.
struct FailedServerDeploy: Equatable, Identifiable {
    let id: String
    let name: String
    let region: String
    let sizeSlug: String
    let message: String
}

/// What Workspaces shows for an active or recently failed DigitalOcean deploy.
enum WorkspaceDeployEntry: Equatable {
    case deploying(PendingServerDeploy)
    case failed(FailedServerDeploy)

    var id: String {
        switch self {
        case let .deploying(item): item.id
        case let .failed(item): item.id
        }
    }

    var name: String {
        switch self {
        case let .deploying(item): item.name
        case let .failed(item): item.name
        }
    }

    var region: String {
        switch self {
        case let .deploying(item): item.region
        case let .failed(item): item.region
        }
    }

    var sizeSlug: String {
        switch self {
        case let .deploying(item): item.sizeSlug
        case let .failed(item): item.sizeSlug
        }
    }
}

/// Coordinates DigitalOcean authentication (OAuth 2.0 PKCE + DCR via in-app
/// `ASWebAuthenticationSession`, or Keychain-stored API token fallback), live
/// droplet catalog loading up to the largest droplets, parallel server + relay
/// deployment, and zero-touch encrypted pairing into `AppModel`.
@MainActor
@Observable
final class ServerDeployModel {
    private static let tokenAccount = "digitalocean.api.token"

    var token = ""
    private(set) var storedAuth: DigitalOceanStoredAuth?
    private(set) var signingIn = false
    private(set) var loadingCatalog = false
    private(set) var catalog = DigitalOceanCatalog()

    var selectedSizeSlug = ServerPreset.fast.slug
    var region = "nyc3"
    var serverName = ServerCloudInit.defaultServerName(region: "nyc3")
    var customDomain = ""
    var selectedAgents: Set<CodingAgentChoice> = [.claude, .codex]
    var addRelayToPhone = true
    let secrets = DeploySecrets()

    private(set) var activeStep: ServerDeployStep?
    private(set) var elapsedSeconds = 0
    private(set) var deployingName: String?
    private(set) var deployingRegion: String?
    private(set) var deployingSizeSlug: String?
    private(set) var failedDeploy: FailedServerDeploy?
    private(set) var completedServerName: String?
    private(set) var completedRelayURL: String?
    private(set) var accountErrorMessage: String?
    private(set) var deployErrorMessage: String?
    private(set) var destroyingIDs: Set<Int> = []

    private var deployTask: Task<Void, Never>?
    private var deployGeneration: UInt64 = 0
    private var accountGeneration: UInt64 = 0
    private var timerTask: Task<Void, Never>?
    private var backgroundTaskID: UIBackgroundTaskIdentifier = .invalid
    private var authAnchor: WebAuthAnchor?
    private var authSession: ASWebAuthenticationSession?
    private let client = DigitalOceanClient()
    private let oauth = DigitalOceanOAuth()

    var isDeploying: Bool { activeStep != nil }
    var pendingDeploy: PendingServerDeploy? {
        guard let activeStep else { return nil }
        let trimmed = serverName.trimmingCharacters(in: .whitespacesAndNewlines)
        let name = (deployingName?.isEmpty == false ? deployingName : nil)
            ?? (trimmed.isEmpty ? "DigitalOcean server" : trimmed)
        return PendingServerDeploy(
            id: "deploy/\(deployGeneration)",
            name: name,
            region: deployingRegion ?? region,
            sizeSlug: deployingSizeSlug ?? selectedSizeSlug,
            step: activeStep,
            elapsedSeconds: elapsedSeconds
        )
    }
    var workspaceEntry: WorkspaceDeployEntry? {
        if let pending = pendingDeploy { return .deploying(pending) }
        if let failed = failedDeploy { return .failed(failed) }
        return nil
    }
    var hasWorkspaceEntry: Bool { workspaceEntry != nil }
    var tokenSaved: Bool { storedAuth != nil }
    var isSignedInWithOAuth: Bool { storedAuth?.isOAuth == true }
    var hasAccount: Bool {
        storedAuth != nil || !token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var availableSizes: [DropletSize] {
        let live = DropletSizing.sizes(in: region, from: catalog.sizes)
        return live.isEmpty ? ServerPreset.allCases.map(\.fallbackSize) : live
    }

    var selectedSize: DropletSize? {
        availableSizes.first(where: { $0.slug == selectedSizeSlug })
    }

    /// The selected region's name, such as "New York 3".
    var regionName: String {
        catalog.regions.first(where: { $0.slug == region })?.name ?? region
    }

    /// Deploying needs a saved account, not only a typed token.
    var canDeploy: Bool { tokenSaved && !isDeploying && !signingIn && !secrets.hasPending }

    /// The price DigitalOcean lists, or about what it was before its catalog loads.
    func price(of size: DropletSize) -> String {
        catalog.sizes.isEmpty ? "~\(size.monthlyPrice)" : size.monthlyPrice
    }

    #if DEBUG
    private var isDemoDeploy: Bool {
        UserDefaults.standard.bool(forKey: "demoServerDeploy")
    }
    #endif

    func loadSavedTokenAndCatalog() async {
        guard !isDeploying else { return }
        #if DEBUG
        if isDemoDeploy {
            applyDemoState()
            return
        }
        #endif
        if storedAuth != nil {
            if catalog.sizes.isEmpty, !loadingCatalog {
                await refreshCatalog()
            }
            return
        }
        if let data = try? Keychain.read(Self.tokenAccount, group: nil),
           let saved = String(data: data, encoding: .utf8),
           let auth = DigitalOceanStoredAuth.decodeStored(saved)
        {
            storedAuth = auth
            if !auth.isOAuth {
                token = auth.bearer
            }
            await refreshCatalog()
        }
    }

    /// Launches in-app DigitalOcean OAuth 2.0 PKCE sign-in via `ASWebAuthenticationSession`.
    func signInWithDigitalOcean() async {
        guard !signingIn, !isDeploying else { return }
        accountGeneration &+= 1
        let gen = accountGeneration
        signingIn = true
        accountErrorMessage = nil
        #if DEBUG
        // The demo never opens DigitalOcean: it stays signing in until cancelled.
        if isDemoDeploy { return }
        #endif
        do {
            let authRequest = try await oauth.beginAuthorization()
            guard accountGeneration == gen else { return }
            let callbackURL = try await runWebAuthSession(url: authRequest.authorizeURL)
            guard accountGeneration == gen else { return }
            let code = try DigitalOceanOAuth.parseCallback(url: callbackURL, expectedState: authRequest.state)
            let tokens = try await oauth.exchangeCode(request: authRequest, code: code)
            guard accountGeneration == gen else { return }
            let auth = DigitalOceanStoredAuth.oauth(tokens)
            persistAuth(auth)
            storedAuth = auth
            token = ""
            deployErrorMessage = nil
            loadingCatalog = true
            let loaded = try await client.fetchCatalog(token: tokens.accessToken)
            guard accountGeneration == gen else { return }
            applyCatalog(loaded)
        } catch let err as ASWebAuthenticationSessionError where err.code == .canceledLogin {
            // User dismissed the in-app auth sheet.
        } catch is CancellationError {
            // Account state changed while sign-in was in flight.
        } catch {
            if accountGeneration == gen {
                accountErrorMessage = error.localizedDescription
            }
        }
        if accountGeneration == gen {
            loadingCatalog = false
            signingIn = false
            authAnchor = nil
            authSession = nil
        }
    }

    /// Stops a sign-in in flight, closing DigitalOcean's page if it is open.
    func cancelSignIn() {
        guard signingIn else { return }
        accountGeneration &+= 1
        authSession?.cancel()
        authSession = nil
        signingIn = false
        loadingCatalog = false
        authAnchor = nil
    }

    func saveTokenAndRefresh() async {
        accountGeneration &+= 1
        let gen = accountGeneration
        signingIn = false
        authSession?.cancel()
        authSession = nil
        authAnchor = nil
        accountErrorMessage = nil
        #if DEBUG
        if isDemoDeploy {
            saveDemoToken()
            return
        }
        #endif
        do {
            let cleaned = try DigitalOceanClient.cleanToken(token)
            token = cleaned
            loadingCatalog = true
            let loaded = try await client.fetchCatalog(token: cleaned)
            guard accountGeneration == gen else { return }
            let auth = DigitalOceanStoredAuth.personalToken(cleaned)
            persistAuth(auth)
            storedAuth = auth
            deployErrorMessage = nil
            applyCatalog(loaded)
        } catch is CancellationError {
            // Account changed while request was in flight.
        } catch {
            if accountGeneration == gen {
                accountErrorMessage = error.localizedDescription
            }
        }
        if accountGeneration == gen {
            loadingCatalog = false
        }
    }

    func refreshCatalog() async {
        guard hasAccount else { return }
        #if DEBUG
        // The demo's sample account has nothing to fetch.
        if isDemoDeploy { return }
        #endif
        let gen = accountGeneration
        loadingCatalog = true
        accountErrorMessage = nil
        do {
            let bearer = try await resolveBearerToken(expectedGeneration: gen)
            let loaded = try await client.fetchCatalog(token: bearer)
            guard accountGeneration == gen else { return }
            applyCatalog(loaded)
        } catch is CancellationError {
            // Signed out or switched accounts while refreshing.
        } catch {
            if accountGeneration == gen {
                accountErrorMessage = error.localizedDescription
            }
        }
        if accountGeneration == gen {
            loadingCatalog = false
        }
    }

    func forgetToken() {
        accountGeneration &+= 1
        let oldAuth = storedAuth
        try? Keychain.delete(Self.tokenAccount, group: nil)
        storedAuth = nil
        token = ""
        loadingCatalog = false
        signingIn = false
        authSession?.cancel()
        authSession = nil
        authAnchor = nil
        catalog = DigitalOceanCatalog()
        completedServerName = nil
        completedRelayURL = nil
        failedDeploy = nil
        accountErrorMessage = nil
        deployErrorMessage = nil
        if case let .oauth(tokens) = oldAuth {
            let oauthClient = oauth
            Task { await oauthClient.revoke(token: tokens.accessToken) }
        }
    }

    private func persistAuth(_ auth: DigitalOceanStoredAuth) {
        if let encoded = auth.encodeStored() {
            try? Keychain.write(Data(encoded.utf8), account: Self.tokenAccount, group: nil)
        }
    }

    private func resolveBearerToken(expectedGeneration: UInt64) async throws -> String {
        guard accountGeneration == expectedGeneration else { throw CancellationError() }
        if let current = storedAuth {
            switch current {
            case let .personalToken(pat):
                return try DigitalOceanClient.cleanToken(pat)
            case let .oauth(tokens):
                if tokens.isExpiring(), let refresh = tokens.refreshToken {
                    let refreshed = try await oauth.refresh(clientID: tokens.clientID, refreshToken: refresh)
                    guard accountGeneration == expectedGeneration else { throw CancellationError() }
                    let updated = DigitalOceanStoredAuth.oauth(refreshed)
                    persistAuth(updated)
                    storedAuth = updated
                    return refreshed.accessToken
                }
                return tokens.accessToken
            }
        }
        let cleaned = try DigitalOceanClient.cleanToken(token)
        guard accountGeneration == expectedGeneration else { throw CancellationError() }
        let auth = DigitalOceanStoredAuth.personalToken(cleaned)
        persistAuth(auth)
        storedAuth = auth
        return cleaned
    }

    private func runWebAuthSession(url: URL) async throws -> URL {
        let anchor = WebAuthAnchor()
        authAnchor = anchor
        return try await withCheckedThrowingContinuation { continuation in
            let session = ASWebAuthenticationSession(
                url: url,
                callback: .customScheme(DigitalOceanOAuth.mobileCallbackScheme)
            ) { callbackURL, error in
                if let error {
                    continuation.resume(throwing: error)
                } else if let callbackURL {
                    continuation.resume(returning: callbackURL)
                } else {
                    continuation.resume(throwing: DigitalOceanOAuthError.invalidResponse("Sign-in did not complete."))
                }
            }
            session.presentationContextProvider = anchor
            session.prefersEphemeralWebBrowserSession = false
            authSession = session
            if !session.start() {
                continuation.resume(throwing: DigitalOceanOAuthError.invalidResponse("Could not start DigitalOcean sign-in sheet."))
            }
        }
    }

    func selectSize(_ slug: String) {
        selectedSizeSlug = slug
    }

    func selectRegion(_ newRegion: String) {
        region = newRegion
        if let resolved = DropletSizing.resolve(desiredSlug: selectedSizeSlug, in: newRegion, from: catalog.sizes) {
            selectedSizeSlug = resolved
        }
        serverName = ServerCloudInit.defaultServerName(region: newRegion)
    }

    func deploy(into appModel: AppModel) {
        guard !isDeploying, tokenSaved, !secrets.hasPending else { return }
        let currentRegion = region
        let currentSize = selectedSizeSlug
        let currentName = serverName.trimmingCharacters(in: .whitespacesAndNewlines)
        let currentDomain = customDomain.trimmingCharacters(in: .whitespacesAndNewlines)
        let fallbackName = currentName.isEmpty
            ? ServerCloudInit.defaultServerName(region: currentRegion)
            : currentName

        deployGeneration &+= 1
        let gen = deployGeneration
        accountErrorMessage = nil
        deployErrorMessage = nil
        completedServerName = nil
        completedRelayURL = nil
        failedDeploy = nil
        deployingName = fallbackName
        deployingRegion = currentRegion
        deployingSizeSlug = currentSize

        // Immediate synchronous feedback before any await or network round trip.
        activeStep = .creatingDroplet
        elapsedSeconds = 0
        startElapsedTimer(for: gen)

        #if DEBUG
        if isDemoDeploy { return }
        #endif

        let secretIDs = secrets.snapshot(from: appModel.vault)
        beginDeployBackgroundTask()

        let agents = CodingAgentChoice.allCases.filter { selectedAgents.contains($0) }
        let sshKeys = catalog.sshKeys.map(\.id)
        let liveSizes = catalog.sizes
        let deviceName = UIDevice.current.name
        let shouldAddRelay = addRelayToPhone
        let client = self.client

        let accountGen = accountGeneration
        deployTask = Task { [weak self] in
            guard let self else { return }
            var createdDroplet: DropletSummary?
            var bearerForCleanup: String?
            do {
                let cleanedToken = try await self.resolveBearerToken(expectedGeneration: accountGen)
                bearerForCleanup = cleanedToken

                // Generate phone keys locally; private halves NEVER leave this phone.
                let deviceKey = try DeviceKey.create()
                let deviceID = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
                let publicKeyB64 = DeviceKeyEncoding.publicKey(deviceKey.publicKey)
                let relayKeys = RelayKeyPair()
                guard let relayPublic = relayKeys.enrollment else {
                    throw DigitalOceanClient.Failure.invalidResponse
                }

                let resolvedName = try ServerCloudInit.normalizeServerName(fallbackName)
                if self.deployGeneration == gen {
                    self.deployingName = resolvedName
                }
                let resolvedDomain = try ServerCloudInit.normalizeDomain(currentDomain.isEmpty ? nil : currentDomain)
                guard let resolvedSize = DropletSizing.resolve(
                    desiredSlug: currentSize,
                    in: currentRegion,
                    from: liveSizes
                ) else {
                    throw DigitalOceanClient.Failure.api(status: 422, message: "Selected size is unavailable in \(currentRegion).")
                }
                if self.deployGeneration == gen {
                    self.deployingSizeSlug = resolvedSize
                }

                let bootstrapSecret = ServerCloudInit.randomSecret()
                let userData = try ServerCloudInit.render(.init(
                    serverName: resolvedName,
                    customDomain: resolvedDomain,
                    bootstrapSecret: bootstrapSecret,
                    phone: .init(
                        deviceID: deviceID,
                        name: deviceName,
                        publicKey: publicKeyB64,
                        dial: relayPublic.dial,
                        tunnel: relayPublic.tunnel
                    ),
                    agents: agents
                ))

                try Task.checkCancellation()
                let created = try await client.createDroplet(
                    token: cleanedToken,
                    name: resolvedName,
                    region: currentRegion,
                    size: resolvedSize,
                    sshKeys: sshKeys,
                    userData: userData
                )
                createdDroplet = created
                self.upsertDroplet(created)
                try Task.checkCancellation()

                if self.deployGeneration == gen {
                    self.deployingName = created.name
                    self.activeStep = .waitingForIP(name: created.name)
                }
                let active = try await client.waitForPublicIP(token: cleanedToken, dropletID: created.id)
                createdDroplet = active
                self.upsertDroplet(active)
                guard let ip = active.ipv4 else { throw DigitalOceanClient.Failure.noPublicIP }
                let relayURL = resolvedDomain.map { "https://\($0)" }
                    ?? "https://\(ip.replacingOccurrences(of: ".", with: "-")).sslip.io"

                if self.deployGeneration == gen {
                    self.activeStep = .bootingAndInstalling(ip: ip, relayURL: relayURL, status: nil)
                }
                let info = try await client.pollBootstrap(
                    relayURL: relayURL,
                    bootstrapSecret: bootstrapSecret,
                    expectedIP: resolvedDomain == nil ? ip : nil,
                    onRelayUp: { [weak self] in
                        Task { @MainActor in
                            guard let self, self.deployGeneration == gen else { return }
                            let currentStatus = self.activeStep?.bootstrapStatus
                            self.activeStep = .waitingForServer(ip: ip, relayURL: relayURL, status: currentStatus)
                        }
                    },
                    onStatus: { [weak self] status in
                        Task { @MainActor in
                            guard let self, self.deployGeneration == gen else { return }
                            if case .waitingForServer = self.activeStep {
                                self.activeStep = .waitingForServer(ip: ip, relayURL: relayURL, status: status)
                            } else {
                                self.activeStep = .bootingAndInstalling(ip: ip, relayURL: relayURL, status: status)
                            }
                        }
                    }
                )

                try Task.checkCancellation()
                if self.deployGeneration == gen {
                    self.activeStep = .connecting
                }
                guard let fingerprint = Fingerprint(info.fingerprint) else {
                    throw DigitalOceanClient.Failure.invalidResponse
                }
                let relayInfo = API.RelayInfo(
                    identity: info.identity,
                    relays: info.relays.isEmpty ? [relayURL] : info.relays,
                    route: info.route
                )
                guard let relayRecord = RelayRecord.make(from: relayInfo, keys: relayKeys) else {
                    throw DigitalOceanClient.Failure.invalidResponse
                }
                let computer = Computer(
                    device: info.device ?? deviceID,
                    name: info.computer,
                    origins: [],
                    fingerprint: fingerprint,
                    keyKind: deviceKey.kind,
                    keyData: deviceKey.data,
                    relay: relayRecord
                )
                _ = appModel.addDeployedServer(computer, relayURL: shouldAddRelay ? relayURL : nil)

                self.upsertDroplet(active)
                if self.deployGeneration == gen {
                    self.completedServerName = info.computer
                    self.completedRelayURL = relayURL
                    self.serverName = ServerCloudInit.defaultServerName(region: currentRegion)
                    self.finishDeploy(for: gen)
                    self.secrets.connected(computer, ids: secretIDs)
                }
            } catch is CancellationError {
                if let created = createdDroplet, let bearer = bearerForCleanup {
                    let dropletID = created.id
                    Task.detached { [weak self] in
                        if (try? await client.destroyDroplet(token: bearer, id: dropletID)) != nil {
                            await MainActor.run {
                                self?.catalog.droplets.removeAll { $0.id == dropletID }
                            }
                        }
                    }
                }
                self.finishDeploy(for: gen)
            } catch {
                if self.deployGeneration == gen {
                    let message = error.localizedDescription
                    self.deployErrorMessage = message
                    self.failedDeploy = FailedServerDeploy(
                        id: "deploy-failed/\(gen)",
                        name: self.deployingName ?? fallbackName,
                        region: self.deployingRegion ?? currentRegion,
                        sizeSlug: self.deployingSizeSlug ?? currentSize,
                        message: message
                    )
                    self.finishDeploy(for: gen)
                }
            }
        }
    }

    func cancelDeploy() {
        deployGeneration &+= 1
        deployTask?.cancel()
        deployTask = nil
        failedDeploy = nil
        clearDeployUI()
    }

    /// Puts away the server that just went live, back to the form for another.
    func startAnother() {
        completedServerName = nil
        completedRelayURL = nil
    }

    func dismissFailedDeploy() {
        failedDeploy = nil
    }

    func destroyDroplet(_ droplet: DropletSummary) async {
        guard !destroyingIDs.contains(droplet.id) else { return }
        #if DEBUG
        // The demo's servers are samples: destroying one only removes its row.
        if isDemoDeploy {
            catalog.droplets.removeAll { $0.id == droplet.id }
            return
        }
        #endif
        let gen = accountGeneration
        destroyingIDs.insert(droplet.id)
        deployErrorMessage = nil
        do {
            let bearer = try await resolveBearerToken(expectedGeneration: gen)
            try await client.destroyDroplet(token: bearer, id: droplet.id)
            if accountGeneration == gen {
                catalog.droplets.removeAll { $0.id == droplet.id }
            }
        } catch is CancellationError {
            // Account changed while destroying.
        } catch {
            if accountGeneration == gen {
                deployErrorMessage = error.localizedDescription
            }
        }
        destroyingIDs.remove(droplet.id)
    }

    private func applyCatalog(_ loaded: DigitalOceanCatalog) {
        catalog = loaded
        if !loaded.regions.contains(where: { $0.slug == region }), let first = loaded.regions.first {
            region = first.slug
        }
        if let resolved = DropletSizing.resolve(desiredSlug: selectedSizeSlug, in: region, from: loaded.sizes) {
            selectedSizeSlug = resolved
        }
    }

    private func upsertDroplet(_ droplet: DropletSummary) {
        if let idx = catalog.droplets.firstIndex(where: { $0.id == droplet.id }) {
            catalog.droplets[idx] = droplet
        } else {
            catalog.droplets.insert(droplet, at: 0)
        }
    }

    private func startElapsedTimer(for generation: UInt64) {
        timerTask?.cancel()
        timerTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                guard !Task.isCancelled, let self, self.deployGeneration == generation else { break }
                self.elapsedSeconds += 1
            }
        }
    }

    private func finishDeploy(for generation: UInt64) {
        guard deployGeneration == generation else { return }
        deployTask = nil
        clearDeployUI()
    }

    private func clearDeployUI() {
        timerTask?.cancel()
        timerTask = nil
        activeStep = nil
        deployingName = nil
        deployingRegion = nil
        deployingSizeSlug = nil
        endDeployBackgroundTask()
    }

    private func beginDeployBackgroundTask() {
        endDeployBackgroundTask()
        backgroundTaskID = UIApplication.shared.beginBackgroundTask(withName: "Deploy Sheprd Server") { [weak self] in
            Task { @MainActor in
                self?.endDeployBackgroundTask()
            }
        }
    }

    private func endDeployBackgroundTask() {
        guard backgroundTaskID != .invalid else { return }
        UIApplication.shared.endBackgroundTask(backgroundTaskID)
        backgroundTaskID = .invalid
    }

    #if DEBUG
    /// `-demoServerDeploy YES` signs in with sample sizes and a running
    /// server, never reaching DigitalOcean; `-demoServerDeployState`
    /// `signedOut`, `deploying`, `done`, or `failed` starts in that state.
    private func applyDemoState() {
        let state = UserDefaults.standard.string(forKey: "demoServerDeployState")
        // Applied once: reopening the sheet keeps what the demo did since.
        guard storedAuth == nil, state != "signedOut" else { return }
        storedAuth = .personalToken("demo-token")
        catalog = ServerDeployDemo.catalog
        switch state {
        case "deploying":
            deployGeneration &+= 1
            deployingName = "sheprd-nyc3-6a9a"
            elapsedSeconds = 74
            activeStep = .bootingAndInstalling(
                ip: "203.0.113.7",
                relayURL: "https://203-0-113-7.sslip.io",
                status: ServerDeployDemo.bootstrapStatus
            )
        case "done":
            completedServerName = "sheprd-nyc3-6a9a"
            completedRelayURL = "https://203-0-113-7.sslip.io"
        case "failed":
            let message = DigitalOceanClient.Failure.bootstrapTimeout.localizedDescription
            deployErrorMessage = message
            failedDeploy = FailedServerDeploy(
                id: "deploy-failed/demo", name: "sheprd-nyc3-6a9a", region: region,
                sizeSlug: selectedSizeSlug, message: message
            )
        default:
            break
        }
    }

    /// The demo takes "demo" as a token and rejects any other, as DigitalOcean would.
    private func saveDemoToken() {
        guard token.trimmingCharacters(in: .whitespacesAndNewlines) == "demo" else {
            accountErrorMessage = DigitalOceanClient.Failure.unauthorized.localizedDescription
            return
        }
        storedAuth = .personalToken("demo-token")
        catalog = ServerDeployDemo.catalog
    }
    #endif
}

private final class WebAuthAnchor: NSObject, ASWebAuthenticationPresentationContextProviding {
    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        if let window = scenes.flatMap(\.windows).first(where: \.isKeyWindow) ?? scenes.flatMap(\.windows).first {
            return window
        }
        return scenes.first.map(UIWindow.init(windowScene:)) ?? ASPresentationAnchor()
    }
}
