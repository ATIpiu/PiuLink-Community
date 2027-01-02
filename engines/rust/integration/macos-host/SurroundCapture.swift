import AVFoundation
import AudioToolbox
import CoreAudio
import Darwin
import Foundation

@available(macOS 14.2, *)
enum SurroundCapture {
    private struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    private struct Route: Equatable {
        let device: AudioObjectID
        let stream: AudioObjectID
        let streamIndex: Int
        let uid: String
        let sampleRate: Double
        let order: [Int]
    }

    // Report supported transport layouts. A stereo endpoint still feeds real
    // front L/R audio when a client explicitly negotiates 5.1 or 7.1.
    static func channelCount() -> Int { route() == nil ? 2 : 8 }

    static func transportOrder(_ channels: Int, source: [Int]) -> [Int] {
        Array(source.prefix(channels)) + Array(repeating: -1, count: max(0, channels - source.count))
    }

    static func run(channels: Int, muteLocal: Bool = false) throws {
        guard (channels == 6 || channels == 8), let route = route() else {
            throw Failure(message: "The selected system output has no compatible stereo or surround stream.")
        }
        var output = stat()
        let pipeFlags = fcntl(STDOUT_FILENO, F_GETFL)
        guard fstat(STDOUT_FILENO, &output) == 0, (output.st_mode & mode_t(S_IFMT)) == mode_t(S_IFIFO),
              pipeFlags >= 0, fcntl(STDOUT_FILENO, F_SETFL, pipeFlags | O_NONBLOCK) != -1 else {
            throw Failure(message: "Surround PCM requires a Host output pipe.")
        }
        _ = signal(SIGPIPE, SIG_IGN)

        let description = CATapDescription(excludingProcesses: excludedProcesses(), deviceUID: route.uid, stream: UInt(route.streamIndex))
        description.name = "PiuLink Surround Capture"
        description.isPrivate = true
        description.isExclusive = true
        description.isMixdown = false
        description.muteBehavior = muteLocal ? .mutedWhenTapped : .unmuted
        // The SDK for older supported macOS builds has only process IDs.
        if description.responds(to: NSSelectorFromString("setBundleIDs:")) {
            description.setValue([receiverBundleID], forKey: "bundleIDs")
        }
        var tap = kAudioObjectUnknown
        try check(AudioHardwareCreateProcessTap(description, &tap), "Create the system audio tap")
        defer { AudioHardwareDestroyProcessTap(tap) }
        guard let format = property(tap, kAudioTapPropertyFormat, initial: AudioStreamBasicDescription()),
              isFloatPCM(format), format.mChannelsPerFrame == route.order.count, self.route() == route else {
            throw Failure(message: "The selected output or the surround tap format changed.")
        }

        let composition: [String: Any] = [
            kAudioAggregateDeviceNameKey: "PiuLink Surround Capture",
            kAudioAggregateDeviceUIDKey: UUID().uuidString,
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceTapListKey: [[kAudioSubTapUIDKey: description.uuid.uuidString]],
        ]
        var aggregate = kAudioObjectUnknown
        try check(AudioHardwareCreateAggregateDevice(composition as CFDictionary, &aggregate), "Create the private input device")
        defer { AudioHardwareDestroyAggregateDevice(aggregate) }

        let buffer = PCMBuffer(sourceChannels: route.order.count, order: transportOrder(channels, source: route.order))
        let context = Unmanaged.passRetained(buffer)
        defer { context.release() }
        var callback: AudioDeviceIOProcID?
        try check(AudioDeviceCreateIOProcID(aggregate, { _, _, input, _, _, _, context in
            if let context { Unmanaged<PCMBuffer>.fromOpaque(context).takeUnretainedValue().append(input) }
            return noErr
        }, context.toOpaque(), &callback), "Create the surround input callback")
        guard let callback else { throw Failure(message: "Core Audio did not return an input callback.") }
        defer { AudioDeviceDestroyIOProcID(aggregate, callback) }

        let signals = [SIGINT, SIGTERM].map { number in
            _ = signal(number, SIG_IGN)
            let handler = DispatchSource.makeSignalSource(signal: number, queue: .global())
            handler.setEventHandler { buffer.stop() }
            handler.resume()
            return handler
        }
        defer { signals.forEach { $0.cancel() } }
        try check(AudioDeviceStart(aggregate, callback), "Start system audio capture")
        defer { AudioDeviceStop(aggregate, callback) }

        var stdinStat = stat()
        let watchStdin = fstat(STDIN_FILENO, &stdinStat) == 0 && (stdinStat.st_mode & mode_t(S_IFMT)) == mode_t(S_IFIFO)
        var nextCheck = ProcessInfo.processInfo.systemUptime
        var samples = [Float](repeating: 0, count: channels * 960)
        var resampler: AVAudioConverter?
        var resampledSamples = [Float]()
        if abs(route.sampleRate - 48_000) > 1.0 {
            guard let conv = surroundResampler(sampleRate: route.sampleRate, channels: channels) else {
                throw Failure(message: "Unable to create surround resampler from \(route.sampleRate) Hz to 48000 Hz.")
            }
            resampler = conv
        }
        while !buffer.isStopped {
            if watchStdin {
                var pfd = pollfd(fd: STDIN_FILENO, events: Int16(POLLIN), revents: 0)
                let ready = poll(&pfd, 1, 0)
                if ready > 0 {
                    if (pfd.revents & Int16(POLLHUP | POLLERR | POLLNVAL)) != 0 {
                        break
                    }
                    if (pfd.revents & Int16(POLLIN)) != 0 {
                        var byte: UInt8 = 0
                        let n = read(STDIN_FILENO, &byte, 1)
                        if n == 0 || (n < 0 && errno != EINTR && errno != EAGAIN) {
                            break
                        }
                    }
                }
            }
            let now = ProcessInfo.processInfo.systemUptime
            if now >= nextCheck {
                guard self.route() == route,
                      let format = property(tap, kAudioTapPropertyFormat, initial: AudioStreamBasicDescription()),
                      isFloatPCM(format), format.mChannelsPerFrame == route.order.count else {
                    throw Failure(message: "The surround audio route changed.")
                }
                nextCheck = now + 0.5
            }
            let count = try buffer.take(into: &samples)
            if count == 0 {
                Thread.sleep(forTimeInterval: 0.005)
            } else if let resampler {
                let inFrames = count / channels
                guard let inBuf = AVAudioPCMBuffer(pcmFormat: resampler.inputFormat, frameCapacity: AVAudioFrameCount(inFrames)),
                      let inData = inBuf.floatChannelData else { continue }
                inBuf.frameLength = AVAudioFrameCount(inFrames)
                samples.withUnsafeBufferPointer { src in
                    inData[0].update(from: src.baseAddress!, count: count)
                }
                let ratio = max(1.0, 48_000.0 / max(1.0, route.sampleRate))
                let outCap = AVAudioFrameCount(ceil(Double(inFrames) * ratio) + 64)
                guard let outBuf = AVAudioPCMBuffer(pcmFormat: resampler.outputFormat, frameCapacity: outCap) else { continue }
                var provided = false
                var convError: NSError?
                let status = resampler.convert(to: outBuf, error: &convError) { _, outStatus in
                    if provided {
                        outStatus.pointee = .noDataNow
                        return nil
                    }
                    provided = true
                    outStatus.pointee = .haveData
                    return inBuf
                }
                if status == .error {
                    throw Failure(message: "Surround resample failed: \(convError?.localizedDescription ?? "unknown").")
                }
                let outSamples = Int(outBuf.frameLength) * channels
                if outSamples > 0, let outData = outBuf.floatChannelData {
                    if resampledSamples.count < outSamples {
                        resampledSamples = [Float](repeating: 0, count: outSamples)
                    }
                    resampledSamples.withUnsafeMutableBufferPointer { dst in
                        dst.baseAddress!.update(from: outData[0], count: outSamples)
                    }
                    try resampledSamples.withUnsafeBytes {
                        try writePCM(UnsafeRawBufferPointer(start: $0.baseAddress, count: outSamples * MemoryLayout<Float>.size),
                                     buffer: buffer)
                    }
                }
            } else {
                try samples.withUnsafeBytes {
                    try writePCM(UnsafeRawBufferPointer(start: $0.baseAddress, count: count * MemoryLayout<Float>.size),
                                 buffer: buffer)
                }
            }
        }
    }

    static func runStereoTap(milliseconds: Int, muteLocal: Bool) throws {
        let encoder = try OpusEncoder(milliseconds: milliseconds)
        let frameLength = encoder.frames * 2
        let frameDurationNs = UInt64(milliseconds) * 1_000_000
        let silenceThresholdNs = max(frameDurationNs + frameDurationNs / 2, 60_000_000)

        let description = CATapDescription(stereoGlobalTapButExcludeProcesses: excludedProcesses())
        description.name = "PiuLink Stereo Capture"
        description.isPrivate = true
        description.isExclusive = true
        description.muteBehavior = muteLocal ? .mutedWhenTapped : .unmuted
        if description.responds(to: NSSelectorFromString("setBundleIDs:")) {
            description.setValue([receiverBundleID], forKey: "bundleIDs")
        }
        var tap = kAudioObjectUnknown
        try check(AudioHardwareCreateProcessTap(description, &tap), "Create stereo system audio tap")
        defer { AudioHardwareDestroyProcessTap(tap) }
        guard let format = property(tap, kAudioTapPropertyFormat, initial: AudioStreamBasicDescription()),
              isFloatPCM(format), format.mChannelsPerFrame >= 2 else {
            throw Failure(message: "Stereo process tap returned an unsupported PCM format.")
        }
        let sourceChannels = Int(format.mChannelsPerFrame)
        let sampleRate = format.mSampleRate > 0 ? format.mSampleRate : 48_000

        let composition: [String: Any] = [
            kAudioAggregateDeviceNameKey: "PiuLink Stereo Capture",
            kAudioAggregateDeviceUIDKey: UUID().uuidString,
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceTapListKey: [[kAudioSubTapUIDKey: description.uuid.uuidString]],
        ]
        var aggregate = kAudioObjectUnknown
        try check(AudioHardwareCreateAggregateDevice(composition as CFDictionary, &aggregate), "Create stereo aggregate device")
        defer { AudioHardwareDestroyAggregateDevice(aggregate) }

        let buffer = PCMBuffer(sourceChannels: sourceChannels, order: [0, 1])
        let context = Unmanaged.passRetained(buffer)
        defer { context.release() }
        var callback: AudioDeviceIOProcID?
        try check(AudioDeviceCreateIOProcID(aggregate, { _, _, input, _, _, _, context in
            if let context { Unmanaged<PCMBuffer>.fromOpaque(context).takeUnretainedValue().append(input) }
            return noErr
        }, context.toOpaque(), &callback), "Create stereo input callback")
        guard let callback else { throw Failure(message: "Core Audio did not return a stereo input callback.") }
        defer { AudioDeviceDestroyIOProcID(aggregate, callback) }

        _ = signal(SIGPIPE, SIG_IGN)
        let signals = [SIGINT, SIGTERM].map { number in
            _ = signal(number, SIG_IGN)
            let handler = DispatchSource.makeSignalSource(signal: number, queue: .global())
            handler.setEventHandler { buffer.stop() }
            handler.resume()
            return handler
        }
        defer { signals.forEach { $0.cancel() } }
        try check(AudioDeviceStart(aggregate, callback), "Start stereo system audio capture")
        defer { AudioDeviceStop(aggregate, callback) }

        var stdinStat = stat()
        let watchStdin = fstat(STDIN_FILENO, &stdinStat) == 0 && (stdinStat.st_mode & mode_t(S_IFMT)) == mode_t(S_IFIFO)
        var resampler: AVAudioConverter?
        if abs(sampleRate - 48_000) > 1.0 {
            guard let srcFmt = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: sampleRate, channels: 2, interleaved: true),
                  let dstFmt = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 2, interleaved: true),
                  let conv = AVAudioConverter(from: srcFmt, to: dstFmt) else {
                throw Failure(message: "Unable to create stereo resampler from \(sampleRate) Hz to 48000 Hz.")
            }
            resampler = conv
        }

        var rawSamples = [Float](repeating: 0, count: 2 * 1024)
        var pcm = [Float]()
        pcm.reserveCapacity(frameLength * 8)
        var readIndex = 0
        var silenceFrame = [Float](repeating: 0, count: frameLength)
        var recordBuffer = Data(count: 4 + milliseconds * 16)
        var lastAudioNs = DispatchTime.now().uptimeNanoseconds
        var lastLeft: Float = 0
        var lastRight: Float = 0
        var fadedToSilence = true

        func writePacket(_ slice: UnsafeMutableBufferPointer<Float>) throws {
            let encoded = try encoder.encode(slice)
            let needed = 4 + encoded.count
            if recordBuffer.count != needed { recordBuffer.count = needed }
            var size = UInt32(encoded.count).bigEndian
            recordBuffer.withUnsafeMutableBytes { dst in
                withUnsafeBytes(of: &size) { src in dst.copyBytes(from: src) }
                encoded.withUnsafeBytes { payload in
                    dst.baseAddress!.advanced(by: 4).copyMemory(from: payload.baseAddress!, byteCount: payload.count)
                }
            }
            try FileHandle.standardOutput.write(contentsOf: recordBuffer)
        }

        func drainFrames() throws {
            while pcm.count - readIndex >= frameLength {
                let start = readIndex
                let end = start + frameLength
                try pcm.withUnsafeMutableBufferPointer { buf in
                    try writePacket(UnsafeMutableBufferPointer(rebasing: buf[start..<end]))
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

        while !buffer.isStopped {
            if watchStdin {
                var pfd = pollfd(fd: STDIN_FILENO, events: Int16(POLLIN | POLLHUP | POLLERR), revents: 0)
                if poll(&pfd, 1, 0) > 0 && (pfd.revents & Int16(POLLHUP | POLLERR)) != 0 { break }
            }
            let count = try buffer.take(into: &rawSamples)
            let now = DispatchTime.now().uptimeNanoseconds
            if count > 0 {
                let startIdx = pcm.count
                if let conv = resampler {
                    let inFrames = AVAudioFrameCount(count / 2)
                    let outCap = AVAudioFrameCount(ceil(Double(inFrames) * 48_000.0 / sampleRate)) + 64
                    guard let inBuf = AVAudioPCMBuffer(pcmFormat: conv.inputFormat, frameCapacity: inFrames),
                          let outBuf = AVAudioPCMBuffer(pcmFormat: conv.outputFormat, frameCapacity: outCap) else {
                        throw Failure(message: "Unable to allocate stereo resample buffers.")
                    }
                    inBuf.frameLength = inFrames
                    if let dst = inBuf.floatChannelData?[0] {
                        rawSamples.withUnsafeBufferPointer { src in
                            dst.update(from: src.baseAddress!, count: count)
                        }
                    }
                    var consumed = false
                    var convErr: NSError?
                    let st = conv.convert(to: outBuf, error: &convErr) { _, outStatus in
                        if consumed { outStatus.pointee = .noDataNow; return nil }
                        consumed = true
                        outStatus.pointee = .haveData
                        return inBuf
                    }
                    if st == .error { throw convErr ?? Failure(message: "Stereo resample failed.") }
                    let outCount = Int(outBuf.frameLength) * 2
                    if outCount > 0, let outPtr = outBuf.floatChannelData?[0] {
                        pcm.append(contentsOf: UnsafeBufferPointer(start: outPtr, count: outCount))
                        lastLeft = outPtr[outCount - 2]
                        lastRight = outPtr[outCount - 1]
                    }
                } else {
                    pcm.append(contentsOf: rawSamples[0..<count])
                    lastLeft = rawSamples[count - 2]
                    lastRight = rawSamples[count - 1]
                }
                let appendedFrames = (pcm.count - startIdx) / 2
                if appendedFrames > 0 {
                    if fadedToSilence {
                        let fadeFrames = min(16, appendedFrames)
                        let denom = Float(fadeFrames)
                        for i in 0..<fadeFrames {
                            let gain = Float(i + 1) / denom
                            let dst = startIdx + i * 2
                            if dst + 1 < pcm.count {
                                pcm[dst] *= gain
                                pcm[dst + 1] *= gain
                            }
                        }
                        fadedToSilence = false
                    }
                    lastAudioNs = now
                }
                try drainFrames()
            } else {
                if now >= lastAudioNs && now - lastAudioNs >= silenceThresholdNs {
                    let available = pcm.count - readIndex
                    if available >= frameLength {
                        try drainFrames()
                    } else {
                        let residualFrames = available / 2
                        var writeIdx = 0
                        if residualFrames > 0 {
                            for i in 0..<(residualFrames * 2) { silenceFrame[i] = pcm[readIndex + i] }
                            readIndex = 0
                            pcm.removeAll(keepingCapacity: true)
                            lastLeft = silenceFrame[(residualFrames - 1) * 2]
                            lastRight = silenceFrame[(residualFrames - 1) * 2 + 1]
                            writeIdx = residualFrames
                        }
                        if !fadedToSilence {
                            let fadeFrames = min(16, encoder.frames - writeIdx)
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
                            for i in zeroStart..<frameLength { silenceFrame[i] = 0 }
                        }
                        try silenceFrame.withUnsafeMutableBufferPointer { try writePacket($0) }
                        lastAudioNs = now >= silenceThresholdNs ? (now - silenceThresholdNs + frameDurationNs) : now
                    }
                }
                Thread.sleep(forTimeInterval: 0.004)
            }
        }
    }

    private static func writePCM(_ bytes: UnsafeRawBufferPointer, buffer: PCMBuffer) throws {
        guard let data = bytes.baseAddress else { return }
        var offset = 0
        let deadline = ProcessInfo.processInfo.systemUptime + 0.5
        while offset < bytes.count && !buffer.isStopped {
            let written = write(STDOUT_FILENO, data.advanced(by: offset), bytes.count - offset)
            if written > 0 { offset += written; continue }
            if written < 0 && errno == EINTR { continue }
            guard written < 0 && errno == EAGAIN && ProcessInfo.processInfo.systemUptime < deadline else {
                throw Failure(message: "The Host surround PCM pipe closed or stopped consuming audio.")
            }
            Thread.sleep(forTimeInterval: 0.005)
        }
    }

    private static func check(_ status: OSStatus, _ operation: String) throws {
        guard status == noErr else { throw Failure(message: "\(operation) failed (\(status)).") }
    }

    private static let system = AudioObjectID(kAudioObjectSystemObject)
    private static let receiverBundleID = "labs.atipiu.piulink.mac.stream"
    private static let global = kAudioObjectPropertyScopeGlobal
    private static let output = kAudioObjectPropertyScopeOutput

    private static func address(_ selector: AudioObjectPropertySelector, scope: AudioObjectPropertyScope) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }

    private static func property<T>(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector,
                                    scope: AudioObjectPropertyScope = global, initial: T) -> T? {
        var key = address(selector, scope: scope)
        var value = initial
        var size = UInt32(MemoryLayout<T>.size)
        let status = withUnsafeMutableBytes(of: &value) {
            AudioObjectGetPropertyData(object, &key, 0, nil, &size, $0.baseAddress!)
        }
        return status == noErr && size == MemoryLayout<T>.size ? value : nil
    }

    private static func objects(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector,
                                scope: AudioObjectPropertyScope = global) -> [AudioObjectID]? {
        var key = address(selector, scope: scope)
        var size: UInt32 = 0
        let stride = MemoryLayout<AudioObjectID>.stride
        guard AudioObjectGetPropertyDataSize(object, &key, 0, nil, &size) == noErr,
              size <= 16_384, size.isMultiple(of: UInt32(stride)) else { return nil }
        if size == 0 { return [] }
        var result = [AudioObjectID](repeating: 0, count: Int(size) / stride)
        let status = result.withUnsafeMutableBytes {
            AudioObjectGetPropertyData(object, &key, 0, nil, &size, $0.baseAddress!)
        }
        return status == noErr && size.isMultiple(of: UInt32(stride)) && Int(size) <= result.count * stride
            ? Array(result.prefix(Int(size) / stride))
            : nil
    }

    private static func string(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector) -> String? {
        property(object, selector, initial: nil as Unmanaged<CFString>?)?.map { $0.takeRetainedValue() as String }
    }

    private static func excludedProcesses() -> [AudioObjectID] {
        var processID = getpid()
        var key = address(kAudioHardwarePropertyTranslatePIDToProcessObject, scope: global)
        var own = kAudioObjectUnknown
        var size = UInt32(MemoryLayout<AudioObjectID>.size)
        let status = AudioObjectGetPropertyData(system, &key, UInt32(MemoryLayout<pid_t>.size), &processID, &size, &own)
        var excluded = status == noErr && own != kAudioObjectUnknown ? [own] : []
        for process in objects(system, kAudioHardwarePropertyProcessObjectList) ?? [] where process != own {
            if string(process, kAudioProcessPropertyBundleID) == receiverBundleID {
                excluded.append(process)
            }
        }
        return excluded
    }

    private static func configuredSinkDevice() -> AudioObjectID? {
        guard let raw = ProcessInfo.processInfo.environment["PIULINK_AUDIO_SINK"]?
            .trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty,
              raw.caseInsensitiveCompare("default") != .orderedSame else { return nil }
        for device in objects(system, kAudioHardwarePropertyDevices) ?? [] {
            let uid = string(device, kAudioDevicePropertyDeviceUID)
            let name = string(device, kAudioObjectPropertyName)
            if uid == raw || name == raw ||
                (name?.localizedCaseInsensitiveCompare(raw) == .orderedSame) {
                if let streams = objects(device, kAudioDevicePropertyStreams, scope: output), !streams.isEmpty {
                    return device
                }
            }
        }
        return nil
    }

    private static func route() -> Route? {
        let device = configuredSinkDevice()
            ?? property(system, kAudioHardwarePropertyDefaultOutputDevice, initial: kAudioObjectUnknown)
        guard let device, device != kAudioObjectUnknown,
              let uid = string(device, kAudioDevicePropertyDeviceUID), !uid.isEmpty,
              let streams = objects(device, kAudioDevicePropertyStreams, scope: output), !streams.isEmpty else { return nil }
        let surroundOrder = channelLabels(device).flatMap(gameStreamOrder)
        var stereo: Route?
        for (index, stream) in streams.enumerated() {
            guard let format = property(stream, kAudioStreamPropertyVirtualFormat, initial: AudioStreamBasicDescription()),
                  isFloatPCM(format), format.mSampleRate > 0 else { continue }
            if let order = surroundOrder, format.mChannelsPerFrame == order.count {
                return Route(device: device, stream: stream, streamIndex: index, uid: uid,
                             sampleRate: format.mSampleRate, order: order)
            }
            if format.mChannelsPerFrame == 2 && stereo == nil {
                stereo = Route(device: device, stream: stream, streamIndex: index, uid: uid,
                               sampleRate: format.mSampleRate, order: [0, 1])
            }
        }
        return stereo
    }

    private static func surroundResampler(sampleRate: Double, channels: Int) -> AVAudioConverter? {
        // Non-stereo formats require an explicit layout. PCMBuffer has already
        // placed the speakers in wire order, so preserve the discrete indices.
        guard channels == 6 || channels == 8,
              let layout = AVAudioChannelLayout(layoutTag: kAudioChannelLayoutTag_DiscreteInOrder | UInt32(channels)) else { return nil }
        let src = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: sampleRate,
                                interleaved: true, channelLayout: layout)
        let dst = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000,
                                interleaved: true, channelLayout: layout)
        return AVAudioConverter(from: src, to: dst)
    }

    private static func isFloatPCM(_ format: AudioStreamBasicDescription) -> Bool {
        let flags = format.mFormatFlags
        let planar = flags & kAudioFormatFlagIsNonInterleaved != 0
        return format.mFormatID == kAudioFormatLinearPCM &&
            (8_000...768_000).contains(format.mSampleRate) &&
            (format.mChannelsPerFrame == 2 || format.mChannelsPerFrame == 6 || format.mChannelsPerFrame == 8) &&
            format.mBitsPerChannel == 32 && format.mFramesPerPacket == 1 &&
            format.mBytesPerFrame == (planar ? 4 : 4 * format.mChannelsPerFrame) &&
            flags & kAudioFormatFlagIsFloat != 0 && flags & kAudioFormatFlagIsPacked != 0 &&
            flags & kAudioFormatFlagIsBigEndian == 0
    }

    private static func channelLabels(_ device: AudioObjectID) -> [AudioChannelLabel]? {
        var key = address(kAudioDevicePropertyPreferredChannelLayout, scope: output)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(device, &key, 0, nil, &size) == noErr else { return nil }
        return layout(size: &size) {
            AudioObjectGetPropertyData(device, &key, 0, nil, &$0, $1)
        }
    }

    static func layout(size: inout UInt32, get: (inout UInt32, UnsafeMutableRawPointer) -> OSStatus,
                       expand: Bool = true) -> [AudioChannelLabel]? {
        guard let offset = MemoryLayout<AudioChannelLayout>.offset(of: \.mChannelDescriptions),
              Int(size) >= offset, size <= 4096 else { return nil }
        let capacity = Int(size)
        let storage = UnsafeMutableRawPointer.allocate(byteCount: capacity, alignment: MemoryLayout<AudioChannelLayout>.alignment)
        defer { storage.deallocate() }
        guard get(&size, storage) == noErr, (offset...capacity).contains(Int(size)) else { return nil }
        // The variable-length layout may have only the header and no channel descriptions.
        var tag = storage.load(as: AudioChannelLayoutTag.self)
        // AudioFormatGetProperty expands the descriptions but can preserve the original layout tag.
        if !expand || tag == kAudioChannelLayoutTag_UseChannelDescriptions {
            let count = Int(storage.load(fromByteOffset: 8, as: UInt32.self))
            let stride = MemoryLayout<AudioChannelDescription>.stride
            guard (count == 6 || count == 8), offset + count * stride <= Int(size) else { return nil }
            let first = storage.advanced(by: offset).assumingMemoryBound(to: AudioChannelDescription.self)
            return (0..<count).map { first[$0].mChannelLabel }
        }
        let useBitmap = tag == kAudioChannelLayoutTag_UseChannelBitmap
        if useBitmap { tag = storage.load(fromByteOffset: 4, as: UInt32.self) }
        let selector = useBitmap ? kAudioFormatProperty_ChannelLayoutForBitmap : kAudioFormatProperty_ChannelLayoutForTag
        var expanded: UInt32 = 0
        guard AudioFormatGetPropertyInfo(selector, 4, &tag, &expanded) == noErr else { return nil }
        return layout(size: &expanded, get: { AudioFormatGetProperty(selector, 4, &tag, &$0, $1) }, expand: false)
    }

    static func gameStreamOrder(_ labels: [AudioChannelLabel]) -> [Int]? {
        let front = [kAudioChannelLabel_Left, kAudioChannelLabel_Right, kAudioChannelLabel_Center, kAudioChannelLabel_LFEScreen]
        let surround = [kAudioChannelLabel_LeftSurround, kAudioChannelLabel_RightSurround]
        let back = [kAudioChannelLabel_RearSurroundLeft, kAudioChannelLabel_RearSurroundRight]
        let direct = [kAudioChannelLabel_LeftSurroundDirect, kAudioChannelLabel_RightSurroundDirect]
        let orders: [[AudioChannelLabel]]
        switch labels.count {
        case 6: orders = [front + surround, front + back, front + direct]
        case 8: orders = [front + back + surround, front + back + direct, front + surround + direct]
        default: return nil
        }
        let present = Set(labels)
        guard present.count == labels.count, let speakers = orders.first(where: { Set($0) == present }) else { return nil }
        return speakers.compactMap { labels.firstIndex(of: $0) }
    }

    private final class PCMBuffer: @unchecked Sendable {
        private static let frameCapacity = 16_384
        private static let frameMask = frameCapacity - 1

        private let sourceChannels: Int
        private let order: [Int]
        private let channelCount: Int
        private let samples: UnsafeMutablePointer<Float>
        private var writeFrame: UInt64 = 0
        private var readFrame: UInt64 = 0
        private var errorCode: Int32 = 0
        private var stoppedFlag: Int32 = 0

        init(sourceChannels: Int, order: [Int]) {
            self.sourceChannels = sourceChannels
            self.order = order
            self.channelCount = order.count
            let totalSamples = Self.frameCapacity * order.count
            self.samples = UnsafeMutablePointer<Float>.allocate(capacity: totalSamples)
            self.samples.initialize(repeating: 0, count: totalSamples)
        }

        deinit {
            samples.deallocate()
        }

        func stop() {
            stoppedFlag = 1
            OSMemoryBarrier()
        }

        var isStopped: Bool {
            OSMemoryBarrier()
            return stoppedFlag != 0
        }

        private static func failureForCode(_ code: Int32) -> Failure? {
            switch code {
            case 1: return Failure(message: "The surround tap changed its audio buffer layout.")
            case 2: return Failure(message: "The surround tap returned incomplete audio buffers.")
            case 3: return Failure(message: "The Host could not keep up with the surround tap.")
            default: return nil
            }
        }

        func append(_ input: UnsafePointer<AudioBufferList>) {
            // Lock-free SPSC producer: never blocks or acquires locks on the real-time Core Audio IOProc.
            OSMemoryBarrier()
            guard stoppedFlag == 0, errorCode == 0 else { return }
            let buffers = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: input))
            let interleaved = buffers.count == 1 && buffers[0].mNumberChannels == sourceChannels
            let planar = buffers.count == sourceChannels && buffers.allSatisfy { $0.mNumberChannels == 1 }
            guard interleaved || planar, let first = buffers.first else {
                errorCode = 1
                OSMemoryBarrier()
                return
            }
            let sourceStride = interleaved ? sourceChannels : 1
            let bytesPerFrame = MemoryLayout<Float>.stride * sourceStride
            let bytes = Int(first.mDataByteSize)
            guard bytes > 0 else { return }
            guard bytes % bytesPerFrame == 0,
                  buffers.allSatisfy({ $0.mData != nil && $0.mDataByteSize == first.mDataByteSize }) else {
                errorCode = 2
                OSMemoryBarrier()
                return
            }
            let frames = bytes / bytesPerFrame
            let w = writeFrame
            let r = readFrame
            let used = Int(w &- r)
            guard frames <= Self.frameCapacity - used else {
                errorCode = 3
                OSMemoryBarrier()
                return
            }
            withUnsafeTemporaryAllocation(of: UnsafePointer<Float>?.self, capacity: channelCount) { channels in
                for position in 0..<channelCount {
                    let channel = order[position]
                    if channel < 0 || channel >= sourceChannels {
                        channels[position] = nil
                        continue
                    }
                    let sound = buffers[interleaved ? 0 : channel].mData!.assumingMemoryBound(to: Float.self)
                    channels[position] = UnsafePointer(sound.advanced(by: interleaved ? channel : 0))
                }
                for frame in 0..<frames {
                    let source = frame * sourceStride
                    let slot = Int((w &+ UInt64(frame)) & UInt64(Self.frameMask)) * channelCount
                    for position in 0..<channelCount {
                        samples[slot + position] = channels[position]?[source] ?? 0
                    }
                }
            }
            OSMemoryBarrier()
            writeFrame = w &+ UInt64(frames)
            OSMemoryBarrier()
        }

        func take(into output: inout [Float]) throws -> Int {
            OSMemoryBarrier()
            if let failure = Self.failureForCode(errorCode) {
                throw failure
            }
            let w = writeFrame
            let r = readFrame
            let availableFrames = Int(w &- r)
            let maxFrames = output.count / channelCount
            let framesToTake = min(availableFrames, maxFrames)
            guard framesToTake > 0 else { return 0 }
            for frame in 0..<framesToTake {
                let slot = Int((r &+ UInt64(frame)) & UInt64(Self.frameMask)) * channelCount
                let dst = frame * channelCount
                for position in 0..<channelCount {
                    output[dst + position] = samples[slot + position]
                }
            }
            OSMemoryBarrier()
            readFrame = r &+ UInt64(framesToTake)
            OSMemoryBarrier()
            return framesToTake * channelCount
        }
    }
}
