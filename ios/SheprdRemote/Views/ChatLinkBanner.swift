import SheprdRemoteCore
import SwiftUI

/// Above the composer, so a retry never covers or dims the conversation.
struct ChatLinkBanner: View {
    @Environment(AppModel.self) private var model
    let device: String
    @State private var patient = false
    @State private var retrying = false

    var body: some View {
        let connection = model.fleet.signals.connections.first { $0.id == device }
        let name = LockState.shared.hidesNames ? "this computer" : connection.map { model.displayName($0.computer) } ?? "this computer"
        // The last presented status can still say online during a reconnect.
        if let notice = ChatLinkNotice(connection?.status, computer: name) {
            let visible = notice.visible(afterGrace: patient)
            ZStack {
                if visible { strip(notice).transition(.opacity) }
            }
            .animation(.snappy(duration: 0.25), value: visible)
            .task(id: notice.kind) {
                patient = false
                guard notice.kind == .reconnecting else { return }
                try? await Task.sleep(for: ConnectionToast.grace)
                if !Task.isCancelled { patient = true }
            }
            .onDisappear { patient = false }
        }
    }

    private func strip(_ notice: ChatLinkNotice) -> some View {
        let reconnecting = notice.kind == .reconnecting
        let tint = reconnecting ? Tokens.Tone.waiting : Tokens.Tone.attention
        let ink = reconnecting ? Tokens.ToneInk.waiting : Tokens.ToneInk.attention
        return HStack(spacing: Tokens.Space.m) {
            switch notice.kind {
            case .reconnecting: ProgressView().controlSize(.small).tint(ink)
            case .blocked: Image(systemName: "wifi.slash")
            case .unpaired: Image(systemName: "laptopcomputer.slash")
            }
            VStack(alignment: .leading, spacing: Tokens.Space.xxs) {
                Text(notice.title).font(.subheadline.weight(.medium)).lineLimit(2)
                if let detail = notice.detail {
                    Text(detail).font(.caption)
                }
            }
            .padding(.vertical, Tokens.Space.m)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            if reconnecting {
                Button {
                    switch model.fleet.status(of: device) {
                    case .connecting, .offline:
                        retrying = true
                        model.fleet.retry(only: device)
                    default: break
                    }
                } label: {
                    Text(retrying ? "Retrying…" : "Retry")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.tint)
                        .frame(minWidth: Tokens.Size.tapTargetIOS, minHeight: Tokens.Size.tapTargetIOS)
                }
                .disabled(retrying)
                .task(id: retrying) {
                    guard retrying else { return }
                    try? await Task.sleep(for: ConnectionToast.grace)
                    retrying = false
                }
            }
        }
        .foregroundStyle(ink)
        .padding(.horizontal, Tokens.Space.xl)
        .background(tint.opacity(0.12), in: .rect(cornerRadius: Tokens.Radius.md))
        .background(.background, in: .rect(cornerRadius: Tokens.Radius.md))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat-link-banner")
    }
}
