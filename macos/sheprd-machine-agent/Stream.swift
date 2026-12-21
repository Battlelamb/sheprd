import CoreGraphics
import CoreMedia
import CoreVideo
import Darwin
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers
import VideoToolbox

/// Binary frame magic (`SHFM`) and host-to-guest live reconfigure magic (`SHCF`).
private let frameMagic: UInt32 = 0x5348_464D // "SHFM"
private let configMagic: UInt32 = 0x5348_4346 // "SHCF"
private let flagHeartbeat: UInt32 = 1
private let maxStreamJpegBytes = 4 << 20

/// Runs a persistent damage-driven ScreenCaptureKit stream on `connection` until
/// the host closes the socket or the agent begins restarting.
///
/// Protocol after the initial framed JSON `{"ok": true, "stream": true, ...}` reply:
/// Guest -> Host (28-byte big-endian header + raw JPEG):
///   [u32 "SHFM"][u32 screenW][u32 screenH][u64 hash][u32 flags][u32 jpegLen][jpeg bytes]
/// Host -> Guest (12-byte big-endian live reconfigure, optional):
///   [u32 "SHCF"][u32 width][u8 quality][u8 maxFps][u16 reserved]
func runStream(_ connection: Int32, request: [String: Any], sendReply: ([String: Any]) -> Void) {
    do {
        try require(\.screenRecording, refusal: .screenRecording) { _ = CGRequestScreenCaptureAccess() }
    } catch let refusal as Refusal {
        sendReply(refusal.reply)
        return
    } catch {
        sendReply(Refusal.failed("\(error)").reply)
        return
    }

    let initialWidth = clampInt((request["width"] as? Int) ?? 960, min: 160, max: 2560)
    let initialQuality = clampInt((request["quality"] as? Int) ?? 65, min: 20, max: 95)
    let initialFps = clampInt((request["max_fps"] as? Int) ?? 20, min: 1, max: 60)

    let (fullWidth, fullHeight, _) = display()
    guard fullWidth > 0, fullHeight > 0 else {
        sendReply(Refusal.failed("main display has no pixel size").reply)
        return
    }

    let runner = StreamRunner(
        connection: connection,
        fullWidth: fullWidth,
        fullHeight: fullHeight,
        width: initialWidth,
        quality: initialQuality,
        maxFps: initialFps
    )
    runner.run(sendReply: sendReply)
}

private func clampInt(_ value: Int, min lo: Int, max hi: Int) -> Int {
    max(lo, min(hi, value))
}

private func scaledStreamSize(fullWidth: Int, fullHeight: Int, maxWidth: Int) -> (width: Int, height: Int) {
    if maxWidth >= fullWidth || fullWidth <= 0 {
        return (fullWidth, fullHeight)
    }
    let height = max(2, ((fullHeight * maxWidth) / fullWidth) & ~1)
    let width = max(2, maxWidth & ~1)
    return (width, height)
}

private final class StreamRunner: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    private let connection: Int32
    private let fullWidth: Int
    private let fullHeight: Int
    private let stateLock = NSLock()
    private let writeLock = NSLock()
    private let done = DispatchSemaphore(value: 0)
    private let outputQueue = DispatchQueue(label: "so.pen.sheprd.stream.output", qos: .userInteractive)

    private var targetWidth: Int
    private var quality: Int
    private var maxFps: Int
    private var lastHash: UInt64 = 0
    private var hasLastHash = false
    private var stopped = false
    private var handshakeSent = false
    private var socketClosed = false
    private var pendingInitialFrame: (hash: UInt64, jpeg: Data)?
    private var scStream: SCStream?

    init(connection: Int32, fullWidth: Int, fullHeight: Int, width: Int, quality: Int, maxFps: Int) {
        self.connection = connection
        self.fullWidth = fullWidth
        self.fullHeight = fullHeight
        self.targetWidth = width
        self.quality = quality
        self.maxFps = maxFps
    }

    func run(sendReply: ([String: Any]) -> Void) {
        let started = DispatchSemaphore(value: 0)
        final class StartResult: @unchecked Sendable {
            var error: String?
        }
        let startResult = StartResult()

        Task {
            do {
                let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
                let mainId = CGMainDisplayID()
                guard let scDisplay = content.displays.first(where: { $0.displayID == mainId }) ?? content.displays.first else {
                    startResult.error = "no shareable display found"
                    started.signal()
                    return
                }
                let filter = SCContentFilter(display: scDisplay, excludingWindows: [])
                let config = self.makeConfig()
                let stream = SCStream(filter: filter, configuration: config, delegate: self)
                try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: self.outputQueue)
                try await stream.startCapture()
                if !self.installStreamIfRunning(stream) {
                    // Caller already timed out or stopped while startCapture() was in flight.
                    try? await stream.stopCapture()
                }
            } catch {
                startResult.error = error.localizedDescription
            }
            started.signal()
        }

        guard started.wait(timeout: .now() + .seconds(8)) == .success else {
            stop()
            writeLock.withLock {
                sendReply(Refusal.failed("timed out starting ScreenCaptureKit stream").reply)
                socketClosed = true
            }
            drainOutputQueue()
            return
        }
        if let err = startResult.error {
            stop()
            writeLock.withLock {
                sendReply(Refusal.failed("cannot start stream: \(err)").reply)
                socketClosed = true
            }
            drainOutputQueue()
            return
        }

        // Send initial JSON handshake reply under writeLock before releasing any
        // binary SHFM frames, then flush any initial frame buffered during startup.
        let initialOk: Bool = writeLock.withLock {
            sendReply([
                "ok": true,
                "stream": true,
                "width": fullWidth,
                "height": fullHeight,
            ])
            handshakeSent = true
            if let buffered = pendingInitialFrame {
                pendingInitialFrame = nil
                return writeFrameLocked(hash: buffered.hash, flags: 0, jpeg: buffered.jpeg)
            }
            return true
        }
        if !initialOk {
            stop()
        }

        // Watch the socket for host live-reconfigure frames (`SHCF`) or EOF disconnect.
        let controlDone = DispatchSemaphore(value: 0)
        Thread.detachNewThread { [weak self] in
            defer { controlDone.signal() }
            self?.readControlLoop()
        }

        // Send lightweight 28-byte heartbeats while idle so broken connections close promptly.
        while !isStopped() {
            if done.wait(timeout: .now() + .seconds(5)) == .success {
                break
            }
            if isStopped() { break }
            if !writeFrame(hash: currentHash(), flags: flagHeartbeat, jpeg: nil) {
                stop()
                break
            }
        }

        // Stop capture and wait for both the control reader thread and output queue
        // to finish before returning so the caller can safely close `connection`.
        stop()
        _ = Darwin.shutdown(connection, SHUT_RDWR)
        _ = controlDone.wait(timeout: .now() + .seconds(2))

        let stream: SCStream? = stateLock.withLock {
            let current = scStream
            scStream = nil
            return current
        }
        if let stream {
            let stopDone = DispatchSemaphore(value: 0)
            Task {
                try? await stream.stopCapture()
                stopDone.signal()
            }
            _ = stopDone.wait(timeout: .now() + .seconds(2))
        }
        writeLock.withLock {
            socketClosed = true
            pendingInitialFrame = nil
        }
        drainOutputQueue()
    }

    private func installStreamIfRunning(_ stream: SCStream) -> Bool {
        stateLock.withLock {
            if stopped {
                return false
            }
            scStream = stream
            return true
        }
    }

    private func drainOutputQueue() {
        outputQueue.sync {}
    }

    private func makeConfig() -> SCStreamConfiguration {
        stateLock.lock()
        let w = targetWidth
        let fps = maxFps
        stateLock.unlock()
        let scaled = scaledStreamSize(fullWidth: fullWidth, fullHeight: fullHeight, maxWidth: w)
        let config = SCStreamConfiguration()
        config.width = scaled.width
        config.height = scaled.height
        config.captureResolution = .best
        config.scalesToFit = true
        config.showsCursor = true
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.queueDepth = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(max(1, fps)))
        return config
    }

    private func isStopped() -> Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return stopped
    }

    private func currentHash() -> UInt64 {
        stateLock.lock()
        defer { stateLock.unlock() }
        return lastHash
    }

    private func stop() {
        stateLock.lock()
        let already = stopped
        stopped = true
        stateLock.unlock()
        if !already {
            done.signal()
        }
    }

    private func readControlLoop() {
        while !isStopped() {
            guard let buf = readExactly(connection, 12) else {
                stop()
                return
            }
            let magic = buf[0..<4].reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
            guard magic == configMagic else { continue }
            let newWidth = clampInt(Int(buf[4..<8].reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }), min: 160, max: 2560)
            let newQuality = clampInt(Int(buf[8]), min: 20, max: 95)
            let newFps = clampInt(Int(buf[9]), min: 1, max: 60)

            stateLock.lock()
            let changedSizeOrFps = (newWidth != targetWidth || newFps != maxFps)
            targetWidth = newWidth
            quality = newQuality
            maxFps = newFps
            hasLastHash = false
            let stream = scStream
            stateLock.unlock()

            if changedSizeOrFps, let stream {
                let config = makeConfig()
                Task {
                    try? await stream.updateConfiguration(config)
                }
            }
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: any Error) {
        stop()
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, !isStopped() else { return }
        // Only encode and emit when ScreenCaptureKit reports an actual new frame.
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
           let first = attachments.first,
           let rawStatus = first[.status] as? Int,
           let status = SCFrameStatus(rawValue: rawStatus),
           status != .complete {
            return
        }
        guard let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }

        let hash = fastPixelHash(pixelBuffer)
        stateLock.lock()
        let same = hasLastHash && lastHash == hash
        let q = quality
        stateLock.unlock()
        if same { return }

        var cgImage: CGImage?
        guard VTCreateCGImageFromCVPixelBuffer(pixelBuffer, options: nil, imageOut: &cgImage) == noErr,
              let image = cgImage else { return }

        guard let jpeg = encodeStreamJpeg(image: image, quality: Double(q) / 100.0),
              jpeg.count <= maxStreamJpegBytes else { return }

        stateLock.lock()
        lastHash = hash
        hasLastHash = true
        stateLock.unlock()

        if !writeFrame(hash: hash, flags: 0, jpeg: jpeg) {
            stop()
        }
    }

    private func writeFrame(hash: UInt64, flags: UInt32, jpeg: Data?) -> Bool {
        writeLock.lock()
        defer { writeLock.unlock() }
        if socketClosed {
            return false
        }
        if !handshakeSent {
            if flags == 0, let jpeg {
                pendingInitialFrame = (hash: hash, jpeg: jpeg)
            }
            return true
        }
        return writeFrameLocked(hash: hash, flags: flags, jpeg: jpeg)
    }

    private func writeFrameLocked(hash: UInt64, flags: UInt32, jpeg: Data?) -> Bool {
        var header = Data(capacity: 28)
        appendBE(&header, frameMagic)
        appendBE(&header, UInt32(clamping: fullWidth))
        appendBE(&header, UInt32(clamping: fullHeight))
        appendBE(&header, hash)
        appendBE(&header, flags)
        appendBE(&header, UInt32(clamping: jpeg?.count ?? 0))
        if !writeAll(connection, header) {
            return false
        }
        if let jpeg, !jpeg.isEmpty {
            return writeAll(connection, jpeg)
        }
        return true
    }
}

private func appendBE(_ data: inout Data, _ value: UInt32) {
    var be = value.bigEndian
    withUnsafeBytes(of: &be) { data.append(contentsOf: $0) }
}

private func appendBE(_ data: inout Data, _ value: UInt64) {
    var be = value.bigEndian
    withUnsafeBytes(of: &be) { data.append(contentsOf: $0) }
}

/// Fast 64-bit FNV-1a hash over the downscaled BGRA pixel buffer (~0.1 ms at 640x400).
private func fastPixelHash(_ pixelBuffer: CVPixelBuffer) -> UInt64 {
    CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddress(pixelBuffer) else { return 0 }
    let width = CVPixelBufferGetWidth(pixelBuffer)
    let height = CVPixelBufferGetHeight(pixelBuffer)
    let bytesPerRow = CVPixelBufferGetBytesPerRow(pixelBuffer)
    let wordsPerRow = (width * 4) / 8
    var hash: UInt64 = 14695981039346656037
    hash ^= UInt64(width)
    hash &*= 1099511628211
    hash ^= UInt64(height)
    hash &*= 1099511628211
    for row in 0..<height {
        let ptr = base.advanced(by: row * bytesPerRow).assumingMemoryBound(to: UInt64.self)
        for col in 0..<wordsPerRow {
            hash ^= ptr[col]
            hash &*= 1099511628211
        }
    }
    return hash
}

private func encodeStreamJpeg(image: CGImage, quality: Double) -> Data? {
    let output = NSMutableData()
    guard let dest = CGImageDestinationCreateWithData(output, UTType.jpeg.identifier as CFString, 1, nil) else {
        return nil
    }
    let options: [CFString: Any] = [
        kCGImageDestinationLossyCompressionQuality: quality,
    ]
    CGImageDestinationAddImage(dest, image, options as CFDictionary)
    guard CGImageDestinationFinalize(dest) else { return nil }
    return output as Data
}
