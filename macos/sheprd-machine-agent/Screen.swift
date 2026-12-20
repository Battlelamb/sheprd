import ApplicationServices
import CoreGraphics
import CryptoKit
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers

/// Bounds for scaled live frames.
private let minFrameWidth = 160
private let maxFrameWidth = 3840
private let defaultFrameWidth = 640
private let minFrameQuality = 20
private let maxFrameQuality = 95
private let defaultFrameQuality = 60

/// The main display: its size in pixels, and pixels per point.
func display() -> (width: Int, height: Int, scale: Double) {
    let id = CGMainDisplayID()
    let points = CGDisplayPixelsWide(id)
    guard let mode = CGDisplayCopyDisplayMode(id), points > 0 else {
        return (CGDisplayPixelsWide(id), CGDisplayPixelsHigh(id), 1)
    }
    return (mode.pixelWidth, mode.pixelHeight, Double(mode.pixelWidth) / Double(points))
}

func hello() -> [String: Any] {
    let (width, height, scale) = display()
    let permissions = Permissions.current()
    return [
        "version": agentVersion,
        "width": width,
        "height": height,
        "scale": scale,
        "accessibility": permissions.accessibility,
        "screen_recording": permissions.screenRecording,
    ]
}

/// The whole main display as a PNG, through macOS's own `screencapture`.
func screenshot() throws -> [String: Any] {
    try require(\.screenRecording, refusal: .screenRecording) { _ = CGRequestScreenCaptureAccess() }
    let path = FileManager.default.temporaryDirectory
        .appendingPathComponent("sheprd-\(UUID().uuidString).png")
    defer { try? FileManager.default.removeItem(at: path) }
    let capture = Process()
    capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    capture.arguments = ["-x", "-m", "-t", "png", path.path]
    do {
        try capture.run()
    } catch {
        throw Refusal.failed("cannot run screencapture: \(error.localizedDescription)")
    }
    capture.waitUntilExit()
    guard capture.terminationStatus == 0, let png = try? Data(contentsOf: path), png.count > 24 else {
        throw Refusal.failed("screencapture made no image")
    }
    // A PNG's IHDR holds its width and height, big-endian, at bytes 16 and 20.
    let width = png[16..<20].reduce(0) { $0 << 8 | Int($1) }
    let height = png[20..<24].reduce(0) { $0 << 8 | Int($1) }
    return ["png": png.base64EncodedString(), "width": width, "height": height]
}

/// A scaled JPEG frame of the main display, or hash-only when unchanged since `since`.
/// Captures directly in memory via ScreenCaptureKit with hardware scaling when
/// available, avoiding PNG encoding and temp-file I/O.
func frame(_ request: [String: Any]) throws -> [String: Any] {
    try require(\.screenRecording, refusal: .screenRecording) { _ = CGRequestScreenCaptureAccess() }
    let requestedWidth = (request["width"] as? Int) ?? defaultFrameWidth
    let requestedQuality = (request["quality"] as? Int) ?? defaultFrameQuality
    let since = request["since"] as? String
    let targetWidth = max(minFrameWidth, min(maxFrameWidth, requestedWidth))
    let quality = max(minFrameQuality, min(maxFrameQuality, requestedQuality))

    let (fullWidth, fullHeight, _) = display()
    guard fullWidth > 0, fullHeight > 0 else {
        throw Refusal.failed("main display has no pixel size")
    }
    let scaled = scaledSize(fullWidth: fullWidth, fullHeight: fullHeight, maxWidth: targetWidth)

    let image: CGImage
    if let scImage = captureViaScreenCaptureKit(width: scaled.width, height: scaled.height) {
        image = scImage
    } else {
        image = try captureViaScreencapture(scaledWidth: scaled.width, scaledHeight: scaled.height)
    }

    let hash = frameHash(image: image, width: scaled.width, height: scaled.height)
    if let since, since == hash {
        return [
            "hash": hash,
            "width": fullWidth,
            "height": fullHeight,
        ]
    }
    let jpeg = try encodeJpeg(image: image, quality: Double(quality) / 100.0)
    return [
        "hash": hash,
        "width": fullWidth,
        "height": fullHeight,
        "jpeg": jpeg.base64EncodedString(),
    ]
}

private func scaledSize(fullWidth: Int, fullHeight: Int, maxWidth: Int) -> (width: Int, height: Int) {
    if maxWidth >= fullWidth || fullWidth <= 0 {
        return (fullWidth, fullHeight)
    }
    let height = max(1, (fullHeight * maxWidth) / fullWidth)
    return (maxWidth, height)
}

private func captureViaScreenCaptureKit(width: Int, height: Int) -> CGImage? {
    final class Box: @unchecked Sendable {
        var image: CGImage?
    }
    let box = Box()
    let done = DispatchSemaphore(value: 0)
    Task {
        defer { done.signal() }
        guard let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true) else {
            return
        }
        let mainId = CGMainDisplayID()
        guard let scDisplay = content.displays.first(where: { $0.displayID == mainId }) ?? content.displays.first else {
            return
        }
        let filter = SCContentFilter(display: scDisplay, excludingWindows: [])
        let config = SCStreamConfiguration()
        config.width = width
        config.height = height
        config.captureResolution = .best
        config.showsCursor = true
        config.scalesToFit = true
        box.image = try? await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
    }
    guard done.wait(timeout: .now() + .seconds(5)) == .success else {
        return nil
    }
    return box.image
}

private func captureViaScreencapture(scaledWidth: Int, scaledHeight: Int) throws -> CGImage {
    let path = FileManager.default.temporaryDirectory
        .appendingPathComponent("sheprd-frame-\(UUID().uuidString).jpg")
    defer { try? FileManager.default.removeItem(at: path) }
    let capture = Process()
    capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    capture.arguments = ["-x", "-m", "-t", "jpg", path.path]
    do {
        try capture.run()
    } catch {
        throw Refusal.failed("cannot run screencapture: \(error.localizedDescription)")
    }
    capture.waitUntilExit()
    guard capture.terminationStatus == 0,
          let data = try? Data(contentsOf: path),
          let source = CGImageSourceCreateWithData(data as CFData, nil),
          let full = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else {
        throw Refusal.failed("screencapture made no image")
    }
    if full.width <= scaledWidth {
        return full
    }
    guard let context = CGContext(
        data: nil,
        width: scaledWidth,
        height: scaledHeight,
        bitsPerComponent: 8,
        bytesPerRow: scaledWidth * 4,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
    ) else {
        return full
    }
    context.interpolationQuality = .high
    context.draw(full, in: CGRect(x: 0, y: 0, width: scaledWidth, height: scaledHeight))
    return context.makeImage() ?? full
}

private func frameHash(image: CGImage, width: Int, height: Int) -> String {
    var hasher = SHA256()
    var w = UInt32(clamping: width).bigEndian
    var h = UInt32(clamping: height).bigEndian
    withUnsafeBytes(of: &w) { hasher.update(bufferPointer: $0) }
    withUnsafeBytes(of: &h) { hasher.update(bufferPointer: $0) }
    if let provider = image.dataProvider, let data = provider.data {
        let bytes = CFDataGetBytePtr(data)
        let count = CFDataGetLength(data)
        if let bytes, count > 0 {
            hasher.update(bufferPointer: UnsafeRawBufferPointer(start: bytes, count: count))
        }
    }
    let digest = Data(hasher.finalize().prefix(16))
    return digest.base64EncodedString()
        .replacingOccurrences(of: "+", with: "-")
        .replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
}

private func encodeJpeg(image: CGImage, quality: Double) throws -> Data {
    let output = NSMutableData()
    guard let dest = CGImageDestinationCreateWithData(output, UTType.jpeg.identifier as CFString, 1, nil) else {
        throw Refusal.failed("cannot create JPEG encoder")
    }
    let options: [CFString: Any] = [
        kCGImageDestinationLossyCompressionQuality: quality,
    ]
    CGImageDestinationAddImage(dest, image, options as CFDictionary)
    guard CGImageDestinationFinalize(dest) else {
        throw Refusal.failed("JPEG encoding failed")
    }
    return output as Data
}
