using System.Text.Json;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Input.Platform;
using Avalonia.Platform.Storage;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private readonly bool useMatteWeb;
    private MacMatteWebHost? webMatte;
    private string webModal = "";
    private string webSettingsScope = "client";
    private string webSettingsTab = "stream";
    private string webHostTab = "security";
    private object? webMenu;
    private string webFormError = "";
    private string? webInputAddress;
    private int webInputRevision;
    private IReadOnlyList<DiscoveredHost> webDiscovered = [];
    private (HostProfile Host, HostConnectionHistory Entry)[] webHistory = [];
    private Button? macWebUpdateButton;
    private object? webPrompt;
    private TaskCompletionSource<(string? Password, bool Once)?>? webPromptResult;
    private bool webPromptOwnerAllowed;
    private string webAuthorizationPreviousModal = "";
    private CancellationTokenSource? webAuthorizationWait;
    private Guid? webVerifiedAppHostId;
    private string? webAppsError;
    private object? webHostTrusted;
    private object? webHostSettings;
    private string webLogsText = "";
    private sealed record WebStreamExtras(
        bool AutoMicrophoneOnDemand = false,
        bool ClipboardPrivacyFilter = true,
        bool VirtualFileDrag = true);
    private Dictionary<string, WebStreamExtras>? webStreamExtras;
    private string WebStreamExtrasPath => Path.Combine(Path.GetDirectoryName(repository.FilePath)!, "matte-stream-extras.json");
    private bool CanShowWebMattePrompt => webMatte is { IsVisible: true, IsOperational: true };

    private bool CanUseWebApps(HostProfile? host) =>
        webModal == "apps" && host is { AppAuthorizationRequired: false } && host.Id == webVerifiedAppHostId;

    private MacMatteWebHost CreateWebMatte()
    {
        var web = new MacMatteWebHost();
        web.CommandReceived += command => _ = HandleWebMatteAsync(command);
        web.StateChanged += () =>
        {
            if (!web.NeedsRetry) return;
            webPromptResult?.TrySetResult(null);
            OpenWebModal("");
        };
        status.PropertyChanged += (_, change) =>
        {
            if (change.Property == TextBlock.TextProperty) RefreshWebMatte();
        };
        liveStreamModeButton.PropertyChanged += (_, change) =>
        {
            if (change.Property == IsVisibleProperty || change.Property == IsEnabledProperty) RefreshWebMatte();
        };
        return web;
    }

    internal void CaptureMatteWorkspace(string destination) => webMatte?.Capture(destination);
    internal Task MatteWorkspaceReady => webMatte?.Ready ?? Task.FromException(new InvalidOperationException("Matte WebKit workspace unavailable."));
    internal void InvokeMatteWorkspaceAction(string action) => webMatte?.Invoke(action);

    private void RefreshWebMatte()
    {
        refreshMacSettingsSummary?.Invoke();
        if (webMatte == null) return;
        var host = hosts.SelectedIndex >= 0 && hosts.SelectedIndex < saved.Count ? saved[hosts.SelectedIndex] : null;
        string? Text(ComboBox control) => OptionValue(control.SelectedItem);
        object Device(HostProfile h) => new
        {
            h.Id, Name = h.DisplayName, h.Remark, h.Address, h.PreferredRouteId, Recent = h.LastConnectedAt.HasValue,
            AuthorizationRequired = h.AppAuthorizationRequired, Invite = h.InviteLink != null,
            CanDisconnectP2p = MacHostInvites(h).Any(IsP2pInvite),
            MacAddress = h.MacAddress ?? "",
            HasUnlockCredential = OperatingSystem.IsMacOS() && PiuLink.Client.Core.Storage.UnlockCredentialStore.HasBoundMac(h.Id),
        };
        var currentStatus = status.Text ?? "";
        var profile = host?.StreamSettings ?? StreamProfile.Default;
        var extras = ReadWebStreamExtras(host?.Id);
        webMatte.Update(new
        {
            Selected = host == null ? null : Device(host),
            Devices = saved.Select(Device).ToArray(),
            Busy = busy,
            Connecting = macStartup != null,
            Status = currentStatus,
            Error = currentStatus.StartsWith("未完成：", StringComparison.Ordinal) ? currentStatus[4..]
                : currentStatus.StartsWith("串流未正常结束", StringComparison.Ordinal) ? currentStatus
                : "",
            Toast = !busy && webModal.Length == 0 &&
                (currentStatus.StartsWith("已保存", StringComparison.Ordinal) ||
                 currentStatus.StartsWith("已移除", StringComparison.Ordinal) ||
                 currentStatus.StartsWith("已发现", StringComparison.Ordinal) ||
                 currentStatus.StartsWith("已导出", StringComparison.Ordinal) ||
                 currentStatus.StartsWith("已发送", StringComparison.Ordinal) ||
                 currentStatus.StartsWith("已向", StringComparison.Ordinal) ||
                 currentStatus.StartsWith("更新", StringComparison.Ordinal))
                ? currentStatus : "",
            Modal = webModal,
            Menu = webMenu,
            SettingsScope = webSettingsScope,
            SettingsTab = webSettingsTab,
            HostTab = webHostTab,
            FormError = webFormError,
            InputAddress = webInputAddress,
            InputRevision = webInputRevision,
            Discovered = webDiscovered.Select(d => new { d.Name, d.Address }).ToArray(),
            History = webHistory.Select(row => new
            {
                Name = row.Host.DisplayName,
                Available = row.Entry.RouteId is null || row.Host.ConnectionRoutes?.Any(route => route.Id == row.Entry.RouteId) == true,
                Detail = $"{row.Entry.ConnectedAt.LocalDateTime:g} · " +
                         (row.Host.ConnectionRoutes?.FirstOrDefault(route => route.Id == row.Entry.RouteId)?.Label ?? row.Entry.Address)
            }).ToArray(),
            Prompt = webPrompt,
            Routes = (host?.ConnectionRoutes ?? []).Select(route => new
            {
                route.Id, route.Label, Detail = DescribeRoute(route.Address),
                Active = route.Id == host?.PreferredRouteId, Invite = PiuLink.Rendezvous.HostInvite.Parse(route.Address) != null
            }).ToArray(),
            Displays = hostDisplay.Items.OfType<DisplayChoice>().Select(display => new
            {
                display.Id, display.Label, Selected = Equals(hostDisplay.SelectedItem, display)
            }).ToArray(),
            AppsVerified = CanUseWebApps(host),
            AppsError = webAppsError,
            Apps = (CanUseWebApps(host) ? apps.Items.OfType<string>() : []).Select(app => new
            {
                Name = app, Recent = host?.RecentApplications?.Contains(app, StringComparer.Ordinal) == true,
                Favorite = host?.FavoriteApplications?.Contains(app, StringComparer.Ordinal) == true
            }).ToArray(),
            Version = typeof(MainWindow).Assembly.GetName().Version?.ToString(3),
            AppStore = IsAppStoreBuild,
            Theme = NormalizeMacTheme(appearance.Theme),
            Transparent = !Classes.Contains("matte-solid"),
            ReducedMotion = appearance.ReducedMotion || MacPageMotion.ReduceMotion(),
            IsMac = OperatingSystem.IsMacOS(),
            MachineName = System.Net.Dns.GetHostName(),
            DefaultPort = HostEndpoint.DefaultSunshineHttpPort,
            CustomPort = ConfiguredCustomPort(),
            DiagnosticsSummary = PiuLink.Diagnostics.DiagnosticUpload.CollectDeviceSummary(),
            LogsText = webLogsText,
            Updates = new
            {
                HasOffered = HasOfferedUpdate,
                OfferedVersion = OfferedUpdateVersion,
                PreviousInstaller = PreviousInstallerName,
                HasPreparedUpdate,
                PreparedUpdatePath = preparedUpdatePath ?? "",
            },
            LiveStream = GetLiveStreamSnapshot(),
            HostSummary = readWebHostSummary?.Invoke(),
            HostTrusted = webHostTrusted,
            HostSettings = webHostSettings,
            Stream = new
            {
                Resolution = Text(resolution), Fps = Text(fps), Bitrate = Text(bitrate), BitrateMode = Text(bitrateMode),
                HostGamepad = Text(hostGamepad), HostMicrophone = Text(hostMicrophone),
                Codec = Text(codec), DisplayMode = Text(displayMode), AudioMode = Text(audioMode),
                Hdr = hdr.IsChecked == true, Yuv444 = yuv444.IsChecked == true,
                ColorRange = profile.ColorRange,
                DisplayScalePercent = profile.DisplayScalePercent,
                ContentAdaptive = profile.ContentAdaptive,
                HoldQualityOnLoss = profile.HoldQualityOnLoss,
                GatherWindows = profile.GatherWindows,
                DesktopMouse = desktopMouse.IsChecked == true, Vsync = vsync.IsChecked == true,
                FramePacing = framePacing.IsChecked == true, AudioOnHost = audioOnHost.IsChecked == true,
                MuteOnBlur = muteOnBlur.IsChecked == true, MultipleGamepads = multipleGamepads.IsChecked == true,
                CaptureSystemKeys = profile.CaptureSystemKeys,
                AutoMicrophoneOnDemand = extras.AutoMicrophoneOnDemand,
                BackgroundGamepad = profile.BackgroundGamepad,
                SwapGamepadFaceButtons = profile.SwapGamepadFaceButtons,
                GamepadDeadzonePercent = profile.GamepadDeadzonePercent,
                MacClipboard = macClipboard.IsChecked == true,
                ShareClipboard = profile.ShareClipboard,
                ClipboardPrivacyFilter = extras.ClipboardPrivacyFilter,
                VirtualFileDrag = extras.VirtualFileDrag,
                SharedRust = sharedRustReceiver.IsChecked == true,
                DisplayId = (hostDisplay.SelectedItem as DisplayChoice)?.Id ?? "",
                EnginePath = engine.Text ?? "",
            },
        });
    }

    private void OpenWebModal(string name, string tab = "stream", string scope = "client", string hostTab = "security")
    {
        webModal = name;
        webSettingsScope = scope;
        webSettingsTab = tab;
        webHostTab = hostTab;
        webMenu = null;
        webFormError = "";
        webInputAddress = null;
        RefreshWebMatte();
    }

    private async Task RefreshWebAppsAsync()
    {
        webVerifiedAppHostId = null;
        webAppsError = null;
        OpenWebModal("apps");
        await Run(RefreshApps, "host");
        if (!CanUseWebApps(SelectedHost())) webAppsError = status.Text;
    }

    private async Task RefreshWebHostTrustedAsync()
    {
        if (readMacHostTrustedSnapshot != null)
            webHostTrusted = await readMacHostTrustedSnapshot();
        RefreshWebMatte();
    }

    private async Task RefreshWebHostSettingsAsync()
    {
        if (readMacHostSettingsSnapshot != null)
            webHostSettings = await readMacHostSettingsSnapshot();
        RefreshWebMatte();
    }

    private async Task HandleWebMatteAsync(JsonElement command)
    {
        if (closed || command.ValueKind != JsonValueKind.Object) return;
        string? Text(string key) => command.TryGetProperty(key, out var value) && value.ValueKind == JsonValueKind.String
            ? value.GetString() : null;
        int Index(string key, int count) => int.TryParse(Text(key), out var id) && (uint)id < count ? id : -1;
        var action = Text("action");
        if (webPromptResult is { } prompt)
        {
            switch (action)
            {
                case "answer-confirm" when webModal == "confirm": prompt.TrySetResult((null, true)); return;
                case "answer-once" when webModal == "authorization" && webPromptOwnerAllowed: prompt.TrySetResult((null, true)); return;
                case "answer-password" when webModal == "authorization" && Text("password") is { Length: > 0 and <= 128 } password:
                    prompt.TrySetResult((password, false)); return;
                case "close" or "answer-cancel" or "cancel-startup": prompt.TrySetResult(null); return;
            }
            if (action is not ("quit" or "minimize" or "maximize")) return;
        }
        if (action == "cancel-startup")
        {
            macStartup?.Cancel();
            webAuthorizationWait?.Cancel();
            return;
        }

        if (action == "close")
        {
            if (webModal == "authorization" && webPrompt != null && webPromptResult == null)
            {
                macStartup?.Cancel();
                webAuthorizationWait?.Cancel();
                webPrompt = null;
            }
            if (webMenu != null) { webMenu = null; RefreshWebMatte(); }
            else OpenWebModal("");
            return;
        }
        if (busy && action is not ("about" or "minimize" or "maximize" or "quit" or
            "disconnect-stream" or "live-drawer" or "live-stream-mode" or "live-command" or
            "settings" or "host-settings" or "settings-scope" or "host-settings-action" or
            "host-disconnect-session" or "host-approval-allow" or "host-approval-trust" or "host-approval-ignore" or
            "appearance" or "link" or "open-website" or "open-updates" or "diagnostics" or "export-skill" or
            "refresh-logs" or "copy-logs" or "open-log-dir" or "clear-logs" or "logs" or "host-invite-view"))
            return;
        try
        {
            switch (action)
            {
                case "minimize": WindowState = WindowState.Minimized; return;
                case "maximize": WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized; return;
                case "quit": Close(); return;
                case "about": OpenWebModal("about"); return;
                case "new": OpenWebModal("new"); return;
                case "settings":
                    OpenWebModal("settings", Text("tab") ?? "stream", Text("scope") ?? "client", Text("hostTab") ?? "security");
                    if (webSettingsScope == "host") await RefreshWebHostSettingsAsync();
                    return;
                case "host-settings":
                    OpenWebModal("settings", "stream", "host", Text("tab") ?? "security");
                    await RefreshWebHostSettingsAsync();
                    return;
                case "settings-scope":
                    webFormError = "";
                    webSettingsScope = !IsAppStoreBuild && Text("scope") == "host" ? "host" : "client";
                    if (webSettingsScope == "host") await RefreshWebHostSettingsAsync();
                    else RefreshWebMatte();
                    return;
                case "host-settings-action":
                    if (IsAppStoreBuild) return;
                    webFormError = "";
                    if (runMacHostSettingsAction != null && Text("cmd") is { Length: > 0 } hostCmd)
                    {
                        bool? hostFlag = command.TryGetProperty("flag", out var hf) && hf.ValueKind is JsonValueKind.True or JsonValueKind.False
                            ? hf.GetBoolean()
                            : null;
                        await runMacHostSettingsAction(hostCmd, Text("value"), hostFlag);
                        if (webModal == "settings" && webSettingsScope == "host")
                            await RefreshWebHostSettingsAsync();
                        else
                            RefreshWebMatte();
                    }
                    return;
                case "open-updates":
                    if (!IsAppStoreBuild) OpenWebModal("settings", "updates");
                    return;
                case "host":
                case "host-console":
                    if (IsAppStoreBuild) return;
                    OpenWebModal("settings", "stream", "host", "security");
                    await RefreshWebHostSettingsAsync();
                    return;
                case "host-toggle":
                case "host-toggle-service":
                    if (IsAppStoreBuild) return;
                    if (toggleMacHostState != null)
                    {
                        bool running = readWebHostSummary?.Invoke() is { } summary &&
                            summary.GetType().GetProperty("Running")?.GetValue(summary) is true;
                        bool nextState = command.TryGetProperty("enabled", out var nextFlag) &&
                            nextFlag.ValueKind is JsonValueKind.True or JsonValueKind.False
                            ? nextFlag.GetBoolean()
                            : !running;
                        if (nextState != running) await toggleMacHostState(nextState);
                    }
                    return;
                case "host-invite-enable":
                    if (runMacHostInviteAction != null) await runMacHostInviteAction("enable");
                    return;
                case "host-invite-view":
                    OpenWebModal("host-invite");
                    return;
                case "host-invite-rotate":
                    if (runMacHostInviteAction != null) await runMacHostInviteAction("rotate");
                    return;
                case "host-invite-disable":
                    if (runMacHostInviteAction != null) await runMacHostInviteAction("disable");
                    if (webModal == "host-invite") OpenWebModal("");
                    return;
                case "host-invite-copy":
                    if (runMacHostInviteAction != null) await runMacHostInviteAction("copy");
                    return;
                case "save-custom-port":
                    bool enabled = command.TryGetProperty("enabled", out var enabledFlag) &&
                        enabledFlag.ValueKind == JsonValueKind.True;
                    if (!enabled)
                    {
                        webFormError = "";
                        SaveConfiguredCustomPort(null);
                        status.Text = $"已恢复默认发现端口 {HostEndpoint.DefaultSunshineHttpPort}。";
                    }
                    else if (int.TryParse(Text("port")?.Trim(), out var parsedPort) &&
                             parsedPort is >= LanHostDiscoveryService.MinCustomPort and <= LanHostDiscoveryService.MaxCustomPort)
                    {
                        webFormError = "";
                        SaveConfiguredCustomPort(parsedPort);
                        status.Text = $"已保存自定义默认端口 {parsedPort}。";
                    }
                    else
                    {
                        webFormError = $"请输入 {LanHostDiscoveryService.MinCustomPort} 至 {LanHostDiscoveryService.MaxCustomPort} 之间的有效端口。";
                    }
                    return;
                case "native-settings":
                    OpenWebModal("");
                    macClientRoutes["画面与输入"].IsChecked = true;
                    return;
                case "link":
                    int link = Index("index", CommunityLinks.Length);
                    if (link >= 0) await Launcher.LaunchUriAsync(new Uri(CommunityLinks[link].Url));
                    return;
                case "open-website":
                    await Launcher.LaunchUriAsync(new Uri("https://blog.atipiu.org/piulink/"));
                    return;
                case "select":
                    SelectWebHost(Text("id"));
                    OpenWebModal("");
                    return;
                case "menu":
                    if (Text("id") is { } id) SelectWebHost(id);
                    if (hosts.SelectedIndex >= 0)
                    {
                        webMenu = new { X = Coordinate(command, "x"), Y = Coordinate(command, "y") };
                        RefreshWebMatte();
                    }
                    return;
                case "save-new":
                    await RunWebFormAsync(async () =>
                    {
                        await AddHost(Text("address"), Text("name"), false, lifetime.Token);
                        OpenWebModal("");
                    });
                    return;
                case "discover":
                    webDiscovered = [];
                    OpenWebModal("discovered");
                    await Run(async () =>
                    {
                        webDiscovered = await FindDiscoveredHostsAsync();
                        RefreshWebMatte();
                    });
                    return;
                case "save-found":
                    int found = Index("index", webDiscovered.Count);
                    if (found >= 0)
                    {
                        var discovered = webDiscovered[found];
                        await RunWebFormAsync(async () =>
                        {
                            await SaveDiscoveredHostsAsync([discovered]);
                            var savedHost = saved.FindIndex(host => string.Equals(host.Address, discovered.Address, StringComparison.OrdinalIgnoreCase));
                            if (savedHost >= 0) hosts.SelectedIndex = savedHost;
                            OpenWebModal("");
                        });
                    }
                    return;
                case "paste":
                    if (Clipboard == null) return;
                    var clipboardText = await Clipboard.TryGetTextAsync();
                    if (!string.IsNullOrWhiteSpace(clipboardText))
                    {
                        webInputAddress = clipboardText.Trim();
                        webInputRevision++;
                        RefreshWebMatte();
                    }
                    return;
                case "qr":
                    var files = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions
                    {
                        Title = "选择邀请二维码图片", AllowMultiple = false, FileTypeFilter = [FilePickerFileTypes.ImageAll],
                    });
                    try
                    {
                        if (files.FirstOrDefault() is { } picked)
                        {
                            if (picked.TryGetLocalPath() is not { } file)
                                throw new IOException("无法读取所选图片的本地路径。");
                            webInputAddress = await ReadMacInviteQrAsync(file, lifetime.Token);
                            webInputRevision++;
                            RefreshWebMatte();
                        }
                    }
                    finally { foreach (var chosen in files) chosen.Dispose(); }
                    return;
                case "history":
                    Guid? historyHostId = Guid.TryParse(Text("id"), out var parsedHistoryHostId) ? parsedHistoryHostId : null;
                    webHistory = saved
                        .Where(host => historyHostId is null || host.Id == historyHostId)
                        .SelectMany(host => HistoryFor(host).Select(entry => (Host: host, Entry: entry)))
                        .OrderByDescending(item => item.Entry.ConnectedAt).Take(30).ToArray();
                    OpenWebModal("history");
                    return;
                case "use-history":
                    int historyIndex = Index("index", webHistory.Length);
                    if (historyIndex >= 0)
                    {
                        var row = webHistory[historyIndex];
                        var chosen = saved.FirstOrDefault(item => item.Id == row.Host.Id);
                        if (chosen == null) return;
                        if (row.Entry.RouteId is { } route && chosen.ConnectionRoutes?.Any(item => item.Id == route) != true)
                        {
                            webFormError = "这条历史线路已删除。请选择其他线路。";
                            break;
                        }
                        SelectWebHost(chosen.Id.ToString());
                        OpenWebModal("");
                        var historicalHost = chosen with { PreferredRouteId = row.Entry.RouteId };
                        if (row.Entry.RouteId is null && chosen.InviteLink is null &&
                            TryParseHistoricalAddress(row.Entry.Address) is { } historicalAddress)
                            historicalHost = historicalHost with { Address = historicalAddress };
                        await Run(() => StartMacConnectionAsync("Desktop", historicalHost), "stream");
                    }
                    return;
                case "appearance":
                    if (Text("key") == "theme")
                    {
                        var nextTheme = NormalizeMacTheme(Text("value"));
                        var updated = appearance with { Theme = nextTheme };
                        if (updated != appearance) SaveMacAppearance(updated);
                    }
                    else if (command.TryGetProperty("value", out var flag) && flag.ValueKind is JsonValueKind.True or JsonValueKind.False)
                    {
                        var updated = Text("key") switch
                        {
                            "transparent" => appearance with { Transparent = flag.GetBoolean() },
                            "reducedMotion" => appearance with { ReducedMotion = flag.GetBoolean() },
                            _ => appearance,
                        };
                        if (updated != appearance) SaveMacAppearance(updated);
                    }
                    return;
                case "save-settings":
                    if (hosts.SelectedIndex >= 0 && command.TryGetProperty("draft", out var draft) && draft.ValueKind == JsonValueKind.Object)
                    {
                        await Run(() => ApplyAndSaveWebStreamSettingsAsync(draft));
                    }
                    return;
                case "logs":
                    await Run(ShowLogs);
                    return;
                case "refresh-logs":
                    webLogsText = LocalLog.ReadAll();
                    if (string.IsNullOrWhiteSpace(webLogsText)) webLogsText = "暂无客户端日志。";
                    RefreshWebMatte();
                    return;
                case "copy-logs":
                    var logText = string.IsNullOrWhiteSpace(webLogsText) ? LocalLog.ReadAll() : webLogsText;
                    if (Clipboard != null) await Clipboard.SetTextAsync(logText);
                    status.Text = "已复制日志。";
                    return;
                case "open-log-dir":
                    Directory.CreateDirectory(LocalLog.DirectoryPath);
                    await Launcher.LaunchUriAsync(new Uri(LocalLog.DirectoryPath));
                    return;
                case "clear-logs":
                    LocalLog.Clear();
                    webLogsText = "日志已清空。";
                    status.Text = "日志已清空。";
                    RefreshWebMatte();
                    return;
                case "diagnostics":
                    await ShowDiagnosticUpload(this);
                    return;
                case "export-skill":
                    await ExportDiagnoseSkillAsync();
                    return;
                case "updates":
                    if (!IsAppStoreBuild && macWebUpdateButton is { IsEnabled: true } updBtn && !updateInProgress)
                        updBtn.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                    return;
                case "open-update":
                    if (!IsAppStoreBuild) OpenPreparedUpdate();
                    return;
                case "choose-update-base":
                    if (!IsAppStoreBuild) await ChooseUpdateBaseAsync();
                    return;
                case "key-mappings":
                    await OpenKeyMappingsAsync();
                    return;
                case "pick-engine":
                    await PickEnginePathAsync();
                    return;
                case "reset-engine":
                    engine.Text = DesktopPlatform.FindEngine();
                    SaveCustomEnginePath(null);
                    status.Text = "已恢复默认接收器路径。";
                    return;
                case "refresh-displays":
                    if (hosts.SelectedIndex >= 0) await Run(RefreshDisplays, "host");
                    return;
                case "live-stream-mode":
                    await OpenActiveStreamModeAsync();
                    return;
                case "live-drawer":
                    OpenWebModal("live-stream");
                    _ = InvokeLiveStreamCommandAsync("refresh");
                    return;
                case "live-command":
                    if (Text("cmd") is { Length: > 0 } liveCmd)
                    {
                        int? IntOpt(string k) => command.TryGetProperty(k, out var p) && p.TryGetInt32(out var v) ? v : null;
                        await InvokeLiveStreamCommandAsync(liveCmd, Text("value"), IntOpt("width"), IntOpt("height"), IntOpt("fps"));
                    }
                    return;
                case "disconnect-stream":
                    if (webModal == "live-stream") OpenWebModal("");
                    DisconnectActiveClientStream();
                    return;
                case "host-disconnect-session":
                    if (disconnectMacHostSession != null) await disconnectMacHostSession();
                    return;
                case "host-approval-allow" or "host-approval-trust" or "host-approval-ignore":
                    if (handleMacHostApproval != null && Guid.TryParseExact(Text("id"), "D", out var approvalId))
                        await handleMacHostApproval(approvalId, action["host-approval-".Length..]);
                    return;
                case "host-access":
                    OpenWebModal("settings", "stream", "host", "security");
                    await RefreshWebHostSettingsAsync();
                    return;
                case "host-trusted-devices":
                    OpenWebModal("host-trusted");
                    await RefreshWebHostTrustedAsync();
                    return;
                case "host-trusted-refresh":
                    await RefreshWebHostTrustedAsync();
                    return;
                case "host-trusted-revoke":
                    if (revokeMacHostTrustedDevice != null && Text("id") is { Length: > 0 } trustedFp)
                    {
                        await revokeMacHostTrustedDevice(trustedFp);
                        await RefreshWebHostTrustedAsync();
                    }
                    return;
                case "host-paired-toggle":
                    if (toggleMacHostPairedDevice != null && Text("id") is { Length: > 0 } pairedId)
                    {
                        bool nextEnabled = command.TryGetProperty("enabled", out var en) && en.ValueKind == JsonValueKind.True;
                        await toggleMacHostPairedDevice(pairedId, nextEnabled);
                        await RefreshWebHostTrustedAsync();
                    }
                    return;
                case "host-paired-revoke":
                    if (revokeMacHostPairedDevice != null && Text("id") is { Length: > 0 } removePairedId)
                    {
                        await revokeMacHostPairedDevice(removePairedId);
                        await RefreshWebHostTrustedAsync();
                    }
                    return;
                case "host-paired-revoke-all":
                    if (revokeAllMacHostPairedDevices != null)
                    {
                        await revokeAllMacHostPairedDevices();
                        await RefreshWebHostTrustedAsync();
                    }
                    return;
                case "host-send-files":
                    if (openMacHostFiles != null) { OpenWebModal(""); openMacHostFiles(); }
                    return;
                case "host-displays":
                    OpenWebModal("settings", "stream", "host", "display");
                    await RefreshWebHostSettingsAsync();
                    return;
            }

            if (hosts.SelectedIndex < 0) return;
            switch (action)
            {
                case "connect":
                    OpenWebModal("");
                    await Run(() => StartMacConnectionAsync("Desktop"), "stream");
                    break;
                case "apps":
                case "refresh-apps":
                    await RefreshWebAppsAsync();
                    break;
                case "open-app":
                    if (CanUseWebApps(SelectedHost()) && Text("app") is { } launchApp && apps.Items.Contains(launchApp))
                    {
                        OpenWebModal("");
                        await Run(() => StartMacConnectionAsync(launchApp), "stream");
                    }
                    break;
                case "toggle-favorite":
                    if (CanUseWebApps(SelectedHost()) && Text("app") is { } favorite && apps.Items.Contains(favorite))
                        await Run(() => ToggleMacAppFavoriteAsync(SelectedHost().Id, favorite));
                    break;
                case "remark": OpenWebModal("remark"); break;
                case "save-remark":
                    await RunWebFormAsync(async () =>
                    {
                        await SaveMacRemarkAsync(SelectedHost(), Text("name"));
                        OpenWebModal("");
                    });
                    break;
                case "edit-address": OpenWebModal("edit-address"); break;
                case "save-address":
                    await RunWebFormAsync(async () =>
                    {
                        await SaveDefaultMacAddressAsync(SelectedHost(), Text("address"));
                        OpenWebModal("routes");
                    });
                    break;
                case "displays":
                    OpenWebModal("displays");
                    await Run(RefreshDisplays, "host");
                    break;
                case "select-display":
                    if (hostDisplay.Items.OfType<DisplayChoice>().FirstOrDefault(item => (item.Id ?? "") == Text("id")) is { } choice)
                    {
                        hostDisplay.SelectedItem = choice;
                        await Run(SaveStreamSettings);
                    }
                    break;
                case "routes" or "back-routes": OpenWebModal("routes"); break;
                case "rename-route": OpenWebModal("renaming"); break;
                case "route-add":
                    await RunWebFormAsync(async () =>
                    {
                        var host = SelectedHost();
                        var routes = (host.ConnectionRoutes ?? []).ToList();
                        bool preferP2p = command.TryGetProperty("tunnel", out var tunnel) && tunnel.ValueKind == JsonValueKind.True;
                        var route = CreateAdditionalMacRoute(host, routes, Text("address"), Text("name"), preferP2p, EffectiveDefaultPort);
                        routes.Add(route);
                        await SaveRouteProfileAsync(host with { ConnectionRoutes = routes.ToArray() });
                    });
                    break;
                case "route-select":
                    await RunWebFormAsync(async () =>
                    {
                        var host = SelectedHost();
                        Guid? routeId = Guid.TryParse(Text("id"), out var parsed) ? parsed : null;
                        if (routeId is null || host.ConnectionRoutes?.Any(route => route.Id == routeId) == true)
                            await SaveRouteProfileAsync(host with { PreferredRouteId = routeId });
                    });
                    break;
                case "route-rename":
                    await RunWebFormAsync(async () =>
                    {
                        var host = SelectedHost();
                        if (!Guid.TryParse(Text("id"), out var routeId) ||
                            !((host.ConnectionRoutes ?? []).Any(route => route.Id == routeId))) return;
                        if (Text("name")?.Trim() is not { Length: > 0 and <= 80 } name)
                            throw new ArgumentException("请输入 80 字以内的线路名称。");
                        await SaveRouteProfileAsync(host with { ConnectionRoutes = host.ConnectionRoutes!
                            .Select(route => route.Id == routeId ? route with { Label = name } : route).ToArray() });
                        OpenWebModal("routes");
                    });
                    break;
                case "delete-route":
                    await RunWebFormAsync(async () =>
                    {
                        var host = SelectedHost();
                        if (!Guid.TryParse(Text("id"), out var routeId) ||
                            ((host.ConnectionRoutes ?? []).FirstOrDefault(route => route.Id == routeId)) is not { } removed) return;
                        await SaveRouteProfileAsync(host with
                        {
                            ConnectionRoutes = host.ConnectionRoutes!.Where(route => route.Id != routeId).ToArray(),
                            PreferredRouteId = host.PreferredRouteId == routeId ? null : host.PreferredRouteId,
                        });
                        if (IsP2pInvite(removed.Address) && !saved.SelectMany(MacHostInvites).Contains(removed.Address, StringComparer.Ordinal))
                            await HostEndpoint.DisconnectInviteAsync(removed.Address);
                    });
                    break;
                case "wake": OpenWebModal(""); await Run(WakeSelectedHostAsync); break;
                case "save-wake-mac":
                    await RunWebFormAsync(async () => { await SaveWakeMacAsync(SelectedHost(), Text("mac")); });
                    break;
                case "read-wake-mac":
                    await RunWebFormAsync(async () => { await ReadWebWakeMacAsync(SelectedHost()); });
                    break;
                case "ssh": OpenWebModal(""); await Run(OpenMacSshAsync); break;
                case "unlock": OpenWebModal(""); await Run(EditMacUnlockCredentialAsync); break;
                case "transfer": OpenWebModal(""); await Run(() => OpenClientFileSender()); break;
                case "transfer-folder": OpenWebModal(""); await Run(() => OpenClientFileSender(directory: true)); break;
                case "disconnect-p2p": OpenWebModal(""); await Run(() => DisconnectMacHostTunnelsAsync(SelectedHost())); break;
                case "remove": OpenWebModal(""); await Run(RemoveHost); break;
            }
        }
        catch (OperationCanceledException) when (closed) { }
        catch (Exception error) when (error is IOException or ArgumentException or FormatException or InvalidOperationException or UnauthorizedAccessException or TimeoutException or HttpRequestException or System.ComponentModel.Win32Exception or JsonException or OperationCanceledException)
        {
            webFormError = error.Message;
            status.Text = "未完成：" + error.Message;
        }
        catch (Exception error)
        {
            webFormError = error.Message;
            status.Text = "未完成：" + error.Message;
            _ = LocalLog.WriteAsync($"WebMatte action failed: {error}");
        }
        finally { RefreshWebMatte(); }
    }

    private async Task<bool> AskWebConfirmationAsync(string title, string message, string confirm)
    {
        var answer = await AskWebPromptAsync("confirm", new { Title = title, Message = message, Confirm = confirm }, false);
        return answer != null;
    }

    private Task<(string? Password, bool Once)?> AskWebAuthorizationAsync(string fingerprint, string result, bool canRequestOwner)
    {
        string message = result switch
        {
            "PasswordRejected" => "连接密码不正确，请重试。",
            "ApprovalTimedOut" => "等待主机确认已超时。",
            "ApprovalInterrupted" => "未收到主机的授权回复。",
            _ => canRequestOwner ? "输入连接密码，或请求电脑主人在 Host 上确认本次连接。" : "请输入 Host 的连接密码。",
        };
        return AskWebPromptAsync("authorization",
            new { Host = SelectedHost().DisplayName, Fingerprint = fingerprint, Message = message, CanRequestOwner = canRequestOwner, Waiting = false },
            canRequestOwner);
    }

    private void ShowWebAuthorizationWaiting(string fingerprint, bool once)
    {
        if (!CanShowWebMattePrompt) return;
        if (webModal != "authorization") webAuthorizationPreviousModal = webModal;
        webPrompt = new
        {
            Host = SelectedHost().DisplayName,
            Fingerprint = fingerprint,
            Message = once
                ? "正在等待被控电脑确认… 请在 PiuLink Host 上点击「允许本次」或「信任」。"
                : "正在核验连接密码…",
            CanRequestOwner = false,
            Waiting = true,
            Once = once,
        };
        OpenWebModal("authorization");
    }

    private void ClearWebAuthorizationWaiting()
    {
        if (webPromptResult != null || webModal != "authorization") return;
        string restore = webAuthorizationPreviousModal;
        webAuthorizationPreviousModal = "";
        webPrompt = null;
        OpenWebModal(webMatte?.NeedsRetry == true ? "" : restore);
    }

    private async Task<(string? Password, bool Once)?> AskWebPromptAsync(string modal, object prompt, bool canRequestOwner)
    {
        string previous = webModal;
        webPrompt = prompt;
        webPromptOwnerAllowed = canRequestOwner;
        var result = new TaskCompletionSource<(string? Password, bool Once)?>(TaskCreationOptions.RunContinuationsAsynchronously);
        webPromptResult = result;
        OpenWebModal(modal);
        try { return await result.Task.WaitAsync(macStartup?.Token ?? lifetime.Token); }
        finally
        {
            webPromptResult = null;
            webPrompt = null;
            webPromptOwnerAllowed = false;
            OpenWebModal(webMatte?.NeedsRetry == true ? "" : previous);
        }
    }

    private async Task RunWebFormAsync(Func<Task> operate)
    {
        if (busy) return;
        busy = true;
        webFormError = "";
        UpdateControls();
        try { await operate(); }
        catch (OperationCanceledException) when (closed) { }
        catch (Exception error) when (error is IOException or ArgumentException or FormatException or InvalidOperationException or HttpRequestException or UnauthorizedAccessException)
        {
            webFormError = error.Message;
        }
        finally
        {
            busy = false;
            if (!closed) UpdateControls();
        }
    }

    private void SelectWebHost(string? id)
    {
        if (Guid.TryParse(id, out var parsed) && saved.FindIndex(host => host.Id == parsed) is var index && index >= 0)
            hosts.SelectedIndex = index;
    }

    private static double Coordinate(JsonElement data, string key) =>
        data.TryGetProperty(key, out var value) && value.TryGetDouble(out var coordinate) ? coordinate : 0;

    private Dictionary<string, WebStreamExtras> LoadWebStreamExtrasMap()
    {
        if (webStreamExtras != null) return webStreamExtras;
        try
        {
            if (File.Exists(WebStreamExtrasPath))
            {
                var loaded = JsonSerializer.Deserialize<Dictionary<string, WebStreamExtras>>(File.ReadAllText(WebStreamExtrasPath));
                if (loaded != null)
                {
                    webStreamExtras = new Dictionary<string, WebStreamExtras>(loaded, StringComparer.OrdinalIgnoreCase);
                    return webStreamExtras;
                }
            }
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or JsonException)
        {
            _ = LocalLog.WriteAsync("Could not load the client extra stream preferences.");
        }
        webStreamExtras = new Dictionary<string, WebStreamExtras>(StringComparer.OrdinalIgnoreCase);
        return webStreamExtras;
    }

    private WebStreamExtras ReadWebStreamExtras(Guid? hostId)
    {
        if (hostId is null) return new WebStreamExtras();
        return LoadWebStreamExtrasMap().TryGetValue(hostId.Value.ToString("D"), out var extras)
            ? extras
            : new WebStreamExtras();
    }

    private void SaveWebStreamExtras(Guid hostId, WebStreamExtras extras)
    {
        var map = LoadWebStreamExtrasMap();
        map[hostId.ToString("D")] = extras;
        var path = WebStreamExtrasPath;
        var temporary = path + "-" + Guid.NewGuid().ToString("N");
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(temporary, JsonSerializer.Serialize(map));
            File.Move(temporary, path, overwrite: true);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            _ = LocalLog.WriteAsync("Could not save the client extra stream preferences.");
        }
        finally
        {
            try { File.Delete(temporary); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
        }
    }

    private async Task ApplyAndSaveWebStreamSettingsAsync(JsonElement draft)
    {
        var host = SelectedHost();
        var profile = ReadStreamSettings(host);
        var currentExtras = ReadWebStreamExtras(host.Id);
        string Value(string key, string current) => draft.TryGetProperty(key, out var value) &&
            value.ValueKind == JsonValueKind.String && value.GetString() is { } text && text.Length <= 64 ? text : current;
        int Integer(string key, int current)
        {
            if (!draft.TryGetProperty(key, out var value)) return current;
            if (value.ValueKind == JsonValueKind.Number && value.TryGetInt32(out var number)) return number;
            if (value.ValueKind == JsonValueKind.String && int.TryParse(value.GetString(), out var parsed)) return parsed;
            return current;
        }
        bool Flag(string key, bool current) => draft.TryGetProperty(key, out var value) &&
            value.ValueKind is JsonValueKind.True or JsonValueKind.False ? value.GetBoolean() : current;
        var mode = Value("bitrateMode", profile.AutoBitrate ? profile.AutoBitratePreference : "fixed");
        var next = profile with
        {
            Resolution = Value("resolution", profile.Resolution),
            FramesPerSecond = Integer("fps", profile.FramesPerSecond),
            BitrateKbps = Integer("bitrate", profile.BitrateKbps),
            DisplayMode = Value("displayMode", profile.DisplayMode),
            VideoCodec = Value("codec", profile.VideoCodec),
            HostGamepad = Value("hostGamepad", profile.HostGamepad),
            HostMicrophone = Value("hostMicrophone", profile.HostMicrophone),
            AudioConfiguration = Value("audioMode", profile.AudioConfiguration),
            EnableHdr = Flag("hdr", profile.EnableHdr), EnableYuv444 = Flag("yuv444", profile.EnableYuv444),
            ColorRange = Value("colorRange", profile.ColorRange),
            DisplayScalePercent = Integer("displayScalePercent", profile.DisplayScalePercent),
            ContentAdaptive = Flag("contentAdaptive", profile.ContentAdaptive),
            HoldQualityOnLoss = Flag("holdQualityOnLoss", profile.HoldQualityOnLoss),
            GatherWindows = Flag("gatherWindows", profile.GatherWindows),
            DesktopMouseMode = Flag("desktopMouse", profile.DesktopMouseMode), EnableVsync = Flag("vsync", profile.EnableVsync),
            FramePacing = Flag("framePacing", profile.FramePacing),
            PlayAudioOnHost = Flag("audioOnHost", profile.PlayAudioOnHost),
            MuteOnFocusLoss = Flag("muteOnBlur", profile.MuteOnFocusLoss),
            MultiController = Flag("multipleGamepads", profile.MultiController),
            CaptureSystemKeys = Value("captureSystemKeys", profile.CaptureSystemKeys),
            BackgroundGamepad = Flag("backgroundGamepad", profile.BackgroundGamepad),
            SwapGamepadFaceButtons = Flag("swapGamepadFaceButtons", profile.SwapGamepadFaceButtons),
            GamepadDeadzonePercent = Math.Clamp(Integer("gamepadDeadzonePercent", profile.GamepadDeadzonePercent), 0, 20),
            MacClipboardOptIn = OperatingSystem.IsMacOS() ? Flag("macClipboard", profile.MacClipboardOptIn) : profile.MacClipboardOptIn,
            ShareClipboard = Flag("shareClipboard", profile.ShareClipboard),
            MacSharedRustReceiver = Flag("sharedRust", profile.MacSharedRustReceiver != false),
            AutoBitrate = mode != "fixed", AutoBitratePreference = mode == "fixed" ? profile.AutoBitratePreference : mode,
        };
        if (draft.TryGetProperty("displayId", out var displayIdProp) && displayIdProp.ValueKind == JsonValueKind.String)
            SelectHostDisplay(displayIdProp.GetString());
        if (draft.TryGetProperty("enginePath", out var engineProp) && engineProp.ValueKind == JsonValueKind.String &&
            engineProp.GetString() is { Length: <= 1024 } engineText)
        {
            engine.Text = engineText.Trim();
            SaveCustomEnginePath(engine.Text);
        }
        next.Validate();
        ApplyStreamSettings(next);
        var nextExtras = currentExtras with
        {
            AutoMicrophoneOnDemand = Flag("autoMicrophoneOnDemand", currentExtras.AutoMicrophoneOnDemand),
            ClipboardPrivacyFilter = Flag("clipboardPrivacyFilter", currentExtras.ClipboardPrivacyFilter),
            VirtualFileDrag = Flag("virtualFileDrag", currentExtras.VirtualFileDrag),
        };
        var displayId = hostDisplay.SelectedItem is DisplayChoice choice ? choice.Id : host.DisplayId;
        var updated = saved.Select(item => item.Id == host.Id ? item with { StreamSettings = next, DisplayId = displayId } : item).ToList();
        await repository.SaveAsync(updated, lifetime.Token);
        saved = updated;
        SaveWebStreamExtras(host.Id, nextExtras);
        refreshMacSettingsSummary?.Invoke();
        status.Text = $"已保存「{host.Name}」的串流设置，下次连接生效。";
    }
}
