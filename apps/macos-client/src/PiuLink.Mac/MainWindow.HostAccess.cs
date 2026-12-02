using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Threading;
using PiuLink.Client.Core.Streaming;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private (Control View, Func<bool> Sync, Func<bool> HasPassword, Func<Task> Refresh, Func<Task> PollApproval) CreateHostAccessCard(
        MacHostRuntime host, Func<bool, string?, CancellationToken, Task<MacHostAccessSettings>> saveAccessAsync)
    {
        var enabled = new CheckBox { Content = "启用设备授权", IsChecked = false };
        var password = new TextBox { PasswordChar = '●', MaxLength = 128, Watermark = "新密码（留空保留当前密码）" };
        var status = HostHint("启动主机后可管理设备授权。");
        var feedback = HostHint("");
        var fingerprint = new SelectableTextBlock { TextWrapping = TextWrapping.Wrap };
        var fingerprintField = Label("主机标识", fingerprint);
        var save = new Button { Content = "保存授权设置", MinHeight = 40 };
        var refresh = new Button { Content = "刷新授权状态", MinHeight = 40 };
        MacHostAccessSettings? verified = null;
        bool updating = false;
        Window? approvalDialog = null;
        CancellationTokenSource? approvalLifetime = null;
        Guid? shownApproval = null;

        bool Sync()
        {
            bool running = host.IsRunning;
            if (!running)
            {
                verified = null;
                if (enabled.IsChecked == true) enabled.IsChecked = false;
                if (!string.IsNullOrEmpty(password.Text)) password.Text = "";
                feedback.Text = "";
            }
            bool editable = running && !updating && verified is not null;
            enabled.IsEnabled = password.IsEnabled = editable;
            refresh.IsEnabled = running && !updating;
            bool changingPassword = !string.IsNullOrEmpty(password.Text);
            bool validPassword = password.Text is { Length: >= 8 and <= 128 } text &&
                !text.All(char.IsWhiteSpace) && !text.Any(char.IsControl);
            save.IsEnabled = editable && (changingPassword ? validPassword : (enabled.IsChecked == true) != verified?.Enabled);
            status.Text = !running ? "启动主机后可管理设备授权。"
                : verified is null ? "正在核对主机的设备授权状态。"
                : verified.Enabled ? verified.HasPassword ? "已启用设备授权，已设置连接密码。"
                    : "已启用设备授权，可在 Mac 上批准连接。"
                    : "当前使用 PIN 配对。";
            fingerprintField.IsVisible = verified?.Enabled == true;
            fingerprint.Text = verified?.HostFingerprint;
            feedback.IsVisible = !string.IsNullOrEmpty(feedback.Text);
            return verified?.Enabled == true;
        }

        async Task UpdateAsync(Func<CancellationToken, Task<MacHostAccessSettings>> action, string progress)
        {
            if (closed || !host.IsRunning || updating) return;
            updating = true;
            feedback.Text = progress;
            Sync();
            try
            {
                var settings = await action(lifetime.Token);
                if (closed) return;
                verified = settings;
                enabled.IsChecked = settings.Enabled;
                feedback.Text = "";
            }
            catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
            catch (Exception error)
            {
                if (!closed)
                {
                    verified = null;
                    feedback.Text = "无法核对设备授权状态。" + error.Message;
                }
            }
            finally
            {
                updating = false;
                if (!closed) Sync();
            }
        }

        Task Refresh() => UpdateAsync(host.ReadDeviceAccessAsync, "正在读取授权设置…");

        async Task PollApproval()
        {
            var active = host.PendingAccessApproval;
            if (approvalDialog is { } current)
            {
                if (active?.Id != shownApproval || verified?.Enabled != true || !host.IsRunning)
                {
                    approvalLifetime?.Cancel();
                    if (current.IsVisible) current.Close();
                }
                return;
            }
            if (closed || !host.IsRunning || verified?.Enabled != true || active is null || active.Id == shownApproval) return;

            shownApproval = active.Id;
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            deadline.CancelAfter(TimeSpan.FromSeconds(25));
            approvalLifetime = deadline;
            var dialog = new Window
            {
                Title = "远程连接请求",
                Width = 460,
                SizeToContent = SizeToContent.Height,
                CanResize = false,
                Topmost = true,
                WindowStartupLocation = WindowStartupLocation.CenterOwner
            };
            approvalDialog = dialog;
            var deny = new Button { Content = "拒绝", IsCancel = true, IsDefault = true };
            var allow = new Button { Content = "仅允许本次", Classes = { "connect" } };
            var verifyPath = Path.Combine(DesktopPlatform.MacHelpers, "PiuLinkDeviceSigner");
            var trust = new Button { Content = "验证身份并信任设备", IsVisible = active.CanTrust && File.Exists(verifyPath) };
            var ownerFeedback = HostHint("");
            ownerFeedback.IsVisible = false;
            deny.Click += (_, _) => dialog.Close("deny");
            allow.Click += (_, _) => dialog.Close("once");
            trust.Click += async (_, _) =>
            {
                if (deadline.IsCancellationRequested || host.PendingAccessApproval?.Id != active.Id) return;
                trust.IsEnabled = allow.IsEnabled = false;
                ownerFeedback.Text = "等待 macOS 验证本机所有者…";
                ownerFeedback.IsVisible = true;
                try
                {
                    var verifier = new MoonlightQtCommandService(verifyPath);
                    var result = await verifier.ExecuteAsync(["--verify-owner"], TimeSpan.FromSeconds(22), deadline.Token);
                    if (result.IsSuccess && !deadline.IsCancellationRequested && host.PendingAccessApproval?.Id == active.Id)
                    {
                        dialog.Close("trust");
                        return;
                    }
                    ownerFeedback.Text = "未通过本机身份验证。可选择仅允许本次或拒绝。";
                }
                catch (OperationCanceledException) when (deadline.IsCancellationRequested) { }
                catch
                {
                    ownerFeedback.Text = "无法使用本机身份验证。可选择仅允许本次或拒绝。";
                }
                finally
                {
                    if (dialog.IsVisible && !deadline.IsCancellationRequested)
                        trust.IsEnabled = allow.IsEnabled = true;
                }
            };
            dialog.Opened += (_, _) => deny.Focus();
            dialog.Content = new Border { Classes = { "dialog" }, Child = new StackPanel { Spacing = 14, Children =
            {
                new TextBlock { Text = dialog.Title, Classes = { "dialog-title" } },
                HostHint($"{active.Name}（{active.Address}）请求操作这台 Mac。"),
                HostHint(active.Fingerprint is { } peer ? $"设备标识 {peer[..16]}" : "客户端请求仅允许本次。"),
                ownerFeedback,
                Flow(deny, allow, trust)
            } } };
            using var closeOnExpiry = deadline.Token.Register(() => Dispatcher.UIThread.Post(() =>
            {
                if (dialog.IsVisible) dialog.Close();
            }));
            try
            {
                var decision = await dialog.ShowDialog<string?>(this);
                if (closed || deadline.IsCancellationRequested || host.PendingAccessApproval?.Id != active.Id) return;
                deadline.Cancel();
                var snapshot = await host.DecideDeviceAccessAsync(active.Id, decision ?? "deny", lifetime.Token);
                if (closed) return;
                verified = snapshot;
                feedback.Text = (decision is "once" or "trust") ? "已提交允许连接的决定。" : "已拒绝这次请求。";
            }
            catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
            catch (Exception error)
            {
                if (!closed) feedback.Text = "无法提交授权决定。" + error.Message;
            }
            finally
            {
                approvalDialog = null;
                approvalLifetime = null;
                if (!closed) Sync();
            }
        }

        enabled.IsCheckedChanged += (_, _) => Sync();
        password.TextChanged += (_, _) => Sync();
        refresh.Click += async (_, _) => await Refresh();
        save.Click += async (_, _) =>
        {
            if (!save.IsEnabled) return;
            bool useAccess = enabled.IsChecked == true;
            string? replacement = string.IsNullOrEmpty(password.Text) ? null : password.Text;
            password.Text = "";
            await UpdateAsync(token => saveAccessAsync(useAccess, replacement, token), "正在保存授权设置…");
        };
        var view = Card("设备授权", status, enabled,
            Label("连接密码（8 至 128 字符）", password), fingerprintField, feedback, Flow(save, refresh));
        Sync();
        return (view, Sync, () => verified is { Enabled: true, HasPassword: true }, Refresh, PollApproval);
    }
}
