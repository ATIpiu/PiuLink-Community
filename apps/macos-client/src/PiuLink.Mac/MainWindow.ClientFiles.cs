using Avalonia;
using Avalonia.Controls;
using Avalonia.Platform.Storage;
using Avalonia.Media;
using PiuLink.Client.Core.Networking;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private Button? sendToHost;

    private async Task OpenClientFileSender()
    {
        var host = SelectedHost();
        var endpoint = await ResolveSelectedAsync();
        if (endpoint.Port != HostEndpoint.DefaultSunshineHttpPort)
            throw new IOException("请使用已配对 PiuLink Host 的默认端口发送文件。");
        var route = host.InviteLink != null && IsTunnelEndpoint(endpoint.Host)
            ? await PairedFileSender.GetInviteRouteAsync(endpoint, host.InviteLink, lifetime.Token)
            : null;
        string target = route == null ? endpoint.MoonlightTarget : $"{host.Name}（P2P）";
        var selectedFiles = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions {
            Title = "选择要发送的文件", AllowMultiple = true
        });
        if (selectedFiles.Count == 0) return;
        string[] paths;
        try
        {
            paths = selectedFiles.Select(file => file.TryGetLocalPath() ??
                throw new IOException("请先把文件保存到 Mac，再发送。")).ToArray();
        }
        finally
        {
            foreach (var file in selectedFiles) file.Dispose();
        }

        var detail = new TextBlock {
            Classes = { "hint" }, TextWrapping = TextWrapping.Wrap,
            Text = $"将 {paths.Length} 个文件发送到 {target}。待对方保存后，这里会显示回执。"
        };
        var progress = new ProgressBar { Minimum = 0, Maximum = 1, IsVisible = false };
        var start = new Button { Content = "确认发送", Classes = { "connect" } };
        var localNetworkSettings = new Button { Content = "打开本地网络设置", IsVisible = false };
        var cancel = new Button { Content = "关闭" };
        var window = new Window {
            Title = $"发送文件到 {host.Name}", Width = 480, MinWidth = 350, SizeToContent = SizeToContent.Height,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new StackPanel {
                Margin = new Thickness(22), Spacing = 12,
                Children = { Card(host.Name, detail, progress, Flow(start, localNetworkSettings, cancel)) }
            }
        };
        CancellationTokenSource? operation = null;
        int confirmed = 0;
        void StopOrClose()
        {
            if (operation == null) window.Close();
            else operation.Cancel();
        }
        cancel.Click += (_, _) => StopOrClose();
        localNetworkSettings.Click += async (_, _) => await Launcher.LaunchUriAsync(LocalNetworkSettings);
        window.Closing += (_, eventArgs) =>
        {
            if (operation == null) return;
            eventArgs.Cancel = true;
            operation.Cancel();
        };
        start.Click += async (_, _) =>
        {
            if (operation != null || confirmed == paths.Length) return;
            using var current = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            operation = current;
            start.IsEnabled = false;
            localNetworkSettings.IsVisible = false;
            cancel.Content = "停止发送";
            detail.Text = "正在连接并验证主机授权…";
            string phase = "authorization";
            try
            {
                using var sender = route == null
                    ? await PairedFileSender.ConnectAsync(endpoint, Environment.MachineName, current.Token)
                    : await route.ConnectAsync(Environment.MachineName, current.Token);
                phase = "send/save";
                for (; confirmed < paths.Length; confirmed++)
                {
                    string filename = Path.GetFileName(paths[confirmed]);
                    int number = confirmed + 1;
                    detail.Text = $"正在发送 {number}/{paths.Length} · {filename}";
                    progress.Value = 0;
                    progress.IsVisible = true;
                    await sender.SendAsync(paths[confirmed], new Progress<(long Sent, long Total)>(bytes =>
                    {
                        if (operation != current || confirmed + 1 != number) return;
                        progress.Value = bytes.Total == 0 ? 1 : (double)bytes.Sent / bytes.Total;
                    }), current.Token);
                }
                detail.Text = $"对方已确认保存全部 {paths.Length} 个文件。";
                status.Text = detail.Text;
            }
            catch (OperationCanceledException)
            {
                string reason = current.IsCancellationRequested ? "已停止发送。" : "连接或发送超时。";
                detail.Text = $"{reason} 已确认保存 {confirmed}/{paths.Length} 个文件。";
                if (!current.IsCancellationRequested)
                    await LocalLog.WriteAsync($"Client file transfer timed out ({phase}); {confirmed}/{paths.Length} saved.");
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException or HttpRequestException or
                System.Net.Sockets.SocketException or System.Security.Authentication.AuthenticationException or TimeoutException)
            {
                bool routeError = route == null && OperatingSystem.IsMacOS() && IsNetworkRouteError(error);
                localNetworkSettings.IsVisible = routeError;
                string reason = routeError ? LocalNetworkGuidance : error.Message;
                string stage = phase == "authorization" ? "主机授权未完成。" : "未收到保存回执。";
                detail.Text = $"{stage} 已确认保存 {confirmed}/{paths.Length} 个文件。\n{reason}";
                var failure = error.GetBaseException();
                string category = failure is System.Net.Sockets.SocketException socket
                    ? socket.SocketErrorCode.ToString()
                    : failure.GetType().Name;
                await LocalLog.WriteAsync($"Client file transfer failed ({phase}, {category}); {confirmed}/{paths.Length} saved.");
            }
            finally
            {
                operation = null;
                progress.IsVisible = false;
                cancel.Content = "关闭";
                start.Content = "重试待确认文件";
                start.IsVisible = start.IsEnabled = confirmed < paths.Length;
            }
        };
        await window.ShowDialog(this);
    }
}
