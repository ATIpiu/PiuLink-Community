import CryptoKit
import Darwin
import Foundation
import ImageIO
import LocalAuthentication
import Security
import Vision

@main
struct DeviceSigner {
    private typealias SigningKey = SecureEnclave.P256.Signing.PrivateKey

    private static var keyQuery: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: "labs.atipiu.piulink.mac.device-proof",
         kSecAttrAccount as String: "secure-enclave-p256-v1",
         kSecUseDataProtectionKeychain as String: false]
    }

    private struct KeychainError: LocalizedError {
        let status: OSStatus
        var errorDescription: String? { "Keychain status \(status)" }
    }

    private static func readKey() throws -> SigningKey? {
        var query = keyQuery
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var value: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &value)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let sealed = value as? Data else {
            throw KeychainError(status: status == errSecSuccess ? errSecDecode : status)
        }
        return try SigningKey(dataRepresentation: sealed)
    }

    private static func signingKey() throws -> SigningKey {
        if let key = try readKey() { return key }
        var failure: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(nil,
            kSecAttrAccessibleWhenUnlockedThisDeviceOnly, .privateKeyUsage, &failure) else {
            if let failure { throw failure.takeRetainedValue() as Error }
            throw KeychainError(status: errSecNotAvailable)
        }
        let key = try SigningKey(compactRepresentable: false, accessControl: access)
        var item = keyQuery
        // CryptoKit returns an encrypted blob that only this Secure Enclave can restore.
        item[kSecValueData as String] = key.dataRepresentation
        let status = SecItemAdd(item as CFDictionary, nil)
        if status == errSecSuccess { return key }
        if status == errSecDuplicateItem, let existing = try readKey() { return existing }
        throw KeychainError(status: status)
    }

    private static func readQr(_ path: String) throws -> String? {
        let url = URL(fileURLWithPath: path)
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

    static func main() async {
        let values = CommandLine.arguments.dropFirst()
        if values.count == 2, values.first == "--read-invite-qr", let path = values.last {
            guard let message = try? readQr(path), let encoded = try? JSONEncoder().encode(message) else {
                exit(EX_DATAERR)
            }
            FileHandle.standardOutput.write(encoded)
            return
        }
        if values.elementsEqual(["--verify-owner"]) || values.elementsEqual(["--check-owner-verification"]) {
            let context = LAContext()
            guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) else { exit(EX_UNAVAILABLE) }
            if values.elementsEqual(["--check-owner-verification"]) { return }
            let verified = try? await context.evaluatePolicy(.deviceOwnerAuthentication,
                localizedReason: "授权 PiuLink 在这台 Mac 上长期信任该设备")
            if verified != true { exit(EX_NOPERM) }
            return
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
