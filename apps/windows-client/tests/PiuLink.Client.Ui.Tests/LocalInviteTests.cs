using System.IO;
using System.Text.Json;
using PiuLink.Client;
using PiuLink.Client.Core.Models;
using PiuLink.Rendezvous;

internal static class LocalInviteTests
{
    public static void CheckStateSelection()
    {
        var directory = Directory.CreateTempSubdirectory("piulink-local-invite-");
        try
        {
            var engine = Directory.CreateDirectory(Path.Combine(directory.FullName, "engine")).FullName;
            var rust = Directory.CreateDirectory(Path.Combine(directory.FullName, "RustHost")).FullName;
            var legacy = Directory.CreateDirectory(Path.Combine(engine, "config")).FullName;
            var current = Guid.NewGuid();
            var previous = Guid.NewGuid();
            var rustState = Path.Combine(rust, "state.json");
            File.WriteAllText(rustState, State(current));
            File.WriteAllText(Path.Combine(legacy, "sunshine_state.json"), State(previous));

            void Expect(Guid? expected, string scenario)
            {
                if (RemoteComputer.ReadInstalledHostId(engine, rust) != expected) throw new Exception(scenario);
            }
            Expect(null, "Uninstalled Host with two retained profiles");
            foreach (var legacyName in new[] { "sunshine.exe", "PiuLink.Engine.exe" })
            {
                var legacyEngine = Path.Combine(engine, legacyName);
                File.WriteAllText(legacyEngine, "");
                Expect(previous, "Legacy Host with unused Rust state");
                File.Delete(legacyEngine);
            }
            File.WriteAllText(Path.Combine(engine, "piulink-stream-host.exe"), "");
            Expect(current, "Rust Host with old Sunshine state");
            File.WriteAllText(Path.Combine(engine, "sunshine.exe"), "");
            Expect(current, "Coexisting binaries follow Host selection");
            foreach (var malformed in new[] { "{", "[]", "null", "{}", "{\"root\":0}", "{\"root\":{}}",
                         "{\"root\":{\"uniqueid\":1}}", "{\"root\":{\"uniqueid\":\"invalid\"}}" })
            {
                File.WriteAllText(rustState, malformed);
                Expect(null, "Invalid active profile must not fall back to stale identity");
            }
            File.Delete(rustState);
            Expect(null, "Missing active state with retained legacy state");
            File.WriteAllText(rustState, State(current));
            Expect(current, "Recovered state is visible without restarting the client");
            Console.WriteLine("PASS Installed Rust and legacy identities, stale profiles, malformed and recovered state.");
        }
        finally { directory.Delete(true); }
    }

    private static string State(Guid id) => JsonSerializer.Serialize(new { root = new { uniqueid = id } });

    public static async Task CheckInstalledAsync()
    {
        var profile = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "PiuLink", "RustHost", "state.json");
        using var state = JsonDocument.Parse(File.ReadAllText(profile));
        var root = state.RootElement.GetProperty("root");
        var id = root.GetProperty("uniqueid").GetGuid();
        var pairings = root.GetProperty("named_devices").GetArrayLength();
        if (pairings == 0) throw new Exception("This check requires an installed paired Rust Host.");

        // The canceled token distinguishes rejection before resolution from reaching the resolver.
        // All invite service URLs are also loopback-only, including the independent remote identity.
        var local = await CheckInviteAsync(id);
        var remote = await CheckInviteAsync(Guid.NewGuid());
        Console.WriteLine($"PairedDevices={pairings} LocalHistorySelf={local.history} LocalResolveSelf={local.resolve} " +
            $"RemoteHistorySelf={remote.history} RemoteResolveSelf={remote.resolve}");
        if (local != (true, true) || remote != (false, false))
            throw new Exception("The installed identity did not agree across history and connection.");
    }

    private static async Task<(bool history, bool resolve)> CheckInviteAsync(Guid id)
    {
        var invite = HostInvite.FromOwner("offline-suite-test", id, "https://127.0.0.1:1").Link;
        var profile = new HostProfile(Guid.NewGuid(), "Guest", "127.0.0.1", DateTimeOffset.UtcNow, InviteLink: invite);
        var history = RemoteComputer.IsSelf(profile);
        try { await RemoteComputer.ResolveAsync(invite, profile.Address, new CancellationToken(true)); }
        catch (InvalidOperationException ex) when (ex.Message == RemoteComputer.SelfMessage) { return (history, true); }
        catch (OperationCanceledException) { return (history, false); }
        throw new Exception("Canceled invite resolution unexpectedly completed.");
    }
}
