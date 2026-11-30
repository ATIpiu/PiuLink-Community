using System.IO;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text.Json;
using PiuLink.Host.Core.Diagnostics;
using PiuLink.Host.Core.Sunshine;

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

    private static Dictionary<string, List<string>> ReadTrustedDevices()
    {
        using var state = JsonDocument.Parse(File.ReadAllText(StateFile));
        return PairedDeviceTrust.Read(state.RootElement.GetProperty("root"));
    }

    public static List<string> PairingIds(string fingerprint)
    {
        using var state = JsonDocument.Parse(File.ReadAllText(StateFile));
        return PairedDeviceTrust.ReadIdsForRemoval(state.RootElement.GetProperty("root"), fingerprint);
    }

    public static HashSet<string>? ReadPairedFingerprints()
    {
        try
        {
            return ReadTrustedDevices().Keys.ToHashSet(StringComparer.OrdinalIgnoreCase);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException or KeyNotFoundException or InvalidOperationException)
        {
            return null;
        }
    }
}
