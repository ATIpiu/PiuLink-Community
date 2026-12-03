using PiuLink.Mac;
using PiuLink.Rendezvous;

internal static class MacHostInviteQrTests
{
    internal static void Check()
    {
        const long now = 2000;
        var active = new MacHostInvitation(Guid.NewGuid(), Guid.NewGuid(), new string('A', 64),
            ["192.168.1.8"], now + 120, null, "direct");
        var link = new HostInvite(new string('b', 64), active.HostId, HostKey: active.HostFingerprint,
            AccessSecret: new string('C', 64), LocalHints: active.Addresses[0]);
        var created = (active.Id, link);
        var external = active with { Mode = "p2p" };

        if (MainWindow.VisibleHostInviteQr(true, active, created, false, now) != link ||
            MainWindow.VisibleHostInviteQr(true, external, created, true, now) != link ||
            MainWindow.VisibleHostInviteQr(true, external, created, false, now) is not null ||
            MainWindow.VisibleHostInviteQr(false, active, created, true, now) is not null ||
            MainWindow.VisibleHostInviteQr(true, null, created, true, now) is not null ||
            MainWindow.VisibleHostInviteQr(true, active with { Id = Guid.NewGuid() }, created, true, now) is not null ||
            MainWindow.VisibleHostInviteQr(true, active, null, true, now) is not null ||
            MainWindow.VisibleHostInviteQr(true, active, created, true, active.ExpiresAtUnixSeconds) is not null)
            throw new InvalidOperationException("Only a current, locally created, usable invitation can show its QR code.");

        byte[] png = MainWindow.EncodeHostInviteQr(link);
        if (!png.AsSpan().StartsWith(new byte[] { 137, 80, 78, 71, 13, 10, 26, 10 }) ||
            !png.AsSpan(16, 4).SequenceEqual(png.AsSpan(20, 4)) ||
            png.AsSpan().SequenceEqual(MainWindow.EncodeHostInviteQr(link with { AccessSecret = new string('D', 64) })))
            throw new InvalidOperationException("The locally encoded PNG must be square and encode the invitation payload.");
        Console.WriteLine("PASS Host invitation QR lifecycle and local PNG encoding");
    }
}
