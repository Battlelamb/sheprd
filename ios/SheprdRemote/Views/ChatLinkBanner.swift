import SheprdRemoteCore
import SwiftUI

/// A strip under the chat's title while its computer can't be reached, so a
/// prompt typed meanwhile isn't a surprise. Connecting is only mentioned
/// once it has lasted past `ConnectionToast.grace`, so a quick reconnect
/// never flashes it. The window's own connection toast stays away from
/// chats (`hidesConnectionToast`), so this is the chat's only word on it.
struct ChatLinkBanner: View {
    @Environment(AppModel.self) private var model
    let device: String
    var refreshing = false
    var problem: String?
    @State private var patient = false

    var body: some View {
        let connection = model.fleet.signals.connections.first { $0.id == device }
        let status = connection?.presentedStatus
        // Behind the Face ID lock, names stay hidden like the title above,
        // and so does an offline reason, which can carry a host or address.
        let locked = LockState.shared.hidesNames
        let name = locked ? "this computer" : connection.map { model.displayName($0.computer) } ?? "this computer"
        let shown: LinkStatus? = if locked, case .offline = status { .offline(reason: "") } else { status }
        let notice = ChatLinkNotice(shown, computer: name, patient: patient)
        Group {
            if let notice {
                strip(notice)
                    .transition(.move(edge: .top).combined(with: .opacity))
            } else if let problem, !locked {
                Label(problem, systemImage: "exclamationmark.triangle")
                    .font(.subheadline)
                    .padding(8)
                    .chatBarGlass(.rect(cornerRadius: 14))
            } else if refreshing, status != .outdated {
                ProgressView()
                    .controlSize(.regular)
                    .frame(width: Self.refreshHeight, height: Self.refreshHeight)
                    .background(.regularMaterial, in: Circle())
                    .allowsHitTesting(false)
                    .accessibilityLabel("Updating chat")
                    .accessibilityIdentifier("chat-refresh")
            }
        }
        .animation(.snappy(duration: 0.25), value: notice)
        .task(id: status == .connecting) {
            patient = false
            guard status == .connecting else { return }
            try? await Task.sleep(for: ConnectionToast.grace)
            patient = !Task.isCancelled
        }
    }

    static let refreshHeight: CGFloat = 44

    static func showsRefresh(stale: Bool, problem: String?, status: LinkStatus?) -> Bool {
        guard stale, problem == nil else { return false }
        switch status {
        case .online, .connecting, nil: return true
        case .offline, .revoked, .relayBanned, .outdated: return false
        }
    }

    private func strip(_ notice: ChatLinkNotice) -> some View {
        let tint: Color = notice.kind == .connecting ? .secondary : .red
        return HStack(spacing: 10) {
            switch notice.kind {
            case .connecting: ProgressView().controlSize(.small)
            case .offline: Image(systemName: "wifi.slash").foregroundStyle(tint)
            case .unpaired: Image(systemName: "laptopcomputer.slash").foregroundStyle(tint)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(notice.title).font(.subheadline.weight(.semibold)).lineLimit(1)
                if let detail = notice.detail {
                    Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(tint.opacity(0.12), in: .rect(cornerRadius: 14))
        .glassEffect(.regular, in: .rect(cornerRadius: 14))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("chat-link-banner")
    }
}

extension View {
    /// Glass for the bars over the top of the chat. Plain glass over a white
    /// page all but vanishes, so a hairline and a soft shadow outline it.
    func chatBarGlass(_ shape: some InsettableShape) -> some View {
        glassEffect(.regular, in: shape)
            .overlay(shape.strokeBorder(.separator, lineWidth: 1))
            .shadow(color: .black.opacity(0.12), radius: 10, y: 3)
    }
}
