import AVFoundation
import CoreAudio
import CoreMedia
import Darwin
import Foundation

// The authenticated stream remains in the parent app. This helper only writes
// complete 20 ms PCM frames to its inherited non-blocking pipe.
final class Recorder: NSObject, AVCaptureAudioDataOutputSampleBufferDelegate {
    private var pending = Data()
    private var partialTail = Data()
    private let frameBytes = 640

    func captureOutput(_ output: AVCaptureOutput, didOutput sample: CMSampleBuffer, from connection: AVCaptureConnection) {
        writeSample(sample)
    }

    private func drainPartialTail() -> Bool {
        while !partialTail.isEmpty {
            let count = partialTail.withUnsafeBytes {
                Darwin.write(STDOUT_FILENO, $0.baseAddress!, partialTail.count)
            }
            if count < 0 {
                if errno == EINTR { continue }
                if errno == EAGAIN || errno == EWOULDBLOCK { return false }
                exit(6)
            }
            if count == 0 { exit(6) }
            partialTail.removeFirst(count)
        }
        return true
    }

    func writeSample(_ sample: CMSampleBuffer) {
        guard let format = sample.formatDescription,
              let description = CMAudioFormatDescriptionGetStreamBasicDescription(format)?.pointee,
              description.mFormatID == kAudioFormatLinearPCM, description.mSampleRate == 16_000,
              description.mChannelsPerFrame == 1, description.mBitsPerChannel == 16,
              description.mFormatFlags & kAudioFormatFlagIsSignedInteger != 0,
              description.mFormatFlags & kAudioFormatFlagIsBigEndian == 0,
              let block = CMSampleBufferGetDataBuffer(sample) else { exit(5) }
        let length = CMBlockBufferGetDataLength(block)
        guard length > 0, length <= 65_536 else { return }
        var chunk = Data(count: length)
        let status = chunk.withUnsafeMutableBytes {
            CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: length, destination: $0.baseAddress!)
        }
        guard status == kCMBlockBufferNoErr else { exit(5) }
        pending.append(chunk)
        while pending.count >= frameBytes {
            writeFrame(pending.prefix(frameBytes))
            pending.removeFirst(frameBytes)
        }
    }

    private func writeFrame(_ frame: Data) {
        let partialWriteDeadlineNs: UInt64 = 200_000_000
        frame.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return }
            var offset = 0
            var deadline: UInt64 = 0
            while offset < frameBytes {
                let count = Darwin.write(STDOUT_FILENO, base.advanced(by: offset), frameBytes - offset)
                if count > 0 {
                    offset += count
                    if offset < frameBytes && deadline == 0 {
                        deadline = DispatchTime.now().uptimeNanoseconds + partialWriteDeadlineNs
                    }
                    continue
                }
                if count < 0 && errno == EINTR { continue }
                if count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) {
                    // A slow network must not block the capture queue or build up old speech.
                    if offset == 0 { return }
                    let now = DispatchTime.now().uptimeNanoseconds
                    if now >= deadline { exit(6) }
                    let remainingMs = max(1, Int32((deadline - now) / 1_000_000))
                    var pfd = pollfd(fd: STDOUT_FILENO, events: Int16(POLLOUT), revents: 0)
                    let polled = Darwin.poll(&pfd, 1, remainingMs)
                    if (polled < 0 && errno != EINTR) || polled == 0 ||
                        (pfd.revents & Int16(POLLERR | POLLHUP | POLLNVAL)) != 0 {
                        exit(6)
                    }
                    continue
                }
                exit(6)
            }
        }
    }
}

private func selectPreferredInputDevice() -> AVCaptureDevice? {
    let defaultDevice = AVCaptureDevice.default(for: .audio)
    var defaultID = AudioDeviceID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    var defaultAddr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDefaultInputDevice,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    let system = AudioObjectID(kAudioObjectSystemObject)
    let gotDefault = AudioObjectGetPropertyData(system, &defaultAddr, 0, nil, &size, &defaultID) == noErr
        && defaultID != kAudioObjectUnknown
    guard gotDefault else { return defaultDevice }

    func transportType(_ id: AudioDeviceID) -> UInt32? {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyTransportType,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var transport: UInt32 = 0
        var tSize = UInt32(MemoryLayout<UInt32>.size)
        return AudioObjectGetPropertyData(id, &addr, 0, nil, &tSize, &transport) == noErr ? transport : nil
    }

    let isBluetooth: Bool
    if let t = transportType(defaultID) {
        isBluetooth = (t == kAudioDeviceTransportTypeBluetooth || t == kAudioDeviceTransportTypeBluetoothLE)
    } else {
        isBluetooth = false
    }
    guard isBluetooth else { return defaultDevice }

    // Prefer built-in mic over Bluetooth HFP/SCO to avoid dropping A2DP stereo output quality.
    var devicesAddr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDevices,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    var listSize: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(system, &devicesAddr, 0, nil, &listSize) == noErr,
          listSize > 0, listSize <= 16_384, listSize % 4 == 0 else {
        return defaultDevice
    }
    var ids = [AudioDeviceID](repeating: 0, count: Int(listSize / 4))
    let status = ids.withUnsafeMutableBytes { bytes in
        AudioObjectGetPropertyData(system, &devicesAddr, 0, nil, &listSize, bytes.baseAddress!)
    }
    guard status == noErr else { return defaultDevice }

    for id in ids.prefix(Int(listSize / 4)) {
        guard transportType(id) == kAudioDeviceTransportTypeBuiltIn else { continue }
        var streamAddr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyStreams,
            mScope: kAudioObjectPropertyScopeInput,
            mElement: kAudioObjectPropertyElementMain
        )
        var streamSize: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(id, &streamAddr, 0, nil, &streamSize) == noErr,
              streamSize > 0 else { continue }
        var uidAddr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyDeviceUID,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var rawUID: Unmanaged<CFString>?
        var uidSize = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        guard AudioObjectGetPropertyData(id, &uidAddr, 0, nil, &uidSize, &rawUID) == noErr,
              let uid = rawUID?.takeRetainedValue() as String?,
              let builtIn = AVCaptureDevice(uniqueID: uid) else { continue }
        fputs("MicrophoneCapture: avoiding Bluetooth HFP downgrade; using built-in mic (\(uid))\n", stderr)
        return builtIn
    }
    return defaultDevice
}

#if !PIULINK_CAPTURE_TEST
@main enum Capture {
    static func main() async {
        guard CommandLine.arguments.count == 1,
              await AVCaptureDevice.requestAccess(for: .audio) else { exit(2) }
        guard let device = selectPreferredInputDevice() else {
            fputs("MicrophoneCapture: no default audio input device available\n", stderr)
            exit(3)
        }
        let input: AVCaptureDeviceInput
        do {
            input = try AVCaptureDeviceInput(device: device)
        } catch {
            fputs("MicrophoneCapture: failed to open audio input device: \(error.localizedDescription)\n", stderr)
            exit(3)
        }
        let session = AVCaptureSession()
        let output = AVCaptureAudioDataOutput()
        let recorder = Recorder()
        output.audioSettings = [
            AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: 16_000,
            AVNumberOfChannelsKey: 1, AVLinearPCMBitDepthKey: 16,
            AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false,
            AVLinearPCMIsNonInterleaved: false,
        ]
        guard session.canAddInput(input) else { exit(3) }
        session.addInput(input)
        guard session.canAddOutput(output) else { exit(4) }
        session.addOutput(output)
        let flags = fcntl(STDOUT_FILENO, F_GETFL)
        guard flags >= 0, fcntl(STDOUT_FILENO, F_SETFL, flags | O_NONBLOCK) == 0 else { exit(6) }
        let queue = DispatchQueue(label: "PiuLink.MicrophoneCapture")
        output.setSampleBufferDelegate(recorder, queue: queue)
        let stopBox = NSLock()
        var stopSignaled = false
        var observers: [NSObjectProtocol] = []
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let signalStop = {
                stopBox.lock()
                let shouldResume = !stopSignaled
                stopSignaled = true
                stopBox.unlock()
                if shouldResume {
                    continuation.resume()
                }
            }
            let center = NotificationCenter.default
            observers.append(center.addObserver(forName: AVCaptureSession.didStopRunningNotification, object: session, queue: nil) { _ in
                signalStop()
            })
            observers.append(center.addObserver(forName: AVCaptureSession.runtimeErrorNotification, object: session, queue: nil) { _ in
                signalStop()
            })
            observers.append(center.addObserver(forName: AVCaptureDevice.wasDisconnectedNotification, object: device, queue: nil) { _ in
                signalStop()
            })
            session.startRunning()
            if !session.isRunning {
                signalStop()
            }
        }
        for observer in observers {
            NotificationCenter.default.removeObserver(observer)
        }
        withExtendedLifetime(recorder) {}
        exit(4)
    }
}
#endif
