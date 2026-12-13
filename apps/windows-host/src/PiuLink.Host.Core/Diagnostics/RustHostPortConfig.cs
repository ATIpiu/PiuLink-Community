using System.IO;
using System.Text;

namespace PiuLink.Host.Core.Diagnostics;

public static class RustHostPortConfig
{
    public const int DefaultHttpPort = 48989;
    public const int LegacyHttpPort = 47989;
    public const int MinPort = 1024;
    public const int MaxPort = 65514;
    public const int CompanionPort = 48011;
    public const int FileTransferPort = 48012;
    public const int PrivateCompanionPort = 48013;

    private static string ProfileLocalAppData =>
        Environment.GetEnvironmentVariable("PIULINK_PROFILE_LOCALAPPDATA") is { Length: > 0 } overridden
            ? overridden
            : Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);

    public static string ConfigPath => Path.Combine(
        ProfileLocalAppData,
        "PiuLink", "RustHost", "sunshine.conf");

    private static readonly int[] DerivedOffsets = [0, -5, 1, 9, 10, 11, 21];

    public static bool IsValidBasePort(int port)
    {
        if (port is < MinPort or > MaxPort) return false;
        foreach (var offset in DerivedOffsets)
        {
            var derived = port + offset;
            if (derived is >= CompanionPort and <= PrivateCompanionPort) return false;
        }
        return true;
    }

    public static int GetConfiguredHttpPort() =>
        TryReadConfiguredHttpPortFromFile(ConfigPath) ?? DefaultHttpPort;

    public static int? TryReadConfiguredHttpPortFromFile(string path)
    {
        try
        {
            if (string.IsNullOrWhiteSpace(path) || !File.Exists(path)) return null;
            int? lastValid = null;
            foreach (var raw in File.ReadLines(path, Encoding.UTF8))
            {
                var line = raw.TrimStart('\uFEFF').Trim();
                if (line.Length == 0 || line.StartsWith('#') || line.StartsWith(';')) continue;
                var sep = line.IndexOf('=');
                if (sep <= 0) continue;
                var key = line[..sep].Trim();
                if (!string.Equals(key, "port", StringComparison.OrdinalIgnoreCase)) continue;
                var val = line[(sep + 1)..].Trim();
                if (int.TryParse(val, out var parsed) && IsValidBasePort(parsed))
                    lastValid = parsed;
            }
            return lastValid;
        }
        catch
        {
            // Fall back to default port when config cannot be read.
        }
        return null;
    }

    /// <summary>
    /// Resolves a non-default custom base port for SYSTEM-context MSI reconciliation.
    /// Checks <paramref name="preferredConfigPath"/> first, then scans user profiles under
    /// <paramref name="usersRoot"/> (newest sunshine.conf first). Returns null when the
    /// configured port is absent or equals <see cref="DefaultHttpPort"/>.
    /// </summary>
    public static int? FindConfiguredCustomHttpPort(string? preferredConfigPath = null, string? usersRoot = null)
    {
        if (!string.IsNullOrWhiteSpace(preferredConfigPath) && File.Exists(preferredConfigPath))
        {
            var preferred = TryReadConfiguredHttpPortFromFile(preferredConfigPath);
            if (preferred.HasValue)
                return preferred.Value == DefaultHttpPort ? null : preferred.Value;
        }

        try
        {
            var root = !string.IsNullOrWhiteSpace(usersRoot)
                ? usersRoot
                : Path.Combine(Path.GetPathRoot(Environment.SystemDirectory) ?? @"C:\", "Users");
            if (!Directory.Exists(root)) return null;

            var candidates = new List<(DateTime LastWriteUtc, int Port)>();
            foreach (var profileDir in Directory.EnumerateDirectories(root))
            {
                var conf = Path.Combine(profileDir, "AppData", "Local", "PiuLink", "RustHost", "sunshine.conf");
                if (!File.Exists(conf)) continue;
                var port = TryReadConfiguredHttpPortFromFile(conf);
                if (port.HasValue && port.Value != DefaultHttpPort)
                {
                    candidates.Add((File.GetLastWriteTimeUtc(conf), port.Value));
                }
            }

            if (candidates.Count == 0) return null;
            candidates.Sort((a, b) => b.LastWriteUtc.CompareTo(a.LastWriteUtc));
            return candidates[0].Port;
        }
        catch
        {
            return null;
        }
    }

    public static void SetConfiguredHttpPort(int? port)
    {
        if (port.HasValue && !IsValidBasePort(port.Value))
            throw new ArgumentOutOfRangeException(nameof(port),
                $"端口必须在 {MinPort} 到 {MaxPort} 之间，且派生端口不能与保留端口 {CompanionPort}-{PrivateCompanionPort} 冲突。");

        var path = ConfigPath;
        var dir = Path.GetDirectoryName(path);
        if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);

        var lines = File.Exists(path)
            ? File.ReadAllLines(path, Encoding.UTF8)
                .Where(raw =>
                {
                    var trimmed = raw.Trim();
                    var sep = trimmed.IndexOf('=');
                    return sep <= 0 || !string.Equals(trimmed[..sep].Trim(), "port", StringComparison.OrdinalIgnoreCase);
                })
                .ToList()
            : [];

        if (port.HasValue)
            lines.Add($"port = {port.Value}");

        var temp = path + "." + Environment.ProcessId + ".tmp";
        File.WriteAllText(temp, string.Join(Environment.NewLine, lines) + (lines.Count > 0 ? Environment.NewLine : ""), new UTF8Encoding(false));
        File.Move(temp, path, overwrite: true);
    }

    public static int HttpPort => ExecutableLocator.FindBundledRustHost() is not null ||
        string.Equals(Environment.GetEnvironmentVariable("PIULINK_UI_PREVIEW"), "1", StringComparison.Ordinal)
        ? GetConfiguredHttpPort()
        : LegacyHttpPort;
    public static int HttpsPort => HttpPort - 5;
    public static int AdminPort => HttpPort + 1;
    public static int VideoPort => HttpPort + 9;
    public static int ControlPort => HttpPort + 10;
    public static int AudioPort => HttpPort + 11;
    public static int RtspPort => HttpPort + 21;
}
