import CoreAudio
import Foundation

private let loopbackUID = "BlackHole2ch_UID"
private let sourceRate = 16_000.0
private let samplesPerFrame = 320
private let frameBytes = samplesPerFrame * 2

private func property<Value>(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal, initial: Value) -> Value? {
    var address = AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    var value = initial
    var size = UInt32(MemoryLayout<Value>.size)
    let status = withUnsafeMutableBytes(of: &value) { bytes in
        AudioObjectGetPropertyData(object, &address, 0, nil, &size, bytes.baseAddress!)
    }
    return status == noErr && size == MemoryLayout<Value>.size ? value : nil
}

private func audioIDs(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> [AudioObjectID] {
    var address = AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(object, &address, 0, nil, &size) == noErr,
          size > 0, size <= 16_384, size % 4 == 0 else { return [] }
    var ids = [AudioObjectID](repeating: 0, count: Int(size / 4))
    let status = ids.withUnsafeMutableBytes { bytes in
        AudioObjectGetPropertyData(object, &address, 0, nil, &size, bytes.baseAddress!)
    }
    return status == noErr ? Array(ids.prefix(Int(size / 4))) : []
}

private struct Loopback {
    let device: AudioDeviceID
    let sampleRate: Double

    static func find(_ uid: String) -> Loopback? {
        guard uid == loopbackUID else { return nil }
        for device in audioIDs(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDevices) {
            let rawUID = property(device, kAudioDevicePropertyDeviceUID, initial: nil as Unmanaged<CFString>?)
            guard let name = rawUID?.map({ $0.takeRetainedValue() as String }), name == uid,
                  property(device, kAudioDevicePropertyTransportType, initial: UInt32(0)) == kAudioDeviceTransportTypeVirtual,
                  property(device, kAudioDevicePropertyDeviceIsAlive, initial: UInt32(0)) == 1 else { continue }
            let inputs = audioIDs(device, kAudioDevicePropertyStreams, scope: kAudioObjectPropertyScopeInput)
            let outputs = audioIDs(device, kAudioDevicePropertyStreams, scope: kAudioObjectPropertyScopeOutput)
            guard inputs.count == 1, outputs.count == 1,
                  let format = property(outputs[0], kAudioStreamPropertyVirtualFormat, initial: AudioStreamBasicDescription()),
                  format.mFormatID == kAudioFormatLinearPCM,
                  format.mFormatFlags == kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked,
                  format.mChannelsPerFrame == 2, format.mBitsPerChannel == 32, format.mBytesPerFrame == 8,
                  (16_000...768_000).contains(format.mSampleRate) else { continue }
            return Loopback(device: device, sampleRate: format.mSampleRate)
        }
        return nil
    }

    func inputIsInUse() -> Bool {
        guard #available(macOS 14.2, *) else { return false }
        return audioIDs(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyProcessObjectList).contains { process in
            property(process, kAudioProcessPropertyIsRunningInput, initial: UInt32(0)) == 1 &&
                audioIDs(process, kAudioProcessPropertyDevices, scope: kAudioObjectPropertyScopeInput).contains(device)
        }
    }
}

private final class VoiceBuffer {
    private let lock = NSLock()
    private var storage = [Float](repeating: 0, count: 6 * samplesPerFrame)
    private var start = 0
    private var count = 0
    private var position = 0.0
    private var lastFrame: UInt64 = 0
    private let step: Double

    init(rate: Double) {
        step = sourceRate / rate
    }

    func push(_ frame: Data, now: UInt64) {
        guard frame.count == frameBytes else { return }
        lock.lock()
        defer { lock.unlock() }
        if now &- lastFrame > 250_000_000 {
            count = 0
            position = 0
        }
        let excess = max(0, count + samplesPerFrame - storage.count)
        if excess > 0 {
            start = (start + excess) % storage.count
            count -= excess
            position = 0
        }
        frame.withUnsafeBytes { bytes in
            for index in 0..<samplesPerFrame {
                let sample = UInt16(bytes[index * 2]) | UInt16(bytes[index * 2 + 1]) << 8
                storage[(start + count + index) % storage.count] = Float(Int16(bitPattern: sample)) / 32768
            }
        }
        count += samplesPerFrame
        lastFrame = now
    }

    func render(_ result: UnsafeMutableBufferPointer<Float>, now: UInt64) {
        // Core Audio preclears the output buffer. A held producer lock or stale
        // input therefore yields silence instead of blocking the I/O thread.
        guard lock.try() else { return }
        defer { lock.unlock() }
        if now &- lastFrame > 250_000_000 {
            count = 0
            position = 0
        }
        for index in stride(from: 0, to: result.count, by: 2) {
            guard count > 1 else { break }
            let following = storage[(start + 1) % storage.count]
            let sample = storage[start] + (following - storage[start]) * Float(position)
            result[index] = sample
            result[index + 1] = sample
            position += step
            if position >= 1 {
                start = (start + 1) % storage.count
                count -= 1
                position -= 1
            }
        }
    }
}

private let renderCallback: AudioDeviceIOProc = { _, _, _, _, output, _, context in
    guard let context, output.pointee.mNumberBuffers == 1 else { return noErr }
    let buffer = output.pointee.mBuffers
    guard let bytes = buffer.mData, buffer.mNumberChannels == 2, buffer.mDataByteSize % 8 == 0 else { return noErr }
    let floats = UnsafeMutableBufferPointer(start: bytes.assumingMemoryBound(to: Float.self),
        count: Int(buffer.mDataByteSize / 4))
    Unmanaged<VoiceBuffer>.fromOpaque(context).takeUnretainedValue()
        .render(floats, now: DispatchTime.now().uptimeNanoseconds)
    return noErr
}

private enum HelperError: Error { case unavailable, badArguments }

private func sendToLoopback(_ uid: String) throws {
    guard let loopback = Loopback.find(uid) else { throw HelperError.unavailable }
    let voice = VoiceBuffer(rate: loopback.sampleRate)
    let context = Unmanaged.passRetained(voice)
    defer { context.release() }
    var callback: AudioDeviceIOProcID?
    guard AudioDeviceCreateIOProcID(loopback.device, renderCallback, context.toOpaque(), &callback) == noErr,
          let callback else { throw HelperError.unavailable }
    defer { AudioDeviceDestroyIOProcID(loopback.device, callback) }
    var input = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyIOProcStreamUsage,
        mScope: kAudioObjectPropertyScopeInput, mElement: kAudioObjectPropertyElementMain)
    var usage = AudioHardwareIOProcStreamUsage(mIOProc: unsafeBitCast(callback, to: UnsafeMutableRawPointer.self),
        mNumberStreams: 1, mStreamIsOn: 0)
    guard AudioObjectSetPropertyData(loopback.device, &input, 0, nil,
        UInt32(MemoryLayout<AudioHardwareIOProcStreamUsage>.size), &usage) == noErr,
        AudioDeviceStart(loopback.device, callback) == noErr else { throw HelperError.unavailable }
    defer { AudioDeviceStop(loopback.device, callback) }
    try FileHandle.standardOutput.write(contentsOf: Data("READY\n".utf8))
    var frame = Data()
    var nextCheck = DispatchTime.now().uptimeNanoseconds + 1_000_000_000
    while let bytes = try FileHandle.standardInput.read(upToCount: frameBytes - frame.count), !bytes.isEmpty {
        frame.append(bytes)
        guard frame.count == frameBytes else { continue }
        let now = DispatchTime.now().uptimeNanoseconds
        if now >= nextCheck {
            guard let current = Loopback.find(uid), current.device == loopback.device,
                  current.sampleRate == loopback.sampleRate else { throw HelperError.unavailable }
            nextCheck = now + 1_000_000_000
        }
        voice.push(frame, now: now)
        frame.removeAll(keepingCapacity: true)
    }
}

@main
private struct MicrophoneHelper {
    static func main() {
        let arguments = Array(CommandLine.arguments.dropFirst())
        do {
            if arguments == ["--list"] {
                let devices = Loopback.find(loopbackUID).map { _ in [["id": loopbackUID, "name": "BlackHole 2ch"]] } ?? []
                try FileHandle.standardOutput.write(contentsOf: JSONEncoder().encode(devices))
            } else if arguments.count == 2, arguments[0] == "--in-use" {
                print(Loopback.find(arguments[1])?.inputIsInUse() ?? false)
            } else if arguments.count == 2, arguments[0] == "--device" {
                try sendToLoopback(arguments[1])
            } else if arguments == ["--help"] {
                print("Usage: PiuLinkMicrophone --list | --in-use UID | --device UID")
            } else {
                throw HelperError.badArguments
            }
        } catch {
            FileHandle.standardError.write(Data("PiuLink microphone loopback unavailable.\n".utf8))
            exit(1)
        }
    }
}
