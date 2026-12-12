import SheprdRemoteCore
import SheprdNearby
import SwiftUI

/// What belongs to one window rather than the whole app: its pair sheet,
/// and what its connection toast gives way to. On iPad each window has its
/// own, so Pair Again or an open chat in one leaves the others alone. A
/// window without one (a chat in a window of its own) has neither.
@MainActor
@Observable
final class WindowState {
    /// The pair sheet is open; Pair Again opens it from any screen.
    var pairing = false
    /// The computer nearby whose proximity card is open.
    var nearby: NearbyComputer? {
        didSet {
            guard nearby?.id != oldValue?.id else { return }
            nearbyPairing.cancel()
            nearbyPairing = PairingModel()
        }
    }
    /// That card's pairing. The window keeps it, not the card: the card
    /// moves when an iPad sheet closes, and the pairing goes on.
    private(set) var nearbyPairing = PairingModel()
    /// That pairing has started and has not finished.
    var exchanging: Bool {
        switch nearbyPairing.step {
        case .working, .code: true
        case .idle, .paired, .failed: false
        }
    }
    /// A Workspaces or Settings sheet covers an iPad window, or the
    /// account sheet a phone's.
    var panelOpen = false
    /// The account sheet, with Settings, is open over a phone's tabs.
    var account = false
    /// Chats and terminals on screen: their input is at the bottom, where
    /// the connection toast would cover it.
    var typing = 0
    /// The quick question composer is open over a phone's tabs.
    var asking = false
    /// Home is on screen, with a card for each unpaired computer.
    var home = false

    /// A sheet, card, or alert covers what the window shows.
    func covered(_ model: AppModel) -> Bool {
        pairing || nearby != nil || panelOpen || account || model.creating != nil || model.voice != nil
            || model.pendingPullRequest != nil || model.notice != nil || model.signing.shown != nil
    }
}
