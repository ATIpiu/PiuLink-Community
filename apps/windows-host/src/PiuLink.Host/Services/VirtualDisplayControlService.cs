using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Text.RegularExpressions;
using Microsoft.Win32;

namespace PiuLink.Host.Services;

internal sealed record VirtualDisplayDeviceStatus(
    bool Installed,
    bool Enabled,
    string? InstanceId,
    string DisplayName,
    uint? ProblemCode)
{
    public bool StateKnown { get; init; } = true;
}

internal sealed record VirtualDisplayActionResult(
    bool Succeeded,
    bool Cancelled,
    string Message,
    VirtualDisplayDeviceStatus Status);

/// <summary>
/// Controls only the explicitly allow-listed MikeTheTech virtual display device.
/// The UI remains unelevated; Windows displays a UAC prompt for the single
/// enable/disable operation.
/// </summary>
internal sealed partial class VirtualDisplayControlService
{
    private const string EnumRoot = @"SYSTEM\CurrentControlSet\Enum\ROOT\DISPLAY";
    private const string AllowedHardwareId = @"Root\MttVDD";
    private const uint CrSuccess = 0;
    private const uint DnStarted = 0x00000008;
    private const uint CmProbDisabled = 22;

    public VirtualDisplayDeviceStatus Inspect(string? expectedInstanceId = null)
    {
        using var displayRoot = Registry.LocalMachine.OpenSubKey(EnumRoot);
        if (displayRoot is null)
        {
            return MissingStatus();
        }

        var candidates = new List<VirtualDisplayDeviceStatus>();
        foreach (var deviceKeyName in displayRoot.GetSubKeyNames())
        {
            var instanceId = $@"ROOT\DISPLAY\{deviceKeyName}";
            if (expectedInstanceId != null && !string.Equals(instanceId, expectedInstanceId, StringComparison.OrdinalIgnoreCase)) continue;
            if (!AllowedInstanceId().IsMatch(instanceId))
            {
                continue;
            }

            using var deviceKey = displayRoot.OpenSubKey(deviceKeyName);
            if (deviceKey is null || !HasAllowedHardwareId(deviceKey))
            {
                continue;
            }

            var displayName = deviceKey.GetValue("FriendlyName") as string;
            if (string.IsNullOrWhiteSpace(displayName))
            {
                displayName = "Virtual Display Driver";
            }

            var locateResult = CM_Locate_DevNode(out var deviceNode, instanceId, 0);
            if (locateResult != CrSuccess)
            {
                candidates.Add(new(true, false, instanceId, displayName, null) { StateKnown = false });
                continue;
            }

            var statusResult = CM_Get_DevNode_Status(
                out var nodeStatus,
                out var problemCode,
                deviceNode,
                0);
            if (statusResult != CrSuccess)
            {
                candidates.Add(new(true, false, instanceId, displayName, null) { StateKnown = false });
                continue;
            }

            var enabled = problemCode != CmProbDisabled && (nodeStatus & DnStarted) != 0;
            candidates.Add(new VirtualDisplayDeviceStatus(
                true,
                enabled,
                instanceId,
                displayName,
                problemCode == 0 ? null : problemCode));
        }

        return SelectCandidate(candidates);
    }

    internal static VirtualDisplayDeviceStatus SelectCandidate(IReadOnlyList<VirtualDisplayDeviceStatus> candidates)
    {
        var present = candidates.Where(candidate => candidate.StateKnown).ToArray();
        if (present.Length > 1)
        {
            var bundled = present.FirstOrDefault(candidate =>
                string.Equals(candidate.InstanceId, VirtualDisplaySetup.InstanceId, StringComparison.OrdinalIgnoreCase));
            if (bundled is not null)
            {
                return bundled;
            }
            var enabledOnly = present.Where(candidate => candidate.Enabled).ToArray();
            if (enabledOnly.Length == 1)
            {
                return enabledOnly[0];
            }
            if (enabledOnly.Length == 0)
            {
                return present.FirstOrDefault(candidate => candidate.ProblemCode is null or CmProbDisabled)
                    ?? present[^1];
            }
            return new(true, true, null,
                "Multiple virtual display instances; choose an instance before changing driver state.", null) { StateKnown = false };
        }
        return present.FirstOrDefault() ?? candidates.FirstOrDefault() ?? MissingStatus();
    }

    internal static string[] GetConflictingVirtualDisplayAdapters() =>
        EnumerateConflictingVirtualDisplayAdapters()
            .Select(item => item.DisplayName)
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToArray();

    private static (string InstanceId, string DisplayName)[] EnumerateConflictingVirtualDisplayAdapters()
    {
        using var displayRoot = Registry.LocalMachine.OpenSubKey(EnumRoot);
        if (displayRoot is null) return [];

        var activeConflicts = new List<(string InstanceId, string DisplayName)>();
        foreach (var deviceKeyName in displayRoot.GetSubKeyNames())
        {
            var instanceId = $@"ROOT\DISPLAY\{deviceKeyName}";
            if (!AllowedInstanceId().IsMatch(instanceId))
            {
                continue;
            }
            using var deviceKey = displayRoot.OpenSubKey(deviceKeyName);
            if (deviceKey is null || HasAllowedHardwareId(deviceKey))
            {
                continue;
            }

            if (CM_Locate_DevNode(out var deviceNode, instanceId, 0) != CrSuccess ||
                CM_Get_DevNode_Status(out var nodeStatus, out var problemCode, deviceNode, 0) != CrSuccess)
            {
                continue;
            }

            if (problemCode == CmProbDisabled || (nodeStatus & DnStarted) == 0)
            {
                continue;
            }

            var name = deviceKey.GetValue("FriendlyName") as string
                ?? deviceKey.GetValue("DeviceDesc") as string
                ?? instanceId;
            var semi = name.LastIndexOf(';');
            if (semi >= 0 && semi + 1 < name.Length)
            {
                name = name[(semi + 1)..];
            }
            activeConflicts.Add((instanceId, string.IsNullOrWhiteSpace(name) ? instanceId : name.Trim()));
        }
        return activeConflicts.ToArray();
    }

    public async Task<VirtualDisplayActionResult> SetEnabledAsync(
        bool enabled,
        CancellationToken cancellationToken = default)
    {
        var before = Inspect();
        if (!before.Installed || !before.StateKnown || string.IsNullOrWhiteSpace(before.InstanceId))
        {
            return new VirtualDisplayActionResult(
                false,
                false,
                "Install the supported virtual display driver first.",
                before);
        }

        if (before.Enabled == enabled &&
            (!enabled || DisplayTopologyService.HasAvailableVirtualTarget()))
        {
            return new VirtualDisplayActionResult(
                true,
                false,
                enabled ? "The virtual display is already active." : "The virtual display is already off.",
                before);
        }

        // Revalidate immediately before elevation. No user-controlled path or argument is accepted.
        if (!IsAllowedInstalledDevice(before.InstanceId))
        {
            return new VirtualDisplayActionResult(
                false,
                false,
                "The installed display device did not match PiuLink's safety allow-list.",
                before);
        }

        var conflicts = enabled ? EnumerateConflictingVirtualDisplayAdapters() : [];
        var needsRestartWithoutMonitor = enabled && before.Enabled;
        ProcessStartInfo startInfo;
        if (enabled && (conflicts.Length > 0 || needsRestartWithoutMonitor))
        {
            var script = BuildIsolatedEnableScript(before.InstanceId, conflicts.Select(c => c.InstanceId).ToArray());
            var encoded = Convert.ToBase64String(System.Text.Encoding.Unicode.GetBytes(script));
            startInfo = new ProcessStartInfo
            {
                FileName = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"),
                Arguments = $"-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand {encoded}",
                UseShellExecute = true,
                Verb = "runas",
                WindowStyle = ProcessWindowStyle.Hidden
            };
        }
        else
        {
            var verb = enabled ? "/enable-device" : "/disable-device";
            startInfo = new ProcessStartInfo
            {
                FileName = Path.Combine(Environment.SystemDirectory, "pnputil.exe"),
                Arguments = $"{verb} \"{before.InstanceId}\"",
                UseShellExecute = true,
                Verb = "runas",
                WindowStyle = ProcessWindowStyle.Hidden
            };
        }

        try
        {
            using var process = Process.Start(startInfo);
            if (process is null)
            {
                return new VirtualDisplayActionResult(
                    false,
                    false,
                    "Windows could not start the driver control request.",
                    Inspect());
            }

            await process.WaitForExitAsync(cancellationToken);
            if (process.ExitCode != 0)
            {
                return new VirtualDisplayActionResult(
                    false,
                    false,
                    $"Windows returned driver control error {process.ExitCode}.",
                    Inspect());
            }
        }
        catch (Win32Exception exception) when (exception.NativeErrorCode == 1223)
        {
            return new VirtualDisplayActionResult(
                false,
                true,
                "The Windows permission prompt was cancelled.",
                Inspect());
        }

        VirtualDisplayDeviceStatus after = Inspect(before.InstanceId);
        for (var attempt = 0; attempt < 10 && after.Enabled != enabled; attempt++)
        {
            await Task.Delay(TimeSpan.FromMilliseconds(350), cancellationToken);
            after = Inspect(before.InstanceId);
        }

        var succeeded = after.StateKnown && after.Installed && after.InstanceId == before.InstanceId && after.Enabled == enabled;
        if (succeeded && enabled)
        {
            var monitorAvailable = DisplayTopologyService.HasAvailableVirtualTarget();
            for (var attempt = 0; attempt < 10 && !monitorAvailable; attempt++)
            {
                await Task.Delay(TimeSpan.FromMilliseconds(300), cancellationToken);
                monitorAvailable = DisplayTopologyService.HasAvailableVirtualTarget();
            }

            if (!monitorAvailable)
            {
                var remainingConflicts = GetConflictingVirtualDisplayAdapters();
                var message = remainingConflicts.Length > 0
                    ? $"Virtual display driver started, but Windows did not attach a monitor (conflicting virtual adapter active: {string.Join(", ", remainingConflicts)}). Disable conflicting adapters in Device Manager and retry."
                    : "Virtual display driver started, but Windows did not attach a virtual monitor. Check vdd_settings.xml or restart the driver.";
                return new VirtualDisplayActionResult(false, false, message, after);
            }
        }

        return new VirtualDisplayActionResult(
            succeeded,
            false,
            succeeded
                ? enabled
                    ? "Virtual display created. Windows can now use it as a screen."
                    : "Virtual display closed safely."
                : "Windows accepted the request, but the display state did not change.",
            after);
    }

    internal static string BuildIsolatedEnableScript(string targetInstanceId, IReadOnlyList<string> conflictInstanceIds)
    {
        if (!AllowedInstanceId().IsMatch(targetInstanceId))
            throw new ArgumentException("Invalid virtual display instance id.", nameof(targetInstanceId));

        var validConflicts = conflictInstanceIds
            .Where(id => AllowedInstanceId().IsMatch(id) &&
                         !string.Equals(id, targetInstanceId, StringComparison.OrdinalIgnoreCase))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToArray();

        var conflictList = validConflicts.Length == 0
            ? "@()"
            : $"@({string.Join(",", validConflicts.Select(id => $"'{id}'"))})";

        return string.Join('\n',
            $"$target = '{targetInstanceId}'",
            $"$conflicts = {conflictList}",
            "$disabled = @()",
            "try {",
            "  foreach ($id in $conflicts) {",
            "    & pnputil.exe /disable-device $id | Out-Null",
            "    if ($LASTEXITCODE -eq 0 -or $LASTEXITCODE -eq 3010) { $disabled += $id }",
            "  }",
            "  if ($disabled.Count -gt 0) { Start-Sleep -Milliseconds 800 }",
            "  & pnputil.exe /disable-device $target | Out-Null",
            "  Start-Sleep -Milliseconds 500",
            "  & pnputil.exe /enable-device $target | Out-Null",
            "  $ec = $LASTEXITCODE",
            "  if ($ec -eq 0 -or $ec -eq 3010) { Start-Sleep -Milliseconds 2000 }",
            "  exit $ec",
            "} finally {",
            "  foreach ($id in $disabled) {",
            "    & pnputil.exe /enable-device $id | Out-Null",
            "  }",
            "}");
    }

    public async Task InstallFromWinGetAsync(CancellationToken cancellationToken = default)
    {
        if (Inspect().Installed) return;

        var (infPath, devconPath, settingsPath) = FindWinGetVddAssets();
        if (infPath is null)
        {
            using var identity = WindowsIdentity.GetCurrent();
            if (new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator))
                throw new InvalidOperationException("请使用普通权限运行或通过下载页安装虚拟屏驱动。");

            using var winget = Process.Start(new ProcessStartInfo(
                "winget.exe",
                "install --id=VirtualDrivers.Virtual-Display-Driver -e --accept-package-agreements --accept-source-agreements")
            {
                UseShellExecute = false,
                CreateNoWindow = true
            }) ?? throw new InvalidOperationException("无法启动 winget 下载虚拟显示驱动。");

            await winget.WaitForExitAsync(cancellationToken);
            (infPath, devconPath, settingsPath) = FindWinGetVddAssets();
            if (infPath is null)
                throw new InvalidOperationException("WinGet 未能获取到 MttVDD.inf 驱动文件，请通过官方驱动页手动安装。");
        }

        const string defaultVddDir = @"C:\VirtualDisplayDriver";
        var targetSettings = Path.Combine(defaultVddDir, "vdd_settings.xml");
        if (!File.Exists(targetSettings) && settingsPath is not null && File.Exists(settingsPath))
        {
            try
            {
                Directory.CreateDirectory(defaultVddDir);
                File.Copy(settingsPath, targetSettings, overwrite: false);
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        }
        _ = UpgradeVddSettingsXml();

        var installerExe = devconPath ?? Path.Combine(Environment.SystemDirectory, "pnputil.exe");
        var installerArgs = devconPath is not null
            ? $"install \"{infPath}\" Root\\MttVDD"
            : $"/add-driver \"{infPath}\" /install";

        try
        {
            using var install = Process.Start(new ProcessStartInfo(installerExe, installerArgs)
            {
                UseShellExecute = true,
                Verb = "runas",
                WindowStyle = ProcessWindowStyle.Hidden
            }) ?? throw new InvalidOperationException("无法启动 Windows 驱动安装程序。");

            await install.WaitForExitAsync(cancellationToken);
            if (install.ExitCode != 0)
                throw new InvalidOperationException($"虚拟显示驱动安装失败（退出码 {install.ExitCode}）。");
        }
        catch (Win32Exception exception) when (exception.NativeErrorCode == 1223)
        {
            throw new InvalidOperationException("已取消管理员授权，未安装虚拟显示驱动。", exception);
        }

        for (var attempt = 0; attempt < 15 && !Inspect().Installed; attempt++)
        {
            await Task.Delay(TimeSpan.FromMilliseconds(300), cancellationToken);
        }

        if (!Inspect().Installed)
            throw new InvalidOperationException("驱动安装命令已执行，但 Windows 尚未检测到虚拟显示设备，请重启电脑或检查设备管理器。");
    }

    private static (string? InfPath, string? DevconPath, string? SettingsPath) FindWinGetVddAssets()
    {
        var packagesRoot = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "Microsoft", "WinGet", "Packages");
        if (!Directory.Exists(packagesRoot)) return (null, null, null);

        var archFolder = RuntimeInformation.OSArchitecture == Architecture.Arm64 ? "ARM64" : "x86";
        foreach (var packageDir in Directory.EnumerateDirectories(packagesRoot, "VirtualDrivers.Virtual-Display-Driver*"))
        {
            var preferredInf = Path.Combine(packageDir, "SignedDrivers", archFolder, "VDD", "MttVDD.inf");
            var infPath = File.Exists(preferredInf)
                ? preferredInf
                : Directory.EnumerateFiles(packageDir, "MttVDD.inf", SearchOption.AllDirectories).FirstOrDefault();
            if (infPath is null) continue;

            var preferredDevcon = Path.Combine(packageDir, "Dependencies", "devcon.exe");
            var devconPath = File.Exists(preferredDevcon)
                ? preferredDevcon
                : Directory.EnumerateFiles(packageDir, "devcon.exe", SearchOption.AllDirectories).FirstOrDefault();

            var depSettings = Path.Combine(packageDir, "Dependencies", "vdd_settings.xml");
            var infDirSettings = Path.Combine(Path.GetDirectoryName(infPath)!, "vdd_settings.xml");
            var settingsPath = File.Exists(depSettings) ? depSettings
                : File.Exists(infDirSettings) ? infDirSettings : null;

            return (infPath, devconPath, settingsPath);
        }

        return (null, null, null);
    }

    // The supported driver's SETDISPLAYCOUNT command reloads its adapter. Keep
    // that operation off a captured virtual display and verify a new Windows target.
    internal (int? Count, string Status) GetCreationCapability(DisplayTopologyService.SessionOutput[] outputs)
    {
        var device = Inspect();
        if (!device.Installed) return (null, "driver_required");
        if (!device.Enabled || !device.StateKnown) return (null, "enable_driver");
        if (!outputs.Any(o => o.Active && o.Capture && !o.Virtual)) return (null, "physical_capture_required");
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\MikeTheTech\VirtualDisplayDriver");
            var directory = key?.GetValue("VDDPATH") as string ?? @"C:\VirtualDisplayDriver";
            var document = System.Xml.Linq.XDocument.Load(Path.Combine(directory, "vdd_settings.xml"));
            var count = (int?)document.Root?.Element("monitors")?.Element("count");
            if (count is null or < 0) return (null, "driver_unavailable");
            if (count >= 16) return (null, "limit_reached");
            return (count, "available");
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.Xml.XmlException or FormatException or OverflowException)
        {
            return (null, "driver_unavailable");
        }
    }

    internal async Task CreateOutputAsync(string captureKey, int expectedCount, CancellationToken token)
    {
        var before = DisplayTopologyService.SessionOutputs(captureKey);
        var capability = GetCreationCapability(before);
        if (capability.Count != expectedCount) throw new InvalidOperationException("outputs_changed");
        await using var pipe = new System.IO.Pipes.NamedPipeClientStream(".", "MTTVirtualDisplayPipe",
            System.IO.Pipes.PipeDirection.InOut, System.IO.Pipes.PipeOptions.Asynchronous);
        await pipe.ConnectAsync(1500, token);
        if (GetCreationCapability(DisplayTopologyService.SessionOutputs(captureKey)).Count != expectedCount)
            throw new InvalidOperationException("outputs_changed");
        var command = System.Text.Encoding.Unicode.GetBytes(FormattableString.Invariant($"SETDISPLAYCOUNT {expectedCount + 1}"));
        await pipe.WriteAsync(command, token);
        await pipe.FlushAsync(token);
        pipe.Close();
        var previousVirtual = before.Where(o => o.Virtual).Select(o => o.Key).ToHashSet();
        for (var attempt = 0; attempt < 36; attempt++)
        {
            await Task.Delay(250, token);
            var after = DisplayTopologyService.SessionOutputs(captureKey);
            if (after.Any(o => o.Active && o.Capture) &&
                after.Count(o => o.Virtual) > previousVirtual.Count &&
                previousVirtual.IsSubsetOf(after.Where(o => o.Virtual).Select(o => o.Key))) return;
        }
        throw new InvalidOperationException("creation_unconfirmed");
    }

    internal static bool UpgradeVddSettingsXml()
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\MikeTheTech\VirtualDisplayDriver");
            var directory = key?.GetValue("VDDPATH") as string ?? @"C:\VirtualDisplayDriver";
            var xmlPath = Path.Combine(directory, "vdd_settings.xml");
            if (!File.Exists(xmlPath)) return false;

            var document = System.Xml.Linq.XDocument.Load(xmlPath);
            var root = document.Root;
            if (root is null) return false;
            var customEdid = (string?)root.Element("options")?.Element("CustomEdid");
            if (string.Equals(customEdid?.Trim(), "true", StringComparison.OrdinalIgnoreCase))
                return false;

            var changed = false;
            var rawBytes = File.ReadAllBytes(xmlPath);
            if (rawBytes.Length >= 3 && rawBytes[0] == 0xEF && rawBytes[1] == 0xBB && rawBytes[2] == 0xBF)
                changed = true;

            var rateCount = 0;
            var global = root.Element("global");
            if (global != null)
            {
                var existingRates = global.Elements("g_refresh_rate")
                    .Select(e => int.TryParse(e.Value.Trim(), out var hz) ? hz : -1)
                    .Where(hz => hz > 0)
                    .ToHashSet();
                foreach (var hz in new[] { 60, 90, 120, 144 })
                {
                    if (existingRates.Add(hz))
                    {
                        global.Add(new System.Xml.Linq.XElement("g_refresh_rate", hz));
                        changed = true;
                    }
                }
                rateCount = existingRates.Count;
            }

            var resolutions = root.Element("resolutions");
            if (resolutions != null)
            {
                (int Width, int Height)[] safeCurated =
                [
                    (1280, 720), (1920, 1080), (2560, 1440), (3840, 2160),
                    (1920, 1200), (2560, 1600), (2880, 1800),
                    (2160, 1440), (2048, 1536), (3440, 1440)
                ];

                // MttVDD's IddCxMonitorArrival buffer rejects > ~90 target modes with STATUS_NOT_SUPPORTED (0xC00000BB).
                const int maxSafeTargetModes = 80;
                var maxResolutions = Math.Max(1, maxSafeTargetModes / Math.Max(1, 1 + rateCount));

                var existingPairs = resolutions.Elements("resolution")
                    .Select(r => (
                        W: int.TryParse(r.Element("width")?.Value.Trim(), out var w) ? w : 0,
                        H: int.TryParse(r.Element("height")?.Value.Trim(), out var h) ? h : 0))
                    .Where(p => p.W > 0 && p.H > 0)
                    .ToHashSet();

                if (existingPairs.Count > maxResolutions)
                {
                    resolutions.RemoveNodes();
                    existingPairs.Clear();
                    changed = true;
                }

                foreach (var (w, h) in safeCurated)
                {
                    if (existingPairs.Count >= maxResolutions) break;
                    if (existingPairs.Add((w, h)))
                    {
                        resolutions.Add(new System.Xml.Linq.XElement("resolution",
                            new System.Xml.Linq.XElement("width", w),
                            new System.Xml.Linq.XElement("height", h),
                            new System.Xml.Linq.XElement("refresh_rate", 30)));
                        changed = true;
                    }
                }
            }

            if (!changed) return false;

            var tempPath = xmlPath + ".piulink.tmp";
            using (var fs = new FileStream(tempPath, FileMode.Create, FileAccess.Write, FileShare.None))
            using (var writer = new StreamWriter(fs, new System.Text.UTF8Encoding(encoderShouldEmitUTF8Identifier: false)))
            {
                document.Save(writer);
            }
            File.Move(tempPath, xmlPath, overwrite: true);
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.Xml.XmlException)
        {
            return false;
        }
    }

    internal static Task<bool> EnsureCuratedSettingsAsync(CancellationToken token = default)
    {
        token.ThrowIfCancellationRequested();
        return Task.FromResult(UpgradeVddSettingsXml());
    }

    private static bool IsAllowedInstalledDevice(string instanceId)
    {
        if (!AllowedInstanceId().IsMatch(instanceId))
        {
            return false;
        }

        var keyName = instanceId[(instanceId.LastIndexOf('\\') + 1)..];
        using var deviceKey = Registry.LocalMachine.OpenSubKey($@"{EnumRoot}\{keyName}");
        return deviceKey is not null && HasAllowedHardwareId(deviceKey);
    }

    internal static bool HasBundledAdapterHardwareId()
    {
        using var device = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Enum\" + VirtualDisplaySetup.InstanceId);
        return device is not null && HasAllowedHardwareId(device);
    }

    internal static bool IsBundledAdapter()
    {
        using var device = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Enum\" + VirtualDisplaySetup.InstanceId);
        return device is not null && HasAllowedHardwareId(device) &&
            string.Equals(device.GetValue("FriendlyName") as string, VirtualDisplaySetup.Name, StringComparison.Ordinal);
    }

    private static bool HasAllowedHardwareId(RegistryKey deviceKey)
    {
        var value = deviceKey.GetValue("HardwareID");
        var hardwareIds = value switch
        {
            string one => new[] { one },
            string[] many => many,
            _ => Array.Empty<string>()
        };

        return hardwareIds.Any(id =>
            string.Equals(id, AllowedHardwareId, StringComparison.OrdinalIgnoreCase));
    }

    private static VirtualDisplayDeviceStatus MissingStatus() =>
        new(false, false, null, "Virtual Display Driver", null);

    [GeneratedRegex(@"^ROOT\\DISPLAY\\(?:[0-9A-F]{4}|PIULINK)$", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant)]
    private static partial Regex AllowedInstanceId();

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern uint CM_Locate_DevNode(
        out uint deviceInstance,
        string deviceId,
        uint flags);

    [DllImport("cfgmgr32.dll")]
    private static extern uint CM_Get_DevNode_Status(
        out uint status,
        out uint problemNumber,
        uint deviceInstance,
        uint flags);
}
