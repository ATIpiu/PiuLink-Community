using System.Globalization;
using System.Net;
using System.Xml;
using System.Xml.Linq;
using PiuLink.Client.Core.Networking;

namespace PiuLink.Client.Core.Streaming;

/// <summary>Uses the same paired Host certificate and client identity as the packaged Qt engine.</summary>
public sealed class GameStreamSessionControl : IDisposable
{
    private readonly string _hostId;
    private readonly int? _httpsPort;
    private string? _preparedRequest;

    internal GameStreamSessionControl(HostEndpoint endpoint, string hostId, int? httpsPort, HttpClient client,
        int companionPort = HostCompanionClient.DefaultPort)
    {
        Endpoint = endpoint;
        _hostId = hostId;
        _httpsPort = httpsPort;
        Client = client;
        CompanionPort = companionPort;
    }

    internal HttpClient Client { get; }
    internal HostEndpoint Endpoint { get; }
    internal int CompanionPort { get; }
    internal void RememberPreparedRequest(string id) => Interlocked.Exchange(ref _preparedRequest, id);
    internal string? TakePreparedRequest() => Interlocked.Exchange(ref _preparedRequest, null);

    public static async Task<GameStreamSessionControl> ConnectAsync(HostEndpoint endpoint, CancellationToken token)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(5));
        var advertised = await QtCompanionIdentity.ReadIdentityAdvertisementAsync(endpoint, timeout.Token).ConfigureAwait(false);
        return new(endpoint, advertised.Id, advertised.HttpsPort, QtCompanionIdentity.CreateClient(advertised.Id), advertised.CompanionPort);
    }

    public async Task<IReadOnlyList<string>> ListAppsAsync(CancellationToken token)
    {
        int port = _httpsPort ?? (Endpoint.Port == HostEndpoint.DefaultSunshineHttpPort
            ? HostEndpoint.DefaultSunshineHttpPort - 5
            : throw new IOException("Host 未公布有效的 HTTPS 应用列表端口。"));
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(8));
        using var response = await SendRequestAsync(port, "applist", deadline.Token).ConfigureAwait(false);
        var xml = await ReadSuccessXmlAsync(response, deadline.Token).ConfigureAwait(false);
        return GameStreamHttpClient.ParseAppList(xml).Select(app => app.Name)
            .Distinct(StringComparer.OrdinalIgnoreCase).Order(StringComparer.OrdinalIgnoreCase).ToArray();
    }

    public async Task<string?> ReadWakeAddressAsync(CancellationToken token)
    {
        var root = await ReadServerInfoAsync(token).ConfigureAwait(false);
        if (root.Element("PairStatus")?.Value != "1" ||
            !string.Equals(root.Element("uniqueid")?.Value, _hostId, StringComparison.OrdinalIgnoreCase))
            throw new IOException("Host 没有确认当前配对身份。");
        return root.Element("mac")?.Value;
    }

    internal async Task<XElement> ReadServerInfoAsync(CancellationToken token)
    {
        int port = _httpsPort ?? (Endpoint.Port == HostEndpoint.DefaultSunshineHttpPort
            ? HostEndpoint.DefaultSunshineHttpPort - 5
            : throw new IOException("Host 未公布有效的 HTTPS 控制端口。"));
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(5));
        using var response = await SendRequestAsync(port, "serverinfo", deadline.Token).ConfigureAwait(false);
        var xml = await ReadSuccessXmlAsync(response, deadline.Token).ConfigureAwait(false);
        return XDocument.Parse(xml).Root ?? throw new IOException("Host 没有返回有效的串流状态。");
    }

    public async Task QuitAsync(CancellationToken token)
    {
        int port = _httpsPort ?? throw new IOException("Host 未公布有效的 HTTPS 控制端口。");
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(10));
        // Only send cancel once. A lost response can still mean the Host received it.
        await SendCancelAsync(port, deadline.Token).ConfigureAwait(false);
        while (true)
        {
            using (var response = await SendRequestAsync(port, "serverinfo", deadline.Token).ConfigureAwait(false))
            {
                var status = await ReadSuccessXmlAsync(response, deadline.Token).ConfigureAwait(false);
                if (IsIdle(status, _hostId)) return;
            }
            await Task.Delay(150, deadline.Token).ConfigureAwait(false);
        }
    }

    private async Task SendCancelAsync(int port, CancellationToken token)
    {
        using var response = await SendRequestAsync(port, "cancel", token).ConfigureAwait(false);
        var status = response.StatusCode;
        if (!response.IsSuccessStatusCode && status != HttpStatusCode.ServiceUnavailable)
            response.EnsureSuccessStatusCode();
        var xml = await QtCompanionIdentity.ReadXmlBodyAsync(response, token).ConfigureAwait(false);
        // GameStream carries its own status in XML even when the HTTP envelope is 200.
        if (status is (HttpStatusCode.OK or HttpStatusCode.ServiceUnavailable) && IsPendingCancel(xml))
            return;
        response.EnsureSuccessStatusCode();
        GameStreamHttpClient.EnsureXmlStatusOk(xml);
        if (!GameStreamHttpClient.IsQuitAccepted(xml))
            throw new IOException("Host 未接受结束串流的请求。");
    }

    private async Task<HttpResponseMessage> SendRequestAsync(int port, string command, CancellationToken token)
    {
        var uri = new UriBuilder("https", Endpoint.Host, port, command)
        {
            Query = $"uniqueid=0123456789ABCDEF&uuid={Guid.NewGuid():N}"
        }.Uri;
        using var request = new HttpRequestMessage(HttpMethod.Get, uri);
        request.Headers.ConnectionClose = true;
        return await Client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, token).ConfigureAwait(false);
    }

    private static async Task<string> ReadSuccessXmlAsync(HttpResponseMessage response, CancellationToken token)
    {
        response.EnsureSuccessStatusCode();
        var xml = await QtCompanionIdentity.ReadXmlBodyAsync(response, token).ConfigureAwait(false);
        GameStreamHttpClient.EnsureXmlStatusOk(xml);
        return xml;
    }

    private static bool IsPendingCancel(string xml)
    {
        try
        {
            var root = XDocument.Parse(xml).Root;
            return root?.Name == "root" && (string?)root.Attribute("status_code") == "503" &&
                   root.Element("cancel")?.Value == "0" && root.Element("cancelpending")?.Value == "1";
        }
        catch (XmlException) { return false; }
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
