using System.Globalization;
using System.Xml.Linq;
using PiuLink.Client.Core.Networking;

namespace PiuLink.Client.Core.Streaming;

/// <summary>Ends a session using the same Host certificate and client identity as the packaged Qt engine.</summary>
public sealed class GameStreamSessionControl : IDisposable
{
    private readonly HostEndpoint _endpoint;
    private readonly string _hostId;
    private readonly int? _httpsPort;

    internal GameStreamSessionControl(HostEndpoint endpoint, string hostId, int? httpsPort, HttpClient client)
    {
        _endpoint = endpoint;
        _hostId = hostId;
        _httpsPort = httpsPort;
        Client = client;
    }

    internal HttpClient Client { get; }

    public static async Task<GameStreamSessionControl> ConnectAsync(HostEndpoint endpoint, CancellationToken token)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(5));
        var advertised = await QtCompanionIdentity.ReadIdentityAdvertisementAsync(endpoint, timeout.Token).ConfigureAwait(false);
        return new(endpoint, advertised.Id, advertised.HttpsPort, QtCompanionIdentity.CreateClient(advertised.Id));
    }

    public async Task QuitAsync(CancellationToken token)
    {
        int port = _httpsPort ?? throw new IOException("Host 未公布有效的 HTTPS 控制端口。");
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(10));
        // Only send cancel once. A lost response can still mean the Host received it.
        var response = await GetXmlAsync(port, "cancel", deadline.Token).ConfigureAwait(false);
        if (!GameStreamHttpClient.IsQuitAccepted(response))
            throw new IOException("Host 未接受结束串流的请求。");
        while (true)
        {
            var status = await GetXmlAsync(port, "serverinfo", deadline.Token).ConfigureAwait(false);
            if (IsIdle(status, _hostId)) return;
            await Task.Delay(150, deadline.Token).ConfigureAwait(false);
        }
    }

    private async Task<string> GetXmlAsync(int port, string command, CancellationToken token)
    {
        var uri = new UriBuilder("https", _endpoint.Host, port, command)
        {
            Query = $"uniqueid=0123456789ABCDEF&uuid={Guid.NewGuid():N}"
        }.Uri;
        using var request = new HttpRequestMessage(HttpMethod.Get, uri);
        request.Headers.ConnectionClose = true;
        using var response = await Client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, token).ConfigureAwait(false);
        response.EnsureSuccessStatusCode();
        var xml = await QtCompanionIdentity.ReadXmlBodyAsync(response, token).ConfigureAwait(false);
        GameStreamHttpClient.EnsureXmlStatusOk(xml);
        return xml;
    }

    private static bool IsIdle(string xml, string hostId)
    {
        var root = XDocument.Parse(xml).Root;
        if (root?.Element("PairStatus")?.Value != "1" ||
            !string.Equals(root.Element("uniqueid")?.Value, hostId, StringComparison.OrdinalIgnoreCase))
            throw new IOException("Host 没有确认当前配对身份。");
        var state = root.Element("state")?.Value;
        if (!int.TryParse(root.Element("currentgame")?.Value, NumberStyles.None, CultureInfo.InvariantCulture, out int game) ||
            state is null || (!state.EndsWith("_SERVER_FREE", StringComparison.Ordinal) &&
                !state.EndsWith("_SERVER_BUSY", StringComparison.Ordinal)))
            throw new IOException("Host 未返回有效的串流状态。");
        return game == 0 && state.EndsWith("_SERVER_FREE", StringComparison.Ordinal);
    }

    public void Dispose() => Client.Dispose();
}
