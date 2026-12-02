using Avalonia;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Media;
using Avalonia.Threading;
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
        private readonly HostCompanionClient companion;
        private readonly GameStreamSessionControl control;
        private readonly string lease;
        private readonly CancellationTokenSource session;
        private Window? window;
        private bool disposed;

        public LiveModeSession(MainWindow owner, HostCompanionClient companion, GameStreamSessionControl control,
            string lease, StreamReader output)
        {
            this.owner = owner;
            this.companion = companion;
            this.control = control;
            this.lease = lease;
            session = CancellationTokenSource.CreateLinkedTokenSource(owner.lifetime.Token);
            owner.activeLiveMode = this;
            _ = ObserveAsync(output, session.Token);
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
                            owner.liveStreamModeButton.IsVisible = true;
                    });
                }
            }
            catch (Exception error) when (error is IOException or OperationCanceledException or ObjectDisposedException) { }
        }

        public async Task OpenAsync()
        {
            if (window is not null || session.IsCancellationRequested) return;
            using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(session.Token);
            var size = new ComboBox { MinWidth = 148, DisplayMemberBinding = new Binding(nameof(HostResolution.Id)) };
            var fps = new ComboBox { MinWidth = 100 };
            var detail = new TextBlock { TextWrapping = TextWrapping.Wrap, Classes = { "hint" } };
            var apply = new Button { Content = "应用到当前串流", Classes = { "connect" } };
            var desktop = new ComboBox { MinWidth = 148, DisplayMemberBinding = new Binding(nameof(HostDisplayMode.Resolution)) };
            var desktopDetail = new TextBlock { TextWrapping = TextWrapping.Wrap, Classes = { "hint" } };
            var resizeDesktop = new Button { Content = "应用到物理屏幕" };
            var encodedControls = new StackPanel { Spacing = 8,
                Children = { Flow(Label("编码分辨率", size), Label("帧率", fps)), apply } };
            var desktopControls = new StackPanel { Spacing = 8,
                Children = { desktopDetail, Flow(Label("物理屏幕分辨率", desktop), resizeDesktop) } };
            var refresh = new Button { Content = "读取当前画面" };
            var close = new Button { Content = "关闭" };
            var dialog = new Window {
                Title = "调整当前串流画面", Width = 460, MinWidth = 360, SizeToContent = SizeToContent.Height,
                WindowStartupLocation = WindowStartupLocation.CenterOwner,
                Content = new StackPanel {
                    Margin = new Thickness(22), Spacing = 14,
                    Children = { detail, encodedControls, desktopControls, Flow(refresh, close) }
                }
            };
            window = dialog;
            HostCompanionClient.LiveSessionModes? current = null;
            bool pending = false;

            HostDisplayMode? SelectedMode() => size.SelectedItem is HostResolution resolution && fps.SelectedItem is int rate
                ? new HostDisplayMode(resolution.Width, resolution.Height, rate) : null;

            static string PhysicalModeLabel(HostDisplayMode mode) =>
                $"{mode.Width} × {mode.Height} · " + (mode.Fps == 0 ? "系统刷新率" : $"{mode.Fps} Hz");

            void UpdateControls()
            {
                encodedControls.IsVisible = current?.Stream is not null;
                desktopControls.IsVisible = current?.Physical is { } screen && screen.Modes.Any(mode => mode != screen.Current);
                size.IsEnabled = fps.IsEnabled = current?.Stream is not null && !pending;
                desktop.IsEnabled = desktopControls.IsVisible && !pending;
                refresh.IsEnabled = !pending;
                apply.IsEnabled = current?.Stream is { } stream && !pending && SelectedMode() is { } selected &&
                    selected != stream.Mode;
                resizeDesktop.IsEnabled = desktopControls.IsVisible && !pending && desktop.SelectedItem is HostDisplayMode;
            }

            void ShowModes(HostCompanionClient.LiveSessionModes? snapshot, string prefix)
            {
                current = snapshot;
                if (snapshot?.Physical is { } screen)
                {
                    desktop.ItemsSource = screen.Modes.Where(mode => mode != screen.Current)
                        .OrderBy(mode => mode.Width).ThenBy(mode => mode.Height).ToArray();
                    desktop.SelectedIndex = -1;
                    desktopDetail.Text = $"当前物理屏幕 · {PhysicalModeLabel(screen.Current)}";
                    desktopDetail.IsVisible = snapshot.Stream is not null;
                }
                if (snapshot?.Stream is not { Mode: { } mode })
                {
                    detail.Text = snapshot?.Physical is { } physical
                        ? prefix + $"物理屏幕 {PhysicalModeLabel(physical.Current)}"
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

            async Task RefreshAsync(HostDisplayMode? requested = null, bool changeDesktop = false)
            {
                if (pending || lifetime.IsCancellationRequested) return;
                pending = true;
                UpdateControls();
                detail.Text = requested is null ? "正在读取串流画面…"
                    : changeDesktop ? "主机正在调整物理屏幕与串流画面…" : "主机正在调整编码画面…";
                using var deadline = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
                deadline.CancelAfter(TimeSpan.FromSeconds(12));
                try
                {
                    var snapshot = requested is null
                        ? await companion.ReadLiveSessionModesAsync(control, lease, deadline.Token)
                        : changeDesktop && current is { Physical: not null } previous
                            ? await companion.ChangeLivePhysicalDisplayAsync(control, lease, previous, requested, deadline.Token)
                            : current?.Stream is { } stream && !changeDesktop
                                ? await companion.ChangeLiveSessionStreamModeAsync(control, lease, stream.Key, requested, deadline.Token)
                                : null;
                    if (!lifetime.IsCancellationRequested)
                        ShowModes(snapshot, requested is null ? "当前画面 · " : "已应用 · ");
                }
                catch (Exception error) when (MacStreamClipboard.IsUnavailable(error))
                {
                    current = null;
                    if (!lifetime.IsCancellationRequested)
                        detail.Text = error is OperationCanceledException ? "等待主机响应超时。请读取当前画面。"
                            : "未确认画面模式。请读取当前画面后重试。\n" + error.Message;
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
            refresh.Click += async (_, _) => await RefreshAsync();
            apply.Click += async (_, _) => await RefreshAsync(SelectedMode());
            resizeDesktop.Click += async (_, _) =>
            {
                if (desktop.SelectedItem is HostDisplayMode selected) await RefreshAsync(selected, changeDesktop: true);
            };
            close.Click += (_, _) => dialog.Close();
            dialog.Closing += (_, _) => lifetime.Cancel();
            dialog.Opened += async (_, _) => await RefreshAsync();
            UpdateControls();
            try { await dialog.ShowDialog(owner); }
            finally { window = null; }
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
