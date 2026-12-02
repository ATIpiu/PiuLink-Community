using System.Text.Json;
using PiuLink.Client.Core.Networking;
using PiuLink.Rendezvous;

internal static class PairedFileSenderTests
{
    internal static async Task VerifyInviteFileRoute()
    {
        foreach (var (fields, expected) in new (string, int?)[]
        {
            ("""{"fileTransferPort":53184}""", 53184),
            ("""{}""", null),
            ("""{"fileTransferPort":48012}""", null),
            ("""{"fileTransferPort":"53184"}""", null),
            ("""{"fileTransferPort":65536}""", null)
        })
        {
            using var ready = JsonDocument.Parse(fields);
            if (DirectInviteClient.ReadFileTransferPort(ready.RootElement) != expected)
                throw new Exception("The sidecar event did not constrain the local upload port.");
        }

        var endpoint = new HostEndpoint("127.0.0.1", HostEndpoint.DefaultSunshineHttpPort);
        var invite = new HostInvite(new string('a', 64), Guid.NewGuid());
        // A loopback endpoint or saved invitation cannot replace an active, matching sidecar.
        await RequiresReconnection(() => PairedFileSender.GetInviteRouteAsync(endpoint, invite.Link, default));
        using var closed = new CancellationTokenSource();
        var route = new PairedFileSender.InviteRoute(invite.HostId, endpoint, 53184, [], closed.Token);
        closed.Cancel();
        await RequiresReconnection(() => route.ConnectAsync("Test device", default));
    }

    private static async Task RequiresReconnection(Func<Task> connect)
    {
        try { await connect(); }
        catch (IOException error) when (error.Message.Contains("邀请连接已断开", StringComparison.Ordinal)) { return; }
        throw new Exception("A missing or closed invite route did not require reconnection.");
    }
}
