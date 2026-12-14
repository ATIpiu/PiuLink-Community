using System.Net;
using System.Net.Http;
using System.Net.Security;
using System.Net.Sockets;
using System.Reflection;
using System.Security.Authentication;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using PiuLink.Host.Core.Sunshine;
using PiuLink.Host.Services;

internal static class RemoteTerminalTests
{
    private static readonly X509Certificate2 ServerCertificate = CompanionContractTests.Certificate("TermHost");
    private static readonly X509Certificate2 ClientCertificate = CompanionContractTests.Certificate("TermClient");

    public static async Task Run()
    {
        await TestFramingAndRingBufferAsync();
        await TestLoopbackCompanionTerminalE2EAsync();
    }

    private static async Task TestFramingAndRingBufferAsync()
    {
        using var ms = new MemoryStream();
        await TerminalProtocol.WriteFrameAsync(ms, TerminalProtocol.FrameInput, Encoding.UTF8.GetBytes("hello"));
        await TerminalProtocol.WriteFrameAsync(ms, TerminalProtocol.FrameResize, TerminalProtocol.EncodeResizePayload(132, 43));
        await TerminalProtocol.WriteFrameAsync(ms, TerminalProtocol.FramePing, ReadOnlyMemory<byte>.Empty);
        await TerminalProtocol.WriteFrameAsync(ms, TerminalProtocol.FrameExit, TerminalProtocol.EncodeExitPayload(42));
        ms.Position = 0;

        var f1 = await TerminalProtocol.ReadFrameAsync(ms, CancellationToken.None);
        if (f1 is null || f1.Value.Type != TerminalProtocol.FrameInput || Encoding.UTF8.GetString(f1.Value.Payload) != "hello")
            throw new Exception("Input frame round-trip failed.");

        var f2 = await TerminalProtocol.ReadFrameAsync(ms, CancellationToken.None);
        if (f2 is null || f2.Value.Type != TerminalProtocol.FrameResize ||
            !TerminalProtocol.TryDecodeResizePayload(f2.Value.Payload, out var cols, out var rows) ||
            cols != 132 || rows != 43)
            throw new Exception("Resize frame round-trip failed.");

        var f3 = await TerminalProtocol.ReadFrameAsync(ms, CancellationToken.None);
        if (f3 is null || f3.Value.Type != TerminalProtocol.FramePing || f3.Value.Payload.Length != 0)
            throw new Exception("Ping frame round-trip failed.");

        var f4 = await TerminalProtocol.ReadFrameAsync(ms, CancellationToken.None);
        if (f4 is null || f4.Value.Type != TerminalProtocol.FrameExit ||
            !TerminalProtocol.TryDecodeExitPayload(f4.Value.Payload, out var exitCode) || exitCode != 42)
            throw new Exception("Exit frame round-trip failed.");

        var eof = await TerminalProtocol.ReadFrameAsync(ms, CancellationToken.None);
        if (eof is not null) throw new Exception("Expected EOF after last frame.");

        var ring = new RemoteTerminalManager.TerminalRingBuffer(16);
        ring.Append(Encoding.ASCII.GetBytes("0123456789"));
        ring.Append(Encoding.ASCII.GetBytes("ABCDEFGHIJ"));
        var snap = Encoding.ASCII.GetString(ring.Snapshot());
        if (snap != "456789ABCDEFGHIJ") throw new Exception($"Ring buffer wrap mismatch: '{snap}'");
        var tail = Encoding.ASCII.GetString(ring.Snapshot(6));
        if (tail != "EFGHIJ") throw new Exception($"Ring buffer tail mismatch: '{tail}'");

        Console.WriteLine("PASS: terminal binary framing (Output/Input/Resize/Ping/Exit) and ring buffer wrap/tail.");
    }

    private static async Task TestLoopbackCompanionTerminalE2EAsync()
    {
        var tempDir = Path.Combine(Path.GetTempPath(), "piulink-term-test-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tempDir);
        try
        {
            using var manager = new RemoteTerminalManager(tempDir);
            string? launchedPipe = null;
            string? launchedToken = null;
            manager.LaunchLocalWindowOverride = (_, pipeName, token) =>
            {
                launchedPipe = pipeName;
                launchedToken = token;
                return true;
            };

            using var server = new DisplayCompanionServer(
                _ => Task.FromResult<SunshineDisplayState?>(null),
                (_, _, _, _, _) => Task.FromResult(false))
            {
                TerminalManager = manager
            };

            // 1. Unauthenticated HTTP must be rejected with 403.
            var unauth = await RequestJsonAsync(server, "GET", "/v1/terminal/sessions", null, secure: false);
            if (unauth.Code != 403 || unauth.Body["error"]?.GetValue<string>() != "paired_tls_required")
                throw new Exception($"Unauthenticated /v1/terminal/sessions returned {unauth.Code}.");

            // 2. Authenticated GET /v1/terminal/sessions.
            var list1 = await RequestJsonAsync(server, "GET", "/v1/terminal/sessions", null);
            if (list1.Code != 200 ||
                list1.Body["protocolVersion"]?.GetValue<int>() != 1 ||
                list1.Body["platform"]?.GetValue<string>() != "windows" ||
                list1.Body["supportsAdmin"]?.GetValue<bool>() != true)
                throw new Exception("GET /v1/terminal/sessions contract mismatch.");

            // 3. Create real ConPTY session (cmd for fast deterministic startup).
            var created = await RequestJsonAsync(server, "POST", "/v1/terminal/sessions",
                "{\"mode\":\"standard\",\"shell\":\"cmd\",\"title\":\"Test Session\",\"cols\":100,\"rows\":30,\"openLocalWindow\":false}");
            if (created.Code != 201)
                throw new Exception($"POST /v1/terminal/sessions failed with {created.Code}: {created.Body}");
            var sessionId = created.Body["id"]?.GetValue<string>() ?? throw new Exception("Missing session id");
            var shortId = created.Body["shortId"]?.GetValue<string>() ?? throw new Exception("Missing shortId");
            if (created.Body["status"]?.GetValue<string>() != "live" ||
                created.Body["mode"]?.GetValue<string>() != "standard" ||
                created.Body["shell"]?.GetValue<string>() != "cmd" ||
                (created.Body["pid"]?.GetValue<int>() ?? 0) <= 0)
                throw new Exception($"Unexpected created session info: {created.Body}");

            // 4. Open local window endpoint.
            var winResp = await RequestJsonAsync(server, "POST", $"/v1/terminal/sessions/{sessionId}/window", "{}");
            if (winResp.Code != 200 || winResp.Body["ok"]?.GetValue<bool>() != true ||
                string.IsNullOrWhiteSpace(launchedPipe) || string.IsNullOrWhiteSpace(launchedToken))
                throw new Exception($"POST /window failed: {winResp.Code} {winResp.Body}");

            // 5. Attach #1 over paired mTLS Upgrade: piulink-terminal-v1, send Ping, Resize, and `echo PIULINK_TERM_OK`.
            using (var attach1 = await AttachAsync(server, sessionId, 100, 30))
            {
                await TerminalProtocol.WriteFrameAsync(attach1.Stream, TerminalProtocol.FramePing, ReadOnlyMemory<byte>.Empty);
                await TerminalProtocol.WriteFrameAsync(attach1.Stream, TerminalProtocol.FrameResize, TerminalProtocol.EncodeResizePayload(110, 35));
                await TerminalProtocol.WriteFrameAsync(attach1.Stream, TerminalProtocol.FrameInput, Encoding.UTF8.GetBytes("echo PIULINK_TERM_OK\r\n"));

                var sawPong = false;
                var output = new StringBuilder();
                using var readCts = new CancellationTokenSource(TimeSpan.FromSeconds(10));
                while (!readCts.IsCancellationRequested && (!sawPong || !output.ToString().Contains("PIULINK_TERM_OK", StringComparison.Ordinal)))
                {
                    var frame = await TerminalProtocol.ReadFrameAsync(attach1.Stream, readCts.Token);
                    if (frame is null) break;
                    if (frame.Value.Type == TerminalProtocol.FramePong) sawPong = true;
                    else if (frame.Value.Type == TerminalProtocol.FrameOutput)
                        output.Append(Encoding.UTF8.GetString(frame.Value.Payload));
                }
                if (!sawPong) throw new Exception("Did not receive Pong frame in response to Ping.");
                if (!output.ToString().Contains("PIULINK_TERM_OK", StringComparison.Ordinal))
                    throw new Exception($"Did not observe PIULINK_TERM_OK in ConPTY output: '{output}'");
            }

            // Brief pause to ensure detach cleans up while session stays live.
            await Task.Delay(150);
            var afterDetach = manager.GetSessionInfo(sessionId);
            if (afterDetach is null || afterDetach.Status != "live")
                throw new Exception("Session should remain live after client detaches.");

            // 6. Re-attach #2 and verify scrollback replay immediately contains PIULINK_TERM_OK.
            using (var attach2 = await AttachAsync(server, sessionId, 110, 35))
            {
                var replay = new StringBuilder();
                using var replayCts = new CancellationTokenSource(TimeSpan.FromSeconds(5));
                while (!replayCts.IsCancellationRequested && !replay.ToString().Contains("PIULINK_TERM_OK", StringComparison.Ordinal))
                {
                    var frame = await TerminalProtocol.ReadFrameAsync(attach2.Stream, replayCts.Token);
                    if (frame is null) break;
                    if (frame.Value.Type == TerminalProtocol.FrameOutput)
                        replay.Append(Encoding.UTF8.GetString(frame.Value.Payload));
                }
                if (!replay.ToString().Contains("PIULINK_TERM_OK", StringComparison.Ordinal))
                    throw new Exception($"Re-attach scrollback replay did not contain PIULINK_TERM_OK: '{replay}'");
            }

            // 7. Transcript endpoint.
            var transcriptResp = await RequestJsonAsync(server, "GET", $"/v1/terminal/sessions/{sessionId}/transcript", null);
            if (transcriptResp.Code != 200 || transcriptResp.Body["shortId"]?.GetValue<string>() != shortId)
                throw new Exception($"GET /transcript failed: {transcriptResp.Code}");
            var decodedTranscript = Encoding.UTF8.GetString(Convert.FromBase64String(transcriptResp.Body["transcriptBase64"]!.GetValue<string>()));
            if (!decodedTranscript.Contains("PIULINK_TERM_OK", StringComparison.Ordinal))
                throw new Exception("Transcript did not contain PIULINK_TERM_OK.");

            // 8. Terminate session (keep history).
            var termResp = await RequestJsonAsync(server, "DELETE", $"/v1/terminal/sessions/{sessionId}", null);
            if (termResp.Code != 200 || termResp.Body["ok"]?.GetValue<bool>() != true)
                throw new Exception($"DELETE session failed: {termResp.Code}");

            // Wait up to 3s for exit transition to complete.
            var deadline = DateTime.UtcNow.AddSeconds(3);
            while (DateTime.UtcNow < deadline && manager.GetSessionInfo(sessionId)?.Status == "live")
                await Task.Delay(50);

            var exitedInfo = manager.GetSessionInfo(sessionId);
            if (exitedInfo is null || exitedInfo.Status != "exited")
                throw new Exception("Terminated session did not transition to exited history.");

            // 9. Verify history persistence & live->exited recovery on fresh RemoteTerminalManager startup.
            var syntheticLive = exitedInfo with { Id = "stale-live-session", ShortId = "STALE1", Status = "live", Pid = 99999 };
            var indexPath = Path.Combine(tempDir, "sessions.json");
            var persisted = new[] { exitedInfo, syntheticLive };
            File.WriteAllText(indexPath, JsonSerializer.Serialize(persisted, TerminalProtocol.JsonOptions));

            using (var reloaded = new RemoteTerminalManager(tempDir))
            {
                var reloadedSession = reloaded.GetSessionInfo(sessionId);
                var recoveredStale = reloaded.GetSessionInfo("stale-live-session");
                if (reloadedSession is null || reloadedSession.Status != "exited")
                    throw new Exception("Persisted session was not reloaded.");
                if (recoveredStale is null || recoveredStale.Status != "exited" || recoveredStale.Pid is not null)
                    throw new Exception("Previously live session was not marked exited on startup.");
                var reloadedTranscript = reloaded.GetTranscript(sessionId);
                if (reloadedTranscript is null ||
                    !Encoding.UTF8.GetString(Convert.FromBase64String(reloadedTranscript.TranscriptBase64)).Contains("PIULINK_TERM_OK", StringComparison.Ordinal))
                    throw new Exception("Persisted transcript log was not reloaded.");
            }

            // 10. Remove history via DELETE ?removeHistory=true.
            var removeResp = await RequestJsonAsync(server, "DELETE", $"/v1/terminal/sessions/{sessionId}?removeHistory=true", null);
            if (removeResp.Code != 200 || manager.GetSessionInfo(sessionId) is not null)
                throw new Exception("DELETE ?removeHistory=true did not remove exited session.");

            Console.WriteLine("PASS: loopback mTLS Remote Terminal E2E (ConPTY, echo, detach/re-attach scrollback, transcript, history persistence, terminate & delete).");
        }
        finally
        {
            try { Directory.Delete(tempDir, recursive: true); } catch { }
        }
    }

    private sealed class AttachedConnection : IDisposable
    {
        private readonly TcpListener _listener;
        private readonly TcpClient _client;
        private readonly Task _serverTask;
        public SslStream Stream { get; }

        public AttachedConnection(TcpListener listener, TcpClient client, SslStream stream, Task serverTask)
        {
            _listener = listener;
            _client = client;
            Stream = stream;
            _serverTask = serverTask;
        }

        public void Dispose()
        {
            try { Stream.Dispose(); } catch { }
            try { _client.Dispose(); } catch { }
            try { _serverTask.Wait(TimeSpan.FromSeconds(2)); } catch { }
            try { _listener.Stop(); } catch { }
        }
    }

    private static async Task<AttachedConnection> AttachAsync(DisplayCompanionServer server, string sessionId, int cols, int rows)
    {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        var port = ((IPEndPoint)listener.LocalEndpoint).Port;
        var client = new TcpClient();
        var connectTask = client.ConnectAsync(IPAddress.Loopback, port);
        var accepted = await listener.AcceptTcpClientAsync();
        await connectTask;

        server.LoadTlsCertificate = () => new X509Certificate2(ServerCertificate.Export(X509ContentType.Pkcs12));
        server.AuthenticatePeer = peer => peer != null && peer.GetRawCertData().AsSpan().SequenceEqual(ClientCertificate.RawData);

        var handleMethod = typeof(DisplayCompanionServer).GetMethod("HandleAsync", BindingFlags.Instance | BindingFlags.NonPublic)!;
        var serverTask = (Task)handleMethod.Invoke(server, [accepted, CancellationToken.None])!;

        var ssl = new SslStream(client.GetStream(), false, (_, peer, _, _) =>
            peer != null && peer.GetRawCertData().AsSpan().SequenceEqual(ServerCertificate.RawData));
        await ssl.AuthenticateAsClientAsync(new SslClientAuthenticationOptions
        {
            TargetHost = "localhost",
            ClientCertificates = new X509CertificateCollection { ClientCertificate },
            EnabledSslProtocols = SslProtocols.Tls12 | SslProtocols.Tls13,
            CertificateRevocationCheckMode = X509RevocationMode.NoCheck
        });

        var req = Encoding.ASCII.GetBytes(
            $"GET /v1/terminal/sessions/{sessionId}/attach?cols={cols}&rows={rows} HTTP/1.1\r\n" +
            $"Host: localhost:{port}\r\n" +
            "Connection: Upgrade\r\n" +
            "Upgrade: piulink-terminal-v1\r\n\r\n");
        await ssl.WriteAsync(req);
        await ssl.FlushAsync();

        var headerBuf = new List<byte>();
        var single = new byte[1];
        while (true)
        {
            await ssl.ReadExactlyAsync(single);
            headerBuf.Add(single[0]);
            var n = headerBuf.Count;
            if (n >= 4 && headerBuf[n - 4] == 13 && headerBuf[n - 3] == 10 && headerBuf[n - 2] == 13 && headerBuf[n - 1] == 10)
                break;
        }
        var headerText = Encoding.ASCII.GetString(headerBuf.ToArray());
        if (!headerText.StartsWith("HTTP/1.1 101 ", StringComparison.Ordinal) ||
            !headerText.Contains("Upgrade: piulink-terminal-v1", StringComparison.OrdinalIgnoreCase))
        {
            throw new Exception($"Expected 101 Switching Protocols, got: {headerText}");
        }

        return new AttachedConnection(listener, client, ssl, serverTask);
    }

    private static async Task<(int Code, JsonObject Body)> RequestJsonAsync(
        DisplayCompanionServer server,
        string method,
        string path,
        string? body,
        bool secure = true)
    {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        try
        {
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            using var client = new HttpClient(new SocketsHttpHandler
            {
                UseProxy = false,
                SslOptions = new SslClientAuthenticationOptions
                {
                    ClientCertificates = new X509CertificateCollection { ClientCertificate },
                    CertificateRevocationCheckMode = X509RevocationMode.NoCheck,
                    RemoteCertificateValidationCallback = (_, peer, _, _) => peer != null &&
                        peer.GetRawCertData().AsSpan().SequenceEqual(ServerCertificate.RawData)
                }
            });
            var scheme = secure ? "https" : "http";
            using var request = new HttpRequestMessage(new HttpMethod(method), $"{scheme}://{listener.LocalEndpoint}{path}");
            if (body != null) request.Content = new StringContent(body, Encoding.UTF8, "application/json");
            var responseTask = client.SendAsync(request, timeout.Token);
            var accepted = await listener.AcceptTcpClientAsync(timeout.Token);
            server.LoadTlsCertificate = () => new X509Certificate2(ServerCertificate.Export(X509ContentType.Pkcs12));
            server.AuthenticatePeer = peer => peer != null && peer.GetRawCertData().AsSpan().SequenceEqual(ClientCertificate.RawData);
            var handling = (Task)typeof(DisplayCompanionServer).GetMethod("HandleAsync", BindingFlags.Instance | BindingFlags.NonPublic)!
                .Invoke(server, [accepted, timeout.Token])!;
            await Task.WhenAll(handling, responseTask);
            using var response = await responseTask;
            var text = await response.Content.ReadAsStringAsync(timeout.Token);
            return ((int)response.StatusCode, JsonNode.Parse(text)!.AsObject());
        }
        finally
        {
            listener.Stop();
        }
    }
}
