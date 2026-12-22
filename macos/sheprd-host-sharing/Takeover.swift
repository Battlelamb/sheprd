import AppKit

/// Viewers and controllers require the same takeover protection. AppKit's
/// global key monitor needs Accessibility even for an otherwise passive viewer.
enum Takeover {
    static func mask(accessibility: Bool) -> NSEvent.EventTypeMask? {
        guard accessibility else { return nil }
        return [.keyDown, .flagsChanged, .leftMouseDown, .rightMouseDown, .otherMouseDown,
                .scrollWheel, .mouseMoved, .leftMouseDragged, .rightMouseDragged, .otherMouseDragged]
    }

    static func isLocal(source: Int64?) -> Bool {
        source != Int64(getpid())
    }
}
