using System.Buffers.Binary;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using PiuLink.Client.Core.Networking;

internal static class TerminalTests
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    public static async Task RunFrameCodecTests()
    {
        var info = new TerminalSessionInfo(
            Id: "sess-001",
            ShortId: "a1b2c3",
            Title: "Admin PowerShell",
            Shell: "pwsh",
            Mode: "admin",
            Status: "live",
            Pid: 4321,
            Cols: 120,
            Rows: 35,
            CreatedAtUtc: DateTimeOffset.Parse("2026-12-14T08:00:00Z"),
            LastActiveAtUtc: DateTimeOffset.Parse("2026-12-14T08:05:00Z"),
            ExitCode: null,
            AttachedClients: 2,
            LocalWindowOpen: true,
            Preview: "PS C:\\> whoami");

        Check(info.IsAdmin && info.IsLive, "TerminalSessionInfo flags");

        var frames = new[]
        {
            TerminalFrame.Output(Encoding.UTF8.GetBytes("hello\r\n")),
            TerminalFrame.Input("ls -la\n"),
            TerminalFrame.Resize(132, 43),
            TerminalFrame.Ping(),
            TerminalFrame.Pong(),
            TerminalFrame.Exit(-1),
            TerminalFrame.Exit(0),
            TerminalFrame.Meta(info)
        };

        using var ms = new MemoryStream();
        foreach (var frame in frames)
            await TerminalFrameCodec.WriteFrameAsync(ms, frame.Type, frame.Payload);

        // Verify exact wire layout of Resize frame: [0x03][0,0,0,4][0,132][0,43]
        var encodedResize = TerminalFrameCodec.Encode(TerminalFrame.Resize(132, 43));
        Check(encodedResize.Length == 9, "Resize wire length");
        Check(encodedResize[0] == 0x03, "Resize type byte");
        Check(BinaryPrimitives.ReadUInt32BigEndian(encodedResize.AsSpan(1, 4)) == 4, "Resize payload length");
        Check(BinaryPrimitives.ReadUInt16BigEndian(encodedResize.AsSpan(5, 2)) == 132, "Resize cols BE");
        Check(BinaryPrimitives.ReadUInt16BigEndian(encodedResize.AsSpan(7, 2)) == 43, "Resize rows BE");

        // Read back through a 1-byte-at-a-time trickle stream to verify partial read handling.
        using var trickle = new OneByteReadStream(ms.ToArray());
        var decoded = new List<TerminalFrame>();
        while (await TerminalFrameCodec.ReadFrameAsync(trickle) is { } f)
            decoded.Add(f);

        Check(decoded.Count == frames.Length, $"Expected {frames.Length} frames, got {decoded.Count}");
        Check(decoded[0].Type == TerminalFrameType.Output && Encoding.UTF8.GetString(decoded[0].Payload) == "hello\r\n", "Output roundtrip");
        Check(decoded[1].Type == TerminalFrameType.Input && Encoding.UTF8.GetString(decoded[1].Payload) == "ls -la\n", "Input roundtrip");
        Check(decoded[2].TryParseResize(out var cols, out var rows) && cols == 132 && rows == 43, "Resize roundtrip");
        Check(decoded[3].Type == TerminalFrameType.Ping && decoded[3].Payload.Length == 0, "Ping roundtrip");
        Check(decoded[4].Type == TerminalFrameType.Pong && decoded[4].Payload.Length == 0, "Pong roundtrip");
        Check(decoded[5].TryParseExitCode(out var negExit) && negExit == -1, "Negative ExitCode roundtrip");
        Check(decoded[6].TryParseExitCode(out var zeroExit) && zeroExit == 0, "Zero ExitCode roundtrip");
        var parsedMeta = decoded[7].TryParseMeta();
        Check(parsedMeta is not null && parsedMeta.Id == info.Id && parsedMeta.ShortId == info.ShortId && parsedMeta.IsAdmin, "Meta roundtrip");

        // Truncated frame must throw EndOfStreamException
        using var truncated = new MemoryStream([0x01, 0x00, 0x00, 0x00, 0x05, 0x41, 0x42]);
        try
        {
            await TerminalFrameCodec.ReadFrameAsync(truncated);
            throw new Exception("Truncated frame did not throw");
        }
        catch (EndOfStreamException) { }

        // Oversized length must throw InvalidDataException
        var oversized = new byte[5];
        oversized[0] = 0x01;
        BinaryPrimitives.WriteUInt32BigEndian(oversized.AsSpan(1, 4), TerminalFrameCodec.MaxPayloadBytes + 1);
        using var oversizedStream = new MemoryStream(oversized);
        try
        {
            await TerminalFrameCodec.ReadFrameAsync(oversizedStream);
            throw new Exception("Oversized frame did not throw");
        }
        catch (InvalidDataException) { }
    }

    public static async Task RunRestClientTests()
    {
        var endpoint = HostEndpoint.Parse("192.168.1.50");
        var createdAt = DateTimeOffset.Parse("2026-12-14T08:10:00Z");
        var sampleSession = new TerminalSessionInfo(
            "sid-123", "123abc", "PowerShell", "pwsh", "standard", "live",
            8888, 120, 30, createdAt, createdAt, null, 1, true, "PS> ");

        using var http = new HttpClient(new StubHandler(async req =>
        {
            var path = req.RequestUri!.AbsolutePath;
            Check(req.RequestUri.Scheme == "https" && req.RequestUri.Port == 48011, "Companion HTTPS port 48011");

            if (req.Method == HttpMethod.Get && path == "/v1/terminal/sessions")
            {
                var payload = new TerminalSessionListResponse(1, "windows", "pwsh", true, [sampleSession]);
                return JsonResponse(HttpStatusCode.OK, payload);
            }

            if (req.Method == HttpMethod.Post && path == "/v1/terminal/sessions")
            {
                var body = JsonNode.Parse(await req.Content!.ReadAsStringAsync())!;
                if (body["mode"]?.GetValue<string>() == "admin")
                {
                    return JsonResponse(HttpStatusCode.Forbidden, new
                    {
                        error = "admin_elevation_denied",
                        message = "UAC prompt was declined on host."
                    });
                }

                Check(body["cols"]?.GetValue<int>() == 100 && body["rows"]?.GetValue<int>() == 40, "Create cols/rows");
                Check(body["openLocalWindow"]?.GetValue<bool>() == true, "Create openLocalWindow");
                return JsonResponse(HttpStatusCode.Created, sampleSession with { Cols = 100, Rows = 40 });
            }

            if (req.Method == HttpMethod.Get && path == "/v1/terminal/sessions/sid-123/transcript")
            {
                var b64 = Convert.ToBase64String(Encoding.UTF8.GetBytes("echo ok\r\nok\r\n"));
                return JsonResponse(HttpStatusCode.OK, new TerminalTranscriptResponse("sid-123", "123abc", "live", "standard", null, b64));
            }

            if (req.Method == HttpMethod.Post && path == "/v1/terminal/sessions/sid-123/window")
            {
                return JsonResponse(HttpStatusCode.OK, new TerminalWindowResponse(true, true));
            }

            if (req.Method == HttpMethod.Delete && path == "/v1/terminal/sessions/sid-123")
            {
                Check(req.RequestUri.Query == "?removeHistory=true", $"Unexpected delete query: {req.RequestUri.Query}");
                return JsonResponse(HttpStatusCode.OK, new TerminalOkResponse(true));
            }

            return JsonResponse(HttpStatusCode.NotFound, new { error = "not_found", message = "Route not found" });
        }));

        using var client = new HostTerminalClient(http);

        var list = await client.ListSessionsAsync(endpoint);
        Check(list.ProtocolVersion == 1 && list.Platform == "windows" && list.SupportsAdmin && list.Sessions.Length == 1, "ListSessionsAsync");
        Check(list.Sessions[0].Id == "sid-123" && list.Sessions[0].IsLive && !list.Sessions[0].IsAdmin, "Session fields");

        var created = await client.CreateSessionAsync(endpoint, new CreateTerminalSessionRequest("standard", "pwsh", "MyTerm", 100, 40, true));
        Check(created.Id == "sid-123" && created.Cols == 100 && created.Rows == 40, "CreateSessionAsync 201");

        try
        {
            await client.CreateSessionAsync(endpoint, new CreateTerminalSessionRequest("admin"));
            throw new Exception("Expected 403 HostTerminalException");
        }
        catch (HostTerminalException ex)
        {
            Check(ex.StatusCode == HttpStatusCode.Forbidden, "403 status");
            Check(ex.ErrorCode == "admin_elevation_denied", "403 error code");
            Check(ex.Message.Contains("UAC", StringComparison.Ordinal), "403 descriptive message");
        }

        var transcript = await client.GetTranscriptAsync(endpoint, "sid-123");
        Check(transcript.DecodeUtf8() == "echo ok\r\nok\r\n", "Transcript UTF-8 decoding");

        var window = await client.OpenLocalWindowAsync(endpoint, "sid-123");
        Check(window.Ok && window.LocalWindowOpen, "OpenLocalWindowAsync");

        var deleted = await client.DeleteSessionAsync(endpoint, "sid-123", removeHistory: true);
        Check(deleted.Ok, "DeleteSessionAsync");
    }

    public static async Task RunAttachUpgradeAndStreamTests()
    {
        using var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        var port = ((IPEndPoint)listener.LocalEndpoint).Port;

        // 1. Successful 101 Upgrade + immediate binary frame + Input/Resize + Ping->Pong + Exit
        var serverTask = Task.Run(async () =>
        {
            using var serverTcp = await listener.AcceptTcpClientAsync();
            using var stream = serverTcp.GetStream();

            var reqHeaders = await ReadHeadersAsync(stream);
            Check(reqHeaders.Contains("GET /v1/terminal/sessions/sess-42/attach?cols=100&rows=40 HTTP/1.1\r\n", StringComparison.Ordinal), "Upgrade request line");
            Check(reqHeaders.Contains("Upgrade: piulink-terminal-v1\r\n", StringComparison.OrdinalIgnoreCase), "Upgrade header");
            Check(reqHeaders.Contains("Connection: Upgrade\r\n", StringComparison.OrdinalIgnoreCase), "Connection header");

            // Concatenate 101 headers + initial Output frame in a SINGLE write to test zero over-read!
            var responseHeaders = Encoding.ASCII.GetBytes(
                "HTTP/1.1 101 Switching Protocols\r\n" +
                "Upgrade: piulink-terminal-v1\r\n" +
                "Connection: Upgrade\r\n\r\n");
            var outputFrame = TerminalFrameCodec.Encode(TerminalFrame.Output(Encoding.UTF8.GetBytes("Welcome!")));
            var combined = new byte[responseHeaders.Length + outputFrame.Length];
            Buffer.BlockCopy(responseHeaders, 0, combined, 0, responseHeaders.Length);
            Buffer.BlockCopy(outputFrame, 0, combined, responseHeaders.Length, outputFrame.Length);
            await stream.WriteAsync(combined);
            await stream.FlushAsync();

            // Send server Ping -> expect client auto-Pong
            await TerminalFrameCodec.WriteFrameAsync(stream, TerminalFrameType.Ping, ReadOnlyMemory<byte>.Empty);

            // Read client Input, Resize, and Pong (in any order due to async auto-pong)
            var gotInput = false;
            var gotResize = false;
            var gotPong = false;
            while (!gotInput || !gotResize || !gotPong)
            {
                var frame = await TerminalFrameCodec.ReadFrameAsync(stream) ?? throw new Exception("Client closed early");
                if (frame.Type == TerminalFrameType.Input && Encoding.UTF8.GetString(frame.Payload) == "dir\r")
                    gotInput = true;
                else if (frame.TryParseResize(out var c, out var r) && c == 140 && r == 50)
                    gotResize = true;
                else if (frame.Type == TerminalFrameType.Pong)
                    gotPong = true;
            }

            // Send Exit(42)
            await TerminalFrameCodec.WriteFrameAsync(stream, TerminalFrameType.Exit, TerminalFrame.Exit(42).Payload);
        });

        using var client = new HostTerminalClient(
            upgradeTransportFactory: async (_, ct) =>
            {
                var tcp = new TcpClient { NoDelay = true };
                await tcp.ConnectAsync(IPAddress.Loopback, port, ct);
                return (tcp.GetStream(), tcp);
            });

        await using (var remote = await client.AttachAsync(HostEndpoint.Parse("127.0.0.1"), "sess-42", 100, 40))
        {
            await remote.SendInputAsync("dir\r");
            await remote.ResizeAsync(140, 50);

            string? receivedOutput = null;
            int? receivedExit = null;
            await foreach (var frame in remote.ReadFramesAsync())
            {
                if (frame.Type == TerminalFrameType.Output)
                    receivedOutput = Encoding.UTF8.GetString(frame.Payload);
                else if (frame.Type == TerminalFrameType.Exit && frame.TryParseExitCode(out var code))
                {
                    receivedExit = code;
                    break;
                }
            }

            Check(receivedOutput == "Welcome!", $"Expected 'Welcome!', got '{receivedOutput}'");
            Check(receivedExit == 42, $"Expected exit 42, got {receivedExit}");
        }

        await serverTask.WaitAsync(TimeSpan.FromSeconds(5));

        // 2. Non-101 Upgrade failure (404 JSON error) -> HostTerminalException
        var rejectTask = Task.Run(async () =>
        {
            using var serverTcp = await listener.AcceptTcpClientAsync();
            using var stream = serverTcp.GetStream();
            await ReadHeadersAsync(stream);
            var body = "{\"error\":\"session_not_found\",\"message\":\"No such session\"}";
            var resp = $"HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {Encoding.UTF8.GetByteCount(body)}\r\n\r\n{body}";
            await stream.WriteAsync(Encoding.UTF8.GetBytes(resp));
            await stream.FlushAsync();
        });

        try
        {
            await client.AttachAsync(HostEndpoint.Parse("127.0.0.1"), "missing");
            throw new Exception("Expected 404 HostTerminalException on failed upgrade");
        }
        catch (HostTerminalException ex)
        {
            Check(ex.StatusCode == HttpStatusCode.NotFound, "Upgrade 404 status");
            Check(ex.ErrorCode == "session_not_found", "Upgrade 404 error code");
            Check(ex.Message == "No such session", "Upgrade 404 message");
        }

        await rejectTask.WaitAsync(TimeSpan.FromSeconds(5));
    }

    private static async Task<string> ReadHeadersAsync(Stream stream)
    {
        var bytes = new List<byte>(256);
        var b = new byte[1];
        while (await stream.ReadAsync(b) == 1)
        {
            bytes.Add(b[0]);
            var n = bytes.Count;
            if (n >= 4 && bytes[n - 4] == '\r' && bytes[n - 3] == '\n' && bytes[n - 2] == '\r' && bytes[n - 1] == '\n')
                return Encoding.ASCII.GetString(bytes.ToArray());
        }
        throw new EndOfStreamException();
    }

    private static HttpResponseMessage JsonResponse(HttpStatusCode status, object payload) =>
        new(status)
        {
            Content = new StringContent(JsonSerializer.Serialize(payload, Json), Encoding.UTF8, "application/json")
        };

    private static void Check(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }

    private sealed class StubHandler(Func<HttpRequestMessage, Task<HttpResponseMessage>> send) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            return send(request);
        }
    }

    private sealed class OneByteReadStream(byte[] data) : Stream
    {
        private int _pos;
        public override bool CanRead => true;
        public override bool CanSeek => false;
        public override bool CanWrite => false;
        public override long Length => data.Length;
        public override long Position { get => _pos; set => throw new NotSupportedException(); }
        public override void Flush() { }
        public override int Read(byte[] buffer, int offset, int count)
        {
            if (_pos >= data.Length || count <= 0) return 0;
            buffer[offset] = data[_pos++];
            return 1;
        }
        public override ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default)
        {
            if (_pos >= data.Length || buffer.IsEmpty) return ValueTask.FromResult(0);
            buffer.Span[0] = data[_pos++];
            return ValueTask.FromResult(1);
        }
        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
    }
}
