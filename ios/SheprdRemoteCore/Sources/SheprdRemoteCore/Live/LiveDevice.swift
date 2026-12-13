import Foundation

/// A virtual screen explicitly attached to one chat by the paired computer.
public struct LiveDevice: Codable, Hashable, Sendable, Identifiable {
    public let id: String
    public let pane: String
    public let label: String
    public let ios: Bool
    public let managed: Bool
    public var platform: String { ios ? "iOS Simulator" : "Android Emulator" }

    public func canType(_ value: String) -> Bool {
        !value.isEmpty && value.utf8.count <= 512 &&
            value.rangeOfCharacter(from: .controlCharacters) == nil &&
            (ios || value.utf8.allSatisfy { (65...90).contains($0) || (97...122).contains($0) ||
                (48...57).contains($0) || " ._-@".utf8.contains($0) })
    }
}

public struct DeviceAction: Encodable, Sendable {
    public let kind: String
    public var x: Int?
    public var y: Int?
    public var end_x: Int?
    public var end_y: Int?
    public let text: String?

    public init(_ kind: String, text: String? = nil) {
        self.kind = kind
        self.text = text
    }

    public static func gesture(from: CGPoint, to: CGPoint, size: CGSize) -> Self? {
        guard size.width > 0, size.height > 0, [from, to].allSatisfy({
            $0.x >= 0 && $0.x <= size.width && $0.y >= 0 && $0.y <= size.height
        }) else { return nil }
        let swipe = hypot(to.x - from.x, to.y - from.y) >= 10
        var action = Self(swipe ? "swipe" : "tap")
        action.x = Int(from.x / size.width * 9999)
        action.y = Int(from.y / size.height * 9999)
        if swipe {
            action.end_x = Int(to.x / size.width * 9999)
            action.end_y = Int(to.y / size.height * 9999)
        }
        return action
    }
}
