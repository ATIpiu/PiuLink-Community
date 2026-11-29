using System.IO;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text.Json;
using PiuLink.Host.Core.Diagnostics;

namespace PiuLink.Host.Services;

internal static class PairedDisplaySecurity
{
    private static string RustEngine => Path.Combine(AppContext.BaseDirectory, "engine", "piulink-stream-host.exe");
    internal static bool IsRustHost => File.Exists(RustEngine);
    internal static string EngineDirectory => Path.GetDirectoryName(IsRustHost ? RustEngine :
        ExecutableLocator.FindSunshine() ?? throw new IOException("Streaming engine is missing."))!;
    private static string Profile => IsRustHost ? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "PiuLink", "RustHost")
        : Path.Combine(EngineDirectory, "config");
    private static string StateFile => Path.Combine(Profile, IsRustHost ? "state.json" : "sunshine_state.json");

    public static X509Certificate2 LoadServerCertificate()
    {
        using var pem = X509Certificate2.CreateFromPemFile(
            Path.Combine(Profile, IsRustHost ? "host.pem" : @"credentials\cacert.pem"),
            Path.Combine(Profile, IsRustHost ? "host-key.pem" : @"credentials\cakey.pem"));
        return new X509Certificate2(pem.Export(X509ContentType.Pkcs12));
    }

    public static bool IsPaired(X509Certificate? peer)
    {
        if (peer is null) return false;
        var peerHash = Convert.ToHexString(SHA256.HashData(peer.GetRawCertData()));
        return ReadPairedFingerprints()?.Contains(peerHash) == true;
    }

    public static List<string> PairingIds(string fingerprint)
    {
        using var state = JsonDocument.Parse(File.ReadAllText(StateFile));
        var ids = new List<string>();
        foreach (var device in state.RootElement.GetProperty("root").GetProperty("named_devices").EnumerateArray())
        {
            var pem = device.GetProperty("cert").GetString();
            using var cert = X509Certificate2.CreateFromPem(pem);
            if (string.Equals(cert.GetCertHashString(HashAlgorithmName.SHA256), fingerprint, StringComparison.OrdinalIgnoreCase))
                ids.Add(device.GetProperty("uuid").GetString() ?? throw new IOException("设备配对标识无效。"));
        }
        return ids;
    }

    public static HashSet<string>? ReadPairedFingerprints()
    {
        try
        {
            var fingerprints = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            using var state = JsonDocument.Parse(File.ReadAllText(StateFile));
            foreach (var device in state.RootElement.GetProperty("root").GetProperty("named_devices").EnumerateArray())
            {
                if (device.TryGetProperty("enabled", out var enabled) &&
                    (enabled.ValueKind == JsonValueKind.False || enabled.ToString() == "false" || enabled.ToString() == "0")) continue;
                if (!device.TryGetProperty("cert", out var certProperty) || certProperty.ValueKind != JsonValueKind.String) continue;
                var pem = certProperty.GetString();
                if (string.IsNullOrWhiteSpace(pem)) continue;
                try
                {
                    using var trusted = X509Certificate2.CreateFromPem(pem);
                    fingerprints.Add(Convert.ToHexString(SHA256.HashData(trusted.RawData)));
                }
                catch (Exception ex) when (ex is CryptographicException or ArgumentException or FormatException) { }
            }
            return fingerprints;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException or KeyNotFoundException or InvalidOperationException)
        {
            return null;
        }
    }
}
