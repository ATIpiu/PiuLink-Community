using PiuLink.Mac;

internal static class MacHostLoginStartupTests
{
    internal static async Task CheckAsync()
    {
        string root = Path.Combine(Path.GetTempPath(), "piulink-login-test-" + Guid.NewGuid().ToString("N"));
        string settings = Path.Combine(root, "host-login.json");
        MacLoginItemStatus status = MacLoginItemStatus.Off;
        int registrationCount = 0;
        Guid chosen = Guid.NewGuid();
        Guid another = Guid.NewGuid();
        int inventoryReads = 0;
        var started = new List<uint?>();
        var displays = new[] { new MacHostDisplay(40, 1920, 1080, true, 0, 0), new MacHostDisplay(41, 1920, 1080, false, 1920, 0) };
        Task<IReadOnlyList<MacHostDisplay>> ListDisplays()
        {
            inventoryReads++;
            return Task.FromResult<IReadOnlyList<MacHostDisplay>>(displays);
        }
        Task Start(uint? id)
        {
            started.Add(id);
            return Task.CompletedTask;
        }
        MacHostLoginStartup Load(bool mayUnregister = true)
        {
            var result = new MacHostLoginStartup(settings, () => status, enable =>
            {
                registrationCount++;
                if (!enable && !mayUnregister) return false;
                status = enable ? MacLoginItemStatus.NeedsApproval : MacLoginItemStatus.Off;
                return true;
            }, () => throw new InvalidOperationException("Test cannot open System Settings."),
                id => id is 9 or 41 ? chosen : another);
            result.Refresh();
            return result;
        }
        static void Expect(bool success, string scenario)
        {
            if (!success) throw new InvalidOperationException(scenario);
        }
        try
        {
            var app = Load();
            Expect(!app.Enabled && await app.StartOnceAsync(ListDisplays, Start) is null && inventoryReads == 0 &&
                registrationCount == 0 && !File.Exists(settings), "Host login startup requires an explicit action.");
            Expect(app.SetEnabled(true, 9) is null && app.Enabled && app.Status == MacLoginItemStatus.NeedsApproval,
                "The user's preferred display is saved with the pending registration.");
            app = Load();
            Expect(await app.StartOnceAsync(ListDisplays, Start) is null && inventoryReads == 0 && started.Count == 0,
                "Pending or revoked system approval prevents starting.");

            status = MacLoginItemStatus.Enabled;
            app = Load();
            Expect(await app.StartOnceAsync(ListDisplays, Start) is null && started.SequenceEqual(new uint?[] { 41 }) &&
                await app.StartOnceAsync(ListDisplays, Start) is null && inventoryReads == 1,
                "An approved application starts once on the same persistent display with a new Quartz ID.");
            app = Load();
            Expect(await app.StartOnceAsync(() => Task.FromResult<IReadOnlyList<MacHostDisplay>>([displays[0]]), Start) is not null &&
                started.Count == 1, "A missing display never falls back to the primary display.");
            app = Load();
            Expect(await app.StartOnceAsync(() => Task.FromResult<IReadOnlyList<MacHostDisplay>>([displays[1], displays[1] with { Id = 9 }]),
                    Start) is not null && started.Count == 1, "Ambiguous persistent display identity prevents starting.");
            app = Load();
            Expect(await app.StartOnceAsync(() =>
                {
                    status = MacLoginItemStatus.NeedsApproval;
                    return ListDisplays();
                }, Start) is null && started.Count == 1, "Approval revoked during display discovery prevents starting.");

            status = MacLoginItemStatus.Enabled;
            app = Load(mayUnregister: false);
            Expect(app.SetEnabled(false, null) is not null && !app.Enabled && status == MacLoginItemStatus.Enabled,
                "Turning off Host startup takes effect even if macOS cannot remove the login item.");
            Expect(await Load().StartOnceAsync(ListDisplays, Start) is null && started.Count == 1,
                "A stale system item cannot override a fresh disabled preference.");

            app = Load();
            Expect(app.SetEnabled(true, null) is null && await Load().StartOnceAsync(ListDisplays, Start) is null &&
                started.SequenceEqual(new uint?[] { 41, null }), "An explicit automatic selection still follows the primary display.");
            app = Load();
            Expect(await app.StartOnceAsync(() =>
                {
                    Expect(app.SetEnabled(false, null) is null && status == MacLoginItemStatus.Off,
                        "Disabling removes the registration in the successful case.");
                    return ListDisplays();
                }, Start) is null && started.Count == 2, "Disabling while the inventory loads cancels auto-start.");
            Console.WriteLine("Mac Host login startup checks passed.");
        }
        finally { if (Directory.Exists(root)) Directory.Delete(root, recursive: true); }
    }
}
