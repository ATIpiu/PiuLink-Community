using System.Net;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json;
using PiuLink.Client.Core.Streaming;

namespace PiuLink.Client.Core.Networking;

public sealed class HostTerminalClient : IDisposable
{
    public const int CompanionPort = 48011;
    public const string UpgradeProtocol = "piulink-terminal-v1";

    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    private readonly HttpClient? _injectedHttp;
    private readonly Func<HostEndpoint, CancellationToken, Task<(Stream Stream, IDisposable? Owner)>>? _upgradeTransportFactory;

    public HostTerminalClient(
        HttpClient? http = null,
        Func<HostEndpoint, CancellationToken, Task<(Stream Stream, IDisposable? Owner)>>? upgradeTransportFactory = null)
    {
        _injectedHttp = http;
        _upgradeTransportFactory = upgradeTransportFactory;
    }

    public async Task<TerminalSessionListResponse> ListSessionsAsync(HostEndpoint endpoint, CancellationToken token = default)
    {
        using var owned = _injectedHttp is null ? await QtCompanionIdentity.CreateClientAsync(endpoint, token).ConfigureAwait(false) : null;
        var client = _injectedHttp ?? owned!;
        using var response = await client.GetAsync(
            BuildUri(endpoint, "/v1/terminal/sessions"),
            HttpCompletionOption.ResponseHeadersRead,
            token).ConfigureAwait(false);
        await EnsureSuccessAsync(response, token).ConfigureAwait(false);
        var body = await ReadBoundedAsync(response, 512 * 1024, token).ConfigureAwait(false);
        var list = JsonSerializer.Deserialize<TerminalSessionListResponse>(body, Json)
            ?? throw new IOException("Host 返回了空的终端会话列表。");
        return list with { Sessions = list.Sessions ?? [] };
    }

    public async Task<TerminalSessionInfo> CreateSessionAsync(
        HostEndpoint endpoint,
        CreateTerminalSessionRequest? request = null,
        CancellationToken token = default)
    {
        request ??= new CreateTerminalSessionRequest();
        using var owned = _injectedHttp is null ? await QtCompanionIdentity.CreateClientAsync(endpoint, token).ConfigureAwait(false) : null;
        var client = _injectedHttp ?? owned!;
        var payload = JsonSerializer.Serialize(request, Json);
        using var message = new HttpRequestMessage(HttpMethod.Post, BuildUri(endpoint, "/v1/terminal/sessions"))
        {
            Content = new StringContent(payload, Encoding.UTF8, "application/json")
        };
        using var response = await client.SendAsync(message, HttpCompletionOption.ResponseHeadersRead, token).ConfigureAwait(false);
        await EnsureSuccessAsync(response, token).ConfigureAwait(false);
        var body = await ReadBoundedAsync(response, 128 * 1024, token).ConfigureAwait(false);
        return JsonSerializer.Deserialize<TerminalSessionInfo>(body, Json)
            ?? throw new IOException("Host 返回了空的终端会话信息。");
    }

    public async Task<TerminalTranscriptResponse> GetTranscriptAsync(
        HostEndpoint endpoint,
        string sessionId,
        CancellationToken token = default)
    {
        ValidateSessionId(sessionId);
        using var owned = _injectedHttp is null ? await QtCompanionIdentity.CreateClientAsync(endpoint, token).ConfigureAwait(false) : null;
        var client = _injectedHttp ?? owned!;
        using var response = await client.GetAsync(
            BuildUri(endpoint, $"/v1/terminal/sessions/{Uri.EscapeDataString(sessionId)}/transcript"),
            HttpCompletionOption.ResponseHeadersRead,
            token).ConfigureAwait(false);
        await EnsureSuccessAsync(response, token).ConfigureAwait(false);
        var body = await ReadBoundedAsync(response, 4 * 1024 * 1024, token).ConfigureAwait(false);
        return JsonSerializer.Deserialize<TerminalTranscriptResponse>(body, Json)
            ?? throw new IOException("Host 返回了空的终端历史记录。");
    }

    public async Task<TerminalWindowResponse> OpenLocalWindowAsync(
        HostEndpoint endpoint,
        string sessionId,
        CancellationToken token = default)
    {
        ValidateSessionId(sessionId);
        using var owned = _injectedHttp is null ? await QtCompanionIdentity.CreateClientAsync(endpoint, token).ConfigureAwait(false) : null;
        var client = _injectedHttp ?? owned!;
        using var message = new HttpRequestMessage(
            HttpMethod.Post,
            BuildUri(endpoint, $"/v1/terminal/sessions/{Uri.EscapeDataString(sessionId)}/window"));
        using var response = await client.SendAsync(message, HttpCompletionOption.ResponseHeadersRead, token).ConfigureAwait(false);
        await EnsureSuccessAsync(response, token).ConfigureAwait(false);
        var body = await ReadBoundedAsync(response, 16 * 1024, token).ConfigureAwait(false);
        return JsonSerializer.Deserialize<TerminalWindowResponse>(body, Json)
            ?? throw new IOException("Host 返回了空的本地窗口响应。");
    }

    public async Task<TerminalOkResponse> DeleteSessionAsync(
        HostEndpoint endpoint,
        string sessionId,
        bool removeHistory = false,
        CancellationToken token = default)
    {
        ValidateSessionId(sessionId);
        using var owned = _injectedHttp is null ? await QtCompanionIdentity.CreateClientAsync(endpoint, token).ConfigureAwait(false) : null;
        var client = _injectedHttp ?? owned!;
        var query = removeHistory ? "removeHistory=true" : "removeHistory=false";
        using var response = await client.DeleteAsync(
            BuildUri(endpoint, $"/v1/terminal/sessions/{Uri.EscapeDataString(sessionId)}", query),
            token).ConfigureAwait(false);
        await EnsureSuccessAsync(response, token).ConfigureAwait(false);
        var body = await ReadBoundedAsync(response, 16 * 1024, token).ConfigureAwait(false);
        return JsonSerializer.Deserialize<TerminalOkResponse>(body, Json)
            ?? new TerminalOkResponse(true);
    }

    public async Task<RemoteTerminalStream> AttachAsync(
        HostEndpoint endpoint,
        string sessionId,
        int cols = 120,
        int rows = 30,
        CancellationToken token = default)
    {
        ValidateSessionId(sessionId);
        var clampedCols = Math.Clamp(cols, 1, ushort.MaxValue);
        var clampedRows = Math.Clamp(rows, 1, ushort.MaxValue);

        Stream? transport = null;
        IDisposable? owner = null;
        try
        {
            if (_upgradeTransportFactory is not null)
            {
                (transport, owner) = await _upgradeTransportFactory(endpoint, token).ConfigureAwait(false);
            }
            else
            {
                var paired = await QtCompanionIdentity.ConnectCompanionSslAsync(endpoint, token, CompanionPort).ConfigureAwait(false);
                transport = paired.Stream;
                owner = paired;
            }

            var hostHeader = FormatHostHeader(endpoint.Host, CompanionPort);
            var path = $"/v1/terminal/sessions/{Uri.EscapeDataString(sessionId)}/attach?cols={clampedCols}&rows={clampedRows}";
            var requestText =
                $"GET {path} HTTP/1.1\r\n" +
                $"Host: {hostHeader}\r\n" +
                $"Connection: Upgrade\r\n" +
                $"Upgrade: {UpgradeProtocol}\r\n" +
                "\r\n";

            var requestBytes = Encoding.ASCII.GetBytes(requestText);
            await transport.WriteAsync(requestBytes, token).ConfigureAwait(false);
            await transport.FlushAsync(token).ConfigureAwait(false);

            var headerText = await ReadHttpHeadersAsync(transport, token).ConfigureAwait(false);
            var (statusCode, headers) = ParseHttpHeaders(headerText);
            if (statusCode != HttpStatusCode.SwitchingProtocols)
            {
                string? errorBody = null;
                if (headers.TryGetValue("Content-Length", out var lengthText) &&
                    int.TryParse(lengthText, out var contentLength) &&
                    contentLength > 0 && contentLength <= 16 * 1024)
                {
                    var bodyBytes = new byte[contentLength];
                    var offset = 0;
                    while (offset < contentLength)
                    {
                        var read = await transport.ReadAsync(bodyBytes.AsMemory(offset, contentLength - offset), token).ConfigureAwait(false);
                        if (read == 0) break;
                        offset += read;
                    }
                    errorBody = Encoding.UTF8.GetString(bodyBytes, 0, offset);
                }

                throw CreateTerminalException(statusCode, errorBody);
            }

            var result = new RemoteTerminalStream(transport, owner, sessionId);
            transport = null;
            owner = null;
            return result;
        }
        finally
        {
            if (owner is not null)
                owner.Dispose();
            else
                transport?.Dispose();
        }
    }

    public void Dispose()
    {
        // Injected HttpClient is owned by the caller; paired HttpClients are short-lived per call.
    }

    private static Uri BuildUri(HostEndpoint endpoint, string path, string? query = null)
    {
        var builder = new UriBuilder("https", endpoint.Host, CompanionPort, path);
        if (!string.IsNullOrEmpty(query))
            builder.Query = query;
        return builder.Uri;
    }

    private static string FormatHostHeader(string host, int port) =>
        host.Contains(':', StringComparison.Ordinal) && !host.StartsWith('[')
            ? $"[{host}]:{port}"
            : $"{host}:{port}";

    private static void ValidateSessionId(string sessionId)
    {
        if (string.IsNullOrWhiteSpace(sessionId))
            throw new ArgumentException("Session ID must not be empty.", nameof(sessionId));
    }

    private static async Task EnsureSuccessAsync(HttpResponseMessage response, CancellationToken token)
    {
        if (response.IsSuccessStatusCode)
            return;

        string? body = null;
        try
        {
            body = await ReadBoundedAsync(response, 16 * 1024, token).ConfigureAwait(false);
        }
        catch (IOException)
        {
            // Ignore body read failure when already failing with HTTP error.
        }

        throw CreateTerminalException(response.StatusCode, body);
    }

    internal static HostTerminalException CreateTerminalException(HttpStatusCode statusCode, string? responseBody)
    {
        string? errorCode = null;
        string? serverMessage = null;
        if (!string.IsNullOrWhiteSpace(responseBody))
        {
            try
            {
                var parsed = JsonSerializer.Deserialize<TerminalErrorResponse>(responseBody, Json);
                errorCode = parsed?.Error;
                serverMessage = parsed?.Message;
            }
            catch (JsonException)
            {
                // Response was not JSON; fall through to default message.
            }
        }

        var message = !string.IsNullOrWhiteSpace(serverMessage)
            ? serverMessage
            : errorCode switch
            {
                "admin_elevation_denied" => "远端主机拒绝了管理员提权请求（UAC 被取消或无管理员权限）。",
                "session_not_found" => "远程终端会话不存在或已被移除。",
                "session_exited" => "远程终端会话已结束，无法继续附加。",
                _ => statusCode switch
                {
                    HttpStatusCode.Unauthorized or HttpStatusCode.Forbidden => "Host 拒绝了设备身份或权限请求，请检查配对与权限状态。",
                    HttpStatusCode.NotFound => "Host 未提供远程终端功能或会话不存在，请检查 Host 版本。",
                    HttpStatusCode.Conflict => "远程终端会话状态冲突，请刷新后重试。",
                    HttpStatusCode.ServiceUnavailable => "Host 远程终端服务暂不可用，请稍后重试。",
                    _ => $"Host 终端请求失败（HTTP {(int)statusCode}）。"
                }
            };

        return new HostTerminalException(statusCode, errorCode, message);
    }

    private static async Task<string> ReadBoundedAsync(HttpResponseMessage response, int maximum, CancellationToken token)
    {
        await using var stream = await response.Content.ReadAsStreamAsync(token).ConfigureAwait(false);
        using var output = new MemoryStream();
        var buffer = new byte[4096];
        int count;
        while ((count = await stream.ReadAsync(buffer, token).ConfigureAwait(false)) > 0)
        {
            if (output.Length + count > maximum)
                throw new IOException("Host 终端响应过大。");
            output.Write(buffer, 0, count);
        }

        return Encoding.UTF8.GetString(output.ToArray());
    }

    private static async Task<string> ReadHttpHeadersAsync(Stream stream, CancellationToken token)
    {
        const int maxHeaderBytes = 16 * 1024;
        var bytes = new List<byte>(256);
        var single = new byte[1];
        while (bytes.Count < maxHeaderBytes)
        {
            var read = await stream.ReadAsync(single, token).ConfigureAwait(false);
            if (read == 0)
                throw new EndOfStreamException("Host 在完成终端协议升级前关闭了连接。");
            bytes.Add(single[0]);
            var count = bytes.Count;
            if (count >= 4 &&
                bytes[count - 4] == (byte)'\r' &&
                bytes[count - 3] == (byte)'\n' &&
                bytes[count - 2] == (byte)'\r' &&
                bytes[count - 1] == (byte)'\n')
            {
                return Encoding.ASCII.GetString(bytes.ToArray());
            }
        }

        throw new IOException("Host 终端协议升级响应头过大。");
    }

    private static (HttpStatusCode StatusCode, Dictionary<string, string> Headers) ParseHttpHeaders(string headerText)
    {
        var lines = headerText.Split("\r\n", StringSplitOptions.RemoveEmptyEntries);
        if (lines.Length == 0)
            throw new IOException("Host 返回了空的终端升级响应。");

        var statusParts = lines[0].Split(' ', 3, StringSplitOptions.RemoveEmptyEntries);
        if (statusParts.Length < 2 ||
            !statusParts[0].StartsWith("HTTP/", StringComparison.OrdinalIgnoreCase) ||
            !int.TryParse(statusParts[1], out var code))
        {
            throw new IOException($"Host 返回了无效的 HTTP 升级状态行：{lines[0]}");
        }

        var headers = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        for (var i = 1; i < lines.Length; i++)
        {
            var colon = lines[i].IndexOf(':');
            if (colon <= 0) continue;
            var name = lines[i][..colon].Trim();
            var value = lines[i][(colon + 1)..].Trim();
            headers[name] = value;
        }

        return ((HttpStatusCode)code, headers);
    }
}

public sealed class RemoteTerminalStream : IAsyncDisposable, IDisposable
{
    public static readonly TimeSpan DefaultPingInterval = TimeSpan.FromSeconds(15);

    private readonly Stream _transport;
    private readonly IDisposable? _owner;
    private readonly SemaphoreSlim _writeLock = new(1, 1);
    private readonly CancellationTokenSource _disposeCts = new();
    private readonly Task? _pingTask;
    private int _disposed;

    public string SessionId { get; }
    public bool IsClosed => Volatile.Read(ref _disposed) != 0;
    public DateTimeOffset? LastPongUtc { get; private set; }

    public RemoteTerminalStream(
        Stream transport,
        IDisposable? owner = null,
        string sessionId = "",
        TimeSpan? pingInterval = null)
    {
        _transport = transport ?? throw new ArgumentNullException(nameof(transport));
        _owner = owner;
        SessionId = sessionId;

        var interval = pingInterval ?? DefaultPingInterval;
        if (interval > TimeSpan.Zero && interval != Timeout.InfiniteTimeSpan)
        {
            _pingTask = RunPingLoopAsync(interval, _disposeCts.Token);
        }
    }

    public Task SendInputAsync(ReadOnlyMemory<byte> data, CancellationToken token = default) =>
        SendFrameAsync(TerminalFrameType.Input, data, token);

    public Task SendInputAsync(string utf8Text, CancellationToken token = default) =>
        SendFrameAsync(TerminalFrameType.Input, Encoding.UTF8.GetBytes(utf8Text), token);

    public Task ResizeAsync(int cols, int rows, CancellationToken token = default)
    {
        var frame = TerminalFrame.Resize(cols, rows);
        return SendFrameAsync(TerminalFrameType.Resize, frame.Payload, token);
    }

    public Task SendPingAsync(CancellationToken token = default) =>
        SendFrameAsync(TerminalFrameType.Ping, ReadOnlyMemory<byte>.Empty, token);

    public Task SendPongAsync(CancellationToken token = default) =>
        SendFrameAsync(TerminalFrameType.Pong, ReadOnlyMemory<byte>.Empty, token);

    public async IAsyncEnumerable<TerminalFrame> ReadFramesAsync(
        [EnumeratorCancellation] CancellationToken token = default,
        bool includeKeepalive = false)
    {
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(token, _disposeCts.Token);
        while (!linked.Token.IsCancellationRequested)
        {
            TerminalFrame? frame;
            try
            {
                frame = await TerminalFrameCodec.ReadFrameAsync(_transport, linked.Token).ConfigureAwait(false);
            }
            catch (OperationCanceledException) when (_disposeCts.IsCancellationRequested && !token.IsCancellationRequested)
            {
                yield break;
            }
            catch (ObjectDisposedException) when (IsClosed)
            {
                yield break;
            }

            if (frame is null)
                yield break;

            var value = frame.Value;
            if (value.Type == TerminalFrameType.Ping)
            {
                try
                {
                    await SendPongAsync(linked.Token).ConfigureAwait(false);
                }
                catch (Exception ex) when (ex is IOException or ObjectDisposedException or OperationCanceledException)
                {
                    yield break;
                }

                if (!includeKeepalive)
                    continue;
            }
            else if (value.Type == TerminalFrameType.Pong)
            {
                LastPongUtc = DateTimeOffset.UtcNow;
                if (!includeKeepalive)
                    continue;
            }

            yield return value;
        }
    }

    private async Task SendFrameAsync(TerminalFrameType type, ReadOnlyMemory<byte> payload, CancellationToken token)
    {
        ObjectDisposedException.ThrowIf(IsClosed, this);
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(token, _disposeCts.Token);
        await _writeLock.WaitAsync(linked.Token).ConfigureAwait(false);
        try
        {
            ObjectDisposedException.ThrowIf(IsClosed, this);
            await TerminalFrameCodec.WriteFrameAsync(_transport, type, payload, linked.Token).ConfigureAwait(false);
        }
        finally
        {
            _writeLock.Release();
        }
    }

    private async Task RunPingLoopAsync(TimeSpan interval, CancellationToken token)
    {
        using var timer = new PeriodicTimer(interval);
        try
        {
            while (await timer.WaitForNextTickAsync(token).ConfigureAwait(false))
            {
                await SendPingAsync(token).ConfigureAwait(false);
            }
        }
        catch (Exception ex) when (ex is OperationCanceledException or IOException or ObjectDisposedException)
        {
            // Expected on stream close or disposal.
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
            return;

        _disposeCts.Cancel();
        if (_owner is not null)
            _owner.Dispose();
        else
            _transport.Dispose();
        _disposeCts.Dispose();
        _writeLock.Dispose();
    }

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
            return;

        await _disposeCts.CancelAsync().ConfigureAwait(false);
        if (_owner is IAsyncDisposable asyncOwner)
            await asyncOwner.DisposeAsync().ConfigureAwait(false);
        else if (_owner is not null)
            _owner.Dispose();
        else
            await _transport.DisposeAsync().ConfigureAwait(false);

        if (_pingTask is not null)
        {
            try { await _pingTask.ConfigureAwait(false); }
            catch { /* already handled */ }
        }

        _disposeCts.Dispose();
        _writeLock.Dispose();
    }
}
