import CryptoKit
import Darwin
import Foundation
import ImageIO
import Vision

@main
struct DeviceSigner {
    private typealias SigningKey = P256.Signing.PrivateKey

    private static var keyFileURL: URL {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support", isDirectory: true)
        return support.appendingPathComponent("PiuLink/device-access-x963.bin", isDirectory: false)
    }

    private static var legacyRawKeyURL: URL {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support", isDirectory: true)
        return support.appendingPathComponent("PiuLink/device-proof-key.bin", isDirectory: false)
    }

    private static func writeKeyExclusive(_ data: Data, to url: URL) throws -> SigningKey? {
        let dir = url.deletingLastPathComponent()
        try FileManager.default.createDirectory(
            at: dir,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        chmod(dir.path, 0o700)

        let tmpName = ".device-access-x963.\(getpid()).\(UUID().uuidString).tmp"
        let tmpURL = dir.appendingPathComponent(tmpName, isDirectory: false)
        let fd = open(tmpURL.path, O_CREAT | O_EXCL | O_WRONLY | O_NOFOLLOW, 0o600)
        guard fd >= 0 else {
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
        var closed = false
        defer {
            if !closed { close(fd) }
            unlink(tmpURL.path)
        }

        try data.withUnsafeBytes { rawBuf in
            guard let base = rawBuf.baseAddress else { return }
            var written = 0
            while written < rawBuf.count {
                let n = Darwin.write(fd, base.advanced(by: written), rawBuf.count - written)
                if n < 0 {
                    if errno == EINTR { continue }
                    throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
                }
                written += n
            }
        }
        if fsync(fd) != 0 {
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
        if close(fd) != 0 {
            closed = true
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
        closed = true

        if link(tmpURL.path, url.path) != 0 {
            if errno == EEXIST {
                let existing = try Data(contentsOf: url)
                return try SigningKey(x963Representation: existing)
            }
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
        return nil
    }

    private static func readKey() throws -> SigningKey? {
        let url = keyFileURL
        if FileManager.default.fileExists(atPath: url.path) {
            let x963 = try Data(contentsOf: url)
            return try SigningKey(x963Representation: x963)
        }
        let legacy = legacyRawKeyURL
        if FileManager.default.fileExists(atPath: legacy.path) {
            let raw = try Data(contentsOf: legacy)
            let migrated = try SigningKey(rawRepresentation: raw)
            do {
                if let existing = try writeKeyExclusive(migrated.x963Representation, to: url) {
                    return existing
                }
            } catch {
                fputs("DeviceSigner: failed to persist migrated x963 key: \(error.localizedDescription)\n", stderr)
            }
            return migrated
        }
        return nil
    }

    private static func signingKey() throws -> SigningKey {
        // Fail closed on read/parse errors for an existing key file instead of rotating and invalidating pairings.
        if let key = try readKey() { return key }
        let key = SigningKey()
        if let existing = try writeKeyExclusive(key.x963Representation, to: keyFileURL) {
            return existing
        }
        return key
    }

    private static func readQr(_ path: String) throws -> String? {
        let url = URL(fileURLWithPath: path).resolvingSymlinksInPath()
        let size = try url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
        guard size.isRegularFile == true, let bytes = size.fileSize, (1...24_000_000).contains(bytes),
              let source = CGImageSourceCreateWithURL(url as CFURL, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: 3072
              ] as CFDictionary) else { return nil }
        let request = VNDetectBarcodesRequest()
        request.symbologies = [.qr]
        try VNImageRequestHandler(cgImage: image).perform([request])
        let messages = Set((request.results ?? []).compactMap { $0.payloadStringValue })
        guard messages.count == 1, let message = messages.first, message.utf8.count <= 2048 else { return nil }
        return message
    }

    static func main() {
        let values = CommandLine.arguments.dropFirst()
        if values.count == 2, values.first == "--read-invite-qr", let path = values.last {
            do {
                guard let message = try readQr(path) else {
                    fputs("DeviceSigner: no valid QR code found in \(path)\n", stderr)
                    exit(EX_DATAERR)
                }
                let encoded = try JSONEncoder().encode(message)
                FileHandle.standardOutput.write(encoded)
                return
            } catch {
                fputs("DeviceSigner: failed to read invite QR (\(error.localizedDescription))\n", stderr)
                exit(EX_DATAERR)
            }
        }
        guard values.count == 3, values.allSatisfy({ value in
            value.utf8.count == 64 && value.utf8.allSatisfy { (48...57).contains($0) || (65...70).contains($0) }
        }) else { exit(EX_USAGE) }
        do {
            let key = try signingKey()
            let transcript = Data((["piulink-device-access-v1"] + values).joined(separator: "\n").utf8)
            let signature = try key.signature(for: transcript)
            let proof = ["key": key.publicKey.derRepresentation.base64EncodedString(),
                         "signature": signature.derRepresentation.base64EncodedString()]
            let encoded = try JSONEncoder().encode(proof)
            FileHandle.standardOutput.write(encoded)
            FileHandle.standardOutput.write(Data([10]))
        } catch {
            FileHandle.standardError.write(Data("Device signing failed (\(error.localizedDescription))\n".utf8))
            exit(EX_UNAVAILABLE)
        }
    }
}
