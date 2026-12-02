using Avalonia.Controls;
using Avalonia.Platform.Storage;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private sealed record FileRecipient(MacHostRuntime.FilePeer Peer, string Label)
    {
        public override string ToString() => Peer.TransferReady ? Label : $"{Label} · 等待文件授权";
    }

    private sealed record HostFileBatch(FileRecipient Recipient, string[] Paths)
    {
        internal int Confirmed { get; set; }
    }

    private (Control View, Action<bool> Sync, Func<Task> Refresh) CreateHostFilesCard(MacHostRuntime host)
    {
        var recipients = new ComboBox { PlaceholderText = "暂无收件设备" };
        var hint = HostHint(string.Empty);
        var status = HostHint(string.Empty);
        Avalonia.Automation.AutomationProperties.SetLiveSetting(status, Avalonia.Automation.AutomationLiveSetting.Polite);
        var progressBar = new ProgressBar { Minimum = 0, Maximum = 100, Height = 6 };
        var refresh = new Button { Content = "刷新收件设备" };
        var send = new Button { Content = "选择文件并发送" };
        var stop = new Button { Content = "停止发送" };
        var discard = new Button { Content = "清除待发送文件" };
        CancellationTokenSource? operation = null;
        HostFileBatch? batch = null;
        bool available = false;
        bool sending = false;

        void UpdateControls()
        {
            var receiver = recipients.SelectedItem as FileRecipient;
            bool idle = available && operation is null;
            recipients.IsEnabled = idle && batch is null && recipients.ItemCount != 0;
            refresh.IsEnabled = idle;
            send.IsEnabled = idle && receiver is { Peer.TransferReady: true } &&
                (batch is null || receiver.Peer.Id == batch.Recipient.Peer.Id);
            send.Content = batch is null ? "选择文件并发送" : $"继续发送剩余 {batch.Paths.Length - batch.Confirmed} 个";
            stop.IsEnabled = available && sending && operation?.IsCancellationRequested == false;
            stop.IsVisible = progressBar.IsVisible = available && sending;
            discard.IsVisible = idle && batch is not null;
            status.IsVisible = !string.IsNullOrEmpty(status.Text);
            hint.Text = !available ? "启动主机后可发送文件。"
                : receiver is { Peer.TransferReady: true } ? "此设备的文件授权已就绪。"
                : batch is not null ? $"等待原收件设备「{batch.Recipient.Label}」。"
                : "请在同一网络的 Android 设备上打开 PiuLink，选择这台 Mac，然后刷新收件设备。";
        }

        void Sync(bool running)
        {
            if (available && !running)
            {
                available = false;
                operation?.Cancel();
                recipients.ItemsSource = null;
                batch = null;
                status.Text = "";
            }
            available = running;
            UpdateControls();
        }

        bool CanUpdate(CancellationToken token) => !closed && available && !token.IsCancellationRequested;

        string PendingFiles() => batch is { } pending
            ? $"对方已确认 {pending.Confirmed}/{pending.Paths.Length} 个文件。尚未确认的文件可以重试。" : "";

        async Task RunAsync(Func<CancellationToken, Task> action, string failure)
        {
            if (closed || !available || operation is not null) return;
            using var tokenSource = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            operation = tokenSource;
            UpdateControls();
            try { await action(tokenSource.Token); }
            catch (Exception) when (tokenSource.IsCancellationRequested)
            {
                if (!closed && available) status.Text = $"已停止发送。{PendingFiles()}";
            }
            catch (Exception error)
            {
                if (CanUpdate(tokenSource.Token)) status.Text = failure + PendingFiles();
                await LocalLog.WriteAsync($"Host file transfer operation failed: {error.GetType().Name}");
            }
            finally
            {
                operation = null;
                sending = false;
                if (!closed) UpdateControls();
            }
        }

        Task RefreshAsync() => RunAsync(async token =>
        {
            var selected = batch?.Recipient.Peer.Id ?? (recipients.SelectedItem as FileRecipient)?.Peer.Id;
            recipients.ItemsSource = null;
            status.Text = "正在读取收件设备…";
            UpdateControls();
            var peers = await host.ListFilePeersAsync(token);
            if (!CanUpdate(token)) return;
            var duplicateNames = peers.GroupBy(peer => peer.Name, StringComparer.OrdinalIgnoreCase)
                .Where(group => group.Count() > 1).Select(group => group.Key).ToHashSet(StringComparer.OrdinalIgnoreCase);
            var choices = peers.Select(peer => new FileRecipient(peer,
                duplicateNames.Contains(peer.Name) ? $"{peer.Name} · {peer.Id[..Math.Min(peer.Id.Length, 8)]}" : peer.Name)).ToArray();
            recipients.ItemsSource = choices;
            recipients.SelectedItem = choices.FirstOrDefault(choice => choice.Peer.Id == selected) ??
                (batch is null ? choices.FirstOrDefault(choice => choice.Peer.TransferReady) ?? choices.FirstOrDefault() : null);
            status.Text = PendingFiles();
        }, "暂时无法读取收件设备。请确认主机的文件传输服务已就绪。");

        async Task SendFilesAsync(CancellationToken token)
        {
            if (recipients.SelectedItem is not FileRecipient { Peer.TransferReady: true } recipient) return;
            if (batch is null)
            {
                var files = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions
                {
                    Title = $"选择要发送给「{recipient.Label}」的文件",
                    AllowMultiple = true
                });
                if (!CanUpdate(token) || files.Count == 0) return;
                var paths = files.Select(file => file.TryGetLocalPath()).ToArray();
                if (paths.Any(path => path is null))
                {
                    status.Text = "请先把要发送的文件保存到本机。";
                    return;
                }
                batch = new HostFileBatch(recipient, paths.Select(path => path!).ToArray());
            }
            var current = batch;
            if (current.Recipient.Peer.Id != recipient.Peer.Id) return;
            sending = true;
            UpdateControls();
            while (current.Confirmed < current.Paths.Length)
            {
                token.ThrowIfCancellationRequested();
                int index = current.Confirmed;
                var path = current.Paths[index];
                var title = $"{index + 1}/{current.Paths.Length} · {Path.GetFileName(path)}";
                status.Text = $"{title} · 正在连接「{recipient.Label}」…";
                status.IsVisible = true;
                progressBar.IsIndeterminate = true;
                var progress = new Progress<(long Sent, long Total)>(bytes =>
                {
                    if (!CanUpdate(token) || batch != current || current.Confirmed != index || bytes.Total < 0 ||
                        bytes.Sent < 0 || bytes.Sent > bytes.Total) return;
                    if (bytes.Total != 0)
                    {
                        progressBar.IsIndeterminate = false;
                        progressBar.Value = 100d * bytes.Sent / bytes.Total;
                    }
                    status.Text = bytes.Sent == bytes.Total
                        ? $"{title} · 等待对方确认保存…" : $"{title} · 正在发送 {progressBar.Value:F0}%";
                });
                await host.SendFileAsync(recipient.Peer.Id, path, progress, token);
                ++current.Confirmed;
            }
            if (closed || !available || batch != current) return;
            batch = null;
            status.Text = $"「{recipient.Label}」已确认保存全部 {current.Paths.Length} 个文件。";
        }

        recipients.SelectionChanged += (_, _) => UpdateControls();
        refresh.Click += async (_, _) => await RefreshAsync();
        send.Click += async (_, _) =>
        {
            if (send.IsEnabled) await RunAsync(SendFilesAsync, "发送未获确认。请检查收件设备是否在线及文件是否可读取。");
        };
        stop.Click += (_, _) =>
        {
            if (!stop.IsEnabled) return;
            operation?.Cancel();
            status.Text = "正在停止发送…";
            UpdateControls();
        };
        discard.Click += (_, _) =>
        {
            batch = null;
            status.Text = "";
            UpdateControls();
        };
        var view = Card("文件传输", hint, Label("收件设备", recipients), status, progressBar, Flow(send, refresh, stop, discard));
        UpdateControls();
        return (view, Sync, RefreshAsync);
    }
}
