@preconcurrency import AVFoundation
import CoreGraphics
import CoreVideo
import Foundation
import ImageIO
import SheprdFleetLog
import SheprdRemoteCore

/// Encode off the main actor. Only the frame being drawn and the encoder's
/// own buffers are live. The second three seconds hold the finished card.
enum ReplayEncoder {
    private static let fps: Int32 = 16
    private static let reveal = 48
    private static let size = YouCardDesign.replay.pixelSize

    private struct EncodingFailed: LocalizedError {
        var errorDescription: String? { "Could not make the Replay video." }
    }

    static func movie(
        _ summary: YouSummary,
        progress: @MainActor @Sendable (String) -> Void
    ) async throws -> URL {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("Sheprd-\(UUID().uuidString).mp4")
        let writer = try AVAssetWriter(outputURL: file, fileType: .mp4)
        var finished = false
        defer {
            if !finished {
                if writer.status == .writing { writer.cancelWriting() }
                try? FileManager.default.removeItem(at: file)
            }
        }
        let settings: [String: Any] = [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: size.width, AVVideoHeightKey: size.height,
            AVVideoCompressionPropertiesKey: [AVVideoAverageBitRateKey: 4_000_000]
        ]
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: size.width, kCVPixelBufferHeightKey as String: size.height,
            kCVPixelBufferCGImageCompatibilityKey as String: true,
            kCVPixelBufferCGBitmapContextCompatibilityKey as String: true
        ])
        guard writer.canAdd(input) else { throw EncodingFailed() }
        writer.add(input)
        guard writer.startWriting() else { throw writer.error ?? EncodingFailed() }
        writer.startSession(atSourceTime: .zero)
        guard let pool = adaptor.pixelBufferPool else { throw EncodingFailed() }
        var lastFrame: CVPixelBuffer?
        for index in 0..<(Int(fps) * 6) {
            try Task.checkCancellation()
            if index <= reveal {
                await progress("Drawing Replay · \(index + 1) of \(reveal + 1)")
                let png = try await UsageCardRenderer.shared.replayFrame(summary, frame: index)
                lastFrame = try autoreleasepool { try pixelBuffer(png, pool: pool) }
            } else if index == reveal + 1 {
                await progress("Finishing video…")
            }
            let deadline = ContinuousClock.now.advanced(by: .seconds(10))
            while !input.isReadyForMoreMediaData {
                guard writer.status == .writing, ContinuousClock.now < deadline else {
                    throw writer.error ?? EncodingFailed()
                }
                try await Task.sleep(for: .milliseconds(10))
            }
            let time = CMTime(value: Int64(index), timescale: fps)
            guard let lastFrame, adaptor.append(lastFrame, withPresentationTime: time) else {
                throw writer.error ?? EncodingFailed()
            }
        }
        writer.endSession(atSourceTime: CMTime(value: 6, timescale: 1))
        input.markAsFinished()
        await writer.finishWriting()
        try Task.checkCancellation()
        guard writer.status == .completed else { throw writer.error ?? EncodingFailed() }
        finished = true
        return file
    }

    private static func pixelBuffer(_ png: Data, pool: CVPixelBufferPool) throws -> CVPixelBuffer {
        var storage: CVPixelBuffer?
        guard let source = CGImageSourceCreateWithData(png as CFData, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil),
              image.width == size.width, image.height == size.height,
              CVPixelBufferPoolCreatePixelBuffer(nil, pool, &storage) == kCVReturnSuccess,
              let buffer = storage,
              CVPixelBufferLockBaseAddress(buffer, []) == kCVReturnSuccess else { throw EncodingFailed() }
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        guard let context = CGContext(
            data: CVPixelBufferGetBaseAddress(buffer), width: size.width, height: size.height,
            bitsPerComponent: 8, bytesPerRow: CVPixelBufferGetBytesPerRow(buffer),
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue
        ) else { throw EncodingFailed() }
        context.draw(image, in: CGRect(x: 0, y: 0, width: size.width, height: size.height))
        return buffer
    }
}
