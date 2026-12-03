using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Text.Json;
using PiuLink.Host.Core.Sunshine;
using PiuLink.Host.Services;

namespace PiuLink.Host;

public partial class MainWindow
{
    private long _nextManagedIdleDriverCheck;

    private async Task NormalizeIdleManagedDisplayAsync(SunshineDeviceCredential credential)
    {
        var now = Environment.TickCount64;
        if (now < _nextManagedIdleDriverCheck || !VirtualDisplayControlService.IsBundledAdapter()) return;
        _nextManagedIdleDriverCheck = now + 15000;
        if (DisplayRecoveryJournal.Pending ||
            !DisplayTopologyService.CanDisableManagedVirtualDisplay(DisplayRecoveryJournal.ManagedVirtualAdapterInstance)) return;

        using var writer = DisplayRecoveryJournal.AcquireSessionWriter();
        if (DisplayRecoveryJournal.Pending || _virtualDisplayBusy || _remoteDisplaySettingsBusy) return;
        var status = await ProbeManagedDisplayAsync(credential, CancellationToken.None);
        if (!status.Available || !status.Enabled) return;
        var current = await _sunshineApi.GetOverviewAsync(credential.Username, credential.Secret);
        if (current.HasActiveStreams || current.HasCurrentApplication || _virtualDisplayBusy || _remoteDisplaySettingsBusy) return;
        // This upgrade path releases only a detached installer-owned adapter.
        // The restore helper and the interactive Rust worker both recheck the active CCD paths.
        await DisplayRecoveryJournal.RestoreManagedDriverAsync(_sunshineApi, credential);
    }

    private async Task<SunshineApiClient.ManagedVirtualDisplayStatus> ProbeManagedDisplayAsync(
        SunshineDeviceCredential credential, CancellationToken token)
    {
        if (!VirtualDisplayControlService.IsBundledAdapter()) return new(false, false);
        try {
            return await _sunshineApi.ManagedVirtualDisplayAsync("status", credential.Username, credential.Secret, token);
        } catch (Exception error) when (error is HttpRequestException or IOException or JsonException) {
            return new(false, false);
        }
    }

    private async Task<DisplayCompanionServer.ManagedVirtualInventory?> GetManagedVirtualDisplayInventoryAsync(
        SunshineDisplayState state, CancellationToken token)
    {
        var credential = ReadSunshineCredential();
        if (credential is null) return null;
        var status = await ProbeManagedDisplayAsync(credential, token);
        if (!status.Available) return null;
        var entry = DisplayRecoveryJournal.Read();
        var selected = entry is { Phase: "Ready" or "Streaming", ManagedVirtual.SuperScreen: true };
        var alias = selected
            ? state.Displays.SingleOrDefault(display => display.IsVirtual &&
                string.Equals(display.DeviceId, entry!.ManagedVirtual!.TargetDeviceId, StringComparison.OrdinalIgnoreCase))
            : null;
        return new(status.Enabled, alias, selected);
    }

    private static DisplayCompanionServer.VirtualExtensionState? ReadManagedVirtualExtension(
        DisplayRecoveryJournal.Entry entry, DisplayTopologyService.SessionOutput[] outputs, bool available)
    {
        var extension = entry.ManagedVirtual is { SuperScreen: false } managed
            ? outputs.SingleOrDefault(output => output.Key == managed.TargetKey && output.Active)
            : null;
        if (!available && entry.ManagedVirtual is null) return null;
        return new(available && !entry.Exclusive && outputs.Any(o => o.Active && o.Capture && !o.Virtual),
            extension is not null, extension?.Capture == true, extension == null ? null : entry.ManagedVirtual?.TargetDeviceId);
    }

    private async Task<DisplayRecoveryJournal.Entry> BeginManagedVirtualLeaseAsync(
        DisplayRecoveryJournal.Entry entry, bool superScreen, SunshineDeviceCredential credential, CancellationToken token)
    {
        var status = await ProbeManagedDisplayAsync(credential, token);
        if (!status.Available) throw new InvalidOperationException("output_unavailable");
        var existing = entry.ManagedVirtual;
        if (existing != null && existing.SuperScreen != superScreen)
            throw new InvalidOperationException("output_protected");
        if (existing is not { DriverRestored: false })
            entry = entry with { ManagedVirtual = new(superScreen, status.Enabled) };
        token.ThrowIfCancellationRequested();
        if (DisplayRecoveryJournal.IsAborted(entry.Owner, entry.RequestId))
            throw new OperationCanceledException("Display preparation was cancelled.");
        // This write also covers a crash while the broker is enabling the device.
        DisplayRecoveryJournal.Save(entry);
        if (!status.Enabled)
        {
            status = await _sunshineApi.ManagedVirtualDisplayAsync("enable", credential.Username, credential.Secret,
                CancellationToken.None, entry.RequestId, entry.Owner);
            if (!status.Available || !status.Enabled)
                throw new IOException("Windows did not start the managed virtual display adapter.");
        }
        return entry;
    }

    private static async Task<DisplayTopologyService.ManagedVirtualTarget> WaitForManagedVirtualTargetAsync(string? key = null,
        bool active = false)
    {
        var deadline = Stopwatch.StartNew();
        while (deadline.Elapsed < TimeSpan.FromSeconds(8))
        {
            try
            {
                var targets = DisplayTopologyService.ManagedVirtualTargets(DisplayRecoveryJournal.ManagedVirtualAdapterInstance);
                if (targets.Length > 1)
                    throw new InvalidOperationException("The installer-owned adapter exposes more than one virtual target.");
                if (targets.Length == 1 && (key == null || targets[0].Key == key) && (!active || targets[0].Source != null))
                    return targets[0];
            }
            catch (System.ComponentModel.Win32Exception) when (deadline.Elapsed < TimeSpan.FromSeconds(7))
            {
                // Device notifications can temporarily race CCD enumeration.
            }
            await Task.Delay(125);
        }
        throw new IOException("Windows did not expose a unique managed virtual display.");
    }

    private async Task PrepareManagedSuperScreenAsync(SunshineDeviceCredential credential, int? width, int? height,
        int? scalePercent, DisplayTopologyService.Snapshot idleDesktop, CancellationToken token)
    {
        var before = DisplayRecoveryJournal.Read() ?? throw new InvalidOperationException("Display preparation expired.");
        _physicalDesktopSnapshot = idleDesktop;
        _physicalDisplayRecovery.CaptureBaseline(idleDesktop.Layout);
        _pendingDisplayScale = null;
        if (DisplayTopologyService.ReadDesktopState().PhysicalOnly)
            WindowPlacementService.CaptureSessionDesktop(idleDesktop.Layout);
        var entry = await BeginManagedVirtualLeaseAsync(before, true, credential, token);
        var slot = await WaitForManagedVirtualTargetAsync();
        token.ThrowIfCancellationRequested();
        if (DisplayRecoveryJournal.IsAborted(entry.Owner, entry.RequestId))
            throw new OperationCanceledException("Display preparation was cancelled.");
        DisplayTopologyService.ActivateManagedVirtualDesktopOnly(DisplayRecoveryJournal.ManagedVirtualAdapterInstance, slot.Key);
        slot = await WaitForManagedVirtualTargetAsync(slot.Key, active: true);
        var source = slot.Source!;
        if (width.HasValue && !DisplayTopologyService.SetTemporaryDisplayMode(source, width.Value, height!.Value,
                DisplayRequestContext.FramesPerSecond.Value ?? 60))
            throw new InvalidOperationException("The selected virtual screen does not support the requested mode.");
        if (scalePercent.HasValue && !DisplayTopologyService.SetDisplayScale(source, scalePercent.Value))
            throw new InvalidOperationException("Windows could not set scaling for the managed virtual screen.");
        var (state, target) = await FindManagedVirtualCaptureAsync(credential, source);
        if (DisplayTopologyService.CaptureOutputKey(source, null) != slot.Key)
            throw new InvalidOperationException("The managed capture output changed during preparation.");
        DisplayRecoveryJournal.Save(entry with { ManagedVirtual = entry.ManagedVirtual! with {
            TargetDeviceId = target.DeviceId, TargetKey = slot.Key
        } });
        _displayState = state with { SelectedDeviceId = target.DeviceId, ExclusiveDisplay = true, SmartDisplay = width.HasValue };
        WindowPlacementService.BeginSessionDesktopTransition();
        ClearPendingDisplaySettings();
        await RegisterPreparedDisplayLeaseAsync(credential, target, true, CancellationToken.None,
            transientRoute: true, output: target.DeviceId);
    }

    private async Task<(SunshineDisplayState State, SunshineDisplay Target)> FindManagedVirtualCaptureAsync(
        SunshineDeviceCredential credential, string source)
    {
        var deadline = Stopwatch.StartNew();
        do
        {
            var state = await _sunshineApi.GetDisplayStateAsync(credential.Username, credential.Secret, CancellationToken.None);
            var target = state.Displays.SingleOrDefault(display => display.IsVirtual && display.Bounds != null &&
                string.Equals(display.DisplayName, source, StringComparison.OrdinalIgnoreCase));
            if (target != null && Guid.TryParse(target.DeviceId, out _)) return (state, target);
            await Task.Delay(125);
        }
        while (deadline.Elapsed < TimeSpan.FromSeconds(3));
        throw new IOException("The streaming engine did not enumerate the active virtual display.");
    }

    private async Task<DisplayRecoveryJournal.Entry> OpenManagedVirtualExtensionAsync(DisplayRecoveryJournal.Entry entry,
        string captureKey, SunshineDeviceCredential credential, CancellationToken token)
    {
        var outputs = DisplayTopologyService.SessionOutputs(captureKey);
        if (entry.Exclusive || !outputs.Any(o => o.Active && o.Capture && !o.Virtual) ||
            !DisplayTopologyService.HasKnownPhysicalDisplay())
            throw new InvalidOperationException("output_protected");
        if (entry.ManagedVirtual is { SuperScreen: false, TargetKey: { } existing } &&
            outputs.Any(o => o.Key == existing && o.Active)) return entry;
        if (entry.ManagedVirtual != null || DisplayTopologyService.ManagedVirtualTargets(DisplayRecoveryJournal.ManagedVirtualAdapterInstance)
                .Any(target => target.Source != null))
            throw new InvalidOperationException("output_protected");

        var before = DisplayTopologyService.CaptureDesktop();
        try
        {
            var next = await BeginManagedVirtualLeaseAsync(entry, false, credential, token);
            var slot = await WaitForManagedVirtualTargetAsync();
            next = next with { ManagedVirtual = next.ManagedVirtual! with { TargetKey = slot.Key } };
            DisplayRecoveryJournal.Save(next);
            DisplayTopologyService.SetSessionOutput(captureKey, slot.Key, true, original: entry.Desktop);
            if (!DisplayTopologyService.ManagedExtensionPreservesDesktop(before, slot.Key))
                throw new IOException("Windows changed an existing display while adding the extension.");
            slot = await WaitForManagedVirtualTargetAsync(slot.Key, active: true);
            var (_, target) = await FindManagedVirtualCaptureAsync(credential, slot.Source!);
            next = next with { ManagedVirtual = next.ManagedVirtual! with { TargetDeviceId = target.DeviceId } };
            DisplayRecoveryJournal.Save(next);
            return next;
        }
        catch (Exception original)
        {
            var partial = DisplayRecoveryJournal.Read();
            if (partial?.ManagedVirtual is not { SuperScreen: false } managed) throw;
            try {
                if (!DisplayTopologyService.RestoreDesktop(before, forceRedrive: false))
                    throw new IOException("Windows did not restore the pre-extension desktop.");
                if (!managed.InitiallyEnabled)
                    await DisplayRecoveryJournal.RestoreManagedDriverAsync(_sunshineApi, credential);
                DisplayRecoveryJournal.Save(entry);
            } catch (Exception rollback) {
                throw new InvalidOperationException("output_restore_pending", new AggregateException(original, rollback));
            }
            throw new InvalidOperationException("output_unavailable", original);
        }
    }

    private async Task<DisplayRecoveryJournal.Entry> CloseManagedVirtualExtensionAsync(DisplayRecoveryJournal.Entry entry,
        string captureKey, SunshineDeviceCredential credential)
    {
        if (entry.ManagedVirtual is not { SuperScreen: false } managed) return entry;
        if (entry.Exclusive || captureKey == managed.TargetKey ||
            !DisplayTopologyService.SessionOutputs(captureKey).Any(o => o.Active && o.Capture && !o.Virtual))
            throw new InvalidOperationException("output_protected");
        var live = DisplayTopologyService.ManagedVirtualTargets(DisplayRecoveryJournal.ManagedVirtualAdapterInstance)
            .Where(target => target.Source != null).ToArray();
        if (live.Length > 0)
        {
            if (live.Length != 1 || live[0].Key != managed.TargetKey)
                throw new InvalidOperationException("output_restore_pending");
            DisplayTopologyService.SetSessionOutput(captureKey, live[0].Key, false);
        }
        if (!managed.InitiallyEnabled)
        {
            try { await DisplayRecoveryJournal.RestoreManagedDriverAsync(_sunshineApi, credential); }
            catch (Exception error) when (error is IOException or HttpRequestException)
            {
                throw new InvalidOperationException("output_restore_pending", error);
            }
        }
        var next = entry with { ManagedVirtual = null };
        DisplayRecoveryJournal.Save(next);
        return next;
    }
}
