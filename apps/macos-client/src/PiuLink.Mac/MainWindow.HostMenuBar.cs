using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Media.Imaging;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    internal readonly record struct HostMenuState(
        bool Running, bool Changing, bool SessionKnown, MacHostSession? Session,
        bool CanStart, bool CanStop, bool CanDisconnect, bool CanOpenInvites);

    internal readonly record struct HostMenuPresentation(
        string Status, string HostAction, bool HostActionEnabled,
        bool ShowDisconnect, bool DisconnectEnabled, bool InvitationsEnabled);

    internal static HostMenuPresentation DescribeHostMenu(HostMenuState state)
    {
        string status = state switch
        {
            { Changing: true } => "正在更新主机状态…",
            { Running: false } => "主机已停止",
            { Session: { Phase: "streaming" } session } =>
                $"正在串流 · {session.Width} × {session.Height} · {session.Fps} fps",
            { Session: not null } => "正在启动串流",
            { SessionKnown: true } => "等待客户端连接",
            _ => "正在获取会话状态…",
        };
        bool active = state.Running && state.Session is not null;
        return new HostMenuPresentation(
            status, state.Running ? "停止主机" : "启动主机",
            !state.Changing && (state.Running ? state.CanStop : state.CanStart),
            active, active && !state.Changing && state.CanDisconnect,
            state.Running && !state.Changing && state.CanOpenInvites);
    }

    private HostMenuBar? CreateHostMenuBar(Action showHost, Func<Task> startHost, Func<Task> stopHost,
        Func<Task> disconnectSession, Action openInvites, Action<string> reportError)
    {
        if (!OperatingSystem.IsMacOS()) return null;
        var menu = new HostMenuBar(this, showHost, startHost, stopHost, disconnectSession, openInvites, reportError);
        Opened += async (_, _) =>
        {
            try { menu.Attach(); }
            catch (Exception error)
            {
                menu.Dispose();
                await LocalLog.WriteAsync($"Host menu bar setup failed: {error.GetType().Name}");
            }
        };
        Closed += (_, _) => menu.Dispose();
        return menu;
    }

    private sealed class HostMenuBar : IDisposable
    {
        private readonly MainWindow owner;
        private readonly Action showHost;
        private readonly Func<Task> startHost;
        private readonly Func<Task> stopHost;
        private readonly Func<Task> disconnectSession;
        private readonly Action openInvites;
        private readonly Action<string> reportError;

        private readonly NativeMenuItem status = new() { IsEnabled = false };
        private readonly NativeMenuItem hostAction = new();
        private readonly NativeMenuItem disconnect = new() { Header = "断开串流" };
        private readonly NativeMenuItem invitations = new() { Header = "连接邀请…" };

        private TrayIcon? icon;
        private TrayIcons? icons;
        private HostMenuState state;
        private bool actionPending;
        private bool disposed;

        internal HostMenuBar(MainWindow owner, Action showHost, Func<Task> startHost, Func<Task> stopHost,
            Func<Task> disconnectSession, Action openInvites, Action<string> reportError)
        {
            this.owner = owner;
            this.showHost = showHost;
            this.startHost = startHost;
            this.stopHost = stopHost;
            this.disconnectSession = disconnectSession;
            this.openInvites = openInvites;
            this.reportError = reportError;
        }

        internal void Attach()
        {
            if (disposed || icon is not null || Application.Current is not { } application) return;

            var show = new NativeMenuItem { Header = "打开本机被控" };
            show.Click += (_, _) => RevealHost();
            hostAction.Click += async (_, _) => await RunActionAsync(ChangeHostAsync);
            disconnect.Click += async (_, _) => await RunActionAsync(DisconnectAsync);
            invitations.Click += (_, _) =>
            {
                if (!invitations.IsEnabled || disposed) return;
                RevealHost();
                openInvites();
            };

            var menu = new NativeMenu();
            menu.Items.Add(status);
            menu.Items.Add(new NativeMenuItemSeparator());
            menu.Items.Add(show);
            menu.Items.Add(hostAction);
            menu.Items.Add(disconnect);
            menu.Items.Add(invitations);

            icon = new TrayIcon { IsVisible = false };
            MacOSProperties.SetIsTemplateIcon(icon, true);
            icon.Icon = CreateIcon();
            icon.Menu = menu;
            icons = TrayIcon.GetIcons(application);
            if (icons is null)
            {
                icons = [];
                TrayIcon.SetIcons(application, icons);
            }
            icons.Add(icon);
            Apply();
            icon.IsVisible = true;
        }

        internal void Update(HostMenuState snapshot)
        {
            if (disposed || snapshot == state) return;
            state = snapshot;
            Apply();
        }

        private void Apply()
        {
            if (icon is null) return;
            var presentation = DescribeHostMenu(state);
            status.Header = presentation.Status;
            icon.ToolTipText = $"PiuLink · {presentation.Status}";
            hostAction.Header = presentation.HostAction;
            hostAction.IsEnabled = !actionPending && presentation.HostActionEnabled;
            disconnect.IsVisible = presentation.ShowDisconnect;
            disconnect.IsEnabled = !actionPending && presentation.DisconnectEnabled;
            invitations.IsEnabled = !actionPending && presentation.InvitationsEnabled;
        }

        private void RevealHost()
        {
            if (disposed) return;
            if (!owner.IsVisible) owner.Show();
            if (owner.WindowState == WindowState.Minimized) owner.WindowState = WindowState.Normal;
            owner.Activate();
            showHost();
        }

        private async Task ChangeHostAsync()
        {
            if (!DescribeHostMenu(state).HostActionEnabled) return;
            if (!state.Running)
            {
                await startHost();
                return;
            }

            if (!state.SessionKnown || state.Session is not null)
            {
                Guid? sessionId = state.Session?.Id;
                RevealHost();
                bool approved = await ConfirmAsync(owner, "停止主机",
                    "停止主机会断开串流。确定停止主机？", "停止主机");
                if (!approved || disposed || (sessionId.HasValue && state.Session?.Id != sessionId) ||
                    !state.Running || !DescribeHostMenu(state).HostActionEnabled) return;
            }
            await stopHost();
        }

        private async Task DisconnectAsync()
        {
            if (!DescribeHostMenu(state).DisconnectEnabled) return;
            RevealHost();
            await disconnectSession();
        }

        private async Task RunActionAsync(Func<Task> action)
        {
            if (disposed || actionPending) return;
            actionPending = true;
            Apply();
            try
            {
                await action();
            }
            catch (OperationCanceledException) when (owner.lifetime.IsCancellationRequested) { }
            catch (Exception error)
            {
                await LocalLog.WriteAsync($"Host menu bar action failed: {error.GetType().Name}");
                if (!disposed)
                {
                    RevealHost();
                    reportError("菜单栏操作未完成。请检查主机状态。");
                }
            }
            finally
            {
                actionPending = false;
                Apply();
            }
        }

        private static WindowIcon CreateIcon()
        {
            using var bitmap = new RenderTargetBitmap(new PixelSize(36, 36), new Vector(192, 192));
            using (var drawing = bitmap.CreateDrawingContext())
            {
                var outline = new Pen(Brushes.Black, 1.5);
                drawing.DrawRectangle(null, outline, new Rect(2, 3, 14, 10), 1.5, 1.5);
                drawing.DrawLine(outline, new Point(9, 13), new Point(9, 16));
                drawing.DrawLine(outline, new Point(5, 16), new Point(13, 16));
            }
            using var png = new MemoryStream();
            bitmap.Save(png);
            png.Position = 0;
            return new WindowIcon(png);
        }

        public void Dispose()
        {
            disposed = true;
            if (icon is null) return;
            if (icons?.Remove(icon) != true) icon.Dispose();
            icon = null;
            icons = null;
        }
    }
}
