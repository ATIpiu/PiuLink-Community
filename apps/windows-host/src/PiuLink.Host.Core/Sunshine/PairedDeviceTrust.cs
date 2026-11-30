using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text.Json;

namespace PiuLink.Host.Core.Sunshine;

public static class PairedDeviceTrust
{
    public static Dictionary<string, List<string>> Read(JsonElement root)
    {
        var pairs = new Dictionary<string, List<string>>(StringComparer.OrdinalIgnoreCase);
        var disabled = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var device in root.GetProperty("named_devices").EnumerateArray())
        {
            if (!device.TryGetProperty("cert", out var cert) || cert.ValueKind != JsonValueKind.String) continue;
            string fingerprint;
            try
            {
                using var trusted = X509Certificate2.CreateFromPem(cert.GetString());
                fingerprint = trusted.GetCertHashString(HashAlgorithmName.SHA256);
            }
            catch (Exception ex) when (ex is CryptographicException or ArgumentException or FormatException)
            {
                continue;
            }

            if (device.TryGetProperty("enabled", out var enabled) && !IsEnabled(enabled))
            {
                disabled.Add(fingerprint);
                continue;
            }
            if (!device.TryGetProperty("uuid", out var id) || id.ValueKind != JsonValueKind.String ||
                string.IsNullOrEmpty(id.GetString())) continue;
            if (!pairs.TryGetValue(fingerprint, out var ids)) pairs.Add(fingerprint, ids = new());
            ids.Add(id.GetString()!);
        }
        foreach (var fingerprint in disabled) pairs.Remove(fingerprint);
        return pairs;
    }

    private static bool IsEnabled(JsonElement enabled) => enabled.ValueKind switch
    {
        JsonValueKind.True => true,
        JsonValueKind.String => enabled.GetString() is "true" or "1",
        JsonValueKind.Number => enabled.TryGetUInt64(out var number) && number == 1,
        _ => false
    };
}
