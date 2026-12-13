using System.Globalization;
using System.Net;
using System.Net.Sockets;
using System.Xml;
using System.Xml.Linq;

namespace PiuLink.Mac;

internal enum MacHostLocalConnection
{
    Ready,
    NotRunning,
    Refused,
    TimedOut,
    InvalidResponse,
    WrongIdentity,
    Unreachable,
    HostChanged,
    StatusUnavailable
}

internal sealed record MacHostLocalDiagnostics(MacHostLocalConnection Connection, bool IsAvailable, bool IsRunning,
    bool? AdminReady = null, int? ActiveDisplays = null, bool? FileTransferReady = null, bool? InputAllowed = null,
    bool? Hevc = null, bool? Discovery = null, bool? CompanionReady = null, bool? DeviceAccess = null,
    bool? ScreenCaptureAllowed = null);

internal static class MacHostLocalProbe
{
    private const int MaximumBody = 16 * 1024;
    private static readonly HttpRequestOptionsKey<IPAddress> TargetIpKey = new("MacHostLocalProbe.TargetIp");
    private static readonly HttpClient Http = new(new SocketsHttpHandler
    {
        AllowAutoRedirect = false,
        UseProxy = false,
        MaxResponseHeadersLength = 8,
        ConnectCallback = async (context, cancellationToken) =>
        {
            if (context.InitialRequestMessage.Options.TryGetValue(TargetIpKey, out var literalIp))
            {
                var socket = new Socket(literalIp.AddressFamily, SocketType.Stream, ProtocolType.Tcp) { NoDelay = true };
                try
                {
                    await socket.ConnectAsync(new IPEndPoint(literalIp, context.DnsEndPoint.Port), cancellationToken)
                        .ConfigureAwait(false);
                    return new NetworkStream(socket, ownsSocket: true);
                }
                catch
                {
                    socket.Dispose();
                    throw;
                }
            }
            var defaultSocket = new Socket(SocketType.Stream, ProtocolType.Tcp) { NoDelay = true };
            try
            {
                await defaultSocket.ConnectAsync(context.DnsEndPoint, cancellationToken).ConfigureAwait(false);
                return new NetworkStream(defaultSocket, ownsSocket: true);
            }
            catch
            {
                defaultSocket.Dispose();
                throw;
            }
        }
    }) { Timeout = Timeout.InfiniteTimeSpan };

    internal static Task<MacHostLocalConnection> CheckAsync(int port, Guid? expectedHost,
        CancellationToken token, TimeSpan? timeout = null) =>
        CheckAsync("127.0.0.1", port, expectedHost, token, timeout);

    internal static async Task<MacHostLocalConnection> CheckAsync(string host, int port, Guid? expectedHost,
        CancellationToken token, TimeSpan? timeout = null) =>
        (await CheckWithCompanionPortAsync(host, port, expectedHost, token, timeout).ConfigureAwait(false)).Connection;

    internal static async Task<(MacHostLocalConnection Connection, int? CompanionPort)> CheckWithCompanionPortAsync(
        string host, int port, Guid? expectedHost, CancellationToken token, TimeSpan? timeout = null)
    {
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(timeout ?? TimeSpan.FromSeconds(3));
        Uri uri;
        IPAddress? literalIp = null;
        try
        {
            string trimmed = host.Trim();
            string bare = trimmed.StartsWith('[') && trimmed.EndsWith(']') ? trimmed[1..^1] : trimmed;
            if (IPAddress.TryParse(bare, out var parsed))
            {
                literalIp = parsed;
                string uriHost = parsed.AddressFamily == AddressFamily.InterNetworkV6
                    ? new IPAddress(parsed.GetAddressBytes()).ToString()
                    : parsed.ToString();
                uri = new UriBuilder("http", uriHost, port, "/serverinfo").Uri;
            }
            else
            {
                uri = new UriBuilder("http", trimmed, port, "/serverinfo").Uri;
            }
        }
        catch (Exception error) when (error is UriFormatException or ArgumentOutOfRangeException)
        {
            return (MacHostLocalConnection.Unreachable, null);
        }
        using var request = new HttpRequestMessage(HttpMethod.Get, uri);
        if (literalIp is not null) request.Options.Set(TargetIpKey, literalIp);
        request.Headers.ConnectionClose = true;
        try
        {
            using var response = await Http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, deadline.Token)
                .ConfigureAwait(false);
            if (response.StatusCode != HttpStatusCode.OK || response.Content.Headers.ContentLength > MaximumBody)
                return (MacHostLocalConnection.InvalidResponse, null);
            await using var input = await response.Content.ReadAsStreamAsync(deadline.Token).ConfigureAwait(false);
            var bytes = new byte[MaximumBody + 1];
            int total = 0;
            while (total < bytes.Length)
            {
                int count = await input.ReadAsync(bytes.AsMemory(total), deadline.Token).ConfigureAwait(false);
                if (count == 0) break;
                total += count;
            }
            if (total > MaximumBody) return (MacHostLocalConnection.InvalidResponse, null);
            using var body = new MemoryStream(bytes, 0, total, writable: false);
            using var reader = XmlReader.Create(body, new XmlReaderSettings
            {
                DtdProcessing = DtdProcessing.Prohibit,
                XmlResolver = null,
                MaxCharactersInDocument = MaximumBody
            });
            var root = XDocument.Load(reader).Root;
            if (root?.Name != "root" || (string?)root.Attribute("status_code") != "200" ||
                !TrySingleValue(root, "uniqueid", out var advertised) || advertised.Length is not (32 or 36) ||
                !Guid.TryParseExact(advertised, advertised.Length == 32 ? "N" : "D", out var responseId) || responseId == Guid.Empty ||
                !TrySingleValue(root, "currentgame", out var application) ||
                !int.TryParse(application, NumberStyles.None, CultureInfo.InvariantCulture, out _))
                return (MacHostLocalConnection.InvalidResponse, null);
            int? companionPort = TrySingleValue(root, "PiuLinkCompanionPort", out var companionValue) &&
                int.TryParse(companionValue, NumberStyles.None, CultureInfo.InvariantCulture, out int parsedCompanion) &&
                parsedCompanion is >= 1 and <= 65535
                ? parsedCompanion
                : null;
            if (expectedHost is null || expectedHost == Guid.Empty)
                return (MacHostLocalConnection.StatusUnavailable, companionPort);
            return (responseId == expectedHost ? MacHostLocalConnection.Ready : MacHostLocalConnection.WrongIdentity, companionPort);
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { return (MacHostLocalConnection.TimedOut, null); }
        catch (HttpRequestException error) when (error.InnerException is SocketException { SocketErrorCode: SocketError.ConnectionRefused })
        { return (MacHostLocalConnection.Refused, null); }
        catch (HttpRequestException error) when (error.InnerException is SocketException { SocketErrorCode: SocketError.TimedOut })
        { return (MacHostLocalConnection.TimedOut, null); }
        catch (HttpRequestException error) when (error.HttpRequestError is HttpRequestError.InvalidResponse or
            HttpRequestError.ConfigurationLimitExceeded or HttpRequestError.ResponseEnded)
        { return (MacHostLocalConnection.InvalidResponse, null); }
        catch (HttpIOException error) when (error.HttpRequestError is HttpRequestError.InvalidResponse or
            HttpRequestError.ConfigurationLimitExceeded or HttpRequestError.ResponseEnded)
        { return (MacHostLocalConnection.InvalidResponse, null); }
        catch (XmlException) { return (MacHostLocalConnection.InvalidResponse, null); }
        catch (Exception error) when (error is HttpRequestException or IOException)
        { return (MacHostLocalConnection.Unreachable, null); }
    }

    private static bool TrySingleValue(XElement root, XName name, out string value)
    {
        using var elements = root.Elements(name).GetEnumerator();
        if (elements.MoveNext())
        {
            var field = elements.Current;
            if (!field.HasElements && !elements.MoveNext())
            {
                value = field.Value;
                return true;
            }
        }
        value = string.Empty;
        return false;
    }
}
