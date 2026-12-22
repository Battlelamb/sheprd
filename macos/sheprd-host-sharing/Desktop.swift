import AppKit
import ScreenCaptureKit
import CryptoKit

// Input.swift is shared with the guest agent. The foreground helper never
// starts its listener, requests permissions on a remote call, or runs exec.
enum Refusal: Error {
    case invalid(String), accessibility, failed(String)
}
struct Permissions {
    var accessibility: Bool
}
func askForAccessibility() {
    let options = ["AXTrustedCheckOptionPrompt": true] as CFDictionary
    _ = AXIsProcessTrustedWithOptions(options)
}
func require(_ permitted: (Permissions) -> Bool, refusal: Refusal, ask: () -> Void) throws {
    guard permitted(Permissions(accessibility: AXIsProcessTrusted())), unlocked() else { throw refusal }
}

func unlocked() -> Bool {
    guard let session = CGSessionCopyCurrentDictionary() as? [String: Any],
          session["kCGSSessionOnConsoleKey"] as? Bool == true else { return false }
    return session["CGSSessionScreenIsLocked"] as? Bool != true
}

func display() -> (width: Int, height: Int, scale: Double) {
    let id = CGMainDisplayID()
    let w = CGDisplayPixelsWide(id)
    guard w > 0, let mode = CGDisplayCopyDisplayMode(id) else { return (0, 0, 1) }
    return (mode.pixelWidth, mode.pixelHeight, Double(mode.pixelWidth) / Double(w))
}

struct Geometry: Equatable {
    let id = CGMainDisplayID()
    let width = display().width
    let height = display().height
    let scale = display().scale
}

func capture(_ action: [String: Any], geometry: Geometry) async throws -> [String: Any] {
    guard unlocked(), CGPreflightScreenCaptureAccess(), geometry.width > 0, geometry.height > 0 else {
        throw Refusal.failed("Screen capture unavailable")
    }
    let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
    guard let screen = content.displays.first(where: { $0.displayID == geometry.id }) else {
        throw Refusal.failed("Display changed")
    }
    let config = SCStreamConfiguration()
    let bound = min(1024, max(160, action["width"] as? Int ?? 1024))
    let ratio = min(1.0, Double(bound) / Double(max(geometry.width, geometry.height)))
    config.width = max(1, Int(Double(geometry.width) * ratio))
    config.height = max(1, Int(Double(geometry.height) * ratio))
    config.showsCursor = true
    let filter = SCContentFilter(display: screen, excludingWindows: [])
    let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
    guard unlocked(), geometry == Geometry() else { throw Refusal.failed("Display changed") }
    let quality = min(0.75, max(0.25, Double(action["quality"] as? Int ?? 60) / 100))
    guard let jpeg = NSBitmapImageRep(cgImage: image).representation(using: .jpeg, properties: [.compressionFactor: quality]),
          jpeg.count <= 1_400_000 else { throw Refusal.failed("Frame too large") }
    let hash = Data(SHA256.hash(data: jpeg)).base64EncodedString()
    var result: [String: Any] = ["ok": true, "hash": hash, "width": geometry.width, "height": geometry.height]
    if action["since"] as? String != hash { result["jpeg"] = jpeg.base64EncodedString() }
    return result
}

func postInput(_ op: String, _ action: [String: Any], geometry: Geometry, gate: InputGate) throws {
    guard geometry == Geometry(), unlocked(), AXIsProcessTrusted() else { throw Refusal.accessibility }
    for prefix in ["", "from_", "to_"] {
        if let x = action[prefix + "x"] as? Int, !(0..<geometry.width).contains(x) { throw Refusal.invalid("x") }
        if let y = action[prefix + "y"] as? Int, !(0..<geometry.height).contains(y) { throw Refusal.invalid("y") }
    }
    switch op {
    case "click": _ = try click(action, gate: gate)
    case "move": _ = try move(action, gate: gate)
    case "scroll": _ = try scroll(action, gate: gate)
    case "drag": _ = try drag(action, gate: gate)
    case "key": _ = try key(action, gate: gate)
    case "type":
        guard let text = action["text"] as? String, text.utf16.count <= 128 else { throw Refusal.invalid("text") }
        _ = try type(action, gate: gate)
    default: throw Refusal.invalid("Unsupported host action")
    }
}
