import CoreAudio
import Darwin
import Foundation

private let defaultLoopbackUID = "BlackHole2ch_UID"
private let sourceRate = 16_000.0
private let samplesPerFrame = 320
private let frameBytes = samplesPerFrame * 2

private func configuredLoopbackPreference() -> String? {
    for key in ["PIULINK_AUDIO_MIC_SINK", "PIULINK_AUDIO_SINK"] {
        if let raw = ProcessInfo.processInfo.environment[key]?
            .trimmingCharacters(in: .whitespacesAndNewlines),
           !raw.isEmpty,
           raw.caseInsensitiveCompare("default") != .orderedSame {
            return raw
        }
    }
    return nil
}

private func isKnownLoopbackDevice(uid: String, name: String) -> Bool {
    if uid == defaultLoopbackUID { return true }
    let hay = (uid + " " + name).lowercased()
    return hay.contains("blackhole") || hay.contains("vb-cable") ||
        hay.contains("loopback") || hay.contains("soundflower")
}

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
    let uid: String
    let name: String
    let sampleRate: Double

    static func listAll() -> [Loopback] {
        var found = [Loopback]()
        let preferred = configuredLoopbackPreference()
        for device in audioIDs(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDevices) {
            let rawUID = property(device, kAudioDevicePropertyDeviceUID, initial: nil as Unmanaged<CFString>?)
            guard let uid = rawUID?.map({ $0.takeRetainedValue() as String }), !uid.isEmpty,
                  property(device, kAudioDevicePropertyTransportType, initial: UInt32(0)) == kAudioDeviceTransportTypeVirtual,
                  property(device, kAudioDevicePropertyDeviceIsAlive, initial: UInt32(0)) == 1 else { continue }
            let rawName = property(device, kAudioObjectPropertyName, initial: nil as Unmanaged<CFString>?)
            let name = rawName?.map({ $0.takeRetainedValue() as String }) ?? uid
            let matches = (preferred != nil && (uid == preferred || name.localizedCaseInsensitiveCompare(preferred!) == .orderedSame)) ||
                isKnownLoopbackDevice(uid: uid, name: name)
            guard matches else { continue }
            let inputs = audioIDs(device, kAudioDevicePropertyStreams, scope: kAudioObjectPropertyScopeInput)
            let outputs = audioIDs(device, kAudioDevicePropertyStreams, scope: kAudioObjectPropertyScopeOutput)
            guard inputs.count == 1, outputs.count == 1,
                  let format = property(outputs[0], kAudioStreamPropertyVirtualFormat, initial: AudioStreamBasicDescription()),
                  format.mFormatID == kAudioFormatLinearPCM,
                  format.mFormatFlags == kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked,
                  format.mChannelsPerFrame == 2, format.mBitsPerChannel == 32, format.mBytesPerFrame == 8,
                  (16_000...768_000).contains(format.mSampleRate) else { continue }
            found.append(Loopback(device: device, uid: uid, name: name, sampleRate: format.mSampleRate))
        }
        return found
    }

    static func find(_ uid: String) -> Loopback? {
        if let exact = listAll().first(where: { $0.uid == uid }) {
            return exact
        }
        for device in audioIDs(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDevices) {
            let rawUID = property(device, kAudioDevicePropertyDeviceUID, initial: nil as Unmanaged<CFString>?)
            guard let devUID = rawUID?.map({ $0.takeRetainedValue() as String }), devUID == uid,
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
            let rawName = property(device, kAudioObjectPropertyName, initial: nil as Unmanaged<CFString>?)
            let name = rawName?.map({ $0.takeRetainedValue() as String }) ?? devUID
            return Loopback(device: device, uid: devUID, name: name, sampleRate: format.mSampleRate)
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
    // Lock-free SPSC ring buffer (power-of-2 capacity): never blocks the real-time IOProc thread.
    private static let capacity = 8192
    private static let mask = capacity - 1
    private static let maxQueuedSamples = 6 * samplesPerFrame
    private let storage: UnsafeMutablePointer<Float>
    private var writeIndex: UInt64 = 0
    private var readIndex: UInt64 = 0
    private var lastFrameNs: UInt64 = 0
    private var position = 0.0
    private let step: Double

    init(rate: Double) {
        step = sourceRate / rate
        storage = UnsafeMutablePointer<Float>.allocate(capacity: Self.capacity)
        storage.initialize(repeating: 0, count: Self.capacity)
    }

    deinit {
        storage.deallocate()
    }

    func push(_ frame: Data, now: UInt64) {
        guard frame.count == frameBytes else { return }
        OSMemoryBarrier()
        let w = writeIndex
        let r = readIndex
        let used = Int(w &- r)
        guard samplesPerFrame <= Self.capacity - used else {
            // Ring is full; drop frame rather than mutating consumer-owned readIndex.
            lastFrameNs = now
            OSMemoryBarrier()
            return
        }
        frame.withUnsafeBytes { bytes in
            for index in 0..<samplesPerFrame {
                let sample = UInt16(bytes[index * 2]) | UInt16(bytes[index * 2 + 1]) << 8
                let slot = Int((w &+ UInt64(index)) & UInt64(Self.mask))
                storage[slot] = Float(Int16(bitPattern: sample)) / 32768
            }
        }
        lastFrameNs = now
        OSMemoryBarrier()
        writeIndex = w &+ UInt64(samplesPerFrame)
        OSMemoryBarrier()
    }

    func render(_ result: UnsafeMutableBufferPointer<Float>, now: UInt64) {
        // Core Audio preclears the output buffer. Strictly single-writer on readIndex.
        OSMemoryBarrier()
        let w = writeIndex
        var r = readIndex
        let last = lastFrameNs
        var available = Int(w &- r)
        if last > 0 && now > last && now - last > 250_000_000 {
            r = w
            available = 0
            position = 0
        } else if available > Self.maxQueuedSamples {
            let skip = UInt64(available - Self.maxQueuedSamples)
            r = r &+ skip
            available = Self.maxQueuedSamples
            position = 0
        }
        for index in stride(from: 0, to: result.count, by: 2) {
            guard available > 1 else { break }
            let cur = storage[Int(r & UInt64(Self.mask))]
            let next = storage[Int((r &+ 1) & UInt64(Self.mask))]
            let sample = cur + (next - cur) * Float(position)
            result[index] = sample
            result[index + 1] = sample
            position += step
            if position >= 1 {
                r = r &+ 1
                available -= 1
                position -= 1
            }
        }
        OSMemoryBarrier()
        readIndex = r
        OSMemoryBarrier()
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

// A journal exists only for a change that this invocation was prepared to make.
// The renderer and any recovery process serialize across the same profile lock.
struct DefaultInputRoute {
    let journal: URL
    let targetUID: String
    let current: () -> String?
    let canSelect: (String) -> Bool
    let select: (String, String) -> Bool
    var now: () -> Date = { Date() }
    var fallbackPhysical: () -> String? = { nil }

    private struct Snapshot: Codable {
        let previous: String
        let target: String
        let created: Date
    }

    func recover() throws -> Bool {
        guard FileManager.default.fileExists(atPath: journal.path) else { return true }
        let contents = try Data(contentsOf: journal)
        guard contents.count <= 8192 else { throw HelperError.unavailable }
        let state = try JSONDecoder().decode(Snapshot.self, from: contents)
        guard !state.target.isEmpty, !state.previous.isEmpty, state.previous != state.target else {
            throw HelperError.unavailable
        }
        guard let observed = current() else { return false }
        if observed == state.target {
            if canSelect(state.previous) {
                guard select(state.previous, state.target) else { return false }
            } else {
                guard let fallback = fallbackPhysical(), fallback != state.target,
                      canSelect(fallback), select(fallback, state.target) else { return false }
            }
        } else if observed == state.previous, now().timeIntervalSince(state.created) < 2 {
            // A process can die while the asynchronous change is still pending.
            return false
        }
        try FileManager.default.removeItem(at: journal)
        return true
    }

    func acquire() throws -> Bool {
        guard try recover(), let previous = current(), previous != targetUID,
              canSelect(previous), canSelect(targetUID) else { return false }
        // A helper killed after the HAL call can be recovered by another process.
        let state = Snapshot(previous: previous, target: targetUID, created: now())
        try JSONEncoder().encode(state).write(to: journal, options: .atomic)
        if select(targetUID, previous) { return true }
        // An asynchronous write that missed verification may still complete.
        // Leave the durable record for route teardown or the next launch.
        return false
    }
}

private func deviceUID(_ device: AudioDeviceID) -> String? {
    property(device, kAudioDevicePropertyDeviceUID, initial: nil as Unmanaged<CFString>?)?
        .map { $0.takeRetainedValue() as String }
}

private let systemAudioObject = AudioObjectID(kAudioObjectSystemObject)

private func currentInputUID() -> String? {
    guard let device = property(systemAudioObject, kAudioHardwarePropertyDefaultInputDevice, initial: AudioDeviceID(0)),
          device != 0 else { return nil }
    return deviceUID(device)
}

private func selectableInput(_ uid: String) -> AudioDeviceID? {
    let matches = audioIDs(systemAudioObject, kAudioHardwarePropertyDevices).filter { device in
        deviceUID(device) == uid && property(device, kAudioDevicePropertyDeviceIsAlive, initial: UInt32(0)) == 1 &&
            property(device, kAudioDevicePropertyDeviceCanBeDefaultDevice,
                scope: kAudioObjectPropertyScopeInput, initial: UInt32(0)) == 1
    }
    return matches.count == 1 ? matches[0] : nil
}

private func firstActivePhysicalInputUID() -> String? {
    for device in audioIDs(systemAudioObject, kAudioHardwarePropertyDevices) {
        guard property(device, kAudioDevicePropertyDeviceIsAlive, initial: UInt32(0)) == 1,
              property(device, kAudioDevicePropertyDeviceCanBeDefaultDevice,
                  scope: kAudioObjectPropertyScopeInput, initial: UInt32(0)) == 1,
              let uid = deviceUID(device), !uid.isEmpty,
              property(device, kAudioDevicePropertyTransportType, initial: UInt32(0)) != kAudioDeviceTransportTypeVirtual,
              !uid.localizedCaseInsensitiveContains("blackhole") else { continue }
        return uid
    }
    return nil
}

private func selectInput(_ uid: String, replacing expected: String) -> Bool {
    guard let device = selectableInput(uid), currentInputUID() == expected else { return false }
    var address = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultInputDevice,
        mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
    var target = device
    guard AudioObjectSetPropertyData(systemAudioObject, &address, 0, nil,
        UInt32(MemoryLayout<AudioDeviceID>.size), &target) == noErr else { return false }
    // The HAL may accept a deferred property write. Read it back with a bounded wait.
    for _ in 0..<40 {
        if let observed = currentInputUID(), observed != expected { return observed == uid }
        usleep(10_000)
    }
    return currentInputUID() == uid
}

private struct InputRouteLock {
    let fd: Int32
    let policy: DefaultInputRoute

    init(_ path: String, targetUID: String = defaultLoopbackUID) throws {
        guard path.hasPrefix("/"), URL(fileURLWithPath: path).lastPathComponent == "microphone-route.json" else {
            throw HelperError.badArguments
        }
        fd = open(path + ".lock", O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, S_IRUSR | S_IWUSR)
        guard fd >= 0 else { throw HelperError.unavailable }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else { close(fd); throw HelperError.unavailable }
        policy = DefaultInputRoute(journal: URL(fileURLWithPath: path), targetUID: targetUID,
            current: currentInputUID,
            canSelect: { selectableInput($0) != nil }, select: selectInput,
            fallbackPhysical: firstActivePhysicalInputUID)
    }
}

private func sendToLoopback(_ uid: String, routePath: String? = nil) throws {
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
    var route: InputRouteLock?
    var routeAttempted = false
    defer {
        if let route {
            do {
                _ = try route.policy.recover()
            } catch {
                fputs("PiuLinkMicrophone: failed to recover default input route: \(error)\n", stderr)
            }
            close(route.fd)
        }
    }
    var nextCheck = DispatchTime.now().uptimeNanoseconds + 1_000_000_000
    while let bytes = try FileHandle.standardInput.read(upToCount: frameBytes - frame.count), !bytes.isEmpty {
        frame.append(bytes)
        guard frame.count == frameBytes else { continue }
        // READY reports the renderer only. Rust relays a complete frame after
        // its authenticated upgrade and rechecks that session before each write.
        if !routeAttempted, let routePath {
            routeAttempted = true
            do {
                route = try InputRouteLock(routePath, targetUID: uid)
                _ = try route?.policy.acquire()
            } catch {
                fputs("PiuLinkMicrophone: failed to acquire default input route lock: \(error)\n", stderr)
            }
        }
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
#if PIULINK_MICROPHONE_ROUTE_TESTS
            if arguments == ["--test-default-input-route"] {
                try testDefaultInputRoute()
                return
            }
#endif
            if arguments == ["--list"] {
                let devices = Loopback.listAll().map { ["id": $0.uid, "name": $0.name] }
                try FileHandle.standardOutput.write(contentsOf: JSONEncoder().encode(devices))
            } else if arguments.count == 2, arguments[0] == "--in-use" {
                guard let device = Loopback.find(arguments[1]) else { throw HelperError.unavailable }
                print(device.inputIsInUse())
            } else if arguments.count == 2, arguments[0] == "--device" {
                try sendToLoopback(arguments[1])
            } else if arguments.count == 4, arguments[0] == "--device", arguments[2] == "--default-input-route" {
                try sendToLoopback(arguments[1], routePath: arguments[3])
            } else if arguments.count == 2, arguments[0] == "--recover-default-input" {
                let route = try InputRouteLock(arguments[1])
                defer { close(route.fd) }
                guard try route.policy.recover() else { throw HelperError.unavailable }
            } else if arguments == ["--help"] {
                print("Usage: PiuLinkMicrophone --list | --in-use UID | --device UID [--default-input-route JOURNAL] | --recover-default-input JOURNAL")
            } else {
                throw HelperError.badArguments
            }
        } catch {
            FileHandle.standardError.write(Data("PiuLink microphone loopback unavailable.\n".utf8))
            exit(1)
        }
    }
}
