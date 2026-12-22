import Foundation

/// What a failed terminal request says about its keys, which decides
/// whether they may be sent again.
public enum TermSendFailure: Equatable, Sendable {
    /// They certainly never left the phone.
    case unsent
    /// The computer, or the app itself, said no.
    case refused
    /// They may have arrived; nothing says either way.
    case unsure

    /// Whether an HTTP `status` says the computer did not take the keys. A
    /// timeout (408) or a server's failure may follow keys it already typed.
    public static func refuses(status: Int) -> Bool {
        (400 ..< 500).contains(status) && status != 408
    }

    /// `began` is whether the request itself was handed to the network, and
    /// `refused` whether something answered no.
    public init(_ error: any Error, began: Bool, refused: Bool) {
        if refused {
            self = .refused
        } else if !began {
            self = .unsent
        } else {
            // Only failures to open a connection prove nothing went out. A
            // lost one, a timeout, or a cancelled call may follow the keys.
            switch (error as? URLError)?.code {
            case .cannotConnectToHost?, .cannotFindHost?, .dnsLookupFailed?: self = .unsent
            default: self = .unsure
            }
        }
    }
}
