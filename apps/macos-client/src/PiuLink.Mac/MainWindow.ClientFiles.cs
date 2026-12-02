using Avalonia;
using Avalonia.Controls;
using Avalonia.Platform.Storage;
using PiuLink.Client.Core.Networking;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private Button? sendToHost;

    private async Task OpenClientFileSender()
    {
        var host = SelectedHost();
        var endpoint = await ResolveSelectedAsync();
        if (endpoint.Port != HostEndpoint.DefaultSunshineHttpPort ||
            (host.InviteLink != null && IsTunnelEndpoint(endpoint.Host)))
            throw new IOException("请添加已配对主机的局域网地址，再发送文件。");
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

        var detail = new TextBlock { Classes = { "hint" }, Text = $"将 {paths.Length} 个文件发送到 {endpoint.MoonlightTarget}。" };
        var progress = new ProgressBar { Minimum = 0, Maximum = 1, IsVisible = false };
        var start = new Button { Content = "确认发送", Classes = { "connect" } };
        var cancel = new Button { Content = "关闭" };
        var window = new Window {
            Title = $"发送文件到 {host.Name}", Width = 480, MinWidth = 350, SizeToContent = SizeToContent.Height,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new StackPanel {
                Margin = new Thickness(22), Spacing = 12,
                Children = { Card(host.Name, detail, progress, Flow(start, cancel)) }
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
            cancel.Content = "停止发送";
            detail.Text = "正在连接并验证主机授权…";
            try
            {
                using var sender = await PairedFileSender.ConnectAsync(endpoint, Environment.MachineName, current.Token);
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
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException or HttpRequestException or
                System.Net.Sockets.SocketException or System.Security.Authentication.AuthenticationException or TimeoutException)
            {
                detail.Text = $"发送未完成。已确认保存 {confirmed}/{paths.Length} 个文件。\n{error.Message}";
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
