import AVFoundation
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
            // macOS PIPE_BUF (512) is smaller than frameBytes (640), so a legal partial
            // write can occur under backpressure; finish its tail before starting a new
            // frame so downstream 640-byte PCM alignment is never broken.
            if !drainPartialTail() {
                // Drop whole unstarted frames while the pipe is full so speech stays live.
                pending.removeFirst(frameBytes)
                continue
            }
            let count = pending.withUnsafeBytes { Darwin.write(STDOUT_FILENO, $0.baseAddress!, frameBytes) }
            if count < 0 {
                if errno == EINTR { continue }
                if errno == EAGAIN || errno == EWOULDBLOCK {
                    pending.removeFirst(frameBytes)
                    continue
                }
                exit(6)
            }
            if count == 0 { exit(6) }
            if count < frameBytes {
                partialTail = Data(pending.prefix(frameBytes).dropFirst(count))
            }
            pending.removeFirst(frameBytes)
        }
    }
}

#if !PIULINK_CAPTURE_TEST
@main enum Capture {
    static func main() async {
        guard CommandLine.arguments.count == 1,
              await AVCaptureDevice.requestAccess(for: .audio) else { exit(2) }
        guard let device = AVCaptureDevice.default(for: .audio) else {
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
        output.setSampleBufferDelegate(recorder, queue: DispatchQueue(label: "PiuLink.MicrophoneCapture"))
        session.startRunning()
        while session.isRunning {
            try? await Task.sleep(nanoseconds: 500_000_000)
            withExtendedLifetime(recorder) {}
        }
        exit(4)
    }
}
#endif
