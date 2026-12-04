using Avalonia;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Media;
using Avalonia.Threading;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;
using PiuLink.Client.Core.Streaming;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private readonly Button liveStreamModeButton = new() { Content = "调整当前串流画面", IsVisible = false };
    private LiveModeSession? activeLiveMode;

    private Task OpenActiveStreamModeAsync() => activeLiveMode?.OpenAsync() ?? Task.CompletedTask;

    private static async Task<bool> HostSupportsLiveModeAsync(HostCompanionClient companion,
        GameStreamSessionControl control, CancellationToken token)
    {
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(3));
        try { return await companion.SupportsSessionDisplayAsync(control, deadline.Token); }
        catch (Exception error) when (!token.IsCancellationRequested && MacStreamClipboard.IsUnavailable(error)) { return false; }
    }

    private sealed class LiveModeSession : IDisposable
    {
        private readonly MainWindow owner;
        private readonly Guid hostId;
        private readonly HostCompanionClient companion;
        private readonly GameStreamSessionControl control;
        private readonly string lease;
        private readonly CancellationTokenSource session;
        private Action? refreshControls;
        private Window? window;
        private bool hardwareReady;
        private bool canSave;
        private bool restoringPhysicalMode;
        private bool restoredPhysicalModeOnConnect;
        private bool disposed;

        public LiveModeSession(MainWindow owner, Guid hostId, HostCompanionClient companion, GameStreamSessionControl control,
            string lease, StreamReader output)
        {
            this.owner = owner;
            this.hostId = hostId;
            this.companion = companion;
            this.control = control;
            this.lease = lease;
            session = CancellationTokenSource.CreateLinkedTokenSource(owner.lifetime.Token);
            owner.activeLiveMode = this;
            _ = ObserveAsync(output, session.Token);
            _ = ObserveSessionOutputsAsync(session.Token);
        }

        public void EnableSaving()
        {
            canSave = true;
            refreshControls?.Invoke();
        }

        private async Task ObserveAsync(StreamReader output, CancellationToken token)
        {
            try
            {
                bool announced = false;
                while (await output.ReadLineAsync(token).ConfigureAwait(false) is { } line)
                {
                    if (announced || line != MoonlightQtCommandService.LiveStreamModeReadySignal) continue;
                    announced = true;
                    Dispatcher.UIThread.Post(() =>
                    {
                        if (!token.IsCancellationRequested && owner.activeLiveMode == this)
                        {
                            hardwareReady = true;
                            owner.liveStreamModeButton.IsVisible = true;
                            refreshControls?.Invoke();
                        }
                    });
                }
            }
            catch (Exception error) when (error is IOException or OperationCanceledException or ObjectDisposedException) { }
        }

        private static bool HasSessionOutputs(HostCompanionClient.LiveSessionModes snapshot) =>
            snapshot.CanCreateVirtualDisplay || snapshot.Outputs.Any(row =>
                row.Virtual || (row.Active && !row.Capture && row.CaptureAllowed));

        private async Task ObserveSessionOutputsAsync(CancellationToken token)
        {
            bool hasSavedMode = owner.saved.Any(host => host.Id == hostId && host.PhysicalMode is not null);
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
            deadline.CancelAfter(TimeSpan.FromSeconds(25));
            try
            {
                while (!hardwareReady || hasSavedMode)
                {
                    await Task.Delay(1200, deadline.Token);
                    if (hardwareReady && !hasSavedMode) return;
                    HostCompanionClient.LiveSessionModes? snapshot;
                    try { snapshot = await companion.ReadLiveSessionModesAsync(control, lease, deadline.Token); }
                    catch (Exception error) when (!deadline.IsCancellationRequested && MacStreamClipboard.IsUnavailable(error))
                    { continue; }
                    if (deadline.IsCancellationRequested || owner.activeLiveMode != this) return;
                    if (snapshot is null) continue;
                    if (hasSavedMode && !hardwareReady) continue;
                    if (hasSavedMode && window is null && SavedPhysicalMode(snapshot) is not null && !restoredPhysicalModeOnConnect)
                    {
                        restoredPhysicalModeOnConnect = true;
                        restoringPhysicalMode = true;
                        owner.liveStreamModeButton.IsEnabled = false;
                        try { await RestorePhysicalModeAsync(snapshot, deadline.Token); }
                        finally
                        {
                            restoringPhysicalMode = false;
                            owner.liveStreamModeButton.IsEnabled = true;
                        }
                    }
                    if (snapshot.CaptureUnidentified || snapshot.Stream is not null || HasSessionOutputs(snapshot))
                        owner.liveStreamModeButton.IsVisible = true;
                    return;
                }
            }
            catch (Exception error) when (error is ObjectDisposedException || MacStreamClipboard.IsUnavailable(error)) { }
        }

        private HostDisplayMode? SavedPhysicalMode(HostCompanionClient.LiveSessionModes current)
        {
            var savedMode = owner.saved.FirstOrDefault(host => host.Id == hostId)?.PhysicalMode;
            if (savedMode is null || current.Physical is not { } physical ||
                !string.Equals(savedMode.OutputKey, physical.Key, StringComparison.OrdinalIgnoreCase)) return null;
            var mode = new HostDisplayMode(savedMode.Width, savedMode.Height, savedMode.RefreshRate);
            return mode != physical.Current && mode.Fps == physical.Current.Fps && physical.Modes.Contains(mode) ? mode : null;
        }

        private async Task<HostCompanionClient.LiveSessionModes> RestorePhysicalModeAsync(
            HostCompanionClient.LiveSessionModes current, CancellationToken token)
        {
            if (SavedPhysicalMode(current) is not { } mode) return current;
            try { return await companion.ChangeLivePhysicalDisplayAsync(control, lease, current, mode, token); }
            catch (Exception error) when (!token.IsCancellationRequested && MacStreamClipboard.IsUnavailable(error))
            {
                await LocalLog.WriteAsync("Could not restore the saved physical display mode: " + error.Message);
                return current;
            }
        }

        public async Task OpenAsync()
        {
            if (window is not null || restoringPhysicalMode || session.IsCancellationRequested) return;
            using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(session.Token);
            var size = new ComboBox { MinWidth = 148, DisplayMemberBinding = new Binding(nameof(HostResolution.Id)) };
            var fps = new ComboBox { MinWidth = 100 };
            var detail = new TextBlock { TextWrapping = TextWrapping.Wrap, Classes = { "hint" } };
            var apply = new Button { Content = "应用到当前串流", Classes = { "connect" } };
            var remember = new Button { Content = "记住当前画面" };
            var desktop = new ComboBox { MinWidth = 148, DisplayMemberBinding = new Binding(nameof(HostDisplayMode.Resolution)) };
            var desktopTitle = new TextBlock();
            Avalonia.Automation.AutomationProperties.SetLabeledBy(desktop, desktopTitle);
            var desktopDetail = new TextBlock { TextWrapping = TextWrapping.Wrap, Classes = { "hint" } };
            var resizeDesktop = new Button();
            var modeEditor = new StackPanel { Spacing = 8,
                Children = { Flow(Label("编码分辨率", size), Label("帧率", fps)), Flow(apply) } };
            var encodedControls = new StackPanel { Spacing = 8, Children = { modeEditor, Flow(remember) } };
            var desktopControls = new StackPanel { Spacing = 8,
                Children = { desktopDetail,
                    Flow(new StackPanel { Spacing = 6, Children = { desktopTitle, desktop } }, resizeDesktop) } };
            var outputs = new ComboBox { MinWidth = 220, PlaceholderText = "选择屏幕",
                DisplayMemberBinding = new Binding(nameof(SessionOutputChoice.Label)) };
            var outputDetail = new TextBlock { TextWrapping = TextWrapping.Wrap, Classes = { "hint" } };
            var create = new Button { Content = "创建虚拟屏幕" };
            var capture = new Button { Content = "切换串流到此屏幕" };
            var remove = new Button { Content = "移除虚拟屏幕" };
            var superScreen = new Button();
            var outputControls = new StackPanel { Spacing = 8,
                Children = { outputDetail, outputs, Flow(superScreen, create, capture, remove) } };
            var refresh = new Button { Content = "读取当前画面" };
            var close = new Button { Content = "关闭" };
            var dialog = new Window {
                Title = "调整当前串流画面", Width = 510, MinWidth = 400, MaxHeight = 660,
                SizeToContent = SizeToContent.Height, WindowStartupLocation = WindowStartupLocation.CenterOwner,
                Content = new ScrollViewer { Content = new StackPanel {
                    Margin = new Thickness(22), Spacing = 14,
                    Children = { detail, encodedControls, desktopControls, outputControls, Flow(refresh, close) }
                } }
            };
            window = dialog;
            HostCompanionClient.LiveSessionModes? current = null;
            bool? windowsSuperScreen = null;
            bool pending = false;

            HostDisplayMode? SelectedMode() => size.SelectedItem is HostResolution resolution && fps.SelectedItem is int rate
                ? new HostDisplayMode(resolution.Width, resolution.Height, rate) : null;

            static string DesktopModeLabel(HostDisplayMode mode) =>
                $"{mode.Width} × {mode.Height} · " + (mode.Fps == 0 ? "系统刷新率" : $"{mode.Fps} Hz");

            HostCompanionClient.LiveSessionOutput? SelectedOutput() => (outputs.SelectedItem as SessionOutputChoice)?.Output;

            void UpdateControls()
            {
                encodedControls.IsVisible = current?.Stream is not null;
                modeEditor.IsVisible = hardwareReady;
                desktopControls.IsVisible = hardwareReady && (current?.Virtual ?? current?.Physical) is { } screen &&
                    screen.Modes.Any(mode => mode != screen.Current);
                size.IsEnabled = fps.IsEnabled = modeEditor.IsVisible && !pending;
                desktop.IsEnabled = desktopControls.IsVisible && !pending;
                refresh.IsEnabled = !pending;
                apply.IsEnabled = modeEditor.IsVisible && current?.Stream is { } stream && !pending && SelectedMode() is { } selected &&
                    selected != stream.Mode;
                remember.IsEnabled = canSave && encodedControls.IsVisible && !pending;
                resizeDesktop.IsEnabled = desktopControls.IsVisible && !pending && desktop.SelectedItem is HostDisplayMode;
                var selectedOutput = SelectedOutput();
                create.IsVisible = current?.CanCreateVirtualDisplay == true;
                capture.IsVisible = selectedOutput is { Active: true, Capture: false, CaptureAllowed: true };
                remove.IsVisible = selectedOutput is { Virtual: true, Capture: false, RemoveAllowed: true };
                superScreen.IsVisible = windowsSuperScreen.HasValue;
                superScreen.Content = windowsSuperScreen == true ? "返回实体屏幕" : "切换到超级屏幕";
                superScreen.IsEnabled = !pending;
                outputs.IsEnabled = create.IsEnabled = capture.IsEnabled = remove.IsEnabled = !pending;
                outputControls.IsVisible = windowsSuperScreen.HasValue || current is { } snapshot && (HasSessionOutputs(snapshot) || snapshot.CreateStatus is
                        "driver_required" or "enable_driver" or "driver_unavailable" or "physical_capture_required" or "limit_reached" or
                        "desktop_locked" or "desktop_unavailable" or "virtual_display_unsupported");
            }

            void ShowOutputs(HostCompanionClient.LiveSessionModes? snapshot)
            {
                string? selectedKey = SelectedOutput()?.Key;
                var choices = snapshot?.Outputs
                    .Where(row => row.Active || row.Virtual)
                    .OrderByDescending(row => row.Capture)
                    .Select(row => new SessionOutputChoice(row)).ToArray() ?? [];
                outputs.ItemsSource = choices;
                outputs.SelectedItem = choices.FirstOrDefault(choice =>
                    string.Equals(choice.Output.Key, selectedKey, StringComparison.OrdinalIgnoreCase))
                    ?? choices.FirstOrDefault(choice => choice.Output.Capture);
                outputs.IsVisible = choices.Length > 0;
                string status = snapshot?.CreateStatus switch
                {
                    "driver_required" => "Host 需要安装虚拟屏幕驱动。",
                    "enable_driver" => "请在 Host 上启用虚拟屏幕驱动。",
                    "driver_unavailable" => "Host 的虚拟屏幕功能暂不可用。",
                    "desktop_locked" or "desktop_unavailable" or "virtual_display_unsupported" =>
                        HostVirtualDisplayUnavailableMessage(snapshot.CreateStatus),
                    "physical_capture_required" => "请先切回物理屏幕，再创建虚拟屏幕。",
                    "limit_reached" => "Host 已达到虚拟屏幕数量上限。",
                    _ => ""
                };
                outputDetail.Text = choices.FirstOrDefault(choice => choice.Output.Capture) is { } active
                    ? $"当前串流屏幕 · {active.Output.Name}" + (status.Length == 0 ? "" : "\n" + status)
                    : status;
            }

            void ShowModes(HostCompanionClient.LiveSessionModes? snapshot, string prefix)
            {
                current = snapshot;
                ShowOutputs(snapshot);
                string desktopName = snapshot?.Virtual is null ? "物理屏幕" : "虚拟屏幕";
                var screen = snapshot?.Virtual ?? snapshot?.Physical;
                if (screen is not null)
                {
                    desktop.ItemsSource = screen.Modes.Where(mode => mode != screen.Current)
                        .OrderBy(mode => mode.Width).ThenBy(mode => mode.Height).ToArray();
                    desktop.SelectedIndex = -1;
                    desktopTitle.Text = $"{desktopName}分辨率";
                    resizeDesktop.Content = $"应用到{desktopName}";
                    desktopDetail.Text = $"当前{desktopName} · {DesktopModeLabel(screen.Current)}";
                    desktopDetail.IsVisible = snapshot?.Stream is not null;
                }
                if (snapshot?.Stream is not { Mode: { } mode })
                {
                    detail.Text = snapshot?.CaptureUnidentified == true
                        ? "主机未报告当前采集的屏幕。请退出串流，在「画面与输入」读取主机屏幕，指定屏幕后再连接。"
                        : screen is not null
                        ? prefix + $"{desktopName} {DesktopModeLabel(screen.Current)}"
                        : snapshot?.Outputs.Count > 0
                            ? prefix + "会话屏幕"
                            : "主机暂未提供可调整的当前会话画面模式。";
                    return;
                }
                var resolution = new HostResolution(mode.Width, mode.Height);
                HostResolution[] resolutions = [new(1280, 720), new(1920, 1080), new(2560, 1440), new(3840, 2160), resolution];
                int[] rates = [30, 60, 90, 120, mode.Fps];
                size.ItemsSource = resolutions.Distinct().OrderBy(item => item.Width).ThenBy(item => item.Height).ToArray();
                fps.ItemsSource = rates.Distinct().Order().ToArray();
                size.SelectedItem = resolution;
                fps.SelectedItem = mode.Fps;
                detail.Text = $"{prefix}{mode.Width} × {mode.Height} · {mode.Fps} fps";
            }

            async Task RefreshAsync(Func<CancellationToken, Task<HostCompanionClient.LiveSessionModes?>>? change = null,
                string working = "正在读取串流画面…", string confirmed = "已应用 · ", TimeSpan? timeout = null)
            {
                if (pending || lifetime.IsCancellationRequested) return;
                pending = true;
                UpdateControls();
                detail.Text = working;
                using var deadline = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
                deadline.CancelAfter(timeout ?? TimeSpan.FromSeconds(15));
                try
                {
                    var snapshot = change is null
                        ? await companion.ReadLiveSessionModesAsync(control, lease, deadline.Token)
                        : await change(deadline.Token);
                    if (change is null && hardwareReady && snapshot is not null && !restoredPhysicalModeOnConnect &&
                        SavedPhysicalMode(snapshot) is not null)
                    {
                        restoredPhysicalModeOnConnect = true;
                        snapshot = await RestorePhysicalModeAsync(snapshot, deadline.Token);
                    }
                    windowsSuperScreen = snapshot is null ? null :
                        await companion.ReadWindowsSuperScreenAsync(control, snapshot, deadline.Token);
                    if (!lifetime.IsCancellationRequested)
                        ShowModes(snapshot, change is null ? "当前画面 · " : confirmed);
                }
                catch (Exception error) when (MacStreamClipboard.IsUnavailable(error))
                {
                    current = null;
                    windowsSuperScreen = null;
                    if (!lifetime.IsCancellationRequested)
                        detail.Text = error is OperationCanceledException ? "等待主机响应超时。请读取当前画面。"
                            : "未确认串流屏幕状态。请读取当前画面后重试。\n" + error.Message;
                }
                finally
                {
                    pending = false;
                    if (!lifetime.IsCancellationRequested) UpdateControls();
                }
            }

            size.SelectionChanged += (_, _) => UpdateControls();
            fps.SelectionChanged += (_, _) => UpdateControls();
            desktop.SelectionChanged += (_, _) => UpdateControls();
            outputs.SelectionChanged += (_, _) => UpdateControls();
            refresh.Click += async (_, _) => await RefreshAsync();
            apply.Click += async (_, _) =>
            {
                if (hardwareReady && SelectedMode() is { } selected && current?.Stream is { } stream)
                    await RefreshAsync(async token => await companion.ChangeLiveSessionStreamModeAsync(control, lease, stream.Key,
                        selected, token), "主机正在调整编码画面…");
            };
            remember.Click += async (_, _) =>
            {
                if (!canSave || pending || current?.Stream is not { Mode: { } mode }) return;
                var host = owner.saved.FirstOrDefault(item => item.Id == hostId);
                if (host is null) return;
                var profile = (host.StreamSettings ?? StreamProfile.Default with { DisplayMode = "windowed" }) with
                {
                    Resolution = $"{mode.Width}x{mode.Height}",
                    FramesPerSecond = mode.Fps,
                };
                pending = true;
                UpdateControls();
                try
                {
                    profile.Validate();
                    var next = owner.saved.Select(item => item.Id == hostId ? item with { StreamSettings = profile } : item).ToList();
                    await owner.repository.SaveAsync(next, lifetime.Token);
                    owner.saved = next;
                    if (owner.hosts.SelectedIndex >= 0 && owner.SelectedHost().Id == hostId)
                    {
                        SelectOption(owner.resolution, profile.Resolution);
                        SelectOption(owner.fps, profile.FramesPerSecond.ToString());
                    }
                    detail.Text = $"下次连接将使用 {mode.Width} × {mode.Height} · {mode.Fps} fps。";
                }
                catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException)
                {
                    detail.Text = "无法保存当前画面设置。 " + error.Message;
                }
                finally
                {
                    pending = false;
                    if (!lifetime.IsCancellationRequested) UpdateControls();
                }
            };
            resizeDesktop.Click += async (_, _) =>
            {
                if (!hardwareReady || desktop.SelectedItem is not HostDisplayMode selected || current is not { } previous) return;
                if (previous.Virtual is not null)
                    await RefreshAsync(async token => await companion.ChangeLiveVirtualDisplayModeAsync(control, lease, previous,
                        selected, token), "主机正在调整虚拟屏幕与串流画面…");
                else if (previous.Physical is not null)
                    await RefreshAsync(async token =>
                    {
                        var actual = await companion.ChangeLivePhysicalDisplayAsync(control, lease, previous, selected, token);
                        if (canSave && actual.Physical is { } physical)
                        {
                            var mode = physical.Current;
                            var preference = new HostPhysicalModePreference(physical.Key, mode.Width, mode.Height, mode.Fps);
                            try
                            {
                                await owner.repository.MutateAsync(hosts => hosts.Select(host =>
                                    host.Id == hostId ? host with { PhysicalMode = preference } : host).ToArray(), token);
                                int index = owner.saved.FindIndex(host => host.Id == hostId);
                                if (index >= 0) owner.saved[index] = owner.saved[index] with { PhysicalMode = preference };
                            }
                            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
                            { await LocalLog.WriteAsync("Could not save the confirmed physical display mode: " + error.Message); }
                        }
                        return actual;
                    }, "主机正在调整物理屏幕与串流画面…");
            };
            superScreen.Click += async (_, _) =>
            {
                if (current is not { } previous || windowsSuperScreen is not bool enabled) return;
                await RefreshAsync(async token =>
                    {
                        var actual = await companion.ChangeWindowsSuperScreenAsync(control, lease, previous, !enabled, token);
                        return enabled ? await RestorePhysicalModeAsync(actual, token) : actual;
                    }, "主机正在切换串流屏幕…", "已切换串流屏幕 · ", TimeSpan.FromSeconds(55));
            };
            create.Click += async (_, _) =>
            {
                if (current is { CanCreateVirtualDisplay: true } previous)
                    await RefreshAsync(async token => await companion.CreateLiveVirtualDisplayAsync(control, lease, previous, token),
                        "Host 正在创建虚拟屏幕…", "已创建虚拟屏幕 · ");
            };
            capture.Click += async (_, _) =>
            {
                if (current is { } previous && SelectedOutput() is { Active: true, Capture: false, CaptureAllowed: true } selected)
                    await RefreshAsync(async token => await companion.CaptureLiveSessionOutputAsync(control, lease, previous,
                        selected.Key, token), "Host 正在切换串流屏幕…", "已切换串流屏幕 · ");
            };
            remove.Click += async (_, _) =>
            {
                if (current is { } previous && SelectedOutput() is { Virtual: true, Capture: false, RemoveAllowed: true } selected)
                    await RefreshAsync(async token => await companion.RemoveLiveVirtualDisplayAsync(control, lease, previous,
                        selected.Key, token), "Host 正在移除虚拟屏幕…", "已移除虚拟屏幕 · ");
            };
            close.Click += (_, _) => dialog.Close();
            dialog.Closing += (_, _) => lifetime.Cancel();
            dialog.Opened += async (_, _) => await RefreshAsync();
            refreshControls = UpdateControls;
            UpdateControls();
            try { await dialog.ShowDialog(owner); }
            finally { refreshControls = null; window = null; }
        }

        private sealed record SessionOutputChoice(HostCompanionClient.LiveSessionOutput Output)
        {
            public string Label => $"{Output.Name} · {(Output.Virtual ? "虚拟屏幕" : "物理屏幕")}" +
                (Output.Capture ? " · 串流中" : Output.Active ? "" : " · 未启用");
        }

        public void Dispose()
        {
            if (disposed) return;
            disposed = true;
            session.Cancel();
            if (owner.activeLiveMode == this)
            {
                owner.activeLiveMode = null;
                owner.liveStreamModeButton.IsVisible = false;
            }
            window?.Close();
            session.Dispose();
        }
    }
}
