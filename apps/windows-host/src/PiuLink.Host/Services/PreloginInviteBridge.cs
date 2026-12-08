using System.IO;
using System.Security.Cryptography;
using System.Text.Json;
using PiuLink.Host.Core.Diagnostics;
using PiuLink.Rendezvous;

namespace PiuLink.Host.Services;

internal static class PreloginInviteBridge
{
    private sealed record Snapshot(string Owner, string Service, bool AllowDeviceAccess);

    private static string StatePath()
    {
        var localAppData = Environment.GetEnvironmentVariable("PIULINK_PROFILE_LOCALAPPDATA");
        if (string.IsNullOrWhiteSpace(localAppData))
            localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        return Path.Combine(localAppData, "PiuLink", "prelogin-invite.bin");
    }

    internal static void Save(string owner, string service, bool allowDeviceAccess)
    {
        try
        {
            var path = StatePath();
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            var json = JsonSerializer.SerializeToUtf8Bytes(new Snapshot(owner, service, allowDeviceAccess));
            var protectedBytes = ProtectedData.Protect(json, null, DataProtectionScope.LocalMachine);
            var temp = path + ".tmp";
            File.WriteAllBytes(temp, protectedBytes);
            File.Move(temp, path, overwrite: true);
        }
        catch
        {
            // Pre-login WAN persistence is best-effort and must not block normal invitations.
        }
    }

    internal static void Clear()
    {
        try
        {
            var path = StatePath();
            if (File.Exists(path)) File.Delete(path);
        }
        catch { }
    }

    internal static async Task RunAsync(CancellationToken token)
    {
        Snapshot? state;
        try
        {
            var path = StatePath();
            if (!File.Exists(path)) return;
            var protectedBytes = await File.ReadAllBytesAsync(path, token);
            var json = ProtectedData.Unprotect(protectedBytes, null, DataProtectionScope.LocalMachine);
            state = JsonSerializer.Deserialize<Snapshot>(json);
            if (state is null || string.IsNullOrWhiteSpace(state.Owner) || string.IsNullOrWhiteSpace(state.Service))
                return;
        }
        catch
        {
            return;
        }

        using var log = new LocalLog();
        await log.WriteAsync("Pre-login WAN direct-invite bridge started.");
        using var session = CancellationTokenSource.CreateLinkedTokenSource(token);
        Task? punch = null;
        try
        {
            while (!session.Token.IsCancellationRequested)
            {
                try
                {
                    var port = RustHostPortConfig.HttpPort;
                    var invite = await InvitePublisher.PublishAsync(state.Owner, session.Token, state.Service, port);
                    if (punch is null || punch.IsCompleted)
                    {
                        punch = DirectInviteHost.RunAsync(
                            state.Owner,
                            invite,
                            (_, _) => Task.FromResult(false),
                            msg => log.WriteAsync("[prelogin] " + msg),
                            session.Token,
                            state.AllowDeviceAccess ? () => true : null);
                    }
                }
                catch (OperationCanceledException) when (session.Token.IsCancellationRequested)
                {
                    break;
                }
                catch (Exception ex)
                {
                    await log.WriteAsync("Pre-login WAN bridge retry: " + ex.GetType().Name);
                }

                await Task.Delay(TimeSpan.FromSeconds(30), session.Token);
            }
        }
        catch (OperationCanceledException) when (session.Token.IsCancellationRequested) { }
        finally
        {
            session.Cancel();
            if (punch is not null)
            {
                try { await punch; } catch { }
            }
            await log.WriteAsync("Pre-login WAN direct-invite bridge stopped.");
        }
    }
}
