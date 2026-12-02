import AppKit
import CoreGraphics
import CoreMedia
import Darwin
import Foundation
import ScreenCaptureKit
import UniformTypeIdentifiers
import VideoToolbox

private struct CaptureFailure: LocalizedError {
    let message: String
    var errorDescription: String? { message }

    init(_ message: String) {
        self.message = message
    }
}

private enum Codec: String {
    case h264
    case hevc

    var type: CMVideoCodecType {
        switch self {
        case .h264: kCMVideoCodecType_H264
        case .hevc: kCMVideoCodecType_HEVC
        }
    }

    var profile: CFString {
        switch self {
        case .h264: kVTProfileLevel_H264_Main_AutoLevel
        case .hevc: kVTProfileLevel_HEVC_Main_AutoLevel
        }
    }

    func isRandomAccess(_ firstByte: UInt8) -> Bool {
        switch self {
        case .h264: firstByte & 0x1f == 5
        case .hevc: (16...21).contains((firstByte >> 1) & 0x3f)
        }
    }
}

private struct Options {
    var width: Int?
    var height: Int?
    var fps = 30
    var codec = Codec.h264
    var frames: Int?
    var displayID: CGDirectDisplayID?
    var framed = false
    var requestAccess = false

    static let usage = """
    Usage: piulink-mac-capture [--display-id ID] [--width WIDTH --height HEIGHT]
                               [--fps FPS] [--frames COUNT] [--codec h264|hevc] [--framed] [--request-access]
    Writes H.264 or HEVC Annex-B to stdout. With --framed, prefixes each access unit with
    its four-byte big-endian byte count.
    Use --encoder-capabilities or --list-displays to query the host without starting capture.
    Use --application-cover /absolute/path/Application.app to write the app icon as a cover PNG.
    """

    init(arguments: [String]) throws {
        var remaining = arguments.makeIterator()
        while let option = remaining.next() {
            switch option {
            case "--framed":
                framed = true
            case "--request-access":
                requestAccess = true
            case "--codec":
                guard let value = remaining.next(), let selected = Codec(rawValue: value) else {
                    throw CaptureFailure("Codec must be h264 or hevc.")
                }
                codec = selected
            default:
                guard ["--width", "--height", "--fps", "--frames", "--display-id"].contains(option),
                    let argument = remaining.next(), let value = Int(argument), value > 0 else {
                    throw CaptureFailure("Invalid option or value: \(option)\n\(Self.usage)")
                }
                switch option {
                case "--width": width = value
                case "--height": height = value
                case "--fps": fps = value
                case "--frames": frames = value
                case "--display-id":
                    guard let id = CGDirectDisplayID(exactly: value) else {
                        throw CaptureFailure("The display ID is out of range.")
                    }
                    displayID = id
                default: break
                }
            }
        }
        guard (width == nil) == (height == nil) else {
            throw CaptureFailure("Specify both --width and --height, or omit both.")
        }
        if let width, let height {
            try Self.validateSize(width: width, height: height)
        }
        guard fps <= 120 else { throw CaptureFailure("Frame rate must be between 1 and 120.") }
    }

    static func validateSize(width: Int, height: Int) throws {
        guard (2...8192).contains(width), (2...8192).contains(height),
            width.isMultiple(of: 2), height.isMultiple(of: 2) else {
            throw CaptureFailure("Frame dimensions must be even and between 2 and 8192.")
        }
    }
}

@available(macOS 13.0, *)
private final class CaptureOutput: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    private let dimensions: CGSize
    private let frameLimit: Int?
    private let framed: Bool
    private let codec: Codec
    private let completion: AsyncStream<Void>.Continuation
    private let lock = NSLock()
    private var session: VTCompressionSession?
    private var submitted = 0
    private var failure: CaptureFailure?
    // A new source must begin with a decodable frame, including when the host
    // stages it before switching the source of an established stream.
    private var needsKeyframe = true

    init(
        width: Int, height: Int, fps: Int, frameLimit: Int?, framed: Bool, codec: Codec,
        completion: AsyncStream<Void>.Continuation
    ) throws {
        dimensions = CGSize(width: width, height: height)
        self.frameLimit = frameLimit
        self.framed = framed
        self.codec = codec
        self.completion = completion
        super.init()

        var encoder: VTCompressionSession?
        let status = VTCompressionSessionCreate(
            allocator: nil, width: Int32(width), height: Int32(height), codecType: codec.type,
            encoderSpecification: nil, imageBufferAttributes: nil, compressedDataAllocator: nil,
            outputCallback: { refcon, _, status, _, sample in
                guard let refcon else { return }
                let output = Unmanaged<CaptureOutput>.fromOpaque(refcon).takeUnretainedValue()
                output.writeEncodedFrame(status: status, sample: sample)
            }, refcon: Unmanaged.passUnretained(self).toOpaque(), compressionSessionOut: &encoder
        )
        guard status == noErr, let encoder else {
            throw CaptureFailure("Unable to create a VideoToolbox \(codec.rawValue) encoder (\(status)).")
        }

        do {
            try setProperty(encoder, kVTCompressionPropertyKey_RealTime, kCFBooleanTrue)
            try setProperty(encoder, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse)
            try setProperty(encoder, kVTCompressionPropertyKey_ExpectedFrameRate, NSNumber(value: fps))
            try setProperty(encoder, kVTCompressionPropertyKey_MaxKeyFrameInterval, NSNumber(value: fps * 2))
            let bitrate = min(70_000_000, max(750_000, width * height * fps / 9))
            try setProperty(encoder, kVTCompressionPropertyKey_AverageBitRate, NSNumber(value: bitrate))
            try setProperty(encoder, kVTCompressionPropertyKey_ProfileLevel, codec.profile)
            let preparation = VTCompressionSessionPrepareToEncodeFrames(encoder)
            guard preparation == noErr else {
                throw CaptureFailure("Unable to prepare the VideoToolbox encoder (\(preparation)).")
            }
        } catch {
            VTCompressionSessionInvalidate(encoder)
            throw error
        }
        session = encoder
    }

    private func setProperty(_ encoder: VTCompressionSession, _ key: CFString, _ value: CFTypeRef) throws {
        let status = VTSessionSetProperty(encoder, key: key, value: value)
        guard status == noErr else {
            throw CaptureFailure("VideoToolbox rejected \(key) (\(status)).")
        }
    }

    func requestKeyframe() {
        lock.lock()
        needsKeyframe = true
        lock.unlock()
    }

    private func nextFrameProperties() -> CFDictionary? {
        lock.lock()
        defer { lock.unlock() }
        guard needsKeyframe else { return nil }
        needsKeyframe = false
        return [kVTEncodeFrameOptionKey_ForceKeyFrame as String: true] as CFDictionary
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, let encoder = session, let image = CMSampleBufferGetImageBuffer(sample),
            let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
                as? [[SCStreamFrameInfo: Any]],
            let status = attachments.first?[.status] as? Int,
            SCFrameStatus(rawValue: status) == .complete else { return }

        guard frameLimit.map({ submitted < $0 }) ?? true else { return }
        let statusCode = VTCompressionSessionEncodeFrame(
            encoder, imageBuffer: image, presentationTimeStamp: CMSampleBufferGetPresentationTimeStamp(sample),
            duration: CMSampleBufferGetDuration(sample), frameProperties: nextFrameProperties(), sourceFrameRefcon: nil,
            infoFlagsOut: nil
        )
        guard statusCode == noErr else {
            fail("VideoToolbox could not encode a screen frame (\(statusCode)).")
            return
        }
        submitted += 1
        if submitted == frameLimit {
            // VideoToolbox can hold the final frame until the session is flushed.
            completion.yield(())
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        fail("ScreenCaptureKit stopped: \(error.localizedDescription)")
    }

    func finish() throws {
        if let encoder = session {
            let status = VTCompressionSessionCompleteFrames(encoder, untilPresentationTimeStamp: .invalid)
            VTCompressionSessionInvalidate(encoder)
            session = nil
            if status != noErr { fail("VideoToolbox could not finish encoding (\(status)).") }
        }

        lock.lock()
        defer { lock.unlock() }
        if let failure { throw failure }
    }

    private func fail(_ message: String) {
        lock.lock()
        if failure == nil { failure = CaptureFailure(message) }
        lock.unlock()
        completion.yield(())
    }

    private func writeEncodedFrame(status: OSStatus, sample: CMSampleBuffer?) {
        guard status == noErr else {
            fail("VideoToolbox returned an encoding error (\(status)).")
            return
        }
        guard let sample, CMSampleBufferDataIsReady(sample) else { return }
        do {
            let accessUnit = try annexB(sample)
            lock.lock()
            defer { lock.unlock() }
            guard failure == nil else { return }
            if framed {
                guard let size = UInt32(exactly: accessUnit.count) else {
                    throw CaptureFailure("An encoded access unit exceeded the framing limit.")
                }
                var networkSize = size.bigEndian
                var message = Data(bytes: &networkSize, count: MemoryLayout<UInt32>.size)
                message.append(accessUnit)
                try FileHandle.standardOutput.write(contentsOf: message)
            } else {
                try FileHandle.standardOutput.write(contentsOf: accessUnit)
            }
        } catch {
            fail("Unable to write the encoded frame: \(error.localizedDescription)")
        }
    }

    private func parameterSet(
        _ description: CMFormatDescription, index: Int,
        pointer: UnsafeMutablePointer<UnsafePointer<UInt8>?>?, size: UnsafeMutablePointer<Int>?,
        count: UnsafeMutablePointer<Int>?, length: UnsafeMutablePointer<Int32>?
    ) -> OSStatus {
        switch codec {
        case .h264:
            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                description, parameterSetIndex: index, parameterSetPointerOut: pointer, parameterSetSizeOut: size,
                parameterSetCountOut: count, nalUnitHeaderLengthOut: length
            )
        case .hevc:
            CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                description, parameterSetIndex: index, parameterSetPointerOut: pointer, parameterSetSizeOut: size,
                parameterSetCountOut: count, nalUnitHeaderLengthOut: length
            )
        }
    }

    private func annexB(_ sample: CMSampleBuffer) throws -> Data {
        guard let block = CMSampleBufferGetDataBuffer(sample),
            let description = CMSampleBufferGetFormatDescription(sample) else {
            throw CaptureFailure("VideoToolbox returned a frame without compressed video data.")
        }
        var parameterCount = 0
        var nalLengthBytes: Int32 = 0
        guard parameterSet(
            description, index: 0, pointer: nil, size: nil,
            count: &parameterCount, length: &nalLengthBytes
        ) == noErr, (1...4).contains(nalLengthBytes) else {
            throw CaptureFailure("Unable to read the video format description.")
        }

        let size = CMBlockBufferGetDataLength(block)
        guard size > 0 else { throw CaptureFailure("VideoToolbox returned an empty access unit.") }
        var payload = Data(count: size)
        let copyStatus = payload.withUnsafeMutableBytes { bytes in
            CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: size, destination: bytes.baseAddress!)
        }
        guard copyStatus == noErr else {
            throw CaptureFailure("Unable to read an encoded video access unit (\(copyStatus)).")
        }

        let prefix: [UInt8] = [0, 0, 0, 1]
        var result = Data()
        let lengthSize = Int(nalLengthBytes)
        var offset = 0
        var idr = false
        while offset < payload.count {
            guard payload.count - offset >= lengthSize else {
                throw CaptureFailure("An encoded video unit has an incomplete length.")
            }
            let length = payload[offset..<(offset + lengthSize)].reduce(0) { ($0 << 8) | Int($1) }
            offset += lengthSize
            guard length > 0, payload.count - offset >= length else {
                throw CaptureFailure("An encoded video NAL unit has an invalid size.")
            }
            idr = idr || codec.isRandomAccess(payload[offset])
            result.append(contentsOf: prefix)
            result.append(payload[offset..<(offset + length)])
            offset += length
        }

        guard idr else { return result }
        let visibleDimensions = CMVideoFormatDescriptionGetPresentationDimensions(
            description, usePixelAspectRatio: false, useCleanAperture: true
        )
        guard visibleDimensions == dimensions else {
            throw CaptureFailure("VideoToolbox returned \(visibleDimensions) instead of \(dimensions).")
        }
        var withParameters = Data()
        for index in 0..<parameterCount {
            var bytes: UnsafePointer<UInt8>?
            var count = 0
            guard parameterSet(
                description, index: index, pointer: &bytes, size: &count,
                count: nil, length: nil
            ) == noErr, let bytes, count > 0 else {
                throw CaptureFailure("Unable to read a video parameter set.")
            }
            withParameters.append(contentsOf: prefix)
            withParameters.append(bytes, count: count)
        }
        withParameters.append(result)
        return withParameters
    }
}

@main
private struct Capture {
    static func main() async {
        let arguments = Array(CommandLine.arguments.dropFirst())
        do {
            if arguments == ["--help"] {
                print(Options.usage)
                return
            }
            guard #available(macOS 13.0, *) else {
                throw CaptureFailure("Screen capture requires macOS 13 or newer.")
            }
            if arguments == ["--encoder-capabilities"] {
                print(supportsHEVC() ? "h264 hevc" : "h264")
                return
            }
            if arguments == ["--list-displays"] {
                try listDisplays()
                return
            }
            if arguments.count == 2, arguments[0] == "--application-cover" {
                try renderApplicationCover(arguments[1])
                return
            }
            try await run(Options(arguments: arguments))
        } catch {
            FileHandle.standardError.write(Data(("PiuLink capture: " + error.localizedDescription + "\n").utf8))
            exit(EXIT_FAILURE)
        }
    }

    @MainActor
    private static func renderApplicationCover(_ path: String) throws {
        let url = URL(fileURLWithPath: path, isDirectory: true)
        guard path.hasPrefix("/"), url.pathExtension.lowercased() == "app",
            url.resolvingSymlinksInPath().path == path,
            let metadata = Bundle(url: url)?.infoDictionary,
            ["CFBundleIconFile", "CFBundleIconName"].contains(where: {
                (metadata[$0] as? String)?.isEmpty == false
            }) else {
            throw CaptureFailure("Published application does not have a readable bundle icon.")
        }
        let workspace = NSWorkspace.shared
        guard let cover = coverPNG(workspace.icon(forFile: path)),
            cover != coverPNG(workspace.icon(for: .applicationBundle)) else {
            throw CaptureFailure("Published application has no distinct bundle icon.")
        }
        try FileHandle.standardOutput.write(contentsOf: cover)
    }

    @MainActor
    private static func coverPNG(_ image: NSImage) -> Data? {
        let canvas = NSRect(x: 0, y: 0, width: 300, height: 400)
        guard image.isValid,
            let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 300, pixelsHigh: 400,
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0),
            let graphics = NSGraphicsContext(bitmapImageRep: bitmap) else { return nil }
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = graphics
        graphics.imageInterpolation = .high
        graphics.cgContext.clear(canvas)
        image.draw(in: NSRect(x: 30, y: 80, width: 240, height: 240), from: .zero,
            operation: .sourceOver, fraction: 1)
        return bitmap.representation(using: .png, properties: [:])
    }

    private struct Display: Encodable {
        let id: CGDirectDisplayID
        let width: Int
        let height: Int
        let main: Bool
        let x: Double
        let y: Double
    }

    private static func listDisplays() throws {
        var count: UInt32 = 0
        guard CGGetActiveDisplayList(0, nil, &count) == .success else {
            throw CaptureFailure("Unable to enumerate active displays.")
        }
        var ids = [CGDirectDisplayID](repeating: 0, count: Int(count))
        guard CGGetActiveDisplayList(count, &ids, &count) == .success else {
            throw CaptureFailure("Unable to read the active display list.")
        }
        let main = CGMainDisplayID()
        let displays = ids.prefix(Int(count)).map { id in
            let origin = CGDisplayBounds(id).origin
            return Display(id: id, width: CGDisplayPixelsWide(id), height: CGDisplayPixelsHigh(id),
                           main: id == main, x: origin.x, y: origin.y)
        }
        try FileHandle.standardOutput.write(contentsOf: JSONEncoder().encode(displays))
        try FileHandle.standardOutput.write(contentsOf: Data([10]))
    }

    private static func supportsHEVC() -> Bool {
        var session: VTCompressionSession?
        let status = VTCompressionSessionCreate(
            allocator: nil, width: 1280, height: 720, codecType: Codec.hevc.type,
            encoderSpecification: nil, imageBufferAttributes: nil, compressedDataAllocator: nil,
            outputCallback: nil, refcon: nil, compressionSessionOut: &session
        )
        guard status == noErr, let session else { return false }
        defer { VTCompressionSessionInvalidate(session) }
        return VTSessionSetProperty(session, key: kVTCompressionPropertyKey_ProfileLevel,
                                    value: Codec.hevc.profile) == noErr
            && VTCompressionSessionPrepareToEncodeFrames(session) == noErr
    }

    @available(macOS 13.0, *)
    private static func run(_ options: Options) async throws {
        let allowed = CGPreflightScreenCaptureAccess()
        guard allowed || (options.requestAccess && CGRequestScreenCaptureAccess()) else {
            throw CaptureFailure(
                "Screen Recording permission is required. Enable it in System Settings > Privacy & Security, then restart capture."
            )
        }

        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        let displayID = options.displayID ?? CGMainDisplayID()
        guard let display = content.displays.first(where: { $0.displayID == displayID }) else {
            throw CaptureFailure("Display \(displayID) is unavailable for screen capture.")
        }

        let width = options.width ?? (CGDisplayPixelsWide(displayID) & ~1)
        let height = options.height ?? (CGDisplayPixelsHigh(displayID) & ~1)
        try Options.validateSize(width: width, height: height)

        let configuration = SCStreamConfiguration()
        configuration.width = width
        configuration.height = height
        configuration.minimumFrameInterval = CMTime(value: 1, timescale: Int32(options.fps))
        configuration.queueDepth = 4
        configuration.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        configuration.showsCursor = true

        let (events, completion) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let output = try CaptureOutput(
            width: width, height: height, fps: options.fps, frameLimit: options.frames, framed: options.framed,
            codec: options.codec, completion: completion
        )
        let captureQueue = DispatchQueue(label: "org.piulink.macos-capture")
        let stream = SCStream(
            filter: SCContentFilter(display: display, excludingWindows: []),
            configuration: configuration,
            delegate: output
        )
        defer {
            completion.finish()
            // Also invalidate the encoder if stream setup or shutdown throws.
            try? captureQueue.sync { try output.finish() }
        }
        try stream.addStreamOutput(output, type: .screen, sampleHandlerQueue: captureQueue)
        _ = signal(SIGPIPE, SIG_IGN)
        let signals = [SIGTERM, SIGINT].map { signalNumber in
            _ = signal(signalNumber, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: signalNumber, queue: .global())
            source.setEventHandler { completion.yield(()) }
            source.resume()
            return source
        }
        _ = signal(SIGUSR1, SIG_IGN)
        let keyframeSignal = DispatchSource.makeSignalSource(signal: SIGUSR1, queue: .global())
        keyframeSignal.setEventHandler { output.requestKeyframe() }
        keyframeSignal.resume()
        defer {
            keyframeSignal.cancel()
            signals.forEach { $0.cancel() }
        }

        try await stream.startCapture()
        var iterator = events.makeAsyncIterator()
        _ = await iterator.next()
        do {
            try await stream.stopCapture()
        } catch {
            // If ScreenCaptureKit already stopped, the delegate's error takes precedence.
            try captureQueue.sync { try output.finish() }
            throw error
        }
        try captureQueue.sync { try output.finish() }
    }
}
