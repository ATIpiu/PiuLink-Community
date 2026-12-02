using System.Net;
using System.Net.Http.Json;
using System.IO.Pipes;
using System.Text.Json;
using System.Text.Json.Nodes;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;
using PiuLink.Client.Core.Storage;
using PiuLink.Client.Core.Streaming;

internal static class CompanionTests
{
    public static async Task IncompleteServerInfo()
    {
        using var listener = new System.Net.Sockets.TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        var endpoint = new HostEndpoint("127.0.0.1", ((IPEndPoint)listener.LocalEndpoint).Port);
        foreach (var cancel in new[] { false, true })
        {
            using var guard = new CancellationTokenSource(TimeSpan.FromSeconds(12));
            using var caller = new CancellationTokenSource();
            var read = QtCompanionIdentity.ReadIdentityAdvertisementAsync(endpoint, caller.Token);
            using var peer = await listener.AcceptTcpClientAsync(guard.Token);
            await peer.GetStream().WriteAsync("HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\n<root>"u8.ToArray(), guard.Token);
            if (cancel) caller.Cancel();
            try { await read.WaitAsync(guard.Token); }
            catch (OperationCanceledException) when (caller.IsCancellationRequested) { continue; }
            catch (TimeoutException) when (!cancel) { continue; }
            throw new Exception("Incomplete serverinfo unexpectedly returned.");
        }
    }

    public static async Task Run()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PiuLink.sln"))) root = root.Parent;
        var fixture = JsonNode.Parse(await File.ReadAllTextAsync(Path.Combine(root!.FullName, "contracts", "companion-v1.json")))!;
        var inventory = HostCompanionClient.ParseInventory(fixture["inventory"]!.ToJsonString());
        var privacyProfile = StreamProfile.Default with { Resolution = "1920x1080", FramesPerSecond = 60 };
        var physical = inventory.Displays[0] with { IsVirtual = false };
        var privacy = physical with { IsVirtual = true, DeviceId = "privacy-vdd", Modes = [new(1920, 1080, 60)] };
        var mixed = inventory with { Displays = [physical, privacy] };
        Check(HostCompanionClient.ResolvePrivacyDisplay(mixed, privacyProfile) == privacy, "privacy requires the virtual display with the requested mode");
        foreach (var unusable in new[] { new[] { physical }, new[] { physical, privacy with { Modes = [] } } })
        {
            bool rejected = false;
            try { HostCompanionClient.ResolvePrivacyDisplay(inventory with { Displays = unusable }, privacyProfile); }
            catch (InvalidOperationException) { rejected = true; }
            Check(rejected, "privacy must reject an unavailable virtual mode");
        }
        var unnamed = fixture["inventory"]!.DeepClone();
        unnamed["displays"]![0]!["name"] = "";
        Check(HostCompanionClient.ParseInventory(unnamed.ToJsonString()).Displays[0].Name == "Display 1",
            "an unnamed physical monitor must remain available");
        Check(inventory.Displays.Length == 3 && inventory.Displays[0].Name == inventory.Displays[1].Name &&
            inventory.Displays[0].DeviceId != inventory.Displays[1].DeviceId, "same-name monitors must remain distinct");
        Check(inventory.Displays[2].Width is null && inventory.VirtualRefreshRates.Contains(120), "nullable virtual modes");
        Check(inventory.SupportsWindowGathering, "Host advertises physical window gathering");
        Check(inventory.SupportsDisplayScaling && inventory.Displays[2].ScaleOptions!.Length == 0,
            "Unknown DPI capability must not advertise guessed options");
        var duplicateDevice = fixture["inventory"]!.DeepClone();
        duplicateDevice["displays"]![1]!["deviceId"] = duplicateDevice["displays"]![0]!["deviceId"]!.GetValue<string>();
        RejectInventory(duplicateDevice, "duplicate device IDs must not become ambiguous display choices");
        var invalidRate = fixture["inventory"]!.DeepClone();
        invalidRate["virtualRefreshRates"]![0] = 0;
        RejectInventory(invalidRate, "invalid virtual refresh rates must not become selectable settings");
        var missingModes = fixture["inventory"]!.DeepClone();
        missingModes["virtualResolutions"] = new JsonArray();
        Check(HostCompanionClient.ParseInventory(missingModes.ToJsonString()).Displays[2].Modes!.Length > 0,
            "Per-target modes remain usable without global compatibility arrays");
        var missingDisplays = fixture["inventory"]!.DeepClone();
        missingDisplays["displays"] = new JsonArray();
        RejectInventory(missingDisplays, "an empty display inventory must not produce an ambiguous automatic target");
        var gatherProfile = StreamProfile.Default with { GatherWindows = true };
        Check(HostCompanionClient.Selection(inventory.Displays[0], gatherProfile)["gatherWindows"] is true,
            "physical gathering must reach Host");
        Check(!HostCompanionClient.Selection(inventory.Displays[2], gatherProfile).ContainsKey("gatherWindows"),
            "virtual mode must not gather onto a physical screen");
        var scaleProfile = StreamProfile.Default with { DisplayScalePercent = 150 };
        Check(HostCompanionClient.Selection(inventory.Displays[0], scaleProfile)["scalePercent"] is 150,
            "Windows display scale must reach Host");
        Check(!HostCompanionClient.Selection(null, scaleProfile).ContainsKey("scalePercent"),
            "automatic selection without a resolved display must not send an ambiguous scale target");
        // The contract uses an explicit virtual mode; it must not silently
        // depend on whatever the interactive client currently defaults to.
        var contractProfile = StreamProfile.Default with { Resolution = "1920x1080" };
        HostDisplay?[] choices = [inventory.Displays[2], inventory.Displays[0], null];
        for (int i = 0; i < choices.Length; i++)
            Check(JsonNode.DeepEquals(fixture["selectionRequests"]![i], JsonSerializer.SerializeToNode(
                HostCompanionClient.Selection(choices[i], contractProfile))), "request contract " + i);
        var endpoint = HostEndpoint.Parse("[fd7a:115c:a1e0::1]");
        Check(HostCompanionClient.Endpoint(endpoint, "/v1/displays").AbsoluteUri ==
            "http://[fd7a:115c:a1e0::1]:48011/v1/displays", "IPv6 companion URL");
        int calls = 0;
        using var http = new HttpClient(new Handler(async request => {
            var body = JsonNode.Parse(await request.Content!.ReadAsStringAsync())!.AsObject();
            Check(Guid.TryParse(body["requestId"]?.GetValue<string>(), out _), "opaque preparation request ID");
            body.Remove("requestId");
            Check(JsonNode.DeepEquals(body, fixture["selectionRequests"]![0]), "wire body");
            return ++calls == 1 ? new(HttpStatusCode.Conflict) : new(HttpStatusCode.OK) { Content = new StringContent("{\"status\":\"ready\"}") };
        }));
        using var client = new HostCompanionClient(http);
        await client.PrepareAsync(endpoint, choices[0], contractProfile, default);
        Check(calls == 2, "busy host retry");
        using var retainedHttp = new HttpClient(new Handler(_ => Task.FromResult(new HttpResponseMessage(HttpStatusCode.Conflict) {
            Content = new StringContent("{\"error\":\"retained_application\"}") })));
        using var retainedClient = new HostCompanionClient(retainedHttp);
        try { await retainedClient.PrepareAsync(endpoint, null, StreamProfile.Default, default); throw new Exception("Retained session was not reported"); }
        catch (RetainedDisplayRouteException) { }
        foreach (var body in new[] { "{}", "{\"status\":\"error\"}", new string('x', 4097) }) {
            using var badHttp = new HttpClient(new Handler(_ => Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(body) })));
            using var badClient = new HostCompanionClient(badHttp);
            try { await badClient.PrepareAsync(endpoint, null, StreamProfile.Default, default); throw new Exception("Invalid response accepted"); }
            catch (IOException) { }
        }
        using var cancelled = new CancellationTokenSource(); cancelled.Cancel();
        try { await client.PrepareAsync(endpoint, null, StreamProfile.Default, cancelled.Token); throw new Exception("Cancellation ignored"); }
        catch (OperationCanceledException) { }

        var file = Path.Combine(Path.GetTempPath(), "piulink-parity-" + Guid.NewGuid() + ".json");
        try {
            var repo = new JsonHostRepository(file);
            var old = new HostProfile(Guid.NewGuid(), "desktop", "host.local", DateTimeOffset.UtcNow);
            await File.WriteAllTextAsync(file, JsonSerializer.Serialize(new[] { new { old.Id, old.Name, old.Address, old.CreatedAt } }, new JsonSerializerOptions(JsonSerializerDefaults.Web)));
            Check((await repo.LoadAsync())[0].StreamSettings is null, "legacy settings migration");
            var updated = old with { StreamSettings = StreamProfile.Default with { FramesPerSecond = 120 }, DisplayId = choices[0]!.DeviceId, RecentApplications = ["Desktop"] };
            await repo.SaveAsync([updated]);
            var loaded = (await repo.LoadAsync())[0];
            Check(loaded.StreamSettings == updated.StreamSettings && loaded.DisplayId == updated.DisplayId && loaded.RecentApplications!.SequenceEqual(updated.RecentApplications), "per-host preferences roundtrip");
        } finally { File.Delete(file); }
    }
    public static async Task DiscoverMixedResponses()
    {
        using var http = new HttpClient(new Handler(request => Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) {
            Content = new StringContent(request.RequestUri!.Host == "127.0.0.2" ? "unrelated device" :
                "<root><appversion>7.1</appversion><hostname>Test Host</hostname></root>") })));
        var hosts = await LanHostDiscoveryService.ProbeAddressesAsync(http, ["127.0.0.2", "127.0.0.3"], default);
        Check(hosts.Count == 1 && hosts[0] == new DiscoveredHost("Test Host", "127.0.0.3"), "Mixed discovery results");
        using var stopped = new CancellationTokenSource();
        stopped.Cancel();
        try { await LanHostDiscoveryService.ProbeAddressesAsync(http, ["127.0.0.3"], stopped.Token); throw new Exception("Discovery ignored cancellation"); }
        catch (OperationCanceledException) { }
    }

    public static async Task VerifyBugfixContracts()
    {
        GameStreamHttpClient.EnsureXmlStatusOk("<root status_code=\"200\"/>");
        GameStreamHttpClient.EnsureXmlStatusOk("<root/>");
        foreach (var status in new[] { "400", "409" })
        {
            try
            {
                GameStreamHttpClient.EnsureXmlStatusOk($"<root status_code=\"{status}\" status_message=\"rejected\"/>");
                throw new Exception($"Expected status_code {status} to throw");
            }
            catch (IOException) { }
        }
        Check(!GameStreamHttpClient.IsQuitAccepted("<root/>"), "missing <cancel> must not count as quit success");
        Check(!GameStreamHttpClient.IsQuitAccepted("<root><cancel>0</cancel></root>"), "cancel=0 must fail");
        Check(GameStreamHttpClient.IsQuitAccepted("<root><cancel>1</cancel></root>"), "cancel=1 must succeed");

        var modeCalls = 0;
        using var modeHttp = new HttpClient(new Handler(_ =>
        {
            modeCalls++;
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.Conflict)
            {
                Content = new StringContent("{\"error\":\"display_mode_unavailable\"}")
            });
        }));
        using var modeClient = new HostCompanionClient(modeHttp);
        try
        {
            await modeClient.PrepareAsync(HostEndpoint.Parse("127.0.0.1"), null, StreamProfile.Default, default);
            throw new Exception("display_mode_unavailable must fail fast");
        }
        catch (IOException) { }
        Check(modeCalls == 1, "display_mode_unavailable must not retry 40 times");

        var oversized = new string('A', 40 * 1024);
        using var discoveryHttp = new HttpClient(new Handler(request => Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
        {
            Content = new StringContent(request.RequestUri!.Host == "127.0.0.2"
                ? $"<root><appversion>7.1</appversion><hostname>{oversized}</hostname></root>"
                : "<root><appversion>7.1</appversion><hostname>Bounded Host</hostname></root>")
        })));
        var discovered = await LanHostDiscoveryService.ProbeAddressesAsync(discoveryHttp, ["127.0.0.2", "127.0.0.3"], default);
        Check(discovered.Count == 1 && discovered[0] == new DiscoveredHost("Bounded Host", "127.0.0.3"),
            "oversized discovery response must be skipped");

        var idDir = Path.Combine(Path.GetTempPath(), "piulink-id-" + Guid.NewGuid().ToString("N"));
        try
        {
            var identities = await Task.WhenAll(Enumerable.Range(0, 6).Select(_ => Task.Run(() =>
            {
                using var identity = GameStreamIdentity.LoadOrCreate(idDir);
                return (identity.UniqueId, Certificate: Convert.ToHexString(identity.PemCertificate));
            })));
            Check(identities.Distinct().Count() == 1, "concurrent initialization must return the same persisted identity");
            using var reloaded = GameStreamIdentity.LoadOrCreate(idDir);
            Check(!string.IsNullOrWhiteSpace(reloaded.UniqueId) &&
                (reloaded.UniqueId, Convert.ToHexString(reloaded.PemCertificate)) == identities[0],
                "reloading must preserve the identity created by concurrent callers");
        }
        finally { if (Directory.Exists(idDir)) Directory.Delete(idDir, true); }
    }

    public static async Task VerifyGameStreamShutdown()
    {
        await VerifyCompanionSessionControl();
        const string hostId = "a47234ea-2ec0-4ad3-bccf-5ebfe664cf79";
        const int httpsPort = 49184;
        const string pending = "<cancel>0</cancel><cancelpending>1</cancelpending>";
        var endpoint = HostEndpoint.Parse("127.24.19.7:49189");
        static HttpResponseMessage Reply(string xml, HttpStatusCode status = HttpStatusCode.OK, int? xmlStatus = null) =>
            new(status) { Content = new StringContent($"<root status_code=\"{xmlStatus ?? (int)status}\">{xml}</root>") };
        static string Status(string id, int app, string state, int pair = 1) =>
            $"<uniqueid>{id}</uniqueid><PairStatus>{pair}</PairStatus><currentgame>{app}</currentgame><state>{state}</state>";

        foreach (var cancelReply in new[]
        {
            Reply("<cancel>1</cancel>"),
            Reply(pending, xmlStatus: 503),
            Reply(pending, HttpStatusCode.ServiceUnavailable)
        })
        {
            var requests = new List<string>();
            using var control = new GameStreamSessionControl(endpoint, hostId, httpsPort, new HttpClient(new Handler(request =>
            {
                var uri = request.RequestUri!;
                Check(request.Method == HttpMethod.Get && uri.Scheme == "https" && uri.Host == endpoint.Host &&
                      uri.Port == httpsPort && uri.Query.Contains("uniqueid=", StringComparison.Ordinal),
                    "cancel and readback must use the captured HTTPS forwarding address and advertised port");
                requests.Add(uri.AbsolutePath);
                return Task.FromResult(requests.Count switch
                {
                    1 => cancelReply,
                    2 => Reply(Status(hostId, 42, "SUNSHINE_SERVER_BUSY")),
                    _ => Reply(Status(hostId.ToUpperInvariant(), 0, "SUNSHINE_SERVER_FREE"))
                });
            })));
            await control.QuitAsync(default);
            Check(requests.SequenceEqual(["/cancel", "/serverinfo", "/serverinfo"]),
                "each accepted or pending cancel should be dispatched once while authenticated readback waits for idle");
        }

        foreach (var (response, expectedCalls) in new[]
        {
            (Reply("<cancel>0</cancel>", HttpStatusCode.ServiceUnavailable), 1),
            (Reply("<cancel>0</cancel>", xmlStatus: 503), 1),
            (Reply(pending), 1),
            (Reply(pending, xmlStatus: 403), 1),
            (Reply("<cancel>0</cancel><cancelpending>0</cancelpending>", HttpStatusCode.ServiceUnavailable), 1),
            (Reply(pending, HttpStatusCode.Unauthorized, xmlStatus: 503), 1),
            (Reply(pending, HttpStatusCode.Forbidden, xmlStatus: 503), 1),
            (Reply(Status(Guid.NewGuid().ToString(), 0, "SUNSHINE_SERVER_FREE")), 2),
            (Reply(Status(hostId, 0, "SUNSHINE_SERVER_FREE", pair: 0)), 2),
            (Reply($"<uniqueid>{hostId}</uniqueid><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state>"), 2)
        })
        {
            int count = 0;
            using var control = new GameStreamSessionControl(endpoint, hostId, httpsPort, new HttpClient(new Handler(request =>
            {
                count++;
                return Task.FromResult(expectedCalls == 2 && request.RequestUri!.AbsolutePath == "/cancel"
                    ? Reply("<cancel>1</cancel>") : response);
            })));
            try
            {
                await control.QuitAsync(default);
                throw new InvalidOperationException("Shutdown unexpectedly accepted an unconfirmed state.");
            }
            catch (Exception error) when (error is IOException or HttpRequestException) { }
            Check(count == expectedCalls, "shutdown must stop on a rejected cancel or invalid authenticated state");
        }
    }

    private static async Task VerifyCompanionSessionControl()
    {
        var endpoint = HostEndpoint.Parse("paired.example:49189");
        using var unrelated = new HttpClient(new Handler(_ => throw new InvalidOperationException("Unexpected credential fallback")));
        using var companion = new HostCompanionClient(unrelated);
        foreach (var scenario in new[] { "success", "forbidden", "tls-failure" })
        {
            var paths = new List<string>();
            string? prepared = null;
            using var control = new GameStreamSessionControl(endpoint, "paired-host-id", 49184, new HttpClient(new Handler(async request =>
            {
                var uri = request.RequestUri!;
                Check(uri.Scheme == "https" && uri.Host == endpoint.Host && uri.Port == 48011 &&
                    request.Method == HttpMethod.Post, "display requests must use the captured control address");
                paths.Add(uri.AbsolutePath);
                using var body = JsonDocument.Parse(await request.Content!.ReadAsStringAsync());
                var id = body.RootElement.GetProperty("requestId").GetString();
                if (uri.AbsolutePath == "/v1/displays/select")
                {
                    Check(Guid.TryParse(id, out _) && body.RootElement.GetProperty("accessPermit").GetString() == "test-permit",
                        "selection retains its grant and request identity");
                    prepared = id;
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("{\"status\":\"ready\"}") };
                }
                Check(uri.AbsolutePath == "/v1/displays/lease" && id == prepared &&
                    body.RootElement.GetProperty("action").GetString() == "abort",
                    "release must address the selected display lease");
                if (scenario == "tls-failure") throw new HttpRequestException("TLS authentication failed");
                return new HttpResponseMessage(scenario == "forbidden" ? HttpStatusCode.Forbidden : HttpStatusCode.OK);
            })));
            await companion.AbortAsync(control);
            var id = await companion.PrepareAsync(control, null, StreamProfile.Default, default, "test-permit");
            Check(id == prepared, "prepared request must match the selection the paired Host received");
            // Another launch may publish a newer ID while this control is closing.
            var newer = Guid.NewGuid().ToString();
            GameStreamHttpClient.PreparedRequests[endpoint.Host] = newer;
            try
            {
                await companion.AbortAsync(control);
                Check(scenario == "success", "an unavailable or denying paired channel must fail");
            }
            catch (HttpRequestException error) when (
                (scenario == "forbidden" && error.StatusCode == HttpStatusCode.Forbidden) ||
                (scenario == "tls-failure" && error.StatusCode == null)) { }
            await companion.AbortAsync(control);
            Check(paths.SequenceEqual(["/v1/displays/select", "/v1/displays/lease"]),
                "reuse the paired control, including after denial, and only release once");
            Check(GameStreamHttpClient.PreparedRequests.TryRemove(endpoint.Host, out var remaining) && remaining == newer,
                "an older session must leave the newer preparation available to its viewer");
        }
    }

    private static void Check(bool value, string message) { if (!value) throw new Exception(message); }
    private static void RejectInventory(JsonNode inventory, string message)
    {
        try
        {
            HostCompanionClient.ParseInventory(inventory.ToJsonString());
            throw new Exception(message);
        }
        catch (IOException) { }
    }
    internal static async Task VerifyLiveStreamModes()
    {
        var sessionId = Guid.NewGuid().ToString("D");
        var key = new string('a', 64);
        var endpoint = HostEndpoint.Parse("127.0.0.1");
        var writes = new List<HostDisplayMode>();
        var echoActual = true;
        using var http = new HttpClient(new Handler(async request =>
        {
            Check(request.Method == HttpMethod.Post &&
                request.RequestUri?.AbsoluteUri == "https://127.0.0.1:48011/v1/displays/session", "paired display route");
            var body = JsonNode.Parse(await request.Content!.ReadAsStringAsync())!;
            Check(body["sessionId"]!.GetValue<string>() == sessionId, "use the current session lease");
            if (body["action"]!.GetValue<string>() == "list")
                return new HttpResponseMessage(HttpStatusCode.OK) {
                    Content = JsonContent.Create(new {
                        outputs = new[] { new { key, active = true, capture = true }, new { key = new string('b', 64), active = true, capture = false } },
                        encodedVideo = new { width = 1600, height = 1000, fps = 60 }
                    })
                };
            Check(body["action"]!.GetValue<string>() == "stream-mode" &&
                body["key"]!.GetValue<string>() == key, "apply to the current capture output");
            var requested = new HostDisplayMode(body["width"]!.GetValue<int>(), body["height"]!.GetValue<int>(),
                body["fps"]!.GetValue<int>());
            writes.Add(requested);
            return new HttpResponseMessage(HttpStatusCode.OK) {
                Content = JsonContent.Create(new { encodedVideo = new {
                    width = requested.Width, height = requested.Height, fps = echoActual ? requested.Fps : 59
                } })
            };
        }));
        using var client = new HostCompanionClient(http);
        var resized = await client.RequestLiveStreamModeAsync(endpoint, sessionId, -1920, default);
        Check(resized == new HostDisplayMode(1920, 1200, 60), "retain aspect ratio and current frame rate");
        var changedFps = await client.RequestLiveStreamModeAsync(endpoint, sessionId, 120, default);
        Check(changedFps == new HostDisplayMode(1600, 1000, 120), "retain current encoded dimensions");
        await client.RequestLiveStreamModeAsync(endpoint, sessionId, 60, default);
        Check(writes.SequenceEqual([resized, changedFps]), "skip an unchanged mode");
        echoActual = false;
        try
        {
            await client.RequestLiveStreamModeAsync(endpoint, sessionId, 30, default);
            throw new Exception("the client accepted an unconfirmed frame rate");
        }
        catch (IOException) { }
    }

    internal static async Task VerifyLiveDisplays()
    {
        var endpoint = HostEndpoint.Parse("127.0.0.1");
        var sessionId = Guid.NewGuid().ToString("D");
        var idA = Guid.NewGuid().ToString("D");
        var idB = Guid.NewGuid().ToString("D");
        var keyA = new string('a', 64);
        var keyB = new string('b', 64);
        var before = new HostDisplayMode(1920, 1080, 60);
        var after = new HostDisplayMode(1600, 900, 60);
        var active = keyA;
        var desktopMode = before;
        var encodedMode = before;
        var hasKeys = true;
        var sameLabels = true;
        var virtualB = false;
        var legacyDesktop = false;
        var wrongCapture = false;
        var wrongResize = false;
        var mutations = new List<(string Action, string Key)>();

        HttpResponseMessage JsonReply(object payload) =>
            new(HttpStatusCode.OK) { Content = JsonContent.Create(payload) };

        using var http = new HttpClient(new Handler(async request =>
        {
            Check(request.RequestUri?.Scheme == "https" && request.RequestUri.Port == 48011, "paired TLS companion");
            var nameA = "Studio Panel";
            var nameB = sameLabels ? nameA : "Editing Panel";
            if (request.Method == HttpMethod.Get)
            {
                Check(request.RequestUri!.AbsolutePath == "/v1/displays", "live display inventory route");
                return JsonReply(new {
                    supportsSessionDisplays = true, supportsSessionOutputKeys = hasKeys,
                    virtualResolutions = Array.Empty<HostResolution>(), virtualRefreshRates = Array.Empty<int>(),
                    displays = new[] {
                        new { captureIndex = 0, deviceId = idA, name = nameA, isVirtual = false, sessionOutputKey = hasKeys ? keyA : null, width = 1920, height = 1080 },
                        new { captureIndex = 1, deviceId = idB, name = nameB, isVirtual = virtualB, sessionOutputKey = hasKeys ? keyB : null, width = 1920, height = 1080 }
                    }
                });
            }
            Check(request.Method == HttpMethod.Post && request.RequestUri!.AbsolutePath == "/v1/displays/session",
                "mutations use the authenticated session route");
            var body = JsonNode.Parse(await request.Content!.ReadAsStringAsync())!;
            Check(body["sessionId"]!.GetValue<string>() == sessionId, "every action must carry the active lease");
            var action = body["action"]!.GetValue<string>();
            if (action != "list")
            {
                var key = body["key"]!.GetValue<string>();
                mutations.Add((action, key));
                if (action == "capture")
                {
                    Check(key == idB, "switch must use native DeviceId and not the topology key");
                    if (!wrongCapture) active = keyB;
                }
                else
                {
                    Check(action == (legacyDesktop ? "resize-stream" : "resize-display-stream") && key == keyB,
                        "resize must use the live topology key and the supported endpoint action");
                    Check(body["width"]!.GetValue<int>() == after.Width && body["height"]!.GetValue<int>() == after.Height &&
                        body["fps"] is null, "resize must preserve the desktop refresh rate");
                    desktopMode = after;
                    if (!wrongResize) encodedMode = after;
                }
            }
            var desktop = new { key = active, current = desktopMode, modes = new[] {
                before, after, new HostDisplayMode(1900, 1080, 120), new HostDisplayMode(321, 240, 60)
            } };
            return JsonReply(new {
                outputs = new[] {
                    new { key = keyA, capture = active == keyA, active = true, name = nameA, @virtual = false },
                    new { key = keyB, capture = active == keyB, active = true, name = nameB, @virtual = virtualB }
                },
                encodedVideo = encodedMode,
                captureDesktop = legacyDesktop ? null : desktop,
                virtualDesktop = legacyDesktop ? desktop : null
            });
        }));

        using var client = new HostCompanionClient(http);
        var initial = await client.GetLiveDisplayMenuAsync(endpoint, sessionId, default);
        Check(initial.Captures.Count == 2 && initial.Captures.Single(c => c.IsCurrent).DeviceId == idA,
            "same-name physical displays must be distinguished by stable identity");
        Check(initial.Desktop is { } offered && offered.Key == keyA && offered.Modes.SequenceEqual(new[] { after, before }),
            "host-advertised modes preserve the current display clock and valid video dimensions");

        var second = initial.Captures.Single(c => c.DeviceId == idB);
        wrongCapture = true;
        await RejectAsync(() => client.SwitchLiveCaptureAsync(endpoint, sessionId, second, default), "unconfirmed capture");
        wrongCapture = false;
        var switched = await client.SwitchLiveCaptureAsync(endpoint, sessionId, second, default);
        Check(switched.Capture.IsCurrent && switched.Capture.Key == keyB, "switch reports the Host-confirmed capture");
        var writes = mutations.Count;
        await RejectAsync(() => client.ResizeLiveDesktopAsync(endpoint, sessionId, keyA, after, default), "stale desktop");
        Check(mutations.Count == writes, "stale capture key must fail before a resize write");

        wrongResize = true;
        await RejectAsync(() => client.ResizeLiveDesktopAsync(endpoint, sessionId, keyB, after, default), "unconfirmed video size");
        wrongResize = false;
        var resized = await client.ResizeLiveDesktopAsync(endpoint, sessionId, keyB, after, default);
        Check(resized.Current == after && resized.EncodedVideo == after, "accept only aligned desktop and encoder dimensions");
        writes = mutations.Count;
        await client.ResizeLiveDesktopAsync(endpoint, sessionId, keyB, after, default);
        Check(mutations.Count == writes, "already applied desktop mode must not write again");

        hasKeys = false;
        var ambiguous = await client.GetLiveDisplayMenuAsync(endpoint, sessionId, default);
        Check(ambiguous.Captures.Count == 0, "old Host with ambiguous display names must not allow switching by guesswork");
        sameLabels = false;
        virtualB = true;
        legacyDesktop = true;
        desktopMode = encodedMode = before;
        var legacy = await client.GetLiveDisplayMenuAsync(endpoint, sessionId, default);
        Check(legacy.Captures.Count == 2 && legacy.Desktop is { IsVirtual: true }, "unique older displays and virtual desktop remain usable");
        await client.ResizeLiveDesktopAsync(endpoint, sessionId, keyB, after, default);
        Check(mutations.Last() == ("resize-stream", keyB), "older Host uses its coupled virtual resize action");

        active = keyA;
        hasKeys = true;
        sameLabels = true;
        legacyDesktop = false;
        desktopMode = encodedMode = before;
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(8));
        await using var channel = new PiuLinkEngineChannel();
        using var peer = new NamedPipeClientStream(".", channel.PipeName, PipeDirection.InOut, PipeOptions.Asynchronous);
        var waiting = channel.WaitForConnectionAsync(TimeSpan.FromSeconds(4), deadline.Token);
        await peer.ConnectAsync(deadline.Token);
        await waiting;
        using var reader = new StreamReader(peer, leaveOpen: true);
        var coordinator = new LiveDisplayCoordinator(client, endpoint, sessionId);
        var sample = new PiuLinkEngineTelemetry(1, 1, "streaming", "HEVC", 0, 0, 0, 0, false, false, "off",
            60, 0, 0, 0, 0, 0, 0, DisplayMenuSupported: true);
        var initialRead = ReadPipeCommand();
        await coordinator.HandleTelemetryAsync(channel, sample, deadline.Token);
        var snapshot = await initialRead;
        Check(snapshot["command"]!.GetValue<string>() == "displayMenuSnapshot", "first telemetry publishes menu");
        var firstSnapshot = snapshot["data"]!.GetValue<string>();
        var token = int.Parse(firstSnapshot.Split(';').Select(row => row.Split(','))
            .Single(row => row[1] == "1" && row[2] == "0")[0]);
        var appliedRead = ReadPipeCommandPair();
        var status = await coordinator.HandleTelemetryAsync(channel, sample with { DisplayModeRequest = token }, deadline.Token);
        var (updatedSnapshot, result) = await appliedRead;
        Check(status?.Contains("已切换") == true && result["value"]?.GetValue<int>() == 60 &&
            updatedSnapshot["data"]!.GetValue<string>() != firstSnapshot && active == keyB, "pipe confirms actual capture and updates menu");
        writes = mutations.Count;
        var rejectedRead = ReadPipeCommandPair();
        await coordinator.HandleTelemetryAsync(channel, sample with { DisplayModeRequest = token }, deadline.Token);
        var (_, denied) = await rejectedRead;
        Check(denied["value"]?.GetValue<int>() == 0 && mutations.Count == writes, "a stale menu token cannot mutate the host");

        async Task<JsonNode> ReadPipeCommand() =>
            JsonNode.Parse(await reader.ReadLineAsync(deadline.Token) ?? throw new IOException("Engine pipe closed."))!;

        async Task<(JsonNode, JsonNode)> ReadPipeCommandPair() => (await ReadPipeCommand(), await ReadPipeCommand());

        static async Task RejectAsync(Func<Task> action, string operation)
        {
            try { await action(); }
            catch (IOException) { return; }
            throw new Exception("Client accepted " + operation);
        }
    }

    private sealed class Handler(Func<HttpRequestMessage, Task<HttpResponseMessage>> send) : HttpMessageHandler {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken token) { token.ThrowIfCancellationRequested(); return send(request); }
    }
}
