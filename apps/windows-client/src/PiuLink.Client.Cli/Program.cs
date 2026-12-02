using System.ComponentModel;
using System.Globalization;
using System.Net;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;
using PiuLink.Client.Core.Storage;
using PiuLink.Client.Core.Streaming;
using PiuLink.Rendezvous;

const string help = """
    PiuLink Client CLI for Windows

    piulink hosts [--json]                   List saved Host profiles
    piulink discover [--json]                Find Hosts on the local network
    piulink probe <host> [--json]            Check whether the streaming port responds
    piulink pair <host>                      Generate a PIN for local approval on the Host
    piulink apps <host> [--json]             Read the paired Host's application list
    piulink displays <host> [--json]         Read the paired Host's available displays
    piulink stream <host> <app> [options]    Open a stream and wait for the window to close
    piulink quit <host>                      Close the current Host application
    piulink wake <host> [mac]                Send a Wake-on-LAN packet

    <host> accepts a saved name, profile ID, network address, or quoted Host invitation.
    Stream options override the saved profile for this run:
      --resolution WIDTHxHEIGHT   --fps NUMBER   --bitrate KBPS   --display-id ID
      --display-mode windowed|fullscreen|borderless
      --auto-bitrate balanced|stable|quality
    """;

Console.OutputEncoding = new UTF8Encoding(false);
if (Console.IsInputRedirected) Console.InputEncoding = new UTF8Encoding(false);
using var cancellation = new CancellationTokenSource();
Console.CancelKeyPress += (_, e) =>
{
    e.Cancel = true;
    cancellation.Cancel();
};
var token = cancellation.Token;
var repository = new JsonHostRepository();
var json = args.Length > 0 && args[^1] == "--json";
var command = json ? args[..^1] : args;
NativeClientInput? nativeWindow = null;

try
{
    // The native window sends its own pair PIN and cancellation over the child
    // input pipe. Neither requires a visible console or a command-line secret.
    string? suppliedPin = null;
    string? suppliedTarget = null;
    if (command is ["pair", _, "--pin-stdin"])
        suppliedPin = await Console.In.ReadLineAsync(token);
    if (command is ["save-host", _, "--target-stdin"])
        suppliedTarget = await Console.In.ReadLineAsync(token);
    if (Console.IsInputRedirected && Console.IsOutputRedirected &&
        Environment.GetEnvironmentVariable("PIULINK_CLI_CANCEL_ON_STDIN") == "1")
        nativeWindow = new NativeClientInput(cancellation);

    switch (command)
    {
        case [] or ["-h" or "--help" or "help"] when !json:
            Console.WriteLine(help);
            return 0;
        case ["hosts"]:
        {
            var hosts = await repository.LoadAsync(token);
            if (json) PrintJson(hosts.Select(h => new { h.Id, h.Name, h.Address, h.CreatedAt, h.LastConnectedAt,
                h.StreamSettings, h.DisplayId, h.RecentApplications, h.MacAddress }));
            else PrintList(hosts, host => $"{host.Name}\t{host.Address}\t{host.Id}", "No saved Hosts.");
            return 0;
        }
        case ["discover"]:
        {
            var hosts = await new LanHostDiscoveryService().DiscoverAsync(token);
            PrintList(hosts, host => $"{host.Name}\t{host.Address}", "No Hosts discovered.");
            return 0;
        }
        case ["save-host", var label, "--target-stdin"] when json:
        {
            if (string.IsNullOrWhiteSpace(label) || label.Length > 128)
                throw new ArgumentException("Supply a device name between 1 and 128 characters.");
            var target = suppliedTarget ?? throw new ArgumentException("Supply a device address on standard input.");
            var invite = HostInvite.Parse(target);
            var endpoint = await HostEndpoint.ResolveAsync(target, null, token);
            var saved = new HostProfile(Guid.NewGuid(), label.Trim(), endpoint.MoonlightTarget, DateTimeOffset.UtcNow,
                InviteLink: invite is null ? null : target);
            await repository.MutateAsync(hosts =>
            {
                if (hosts.Any(host => string.Equals(host.Address, saved.Address, StringComparison.OrdinalIgnoreCase)))
                    throw new ArgumentException("This address already exists in the device list.");
                return [.. hosts, saved];
            }, token);
            PrintJson(new { saved.Id, saved.Name, saved.Address });
            return 0;
        }
        case ["remove-host", var profileId] when json && Guid.TryParse(profileId, out var id):
        {
            await repository.MutateAsync(hosts =>
            {
                if (!hosts.Any(host => host.Id == id))
                    throw new ArgumentException("No saved Host has that profile ID.");
                return hosts.Where(host => host.Id != id).ToArray();
            }, token);
            PrintJson(new { removed = id });
            return 0;
        }
        case ["configure-host", var profileId, .. var options] when json && Guid.TryParse(profileId, out var configuredId):
        {
            HostProfile? updated = null;
            await repository.MutateAsync(hosts =>
            {
                var entry = hosts.SingleOrDefault(host => host.Id == configuredId)
                    ?? throw new ArgumentException("No saved Host has that profile ID.");
                var (profile, displayId, _) = ApplyStreamOptions(entry, options);
                var replacement = entry with { StreamSettings = profile, DisplayId = displayId };
                updated = replacement;
                return hosts.Select(host => host.Id == configuredId ? replacement : host).ToArray();
            }, token);
            if (updated is not { } current) throw new InvalidOperationException("The saved profile could not be updated.");
            PrintJson(new { current.Id, current.Name, current.Address, current.DisplayId, current.StreamSettings });
            return 0;
        }
        case ["probe", var target]:
        {
            var (endpoint, _) = await ResolveHostAsync(target);
            var result = await new HostProbeService().ProbeAsync(endpoint, TimeSpan.FromSeconds(3), token);
            if (json) PrintJson(result);
            else Console.WriteLine(result.Detail);
            return result.IsReachable ? 0 : 2;
        }
        case ["pair", var target, .. var pairOptions] when !json && pairOptions is [] or ["--pin-stdin"]:
        {
            var (endpoint, _) = await ResolveHostAsync(target);
            var engine = GetEngine();
            var pin = suppliedPin ?? RandomNumberGenerator.GetInt32(10000).ToString("D4", CultureInfo.InvariantCulture);
            if (command.Length == 3 && (suppliedPin is null || pin.Length != 4 || !pin.All(char.IsAsciiDigit)))
                throw new ArgumentException("Expected exactly four ASCII digits on standard input.");
            if (command.Length == 2)
                Console.Error.WriteLine($"Enter PIN {pin} in PiuLink Host on {endpoint.MoonlightTarget}.");
            EnsureSuccess(await engine.PairAsync(endpoint, pin, TimeSpan.FromSeconds(65), token), "Pairing");
            Console.WriteLine("Pairing completed.");
            return 0;
        }
        case ["apps", var target]:
        {
            var (endpoint, _) = await ResolveHostAsync(target);
            var result = await GetEngine().ListAppsAsync(endpoint, TimeSpan.FromSeconds(45), token);
            EnsureSuccess(result, "Reading applications");
            PrintList(MoonlightProcessService.ParseAppList(result.StandardOutput), name => name, "No applications published.");
            return 0;
        }
        case ["displays", var target]:
        {
            var (endpoint, _) = await ResolveHostAsync(target);
            using var companion = new HostCompanionClient();
            var inventory = await companion.GetInventoryAsync(endpoint, token);
            if (json) PrintJson(inventory);
            else foreach (var display in inventory.Displays)
                Console.WriteLine($"{display.Name}\t{(display.IsVirtual ? "virtual" : "physical")}\t{display.DeviceId}");
            return 0;
        }
        case ["stream", var target, var app, .. var options] when !json:
        {
            var (endpoint, saved) = await ResolveHostAsync(target);
            var (profile, displayId, privacy) = ApplyStreamOptions(saved, options);
            var invitation = saved?.InviteLink ?? (HostInvite.Parse(target) is null ? null : target);
            return await StreamAsync(endpoint, app, profile, displayId, invitation, saved?.Name, privacy);
        }
        case ["quit", var target] when !json:
        {
            var (endpoint, _) = await ResolveHostAsync(target);
            EnsureSuccess(await GetEngine().QuitAsync(endpoint, TimeSpan.FromSeconds(35), token), "Closing the application");
            Console.WriteLine("Host application closed.");
            return 0;
        }
        case ["wake", _] or ["wake", _, _] when !json:
        {
            var (endpoint, saved) = await ResolveHostAsync(command[1]);
            var mac = command.Length == 3 ? command[2] : saved?.MacAddress;
            if (string.IsNullOrWhiteSpace(mac))
                throw new ArgumentException("Supply a MAC address or choose a saved Host with a known MAC address.");
            await new WakeOnLanService().SendAsync(endpoint, mac, token);
            Console.WriteLine("Wake-on-LAN packet sent.");
            return 0;
        }
        default:
            Console.Error.WriteLine("Invalid command or arguments. Run piulink --help.");
            return 64;
    }
}
catch (OperationCanceledException) when (token.IsCancellationRequested)
{
    return 130;
}
catch (OperationCanceledException)
{
    Console.Error.WriteLine("The PiuLink operation timed out.");
    return 1;
}
catch (Exception error) when (error is ArgumentException or FormatException)
{
    Console.Error.WriteLine(error.Message);
    return 64;
}
catch (Exception error) when (error is IOException or InvalidDataException or HttpRequestException or SocketException or Win32Exception
    or UnauthorizedAccessException or InvalidOperationException or JsonException or TimeoutException
    or AuthenticationException or CryptographicException or System.Xml.XmlException)
{
    Console.Error.WriteLine(error.Message);
    return 1;
}

async Task<(HostEndpoint Endpoint, HostProfile? Saved)> ResolveHostAsync(string target)
{
    if (string.IsNullOrWhiteSpace(target) || target.StartsWith('-'))
        throw new ArgumentException("Choose a saved Host or supply a network address.");

    var hosts = await repository.LoadAsync(token);
    HostProfile? saved;
    if (Guid.TryParse(target, out var id))
    {
        saved = hosts.FirstOrDefault(host => host.Id == id)
            ?? throw new ArgumentException("No saved Host has that profile ID.");
    }
    else
    {
        var matches = hosts.Where(host => string.Equals(host.Name, target, StringComparison.OrdinalIgnoreCase)
            || string.Equals(host.Address, target, StringComparison.OrdinalIgnoreCase)).Take(2).ToArray();
        if (matches.Length > 1)
            throw new ArgumentException("Multiple saved Hosts match. Run piulink hosts and use the profile ID.");
        saved = matches.SingleOrDefault();
    }

    return (await HostEndpoint.ResolveAsync(saved?.InviteLink ?? saved?.Address ?? target, saved?.Address, token), saved);
}

void PrintList<T>(IReadOnlyList<T> items, Func<T, string> display, string emptyText)
{
    if (json) PrintJson(items);
    else if (items.Count == 0) Console.WriteLine(emptyText);
    else foreach (var item in items) Console.WriteLine(display(item));
}

static void PrintJson<T>(T value) =>
    Console.WriteLine(JsonSerializer.Serialize(value, new JsonSerializerOptions(JsonSerializerDefaults.Web) { WriteIndented = true }));

static MoonlightQtCommandService GetEngine()
{
    var location = new MoonlightQtEngineLocator().Locate();
    return new MoonlightQtCommandService(location.ExecutablePath ?? throw new IOException(location.Detail));
}

static void EnsureSuccess(MoonlightCommandResult result, string operation)
{
    if (result.IsSuccess) return;

    var detail = string.IsNullOrWhiteSpace(result.StandardError) ? result.StandardOutput : result.StandardError;
    throw new IOException($"{operation} failed ({result.ExitCode}). {detail.Trim()}".TrimEnd());
}

static (StreamProfile Profile, string? DisplayId, bool Privacy) ApplyStreamOptions(HostProfile? saved, string[] options)
{
    var profile = saved?.StreamSettings ?? StreamProfile.Default;
    var displayId = saved?.DisplayId;
    var privacy = false;
    if (options.Length % 2 != 0)
        throw new ArgumentException("Every stream option requires a value. Run piulink --help.");

    for (var i = 0; i < options.Length; i += 2)
    {
        var value = options[i + 1];
        switch (options[i])
        {
            case "--resolution":
                profile = profile with { Resolution = value };
                break;
            case "--fps":
                profile = profile with { FramesPerSecond = ParseNumber(value, "--fps") };
                break;
            case "--bitrate":
                profile = profile with { BitrateKbps = ParseNumber(value, "--bitrate"), AutoBitrate = false };
                break;
            case "--auto-bitrate":
                profile = profile with { AutoBitrate = true, AutoBitratePreference = value };
                break;
            case "--display-id" when !string.IsNullOrWhiteSpace(value) && !value.StartsWith('-'):
                displayId = value;
                break;
            case "--display-mode":
                profile = profile with { DisplayMode = value };
                break;
            case "--codec":
                profile = profile with { VideoCodec = value };
                break;
            case "--hdr":
                profile = profile with { EnableHdr = ParseToggle(value) };
                break;
            case "--desktop-mouse":
                profile = profile with { DesktopMouseMode = ParseToggle(value) };
                break;
            case "--audio":
                profile = profile with { AudioConfiguration = value };
                break;
            case "--play-audio-on-host":
                profile = profile with { PlayAudioOnHost = ParseToggle(value) };
                break;
            case "--vsync":
                profile = profile with { EnableVsync = ParseToggle(value) };
                break;
            case "--clipboard":
                profile = profile with { ShareClipboard = ParseToggle(value) };
                break;
            case "--privacy":
                privacy = ParseToggle(value);
                break;
            default:
                throw new ArgumentException($"Invalid stream option or value: {options[i]}. Run piulink --help.");
        }
    }

    profile.Validate();
    return (profile, displayId, privacy);
}

static bool ParseToggle(string value) => value switch
{
    "on" => true,
    "off" => false,
    _ => throw new ArgumentException("Toggle values must be on or off.")
};

static int ParseNumber(string value, string option) =>
    int.TryParse(value, NumberStyles.None, CultureInfo.InvariantCulture, out var number)
        ? number : throw new ArgumentException($"{option} requires a whole number.");

async Task<int> StreamAsync(HostEndpoint endpoint, string app, StreamProfile profile, string? displayId,
    string? invitation, string? label, bool privacy)
{
    if (string.IsNullOrWhiteSpace(app) || app.TrimStart().StartsWith('-'))
        throw new ArgumentException("Supply an application name from piulink apps <host>.");

    var engine = GetEngine();
    using var companion = new HostCompanionClient();
    var permit = await AuthorizeStreamAsync(endpoint, invitation, label, nativeWindow, token);
    var inventory = await companion.GetInventoryAsync(endpoint, token);
    var display = privacy ? HostCompanionClient.ResolvePrivacyDisplay(inventory, profile)
        : HostCompanionClient.ResolveStreamDisplay(inventory, displayId, profile);
    var launchProfile = profile with { ContentAdaptive = false };

    try
    {
        var sessionId = await companion.PrepareAsync(endpoint, display, profile, token, permit);
        var liveDisplay = inventory.SupportsLiveSessionDisplays
            ? new LiveDisplayCoordinator(companion, endpoint, sessionId) : null;
        await using var session = await engine.LaunchStreamAsync(endpoint, app, launchProfile, token,
            sessionDisplayControl: liveDisplay is not null);
        using var telemetryCancellation = CancellationTokenSource.CreateLinkedTokenSource(token);
        var telemetry = DrainTelemetryAsync(session.Channel, launchProfile, liveDisplay, telemetryCancellation.Token);
        var clipboard = nativeWindow is not null && profile.ShareClipboard
            ? SyncNativeClipboardAsync(nativeWindow, companion, endpoint, sessionId, telemetryCancellation.Token)
            : Task.CompletedTask;
        try
        {
            Console.Error.WriteLine($"Streaming {app} from {endpoint.MoonlightTarget}. Close the window or press Ctrl+C to disconnect.");
            await session.WaitForExitAsync(token);
            token.ThrowIfCancellationRequested();
            if (session.ExitCode != 0)
                throw new IOException($"The streaming engine exited with code {session.ExitCode}.");
            return 0;
        }
        finally
        {
            telemetryCancellation.Cancel();
            await Task.WhenAll(telemetry, clipboard);
        }
    }
    finally
    {
        try { await companion.AbortAsync(endpoint); }
        catch (Exception error) when (error is IOException or HttpRequestException or OperationCanceledException or CryptographicException
            or System.Xml.XmlException)
        {
            Console.Error.WriteLine($"Could not release the Host display request: {error.Message}");
        }
    }
}

static async Task<string?> AuthorizeStreamAsync(HostEndpoint endpoint, string? invitation, string? label,
    NativeClientInput? nativeWindow, CancellationToken token)
{
    var access = await WindowsAccessTarget.FindAsync(endpoint, invitation, token);
    if (access is null) return null;
    label ??= endpoint.MoonlightTarget;
    if (access.RequiresComparison)
    {
        if (nativeWindow is null)
            throw new AuthenticationException("Verify this Host's identity in the PiuLink app before streaming from the command line.");
        var comparison = await nativeWindow.AskAsync("compare", label, access.Fingerprint, "", token);
        if (comparison.Decision != "approve") throw new AuthenticationException("The Host identity was not confirmed.");
    }

    Console.Error.WriteLine("Authorizing the saved device. If the Host asks, approve only this connection.");
    var authorization = await access.AuthorizeAsync(null, false, token);
    if (nativeWindow is not null)
    {
        var initialDecline = authorization.Status == "Declined";
        while (initialDecline || authorization.CanEnterPassword)
        {
            initialDecline = false;
            var decision = await nativeWindow.AskAsync("authorize", label, access.Fingerprint, authorization.Status, token);
            if (decision.Decision == "once") authorization = await access.AuthorizeAsync(null, true, token);
            else if (decision.Decision == "password" && decision.Password is { Length: > 0 and <= 128 } password)
                authorization = await access.AuthorizeAsync(password, false, token);
            else throw new AuthenticationException("The client window returned an invalid authorization choice.");
        }
    }
    else if (authorization.Status == "PasswordRequired")
    {
        Console.Error.WriteLine("Requesting one-time approval on the Host.");
        authorization = await access.AuthorizeAsync(null, true, token);
    }

    return authorization.Status == "Authorized" && !string.IsNullOrEmpty(authorization.LaunchPermit)
        ? authorization.LaunchPermit
        : throw new IOException("The Host did not authorize this connection. Approve it on the Host or connect using the PiuLink app.");
}

static async Task DrainTelemetryAsync(PiuLinkEngineChannel channel, StreamProfile profile,
    LiveDisplayCoordinator? liveDisplay, CancellationToken token)
{
    try
    {
        if (!profile.AutoBitrate)
            await channel.SendAsync(PiuLinkEngineCommand.SetBitrate(profile.BitrateKbps), token);
        await channel.SendAsync(PiuLinkEngineCommand.SetContentAdaptive(profile.ContentAdaptive), token);
        await foreach (var sample in channel.ReadTelemetryAsync(token))
            if (liveDisplay is not null && await liveDisplay.HandleTelemetryAsync(channel, sample, token) is { } status)
                Console.Error.WriteLine(status);
    }
    catch (OperationCanceledException) when (token.IsCancellationRequested) { }
    catch (Exception error) when (error is IOException or InvalidDataException or InvalidOperationException or JsonException)
    {
        Console.Error.WriteLine($"Engine telemetry unavailable: {error.Message}");
    }
}

static async Task SyncNativeClipboardAsync(NativeClientInput window, HostCompanionClient companion, HostEndpoint endpoint,
    string sessionId, CancellationToken token)
{
    try
    {
        using var channel = await companion.OpenClipboardAsync(endpoint, sessionId, token);
        StreamClipboardSync? sync = null;
        while (!token.IsCancellationRequested)
        {
            try
            {
                using var request = CancellationTokenSource.CreateLinkedTokenSource(token);
                request.CancelAfter(TimeSpan.FromSeconds(3));
                if (await window.ClipboardAsync(null, null, request.Token) is { } snapshot)
                {
                    sync ??= new(snapshot.Sequence);
                    await sync.PollAsync(snapshot.Sequence, (sequence, text, cancellation) =>
                        window.ClipboardAsync(sequence, text, cancellation), channel.ExchangeAsync, request.Token);
                }
            }
            catch (HttpRequestException error) when (error.StatusCode == HttpStatusCode.NotFound) { return; }
            catch (HttpRequestException error) when (error.StatusCode is null or HttpStatusCode.Forbidden or HttpStatusCode.ServiceUnavailable) { }
            catch (OperationCanceledException) when (!token.IsCancellationRequested) { }
            await Task.Delay(300, token);
        }
    }
    catch (OperationCanceledException) when (token.IsCancellationRequested) { }
    catch (Exception error) when (error is IOException or HttpRequestException or JsonException or InvalidOperationException)
    {
        // Clipboard values and serialized messages must never reach diagnostics.
        Console.Error.WriteLine($"Text clipboard stopped ({error.GetType().Name}).");
    }
}
