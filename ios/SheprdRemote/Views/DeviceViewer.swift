import SheprdRemoteCore
import SwiftUI

struct DeviceCount: View {
    let count: Int
    var body: some View {
        Image(systemName: "iphone.gen3")
            .overlay(alignment: .topTrailing) {
                if count > 1 {
                    Text("\(count)").font(.caption2.bold()).padding(Tokens.Space.xxs)
                        .background(.tint, in: Circle()).foregroundStyle(.white)
                        .offset(x: Tokens.Space.m, y: -Tokens.Space.xs)
                }
            }
    }
}

private struct DeviceRequest: Encodable, Sendable {
    let session: String
    let pane: String
    let frame: UInt64
    let action: DeviceAction
}

private struct DeviceReply: Decodable, Sendable {
    let state: String
    let frame: UInt64?
    let control: Bool?
    let jpeg: String?
}

/// Once opened, a visit never follows a replacement session automatically.
struct DeviceViewer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    let key: PaneKey

    @State private var selected: String?
    @State private var session: String?
    @State private var frame: UInt64 = 0
    @State private var image: UIImage?
    @State private var control = false
    @State private var pending: DeviceRequest?
    @State private var sending = false
    @State private var status = ""
    @State private var zoom = 1.0
    @State private var typing = false
    @State private var editingFrame: UInt64 = 0
    @State private var draft = ""
    @State private var touch = LiveFrameTouch()
    @GestureState private var dragging = false
    @GestureState private var magnifying = false

    private var machine: Fleet.Machine? { model.fleet.machines.first { $0.id == key.device } }
    private var host: String { machine?.computer.name ?? "Computer" }
    private var devices: [LiveDevice] { machine?.home?.simulators?.filter { $0.pane == key.pane } ?? [] }
    private var target: LiveDevice? { devices.first { $0.id == selected } }
    private var online: Bool {
        guard let machine, case .online = machine.status else { return false }
        return true
    }
    private var busy: Bool { sending || pending != nil || frame == 0 }

    var body: some View {
        NavigationStack {
            VStack(spacing: Tokens.Space.m) {
                if session == nil {
                    picker
                } else if let target, online, phase == .active, !LockState.shared.hidesNames {
                    Text("\(target.platform) · \(host)").font(.subheadline).foregroundStyle(.secondary)
                    if let image {
                        viewport(image)
                        if target.managed {
                            BrowserControlBar(control: control, busy: control ? sending || pending != nil : busy, device: true) {
                                submit(.init(control ? "release" : "claim"))
                            }
                        } else {
                            Label("Watching · View only", systemImage: "eye")
                        }
                        if target.managed {
                            Text(control ? "Agent input paused. Swipe at fit size." : "The agent can still interact with this device.")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        HStack(spacing: Tokens.Space.m) {
                            if control {
                                Button("Type") { editingFrame = frame; typing = true }
                                    .buttonKind(.secondary).disabled(busy)
                                Button("Rotate") { submit(.init("rotate")) }
                                    .buttonKind(.secondary).disabled(busy)
                            }
                            Button(zoom > 1 ? "Fit" : "Zoom") { zoom = zoom > 1 ? 1 : 2 }
                                .buttonKind(.secondary)
                        }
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
            .navigationTitle(session == nil ? "Devices in this chat" : target?.label ?? "Device")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { stop(""); dismiss() }
                }
            }
        }
        .onAppear { if devices.count == 1 { selected = devices.first?.id } }
        .task(id: session) { if let session, let target { await follow(session, target) } }
        .onDisappear { stop("") }
        .onChange(of: phase) { _, value in
            if value != .active { stop("Sharing paused. Request a fresh view.") }
        }
        .onChange(of: LockState.shared.hidesNames) { _, locked in
            if locked { stop("Sharing paused. Request a fresh view.") }
        }
        .onChange(of: online) { _, up in
            if !up { stop("Connection lost. Check the last action before retrying.") }
        }
        .onChange(of: target) { _, _ in
            if session != nil { stop("The device session changed. Choose a device again.") }
        }
        .alert("Type in the selected field", isPresented: $typing) {
            TextField("Text", text: $draft).textInputAutocapitalization(.never).autocorrectionDisabled()
            Button("Cancel", role: .cancel) { draft = "" }
            Button("Insert") {
                if editingFrame == frame { submit(.init("insert", text: draft)) }
                draft = ""
            }.disabled(target?.canType(draft) != true || busy || editingFrame != frame)
        } message: {
            if editingFrame != frame {
                Text("Screen changed. Select the field again.")
            } else {
                Text(target?.ios == true ? "Avoid secrets. Text goes to the virtual device." :
                     "Avoid secrets. Use letters A–Z, digits, spaces and ._-@")
            }
        }
    }

    private var picker: some View {
        List {
            Section(host) {
                ForEach(devices) { device in
                    Button { selected = device.id } label: {
                        HStack {
                            Image(systemName: "iphone.gen3")
                            VStack(alignment: .leading) {
                                Text(device.label).font(.headline)
                                Text(device.platform + (device.managed ? "" : " · Watch only"))
                                    .font(.subheadline).foregroundStyle(.secondary)
                            }
                            Spacer()
                            if device == target { Image(systemName: "checkmark.circle.fill").foregroundStyle(.tint) }
                        }.frame(minHeight: Tokens.Size.tapTargetIOS)
                    }.buttonStyle(.plain).accessibilityAddTraits(device == target ? .isSelected : [])
                }
                if devices.isEmpty { Text("No devices are attached to this chat.") }
            }
            Section {
                Text("The whole virtual screen will be visible. Viewing and control each need approval on the computer.")
                if !online { Text("Computer offline") }
                Button("Request live view") {
                    status = "Requesting view…"
                    session = UUID().uuidString
                }.buttonKind(.prominent).disabled(target == nil || !online || phase != .active || LockState.shared.hidesNames)
            }
        }
    }

    private func viewport(_ image: UIImage) -> some View {
        GeometryReader { box in
            let fit = min(box.size.width / image.size.width, box.size.height / image.size.height)
            let size = CGSize(width: image.size.width * fit * zoom, height: image.size.height * fit * zoom)
            ScrollView([.horizontal, .vertical]) {
                Image(uiImage: image).resizable().frame(width: size.width, height: size.height)
                    .contentShape(Rectangle())
                    .simultaneousGesture(DragGesture(minimumDistance: 0)
                        .updating($dragging) { _, active, _ in active = true }
                        .onChanged { _ in touch.begin(control && !busy ? frame : 0) }
                        .onEnded { event in
                            defer { if !magnifying { touch.reset() } }
                            guard control, touch.frame == frame, !busy,
                                  let action = DeviceAction.gesture(from: event.startLocation, to: event.location, size: size),
                                  zoom == 1 || action.kind == "tap" else { return }
                            submit(action)
                        })
                    .frame(minWidth: box.size.width, minHeight: box.size.height)
            }
            .scrollDisabled(zoom == 1)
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

    private func submit(_ action: DeviceAction) {
        guard let session, online, phase == .active, target?.managed == true, pending == nil, !sending,
              action.kind == "release" || (!busy && (control || action.kind == "claim")) else { return }
        pending = .init(session: session, pane: key.pane, frame: frame, action: action)
        status = "Sending…"
    }

    private func stop(_ reason: String) {
        if let session, let selected {
            let request = DeviceRequest(session: session, pane: key.pane, frame: 0, action: .init("stop"))
            Task { _ = try? await send(request, selected) }
        }
        session = nil
        image = nil
        pending = nil
        control = false
        frame = 0
        sending = false
        typing = false
        draft = ""
        touch.reset()
        zoom = 1
        status = reason
    }

    private func send(_ request: DeviceRequest, _ id: String) async throws -> DeviceReply {
        let path = "/api/v2/simulators/\(RemoteClient.segment(id))/live"
        return try await model.fleet.call(key.device) { client, token in
            try await client.send("POST", path, body: request, bearer: token, timeout: 7)
        }
    }

    private func follow(_ id: String, _ device: LiveDevice) async {
        var first = true
        var repeats = 0
        do {
            while session == id && !Task.isCancelled {
                guard phase == .active, online, !LockState.shared.hidesNames, target == device else {
                    stop("Sharing paused. Request a fresh view.")
                    return
                }
                let request = pending ?? DeviceRequest(session: id, pane: key.pane, frame: frame,
                                                        action: .init(first ? "watch" : "frame"))
                sending = pending != nil
                pending = nil
                first = false
                let answer = try await send(request, device.id)
                guard session == id, !Task.isCancelled else { return }
                sending = false
                switch answer.state {
                case "waiting":
                    frame = 0
                    status = "Waiting for approval on \(host)…"
                case "ready":
                    guard let jpeg = answer.jpeg, jpeg.utf8.count <= 2_796_204,
                          let stamp = answer.frame, stamp > 0, let owns = answer.control
                    else { stop("Invalid frame."); return }
                    let decoded = await Task.detached {
                        Data(base64Encoded: jpeg).flatMap { safeDecodeMachineImage($0) }
                    }.value
                    guard session == id, !Task.isCancelled else { return }
                    guard let decoded else { stop("Invalid image."); return }
                    if decoded.size != image?.size { zoom = 1 }
                    image = decoded
                    repeats = 0
                    control = owns && device.managed
                    frame = stamp
                    if let queued = pending, queued.frame != stamp, queued.action.kind != "release" {
                        pending = nil
                        status = "Screen changed. Try again."
                    } else if pending == nil { status = "" }
                case "unchanged":
                    guard image != nil, frame > 0, frame == answer.frame,
                          answer.control == control else { stop("Invalid frame."); return }
                    repeats = min(repeats + 1, 8)
                case "applied":
                    if request.action.kind == "release" { control = false }
                    frame = 0
                    status = "Refreshing…"
                case "stale": status = "Screen changed. Input skipped."; frame = 0
                case "busy": stop("Another phone is using this device."); return
                case "unavailable": stop("Device or input unavailable. Check before retrying."); return
                default: stop("Sharing ended. Request a fresh view."); return
                }
                let ticks = answer.state == "waiting" ? 25 : frame == 0 ? 2 : (control ? 7 : 12) + repeats * 3
                for _ in 0..<ticks where pending == nil { try await Task.sleep(for: .milliseconds(20)) }
            }
        } catch {
            if session == id { stop("Disconnected. The last action may have arrived. Nothing was retried.") }
        }
    }
}
