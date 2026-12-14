import SheprdRemoteCore
import SwiftUI

struct BrowserControlBar: View {
    let control: Bool
    let busy: Bool
    var device = false
    let act: () -> Void

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack { label.fixedSize(); Spacer(); button.fixedSize() }
            VStack { label; button }
        }
        .padding(.horizontal, Tokens.Space.xl)
    }

    private var label: some View {
        Label(control ? (device ? "You have control" : "You control this tab") : "Watching", systemImage: control ? "iphone" : "eye")
            .font(.subheadline.weight(.semibold))
    }

    private var button: some View {
        Button(control ? "Hand back" : "Take control", action: act)
            .buttonKind(control ? .secondary : .prominent)
            .disabled(busy)
    }
}

private struct PageAction: Encodable, Sendable {
    let kind: String
    var x: Int?
    var y: Int?
    var dy: Int?
    var text: String?
    var url: String?
    var accept: Bool?
}

private struct PageRequest: Encodable, Sendable {
    let session: String
    let workspace: String
    let frame: UInt64
    let action: PageAction
}

private struct PageAnswer: Decodable, Sendable {
    let state: String
    let control: Bool?
    let frame: UInt64?
    let jpeg: String?
    let kind: String?
    let message: String?
    let origin: String?
}

private enum Entry: String, Identifiable {
    case address, typing, newTab, dialog
    var id: Self { self }
}

struct LiveBrowserScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    let key: WorkspaceKey
    let tab: Home.Browser

    @State private var session: String?
    @State private var frame: UInt64 = 0
    @State private var image: UIImage?
    @State private var control = false
    @State private var status = ""
    @State private var pending: PageRequest?
    @State private var entry: Entry?
    @State private var dialog: PageAnswer?
    @State private var draft = ""
    @State private var zoom = 1.0
    @State private var sending = false
    @State private var touch = LiveFrameTouch()
    @GestureState private var dragging = false
    @GestureState private var magnifying = false

    private var machine: Fleet.Machine? { model.fleet.machines.first { $0.id == key.device } }
    private var workspace: Home.Workspace? { machine?.home?.workspaces.first { $0.id == key.workspace } }
    private var live: Home.Browser? { workspace?.browserTabs.first { $0.tab == tab.tab && $0.live == true } }
    private var available: Bool {
        guard let machine, case .online = machine.status else { return false }
        return live != nil
    }
    private var busy: Bool { pending != nil || sending || frame == 0 }
    private var address: String {
        guard let url = live?.url, var parts = URLComponents(string: url) else { return "" }
        parts.query = nil
        parts.fragment = nil
        parts.user = nil
        parts.password = nil
        return parts.string ?? ""
    }

    var body: some View {
        VStack(spacing: Tokens.Space.m) {
            if session == nil {
                choices
            } else {
                Button {
                    draft = address
                    entry = .address
                } label: {
                    Label(address, systemImage: "desktopcomputer").lineLimit(1).truncationMode(.middle)
                }.disabled(!control || busy).frame(minHeight: Tokens.Size.tapTargetIOS)
                if let image {
                    viewport(image)
                    BrowserControlBar(control: control, busy: busy) {
                        submit(PageAction(kind: control ? "release" : "claim"))
                    }
                    HStack {
                        IconCircleButton(systemImage: "chevron.left", label: "Page back") { submit(.init(kind: "back")) }
                        IconCircleButton(systemImage: "chevron.right", label: "Page forward") { submit(.init(kind: "forward")) }
                        IconCircleButton(systemImage: "arrow.clockwise", label: "Reload") { submit(.init(kind: "reload")) }
                        IconCircleButton(systemImage: "plus", label: "New background tab") {
                            draft = address
                            entry = .newTab
                        }
                        IconCircleButton(systemImage: "keyboard", label: "Type in focused field") {
                            draft = ""
                            entry = .typing
                        }
                    }.disabled(!control || busy)
                    Button(zoom > 1 ? "Fit to screen" : "Magnify") { zoom = zoom > 1 ? 1 : 2 }
                } else {
                    Spacer()
                    ProgressView()
                    Spacer()
                }
            }
            if !status.isEmpty {
                Text(status).font(.callout).multilineTextAlignment(.center).padding(Tokens.Space.m)
            }
        }
        .navigationTitle(workspace?.label ?? tab.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Done") { stop(""); dismiss() } }
        }
        .task(id: session) { if let session { await follow(session) } }
        .onDisappear { stop("") }
        .onChange(of: phase) { _, value in
            if value != .active && session != nil { stop("Sharing paused. Request a fresh view.") }
        }
        .onChange(of: available) { _, online in
            if !online { stop("Tab closed or computer offline. Input was not retried.") }
        }
        .alert(alertTitle, isPresented: Binding(get: { entry != nil }, set: { if !$0 { entry = nil } }),
               presenting: entry) { mode in
            if mode != .dialog || dialog?.kind == "prompt" {
                TextField(mode == .address || mode == .newTab ? "URL" : "Text", text: $draft)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
            }
            if mode != .dialog || dialog?.kind != "alert" {
                Button("Cancel", role: .cancel) {
                    if mode == .dialog { submit(.init(kind: "dialog", accept: false)) }
                    draft = ""
                }
            }
            Button(mode == .typing ? "Insert" : mode == .newTab ? "Open in background" : mode == .address ? "Go" : "OK") {
                switch mode {
                case .typing: submit(.init(kind: "insert", text: draft))
                case .address: submit(.init(kind: "navigate", url: draft))
                case .newTab: submit(.init(kind: "new_tab", url: draft))
                case .dialog: submit(.init(kind: "dialog", text: draft, accept: true))
                }
                draft = ""
            }.disabled(busy || (mode != .dialog && draft.isEmpty) || draft.utf8.count > 2048)
        } message: { mode in
            Text(mode == .dialog ? ((dialog?.message ?? "") + (dialog?.kind == "prompt" ? "\nNever enter secrets here." : "")) : "The page runs on your computer. Never enter secrets here.")
        }
    }

    private var alertTitle: String {
        switch entry {
        case .address: "Same-site address"
        case .newTab: "New same-site tab"
        case .dialog: "Page dialog · " + (dialog?.origin ?? "")
        default: "Type in focused field"
        }
    }

    private var choices: some View {
        VStack(spacing: Tokens.Space.xl) {
            Label(tab.subtitle ?? tab.title, systemImage: "globe").font(.headline)
            Text(machine?.computer.name ?? "").foregroundStyle(.secondary)
            Text("Watch the signed-in desktop tab. Viewing and control each need approval on the computer.")
                .multilineTextAlignment(.center)
            Button("Request live view") {
                status = "Asking the computer…"
                session = UUID().uuidString
            }.buttonKind(.prominent).disabled(!available)
            if tab.served {
                NavigationLink("Preview on phone") {
                    ServedBrowserScreen(key: BrowserKey(device: key.device, tab: tab.tab), title: tab.title)
                }
            } else if let url = tab.publicURL {
                Link("Open on phone", destination: url)
            }
        }.padding(Tokens.Space.xl)
    }

    private func viewport(_ image: UIImage) -> some View {
        GeometryReader { box in
            let fit = min(box.size.width / image.size.width, box.size.height / image.size.height)
            let w = image.size.width * fit * zoom
            let h = image.size.height * fit * zoom
            ScrollView([.horizontal, .vertical]) {
                Image(uiImage: image).resizable().frame(width: w, height: h)
                    .contentShape(Rectangle())
                    .simultaneousGesture(DragGesture(minimumDistance: 0)
                        .updating($dragging) { _, active, _ in active = true }
                        .onChanged { _ in touch.begin(control && !busy ? frame : 0) }
                        .onEnded { event in
                            defer { if !magnifying { touch.reset() } }
                            guard control, let start = touch.frame, w > 0, h > 0, fit > 0 else { return }
                            let point = event.startLocation
                            if hypot(event.translation.width, event.translation.height) < 12 {
                                guard point.x >= 0, point.y >= 0, point.x < w, point.y < h else { return }
                                submit(.init(kind: "tap", x: min(9999, Int(point.x / w * 10000)),
                                             y: min(9999, Int(point.y / h * 10000))), started: start)
                            } else if zoom == 1 {
                                let dy = Int(-event.translation.height / fit)
                                if dy != 0 {
                                    submit(.init(kind: "scroll", dy: min(2000, max(-2000, dy))), started: start)
                                }
                            }
                        })
                    .frame(minWidth: box.size.width, minHeight: box.size.height)
            }
            .simultaneousGesture(MagnifyGesture()
                .updating($magnifying) { _, active, _ in active = true }
                .onChanged { _ in touch.magnify() }
                .onEnded {
                    zoom = min(3, max(1, zoom * $0.magnification))
                    if !dragging { touch.reset() }
                })
            // GestureState resets even when a recognizer never gets onEnded.
            .onChange(of: dragging || magnifying) { _, active in
                if !active { touch.reset() }
            }
        }
    }

    private func submit(_ action: PageAction, started: UInt64? = nil) {
        guard let session, phase == .active, available else { return }
        guard BrowserInput.accepts(started ?? frame, current: frame, inFlight: sending, queued: pending != nil) else {
            status = "The view refreshed. Check it and try again."
            return
        }
        pending = PageRequest(session: session, workspace: key.workspace, frame: frame, action: action)
        status = "Sending…"
    }

    private func stop(_ reason: String) {
        if let session {
            let request = PageRequest(session: session, workspace: key.workspace, frame: 0, action: .init(kind: "stop"))
            Task { _ = try? await send(request) }
        }
        session = nil
        control = false
        pending = nil
        sending = false
        image = nil
        frame = 0
        entry = nil
        dialog = nil
        draft = ""
        zoom = 1
        touch.reset()
        status = reason
    }

    private func send(_ request: PageRequest) async throws -> PageAnswer {
        let path = "/api/v2/browser/\(RemoteClient.segment(tab.tab))/live"
        return try await model.fleet.call(key.device) { client, token in
            try await client.send("POST", path, body: request, bearer: token, timeout: 5)
        }
    }

    private func follow(_ id: String) async {
        var first = true
        var repeats = 0
        var waiting = true
        do {
            while session == id && !Task.isCancelled {
                let request = pending ?? PageRequest(session: id, workspace: key.workspace, frame: frame,
                                                     action: .init(kind: first ? "watch" : "frame"))
                sending = true
                pending = nil
                first = false
                let answer = try await send(request)
                guard session == id, !Task.isCancelled else { return }
                switch answer.state {
                case "waiting":
                    waiting = true
                    frame = 0
                    status = "Waiting for approval in this tab on the computer…"
                case "ready":
                    guard let data = answer.jpeg, data.utf8.count <= 2_796_204,
                          let stamp = answer.frame, stamp > 0, let owns = answer.control
                    else { stop("Invalid frame."); return }
                    let decoded = await Task.detached {
                        Data(base64Encoded: data).flatMap { safeDecodeMachineImage($0) }
                    }.value
                    guard session == id else { return }
                    guard let decoded else { stop("Invalid image."); return }
                    image = decoded
                    repeats = 0
                    control = owns
                    frame = stamp
                    if waiting && pending == nil { status = "" }
                    waiting = false
                case "unchanged":
                    guard image != nil, frame != 0, let stamp = answer.frame, stamp > 0,
                          answer.control == control else { stop("Invalid frame."); return }
                    frame = stamp
                    repeats = min(repeats + 1, 8)
                case "dialog":
                    guard let stamp = answer.frame, answer.origin != nil else { stop("Invalid page dialog."); return }
                    if dialog?.frame != stamp || (entry == nil && pending == nil) {
                        dialog = answer
                        draft = ""
                        entry = .dialog
                    }
                    frame = stamp
                    status = "Page waiting for your answer"
                case "created":
                    frame = 0
                    status = "Background tab added to this workspace."
                case "applied":
                    dialog = nil
                    status = ""
                    frame = 0
                    if request.action.kind == "release" { control = false }
                case "stale": status = "The page changed. Check it before trying again."; frame = 0
                case "busy": stop("Another device is using this browser."); return
                case "private": stop("Private page. Continue on the computer."); return
                case "unavailable": stop("The page or action is unavailable. Check the tab on the computer."); return
                default: stop("Sharing ended. Request a fresh view."); return
                }
                sending = false
                let ticks = (answer.state == "waiting" || answer.state == "dialog") ? 25 : frame == 0 ? 4 : (control ? 7 : 12) + repeats * 3
                for _ in 0..<ticks where pending == nil { try await Task.sleep(for: .milliseconds(20)) }
                // Give a drag time to finish without starving the heartbeat.
                for _ in 0..<40 where dragging && touch.frame != nil && pending == nil {
                    try await Task.sleep(for: .milliseconds(20))
                }
            }
        } catch {
            if session == id { stop("Disconnected. The last action may have arrived. Nothing was retried.") }
        }
    }
}
