import AppKit
import Foundation

@MainActor
final class Sharing: ObservableObject {
    @Published private(set) var policy = SharingPolicy()
    @Published private(set) var status = "Sharing is off"
    @Published private(set) var busy = false
    @Published private(set) var key: String?
    @Published private(set) var copiedAt: Int?

    @Published private(set) var phones: [PairedPhone] = []
    @Published var selectedPhone = ""
    private var phone: PhoneLink?
    private var phoneReady = false

    @Published private(set) var loaded = false
    @Published private(set) var revoking = Set<String>()

    func restoreKeys() async {
        guard !loaded, !busy, !policy.running else { return }
        let source = issuer
        busy = true
        status = "Reading saved agent keys…"
        defer { if issuer === source { busy = false } }
        do {
            let grants = try await Task.detached { try source.restore() }.value
            guard issuer === source else { return }
            for grant in grants { policy.add(grant) }
            loaded = true
            status = "Sharing is off"
        } catch {
            if issuer === source { status = "Could not read saved keys. Sharing is off." }
        }
    }

    func loadPhones() {
        guard !policy.running, !busy else { return }
        let source = issuer
        busy = true
        status = "Finding paired devices…"
        Task {
            let found = try? await Task.detached { try source.phones() }.value
            guard source === issuer else { return }
            busy = false
            phones = found ?? []
            if !phones.contains(where: { $0.id == selectedPhone }) { selectedPhone = "" }
            status = phones.isEmpty ? "Pair a phone in Sheprd and turn on Remote Control" : "Choose a paired device"
        }
    }

    func copyCertificate() {
        guard loaded, !busy, !policy.running, key == nil else { return }
        let source = issuer
        busy = true
        status = "Preparing public certificate…"
        Task {
            let pem = try? await Task.detached { try source.certificate() }.value
            guard source === issuer else { return }
            busy = false
            guard let pem else { status = "Cannot load the host certificate"; return }
            let clipboard = NSPasteboard.general
            clipboard.clearContents()
            status = clipboard.setString(pem, forType: .string)
                ? "Public certificate copied" : "Could not copy the certificate"
        }
    }

    func copyKey() {
        guard !policy.running, let key else { return }
        let pasteboard = NSPasteboard.general
        let item = NSPasteboardItem()
        item.setData(Data(), forType: .init("org.nspasteboard.TransientType"))
        guard item.setString(key, forType: .string) else { return }
        pasteboard.clearContents()
        if pasteboard.writeObjects([item]) {
            copiedAt = pasteboard.changeCount
        }
    }

    func dismissKey() {
        if let copiedAt, NSPasteboard.general.changeCount == copiedAt {
            NSPasteboard.general.clearContents()
        }
        copiedAt = nil
        key = nil
    }
    private var issuer = Issuer()
    private var process: Process?
    private var lastFrame: (Principal, Geometry)?
    private var cancellation = InputGate()
    private var monitors: [Any] = []
    private let indicator = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    init() {
        indicator.isVisible = false
        indicator.button?.title = "Stop sharing"
        indicator.button?.target = self
        indicator.button?.action = #selector(stopButton)
        for name in [NSWorkspace.willSleepNotification, NSWorkspace.sessionDidResignActiveNotification,
                     NSWorkspace.screensDidSleepNotification] {
            NSWorkspace.shared.notificationCenter.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.stop("Stopped on sleep or user change") }
            }
        }
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification,
                                                object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.stop() }
        }
        Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
    }

    private func monitorLocalInput() -> Bool {
        guard let mask = Takeover.mask(accessibility: AXIsProcessTrusted()) else { return false }
        let handle: (NSEvent) -> Void = { [weak self] event in
            guard let self, self.policy.active != nil,
                  Takeover.isLocal(source: event.cgEvent?.getIntegerValueField(.eventSourceUnixProcessID)) else { return }
            self.stop("Stopped on local input")
        }
        if let monitor = NSEvent.addGlobalMonitorForEvents(matching: mask, handler: handle) {
            monitors.append(monitor)
        }
        if let monitor = NSEvent.addLocalMonitorForEvents(matching: mask, handler: { handle($0); return $0 }) {
            monitors.append(monitor)
        }
        return monitors.count == 2
    }

    private func tick() {
        guard policy.running else { return }
        guard unlocked(), AXIsProcessTrusted(), CGPreflightScreenCaptureAccess(), indicator.isVisible else {
            stop("Stopped because the session or permissions changed")
            return
        }
        guard policy.needsExpiry(now: now) else { return }
        policy.expire(now: now)
        if !policy.running { stop("Sharing expired") }
        else { updateIndicator() }
    }

    private func updateIndicator() {
        guard policy.running else { return }
        if let principal = policy.active, let grant = policy.grants[principal.token] {
            status = grant.label + (grant.control ? " controls this Mac" : " can see this Mac")
        } else {
            lastFrame = nil
            if phone != nil && !phoneReady { status = "Connecting to Remote Control…" }
            else { status = policy.pending == nil ? "Waiting for an agent" : "Approval requested" }
        }
        indicator.button?.title = "● " + status + " · Stop"
        indicator.button?.contentTintColor = .systemRed
    }

    @objc private func stopButton() { stop() }

    func stop(_ reason: String = "Sharing stopped") {
        cancellation.cancel()
        phone = nil
        phoneReady = false
        selectedPhone = ""
        phones = []
        for monitor in monitors { NSEvent.removeMonitor(monitor) }
        monitors.removeAll()
        if let process, process.isRunning { process.terminate() }
        process = nil
        policy.stop()
        indicator.isVisible = false
        lastFrame = nil
        dismissKey()
        busy = false
        status = reason
        issuer = Issuer()
    }

    func create(label: String, approval: Grant.Approval, control: Bool) {
        guard loaded, !policy.running, !busy, revoking.isEmpty, key == nil, policy.grants.count < 8 else { return }
        busy = true
        status = "Creating a key…"
        let source = issuer
        Task {
            defer { if issuer === source { busy = false } }
            do {
                let (id, secret) = try await Task.detached { try source.issue(label, approval: approval, control: control) }.value
                let grant = Grant(id: id, label: label, approval: approval, control: control)
                guard issuer === source else {
                    if grant.saved { try await Task.detached { try source.revoke(grant) }.value }
                    return
                }
                policy.add(grant)
                key = secret
                status = "Key created for " + label
            } catch {
                if issuer === source { status = "Could not create a key" }
            }
        }
    }

    func revoke(_ id: String) {
        guard let grant = policy.grants[id] else { return }
        let active = policy.active?.token == id
        policy.revoke(id)
        removeKey(grant, disconnect: active || policy.grants.isEmpty)
    }

    private func removeKey(_ grant: Grant, disconnect: Bool) {
        let id = grant.id
        guard revoking.insert(id).inserted else { return }
        let source = issuer
        if disconnect { stop() }
        else { updateIndicator() }
        guard grant.saved || !disconnect else { revoking.remove(id); return }
        Task {
            defer { revoking.remove(id) }
            do {
                try await Task.detached { try source.revoke(grant) }.value
            } catch {
                if grant.saved || source === issuer {
                    stop("Could not revoke the key. Sharing is off. Retry revocation.")
                    if grant.saved { policy.add(grant) }
                }
            }
        }
    }

    func decide(_ who: Principal, allow: Bool) {
        guard unlocked(), policy.pending == who else { return }
        if !allow { revoke(who.token); return }
        policy.decide(who, allow: true, now: now)
        if policy.running { updateIndicator() }
        else { stop("Sharing expired") }
    }

    func start() {
        guard loaded, revoking.isEmpty, !busy, process == nil, !policy.grants.isEmpty, key == nil, unlocked() else { return }
        guard CGPreflightScreenCaptureAccess() else {
            status = "Allow Screen Recording and reopen the app"
            CGRequestScreenCaptureAccess()
            return
        }
        guard AXIsProcessTrusted() else {
            status = "Allow Accessibility to detect local typing, then reopen the app"
            askForAccessibility()
            return
        }
        do {
            let child = try issuer.bridge(policy)
            let requests = Pipe(), results = Pipe()
            child.standardOutput = requests
            child.standardInput = results
            child.terminationHandler = { [weak self] ended in
                Task { @MainActor in
                    if self?.process === ended { self?.stop("Host endpoint closed. Check the certificate and port 7476.") }
                }
            }
            busy = true
            status = "Starting private endpoint…"
            cancellation = InputGate()
            process = child
            try child.run()
            Task.detached { [weak self] in
                do {
                    for try await line in requests.fileHandleForReading.bytes.lines {
                        guard line.utf8.count < 256 * 1024,
                              let request = try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
                              let self else { break }
                        guard let response = await self.handle(request, child: child) else { continue }
                        var data = try JSONSerialization.data(withJSONObject: response)
                        data.append(10)
                        try results.fileHandleForWriting.write(contentsOf: data)
                    }
                } catch { /* A broken private pipe ends the grant. */ }
                await self?.closed(child)
            }
        } catch {
            process = nil
            stop("Cannot start the bundled broker")
        }
    }

    private func closed(_ child: Process) {
        if child === process { stop("Host endpoint closed") }
    }

    private func handle(_ request: [String: Any], child: Process) async -> [String: Any]? {
        guard process === child else { return nil }
        if request["ready"] as? Bool == true {
            guard unlocked() else { stop("Unlock this Mac before sharing"); return nil }
            guard monitorLocalInput() else { stop("Could not monitor local takeover"); return nil }
            if !selectedPhone.isEmpty {
                do {
                    let link = try PhoneLink(device: selectedPhone, child: issuer.process(["host-phone"]))
                    phone = link
                    Task.detached { await link.run(self) }
                } catch {
                    stop("Could not connect to Remote Control")
                    return nil
                }
            }
            policy.begin(now: now)
            busy = phone != nil
            indicator.isVisible = true
            updateIndicator()
            return nil
        }
        let denied: [String: Any] = ["ok": false, "message": "No active grant for this operation"]
        guard let token = request["tokenID"] as? String, let session = request["session"] as? String,
              let action = request["action"] as? [String: Any], let op = action["op"] as? String,
              policy.running, phone == nil || phoneReady, unlocked(), AXIsProcessTrusted(), CGPreflightScreenCaptureAccess() else { return denied }
        let who = Principal(token: token, session: session)
        defer {
            if process === child {
                if policy.running { updateIndicator() }
                else { stop("Sharing expired") }
            }
        }
        if op == "release" {
            policy.release(who)
            return ["ok": true]
        }
        if op == "request" {
            if policy.active == who { lastFrame = nil }
            let result = policy.request(who, now: now)
            return ["ok": true, "status": result.rawValue]
        }
        guard policy.authorize(who, input: op != "frame", now: now) else { return denied }
        do {
            if op == "frame" {
                let geometry = Geometry()
                let reply = try await capture(action, geometry: geometry)
                guard process === child, policy.authorize(who, input: false, now: now), unlocked(),
                      AXIsProcessTrusted(), CGPreflightScreenCaptureAccess() else { return denied }
                lastFrame = (who, geometry)
                return reply
            }
            guard let (owner, geometry) = lastFrame, owner == who else { return denied }
            let gate = cancellation
            try await Task.detached {
                try postInput(op, action, geometry: geometry, gate: gate)
            }.value
            guard process === child else { return denied }
            return ["ok": true]
        } catch {
            return ["ok": false, "message": "Mac unavailable. Check permissions and refresh the screenshot."]
        }
    }
}

extension Sharing {
    func phoneFailed(_ link: PhoneLink) {
        if phone?.epoch == link.epoch { stop("Stopped because Remote Control disconnected") }
    }

    func phoneReply(_ link: PhoneLink, request: [String: Any]) async -> [String: Any] {
        guard phone?.epoch == link.epoch, policy.running, unlocked(), AXIsProcessTrusted(), CGPreflightScreenCaptureAccess() else {
            phoneFailed(link)
            return link.message(session: nil, answer: nil, ended: true)
        }
        if !phoneReady {
            phoneReady = true
            busy = false
            updateIndicator()
        }
        var answer: [String: Any]?
        if let ask = request["ask"] as? [String: Any], let ticket = ask["ticket"] as? String,
           let action = ask["action"] as? [String: Any] {
            var result = await phoneAction(link, action: action)
            result["ticket"] = ticket
            answer = result
        }
        let ended = phone?.epoch != link.epoch || !policy.running
        return link.message(session: ended ? nil : policy.phoneSession(now: now), answer: answer, ended: ended)
    }

    private func phoneAction(_ link: PhoneLink, action: [String: Any]) async -> [String: Any] {
        let denied: [String: Any] = ["ok": false]
        let op = action["op"] as? String
        if op == "stop", let epoch = action["epoch"] as? String, UUID(uuidString: epoch) == link.epoch {
            stop("Stopped from paired device")
            return ["ok": true]
        }
        guard let value = action["id"] as? String, let id = UUID(uuidString: value) else { return denied }
        switch op {
        case "allow", "deny":
            guard let token = policy.pending?.token, let grant = policy.grants[token],
                  policy.review(id, allow: op == "allow", now: now) != nil else { return denied }
            if op == "deny" { removeKey(grant, disconnect: policy.grants.isEmpty) }
            else { updateIndicator() }
            return ["ok": true]
        case "frame":
            // A spectator cannot keep a session alive, change input geometry
            // or see the next agent's screen if a capture spans a handoff.
            guard policy.canWatch(id, now: now) else { return denied }
            var options: [String: Any] = ["width": 1024, "quality": 60]
            options["since"] = action["since"] as? String
            guard let frame = try? await capture(options, geometry: Geometry()),
                  phone?.epoch == link.epoch, policy.canWatch(id, now: now),
                  unlocked(), AXIsProcessTrusted(), CGPreflightScreenCaptureAccess() else { return denied }
            return ["ok": true, "frame": frame]
        default: return denied
        }
    }
}
