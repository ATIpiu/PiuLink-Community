using System.IO;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Text.Json;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;
using PiuLink.Rendezvous;

namespace PiuLink.Client;

internal static class RemoteComputer
{
    internal const string SelfMessage = "这是正在使用的这台电脑。请输入另一台电脑的地址或邀请链接。";

    private static bool OwnInvite(HostInvite invite)
    {
        var engine = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
            "ATIPiu Labs", "PiuLink Host", "engine");
        var rustProfile = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "PiuLink", "RustHost");
        return ReadInstalledHostId(engine, rustProfile) == invite.HostId;
    }

    internal static Guid? ReadInstalledHostId(string engine, string rustProfile)
    {
        // Use the same engine preference as the Host. An uninstall can retain either profile.
        string file;
        if (File.Exists(Path.Combine(engine, "piulink-stream-host.exe")))
            file = Path.Combine(rustProfile, "state.json");
        else if (File.Exists(Path.Combine(engine, "PiuLink.Engine.exe")) || File.Exists(Path.Combine(engine, "sunshine.exe")))
            file = Path.Combine(engine, "config", "sunshine_state.json");
        else
            return null;
        try {
            using var stream = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            using var state = JsonDocument.Parse(stream);
            return state.RootElement.ValueKind == JsonValueKind.Object &&
                state.RootElement.TryGetProperty("root", out var root) && root.ValueKind == JsonValueKind.Object &&
                root.TryGetProperty("uniqueid", out var id) && id.ValueKind == JsonValueKind.String &&
                id.TryGetGuid(out var local) ? local : null;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException) { return null; }
    }

    private static bool OwnAddress(IPAddress ip)
    {
        if (ip.IsIPv4MappedToIPv6) ip = ip.MapToIPv4();
        return IPAddress.IsLoopback(ip) || ip.Equals(IPAddress.Any) || ip.Equals(IPAddress.IPv6Any) ||
            NetworkInterface.GetAllNetworkInterfaces().SelectMany(n => n.GetIPProperties().UnicastAddresses)
                .Any(a => a.Address.Equals(ip));
    }

    private static bool OwnHost(string host)
    {
        var name = host.TrimEnd('.');
        return name.Equals("localhost", StringComparison.OrdinalIgnoreCase) ||
            name.Equals(Environment.MachineName, StringComparison.OrdinalIgnoreCase) ||
            name.Equals(Environment.MachineName + ".local", StringComparison.OrdinalIgnoreCase) ||
            (IPAddress.TryParse(name, out var ip) && OwnAddress(ip));
    }

    internal static bool IsSelf(HostProfile host) =>
        host.InviteLink is { } link && HostInvite.Parse(link) is { } invite ? OwnInvite(invite) :
        OwnHost(HostEndpoint.Parse(host.Address).Host);

    internal static async Task<HostEndpoint> ResolveAsync(string input, string? cached = null, CancellationToken token = default,
        IProgress<InviteConnectionStage>? progress = null)
    {
        var invite = HostInvite.Parse(input);
        if (invite != null) {
            if (OwnInvite(invite)) throw new InvalidOperationException(SelfMessage);
            // A remote invite may use a local forwarding socket. Its host ID identifies the peer.
            return await HostEndpoint.ResolveAsync(input, cached, token, progress: progress);
        }
        var endpoint = HostEndpoint.Parse(input);
        if (OwnHost(endpoint.Host)) throw new InvalidOperationException(SelfMessage);
        if (!IPAddress.TryParse(endpoint.Host, out _)) {
            try {
                var addresses = await Dns.GetHostAddressesAsync(endpoint.Host, token);
                if (addresses.Any(OwnAddress)) throw new InvalidOperationException(SelfMessage);
            }
            catch (SocketException) { /* Keep support for saving an offline computer by name. */ }
        }
        return endpoint;
    }
}
