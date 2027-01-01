import AVFoundation
import AudioToolbox
import CoreGraphics
import CoreMedia
import Darwin
import Foundation
import ScreenCaptureKit

struct AudioFailure: LocalizedError {
    let message: String
    var errorDescription: String? { message }

    init(_ message: String) { self.message = message }
}

final class OpusEncoder {
    private struct Input {
        var pointer: UnsafeMutablePointer<Float>
        var frames: UInt32
    }

    let frames: Int
    private let encoder: AudioConverterRef
    private let packetBytes: Int

    init(milliseconds: Int) throws {
        frames = milliseconds * 48
        // 128 kb/s constant rate gives a fixed packet size for GameStream FEC.
        packetBytes = milliseconds * 16
        var source = AudioStreamBasicDescription(
            mSampleRate: 48_000, mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 8, mFramesPerPacket: 1, mBytesPerFrame: 8,
            mChannelsPerFrame: 2, mBitsPerChannel: 32, mReserved: 0
        )
        var target = AudioStreamBasicDescription(
            mSampleRate: 48_000, mFormatID: kAudioFormatOpus, mFormatFlags: 0,
            mBytesPerPacket: 0, mFramesPerPacket: UInt32(frames), mBytesPerFrame: 0,
            mChannelsPerFrame: 2, mBitsPerChannel: 0, mReserved: 0
        )
        var converter: AudioConverterRef?
        let creation = AudioConverterNew(&source, &target, &converter)
        guard creation == noErr, let converter else {
            throw AudioFailure("Unable to create the AudioToolbox Opus encoder (\(creation)).")
        }
        var mode = UInt32(kAudioCodecBitRateControlMode_Constant)
        var bitrate: UInt32 = 128_000
        var targetSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        let modeStatus = AudioConverterSetProperty(
            converter, kAudioCodecPropertyBitRateControlMode, 4, &mode
        )
        let rateStatus = AudioConverterSetProperty(converter, kAudioConverterEncodeBitRate, 4, &bitrate)
        let formatStatus = AudioConverterGetProperty(
            converter, kAudioConverterCurrentOutputStreamDescription, &targetSize, &target
        )
        guard modeStatus == noErr, rateStatus == noErr, formatStatus == noErr,
            target.mFramesPerPacket == UInt32(frames) else {
            AudioConverterDispose(converter)
            throw AudioFailure("Unable to configure fixed-rate stereo Opus (\(modeStatus), \(rateStatus), \(formatStatus)).")
        }
        encoder = converter
    }

    deinit { AudioConverterDispose(encoder) }

    func encode(_ pcm: UnsafeMutableBufferPointer<Float>) throws -> Data {
        guard pcm.count >= frames * 2, let first = pcm.baseAddress else {
            throw AudioFailure("The Opus frame has too little PCM data.")
        }
        var source = Input(pointer: first, frames: UInt32(frames))
        var result = Data(count: packetBytes)
        var packets: UInt32 = 1
        var description = AudioStreamPacketDescription()
        let status: OSStatus = result.withUnsafeMutableBytes { destination in
            var output = AudioBufferList(
                mNumberBuffers: 1,
                mBuffers: AudioBuffer(
                    mNumberChannels: 2, mDataByteSize: UInt32(destination.count), mData: destination.baseAddress
                )
            )
            return AudioConverterFillComplexBuffer(
                encoder, { _, requested, available, _, context in
                    guard let context else { return -50 }
                    let input = context.assumingMemoryBound(to: Input.self)
                    let count = min(requested.pointee, input.pointee.frames)
                    requested.pointee = count
                    available.pointee = AudioBufferList(
                        mNumberBuffers: 1,
                        mBuffers: AudioBuffer(
                            mNumberChannels: 2, mDataByteSize: count * 8, mData: input.pointee.pointer
                        )
                    )
                    input.pointee.pointer += Int(count) * 2
                    input.pointee.frames -= count
                    return noErr
                }, &source, &packets, &output, &description
            )
        }
        guard status == noErr, packets == 1, description.mStartOffset == 0,
            Int(description.mDataByteSize) == packetBytes, source.frames == 0 else {
            throw AudioFailure("Unable to produce one fixed-length Opus packet (\(status)).")
        }
        return result
    }
}

@available(macOS 13.0, *)
private final class AudioOutput: NSObject, SCStreamOutput, SCStreamDelegate {
    private let encoder: OpusEncoder
    private let events: AsyncStream<AudioFailure?>.Continuation
    private let frameDurationNs: UInt64
    private let silenceThresholdNs: UInt64
    private let frameLength: Int
    private var pcm = [Float]()
    private var readIndex = 0
    private var recordBuffer: Data
    private var silenceFrame: [Float]
    private var lastAudioNs: UInt64
    private var lastLeft: Float = 0
    private var lastRight: Float = 0
    private var fadedToSilence = true
    private var converter: AVAudioConverter?
    private var converterSourceASBD = AudioStreamBasicDescription()
    private let targetFormat: AVAudioFormat
    private var silenceTimer: DispatchSourceTimer?

    init(milliseconds: Int, events: AsyncStream<AudioFailure?>.Continuation) throws {
        encoder = try OpusEncoder(milliseconds: milliseconds)
        self.events = events
        self.frameDurationNs = UInt64(milliseconds) * 1_000_000
        // ScreenCaptureKit delivers CoreAudio IO buffers every 10.67 ms (512 frames) or
        // 21.33 ms (1024 frames). Keep the idle silence keepalive threshold well above that
        // cadence so 5 ms LAN packets never chop live audio or over-produce silence frames.
        self.silenceThresholdNs = max(self.frameDurationNs + self.frameDurationNs / 2, 60_000_000)
        self.frameLength = encoder.frames * 2
        self.recordBuffer = Data(count: 4 + milliseconds * 16)
        self.silenceFrame = [Float](repeating: 0, count: self.frameLength)
        self.lastAudioNs = DispatchTime.now().uptimeNanoseconds
        guard let fmt = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: 48_000,
            channels: 2,
            interleaved: true
        ) else {
            throw AudioFailure("Unable to construct 48 kHz stereo Float32 target format.")
        }
        self.targetFormat = fmt
        super.init()
        pcm.reserveCapacity(self.frameLength * 8)
    }

    func startSilenceTimer(on queue: DispatchQueue, milliseconds: Int) {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        let interval = DispatchTimeInterval.milliseconds(milliseconds)
        timer.schedule(deadline: .now() + interval, repeating: interval, leeway: .milliseconds(1))
        timer.setEventHandler { [weak self] in
            self?.emitSilenceIfIdle()
        }
        timer.resume()
        silenceTimer = timer
    }

    func stopSilenceTimer() {
        silenceTimer?.cancel()
        silenceTimer = nil
    }

    private func emitSilenceIfIdle() {
        let now = DispatchTime.now().uptimeNanoseconds
        guard now >= lastAudioNs, now - lastAudioNs >= silenceThresholdNs else { return }
        do {
            let available = pcm.count - readIndex
            if available >= frameLength {
                try drainFrames()
                return
            }
            // Move any residual tail samples into silenceFrame and apply a 16-frame linear fade-out.
            let residualFrames = available / 2
            var writeIdx = 0
            if residualFrames > 0 {
                for i in 0..<(residualFrames * 2) {
                    silenceFrame[i] = pcm[readIndex + i]
                }
                readIndex = 0
                pcm.removeAll(keepingCapacity: true)
                lastLeft = silenceFrame[(residualFrames - 1) * 2]
                lastRight = silenceFrame[(residualFrames - 1) * 2 + 1]
                writeIdx = residualFrames
            }
            let totalFrames = encoder.frames
            if !fadedToSilence {
                let fadeFrames = min(16, totalFrames - writeIdx)
                if fadeFrames > 0 {
                    let denom = Float(fadeFrames)
                    for i in 0..<fadeFrames {
                        let gain = 1.0 - (Float(i) + 1.0) / denom
                        let dst = (writeIdx + i) * 2
                        silenceFrame[dst] = lastLeft * gain
                        silenceFrame[dst + 1] = lastRight * gain
                    }
                    writeIdx += fadeFrames
                }
                lastLeft = 0
                lastRight = 0
                fadedToSilence = true
            }
            let zeroStart = writeIdx * 2
            if zeroStart < frameLength {
                for i in zeroStart..<frameLength {
                    silenceFrame[i] = 0
                }
            }
            try silenceFrame.withUnsafeMutableBufferPointer { buffer in
                try writeEncodedPacket(buffer)
            }
            // Advance lastAudioNs by one period so silence emits steadily at frame cadence.
            lastAudioNs = now >= silenceThresholdNs ? (now - silenceThresholdNs + frameDurationNs) : now
        } catch {
            events.yield(AudioFailure("Unable to transmit silence keepalive audio: \(error.localizedDescription)"))
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        events.yield(AudioFailure("ScreenCaptureKit audio stopped: \(error.localizedDescription)"))
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio, CMSampleBufferIsValid(sample), CMSampleBufferDataIsReady(sample) else { return }
        do {
            let startSampleIdx = pcm.count
            let appended = try appendAudio(sample)
            if appended > 0 {
                if fadedToSilence {
                    let fadeFrames = min(16, appended)
                    let denom = Float(fadeFrames)
                    for i in 0..<fadeFrames {
                        let gain = Float(i + 1) / denom
                        let dst = startSampleIdx + i * 2
                        if dst + 1 < pcm.count {
                            pcm[dst] *= gain
                            pcm[dst + 1] *= gain
                        }
                    }
                    fadedToSilence = false
                }
                lastAudioNs = DispatchTime.now().uptimeNanoseconds
            }
            try drainFrames()
        } catch {
            events.yield(AudioFailure("Unable to transmit system audio: \(error.localizedDescription)"))
        }
    }

    private func drainFrames() throws {
        while pcm.count - readIndex >= frameLength {
            let start = readIndex
            let end = start + frameLength
            try pcm.withUnsafeMutableBufferPointer { buffer in
                try writeEncodedPacket(UnsafeMutableBufferPointer(rebasing: buffer[start..<end]))
            }
            readIndex = end
        }
        if readIndex == pcm.count {
            readIndex = 0
            pcm.removeAll(keepingCapacity: true)
        } else if readIndex >= frameLength * 4 && readIndex * 2 >= pcm.count {
            pcm.removeFirst(readIndex)
            readIndex = 0
        }
    }

    private func writeEncodedPacket(_ slice: UnsafeMutableBufferPointer<Float>) throws {
        let encoded = try encoder.encode(slice)
        let needed = 4 + encoded.count
        if recordBuffer.count != needed {
            recordBuffer.count = needed
        }
        var size = UInt32(encoded.count).bigEndian
        recordBuffer.withUnsafeMutableBytes { dst in
            withUnsafeBytes(of: &size) { src in
                dst.copyBytes(from: src)
            }
            encoded.withUnsafeBytes { payload in
                dst.baseAddress!.advanced(by: 4).copyMemory(from: payload.baseAddress!, byteCount: payload.count)
            }
        }
        try FileHandle.standardOutput.write(contentsOf: recordBuffer)
    }

    private func sameASBD(_ lhs: AudioStreamBasicDescription, _ rhs: AudioStreamBasicDescription) -> Bool {
        lhs.mSampleRate == rhs.mSampleRate &&
            lhs.mFormatID == rhs.mFormatID &&
            lhs.mFormatFlags == rhs.mFormatFlags &&
            lhs.mBytesPerPacket == rhs.mBytesPerPacket &&
            lhs.mFramesPerPacket == rhs.mFramesPerPacket &&
            lhs.mBytesPerFrame == rhs.mBytesPerFrame &&
            lhs.mChannelsPerFrame == rhs.mChannelsPerFrame &&
            lhs.mBitsPerChannel == rhs.mBitsPerChannel
    }

    private func appendAudio(_ sample: CMSampleBuffer) throws -> Int {
        let frames = CMSampleBufferGetNumSamples(sample)
        guard frames > 0 else { return 0 }
        guard let format = CMSampleBufferGetFormatDescription(sample),
              var asbd = CMAudioFormatDescriptionGetStreamBasicDescription(format)?.pointee else {
            throw AudioFailure("ScreenCaptureKit audio buffer is missing its format description.")
        }
        let maxBuffers = max(2, Int(asbd.mChannelsPerFrame))
        let bytes = MemoryLayout<AudioBufferList>.size + max(0, maxBuffers - 1) * MemoryLayout<AudioBuffer>.stride
        let raw = UnsafeMutableRawPointer.allocate(byteCount: bytes, alignment: MemoryLayout<AudioBufferList>.alignment)
        defer { raw.deallocate() }
        let list = raw.bindMemory(to: AudioBufferList.self, capacity: 1)
        var block: CMBlockBuffer?
        let status = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sample, bufferListSizeNeededOut: nil, bufferListOut: list, bufferListSize: bytes,
            blockBufferAllocator: nil, blockBufferMemoryAllocator: nil, flags: 0, blockBufferOut: &block
        )
        guard status == noErr else { throw AudioFailure("Unable to read PCM audio buffers (\(status)).") }

        let isFastPath = asbd.mFormatID == kAudioFormatLinearPCM &&
            asbd.mSampleRate == 48_000 &&
            asbd.mChannelsPerFrame == 2 &&
            asbd.mBitsPerChannel == 32 &&
            (asbd.mFormatFlags & kAudioFormatFlagIsFloat) != 0 &&
            (asbd.mFormatFlags & kAudioFormatFlagIsBigEndian) == 0 &&
            (asbd.mFormatFlags & kAudioFormatFlagIsPacked) != 0

        if isFastPath {
            return try withExtendedLifetime(block) {
                let buffers = UnsafeMutableAudioBufferListPointer(list)
                func floats(_ buffer: AudioBuffer, count: Int) throws -> UnsafeBufferPointer<Float> {
                    guard let data = buffer.mData, Int(buffer.mDataByteSize) >= count * MemoryLayout<Float>.size else {
                        throw AudioFailure("ScreenCaptureKit returned an incomplete PCM buffer.")
                    }
                    return UnsafeBufferPointer(start: data.assumingMemoryBound(to: Float.self), count: count)
                }
                if buffers.count == 1 && buffers[0].mNumberChannels == 2 {
                    let src = try floats(buffers[0], count: frames * 2)
                    pcm.append(contentsOf: src)
                    lastLeft = src[src.count - 2]
                    lastRight = src[src.count - 1]
                    return frames
                } else if buffers.count == 2 && buffers.allSatisfy({ $0.mNumberChannels == 1 }) {
                    let left = try floats(buffers[0], count: frames)
                    let right = try floats(buffers[1], count: frames)
                    for frame in 0..<frames {
                        pcm.append(left[frame])
                        pcm.append(right[frame])
                    }
                    lastLeft = left[frames - 1]
                    lastRight = right[frames - 1]
                    return frames
                } else {
                    return try convertAndAppend(asbd: &asbd, list: list, block: block, frames: frames)
                }
            }
        }
        return try convertAndAppend(asbd: &asbd, list: list, block: block, frames: frames)
    }

    private func convertAndAppend(
        asbd: inout AudioStreamBasicDescription,
        list: UnsafeMutablePointer<AudioBufferList>,
        block: CMBlockBuffer?,
        frames: Int
    ) throws -> Int {
        if converter == nil || !sameASBD(converterSourceASBD, asbd) {
            guard let inputFormat = AVAudioFormat(streamDescription: &asbd),
                  let created = AVAudioConverter(from: inputFormat, to: targetFormat) else {
                throw AudioFailure("Unable to create AVAudioConverter for \(asbd.mSampleRate) Hz \(asbd.mChannelsPerFrame) ch audio.")
            }
            converter = created
            converterSourceASBD = asbd
        }
        guard let converter,
              let inputBuffer = AVAudioPCMBuffer(pcmFormat: converter.inputFormat, frameCapacity: AVAudioFrameCount(frames)) else {
            throw AudioFailure("Unable to allocate audio conversion input buffer.")
        }
        inputBuffer.frameLength = AVAudioFrameCount(frames)
        withExtendedLifetime(block) {
            let srcBuffers = UnsafeMutableAudioBufferListPointer(list)
            let dstBuffers = UnsafeMutableAudioBufferListPointer(inputBuffer.mutableAudioBufferList)
            let copyCount = min(srcBuffers.count, dstBuffers.count)
            for i in 0..<copyCount {
                if let src = srcBuffers[i].mData, let dst = dstBuffers[i].mData {
                    let n = min(Int(srcBuffers[i].mDataByteSize), Int(dstBuffers[i].mDataByteSize))
                    if n > 0 {
                        dst.copyMemory(from: src, byteCount: n)
                    }
                }
            }
        }
        let ratio = max(1.0, 48_000.0 / max(1.0, asbd.mSampleRate))
        let outCapacity = AVAudioFrameCount(ceil(Double(frames) * ratio) + 64)
        guard let outputBuffer = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: outCapacity) else {
            throw AudioFailure("Unable to allocate audio conversion output buffer.")
        }
        var provided = false
        var convError: NSError?
        let convStatus = converter.convert(to: outputBuffer, error: &convError) { _, outStatus in
            if provided {
                outStatus.pointee = .noDataNow
                return nil
            }
            provided = true
            outStatus.pointee = .haveData
            return inputBuffer
        }
        if convStatus == .error {
            throw AudioFailure("Audio format conversion failed: \(convError?.localizedDescription ?? "unknown error").")
        }
        let outFrames = Int(outputBuffer.frameLength)
        guard outFrames > 0, let channelData = outputBuffer.floatChannelData else { return 0 }
        let interleaved = UnsafeBufferPointer(start: channelData[0], count: outFrames * 2)
        pcm.append(contentsOf: interleaved)
        lastLeft = interleaved[interleaved.count - 2]
        lastRight = interleaved[interleaved.count - 1]
        return outFrames
    }
}

@main
private struct AudioCapture {
    static func main() async {
        do {
            guard #available(macOS 13.0, *) else {
                throw AudioFailure("System audio capture requires macOS 13 or newer.")
            }
            let rawArgs = Array(CommandLine.arguments.dropFirst())
            let muteLocal = rawArgs.contains("--mute-local")
            let arguments = rawArgs.filter { $0 != "--mute-local" }
            if arguments == ["--surround-capabilities"] {
                if #available(macOS 14.2, *) {
                    print(SurroundCapture.channelCount())
                } else {
                    print(2)
                }
                return
            }
            if arguments.count == 2, arguments[0] == "--surround-pcm" {
                guard #available(macOS 14.2, *), let channels = Int(arguments[1]), channels == 6 || channels == 8 else {
                    throw AudioFailure("Surround capture requires macOS 14.2 or newer and 6 or 8 channels.")
                }
                try SurroundCapture.run(channels: channels, muteLocal: muteLocal)
                return
            }
            guard arguments.count == 2, arguments[0] == "--packet-ms",
                let duration = Int(arguments[1]), [5, 10, 20, 40, 60].contains(duration) else {
                throw AudioFailure("Usage: PiuLinkAudioCapture --packet-ms 5|10|20|40|60 [--mute-local] | --surround-capabilities | --surround-pcm 6|8 [--mute-local]")
            }
            if muteLocal {
                if #available(macOS 14.2, *) {
                    do {
                        try SurroundCapture.runStereoTap(milliseconds: duration, muteLocal: true)
                        return
                    } catch {
                        FileHandle.standardError.write(Data(("PiuLink audio: muted process tap unavailable (\(error.localizedDescription)); falling back to SCStream\n").utf8))
                    }
                }
            }
            try await run(milliseconds: duration)
        } catch {
            FileHandle.standardError.write(Data(("PiuLink audio: " + error.localizedDescription + "\n").utf8))
            exit(EXIT_FAILURE)
        }
    }

    @available(macOS 13.0, *)
    private static func run(milliseconds: Int) async throws {
        guard CGPreflightScreenCaptureAccess() else {
            throw AudioFailure("Screen and System Audio Recording permission is required for audio capture.")
        }
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() }) else {
            throw AudioFailure("The main display is unavailable for system audio capture.")
        }
        // Avoid feeding the integrated receiver's playback back into a
        // same-Mac session. External receivers should be muted for loopback.
        let ignoredApps = content.applications.filter { $0.bundleIdentifier == "labs.atipiu.piulink.mac.stream" }
        let filter = SCContentFilter(display: display, excludingApplications: ignoredApps, exceptingWindows: [])
        let configuration = SCStreamConfiguration()
        configuration.width = 2
        configuration.height = 2
        configuration.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        configuration.capturesAudio = true
        configuration.sampleRate = 48_000
        configuration.channelCount = 2
        configuration.excludesCurrentProcessAudio = true

        if let rawSink = ProcessInfo.processInfo.environment["PIULINK_AUDIO_SINK"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !rawSink.isEmpty, rawSink.caseInsensitiveCompare("default") != .orderedSame {
            FileHandle.standardError.write(Data(("PiuLink audio: PIULINK_AUDIO_SINK=\(rawSink) (SCStream captures system mix)\n").utf8))
        }
        let (events, notify) = AsyncStream<AudioFailure?>.makeStream(bufferingPolicy: .bufferingOldest(1))
        let output = try AudioOutput(milliseconds: milliseconds, events: notify)
        let stream = SCStream(filter: filter, configuration: configuration, delegate: output)
        let queue = DispatchQueue(label: "labs.atipiu.piulink.audio")
        try stream.addStreamOutput(output, type: .audio, sampleHandlerQueue: queue)
        output.startSilenceTimer(on: queue, milliseconds: milliseconds)
        _ = signal(SIGPIPE, SIG_IGN)
        let handlers = [SIGINT, SIGTERM].map { number in
            _ = signal(number, SIG_IGN)
            let handler = DispatchSource.makeSignalSource(signal: number, queue: .global())
            handler.setEventHandler { notify.yield(nil) }
            handler.resume()
            return handler
        }
        var stdinWatch: DispatchSourceRead?
        var stdinStat = stat()
        if fstat(STDIN_FILENO, &stdinStat) == 0 && (stdinStat.st_mode & mode_t(S_IFMT)) == mode_t(S_IFIFO) {
            let source = DispatchSource.makeReadSource(fileDescriptor: STDIN_FILENO, queue: .global())
            source.setEventHandler {
                var byte: UInt8 = 0
                let n = read(STDIN_FILENO, &byte, 1)
                if n == 0 || (n < 0 && errno != EINTR && errno != EAGAIN) {
                    notify.yield(nil)
                }
            }
            source.resume()
            stdinWatch = source
        }
        defer {
            output.stopSilenceTimer()
            notify.finish()
            handlers.forEach { $0.cancel() }
            stdinWatch?.cancel()
        }

        try await stream.startCapture()
        var iterator = events.makeAsyncIterator()
        let failure = await iterator.next() ?? nil
        if let failure {
            try? await stream.stopCapture()
            throw failure
        }
        try await stream.stopCapture()
    }
}
