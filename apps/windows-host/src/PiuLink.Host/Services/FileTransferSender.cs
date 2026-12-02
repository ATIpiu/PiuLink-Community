using System.IO;
using System.Net.Security;

namespace PiuLink.Host.Services;

internal static partial class FileTransferSender
{
    private static readonly object TunnelRoutesLock = new();
    private static readonly Dictionary<string, List<int>> TunnelRoutes = new(StringComparer.Ordinal);

    internal static void AddTunnelRoute(string fingerprint, int port)
    {
        lock (TunnelRoutesLock)
        {
            if (!TunnelRoutes.TryGetValue(fingerprint, out var routes)) TunnelRoutes[fingerprint] = routes = [];
            routes.Add(port);
        }
    }

    internal static void RemoveTunnelRoute(string fingerprint, int port)
    {
        lock (TunnelRoutesLock)
        {
            if (!TunnelRoutes.TryGetValue(fingerprint, out var routes)) return;
            routes.Remove(port);
            if (routes.Count == 0) TunnelRoutes.Remove(fingerprint);
        }
    }

    public static async Task SendAsync(FileTransferPairingStore.Peer peer, string path, CancellationToken token,
        IProgress<(long Sent, long Total)>? progress = null)
    {
        await using var input = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read, 65536, true);
        var size = input.Length;
        if (size > 2_147_483_648) throw new IOException("文件不能超过 2 GiB。");
        if (peer.CertificateFingerprint is null)
            throw new IOException("请更新接收设备的 PiuLink，以迁移文件传输授权。");
        peer = new FileTransferPairingStore().Peers().SingleOrDefault(saved => saved.CertificateFingerprint == peer.CertificateFingerprint)
            ?? throw new IOException("此设备的文件传输配对已移除，请在接收设备上重新连接主机。");
        var addresses = FileTransferPairingStore.ReceiverAddresses(peer).ToArray();
        int[] tunnelPorts;
        lock (TunnelRoutesLock)
            tunnelPorts = TunnelRoutes.TryGetValue(peer.CertificateFingerprint!, out var routes) ? routes.ToArray() : [];
        if (addresses.Length == 0 && tunnelPorts.Length == 0)
            throw new IOException("未找到接收路径。请在对方设备启用文件接收，并保持局域网、Tailscale 或 P2P 直连。");
        using var identity = PairedDisplaySecurity.LoadServerCertificate();
        await SendToPeerAsync(input, size, Path.GetFileName(path), peer.DeviceId, FileTransferPairingStore.Token(peer),
            peer.CertificateFingerprint!, addresses, identity,
            PairedDisplaySecurity.IsPaired, token, progress, tunnelPorts, peer.ReceiverPort ?? FileTransferServer.Port).ConfigureAwait(false);
    }

    internal static Task SendPayloadAsync(SslStream stream, Stream input, long size, string filename,
        FileTransferPairingStore.Peer peer, CancellationToken token, IProgress<(long Sent, long Total)>? progress = null) =>
        SendPayloadAsync(stream, input, size, filename, peer.DeviceId, FileTransferPairingStore.Token(peer), token, progress);
}
