using System.Diagnostics;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Threading;
using PiuLink.Client.Core.Streaming;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private (Control View, Func<bool> Sync, Func<bool> HasPassword, Func<Task> Refresh, Func<Task> PollApproval, Action<string?> SetHint) CreateHostAccessCard(
        MacHostRuntime host, Func<bool, string?, CancellationToken, Task<MacHostAccessSettings>> saveAccessAsync,
        Func<MacHostAccessSettings, Task> saved)
    {
        var enabled = new CheckBox { Content = "启用设备授权", IsChecked = false };
        var password = new SecureEntryTextBox { PasswordChar = '●', MaxLength = 128, Watermark = "新密码（留空保留当前密码）" };
        var status = HostHint("启动主机后可管理设备授权。");
        var feedback = HostHint("");
        var routeHint = HostHint("");
        var validation = HostHint("");
        var fingerprint = new SelectableTextBlock { TextWrapping = TextWrapping.Wrap };
        var fingerprintField = Label("主机标识", fingerprint);
        var save = new Button { Content = "保存授权设置", MinHeight = 40 };
        var refresh = new Button { Content = "刷新授权状态", MinHeight = 40 };
        var trusted = new ComboBox { PlaceholderText = "选择受信设备", MinWidth = 180 };
        var revokeTrust = new Button { Content = "撤销信任", MinHeight = 40 };
        var trustedEmpty = HostHint("没有记住的受信设备。");
        var trustedActions = Flow(trusted, revokeTrust);
        var trustedField = Label("已记住的设备信任", new StackPanel { Children = { trustedEmpty, trustedActions } });
        IReadOnlyList<MacHostTrustedDevice> trustedSnapshot = [];
        string? pendingTrustFingerprint = null;
        long pendingTrustAt = 0;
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
                    : verified.HasPassword ? "已保存连接密码。启用设备授权并保存后，密码才会用于连接。"
                    : "当前使用 PIN 配对。";
            validation.Text = changingPassword && !validPassword ? "密码须为 8 至 128 个字符，且不能全为空白或含控制字符。" : "";
            validation.IsVisible = !string.IsNullOrEmpty(validation.Text);
            fingerprintField.IsVisible = verified?.Enabled == true;
            fingerprint.Text = verified?.HostFingerprint;
            feedback.IsVisible = !string.IsNullOrEmpty(feedback.Text);
            var devices = verified?.TrustedDevices;
            trustedField.IsVisible = devices is not null;
            var current = devices ?? [];
            if (!trustedSnapshot.SequenceEqual(current))
            {
                var selection = (trusted.SelectedItem as MacHostTrustedDevice)?.Fingerprint;
                trustedSnapshot = current;
                trusted.ItemsSource = current;
                trusted.SelectedItem = current.FirstOrDefault(item => item.Fingerprint == selection);
            }
            trustedEmpty.IsVisible = current.Length == 0;
            trustedActions.IsVisible = current.Length > 0;
            trusted.IsEnabled = editable;
            revokeTrust.IsEnabled = editable && trusted.SelectedItem is MacHostTrustedDevice;
            return verified?.Enabled == true;
        }

        async Task<MacHostAccessSettings?> UpdateAsync(Func<CancellationToken, Task<MacHostAccessSettings>> action,
            string? progress, bool saving = false)
        {
            if (closed || !host.IsRunning || updating) return null;
            updating = true;
            if (progress is not null) feedback.Text = progress;
            Sync();
            try
            {
                var settings = await action(lifetime.Token);
                if (closed) return null;
                verified = settings;
                if (progress is not null)
                {
                    enabled.IsChecked = settings.Enabled;
                    feedback.Text = "";
                }
                return settings;
            }
            catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
            catch (Exception error)
            {
                if (!closed && progress is not null)
                {
                    if (!saving) verified = null;
                    feedback.Text = (saving ? "未能保存授权设置。请重试。" : "无法核对设备授权状态。") + error.Message;
                }
            }
            finally
            {
                updating = false;
                if (!closed) Sync();
            }
            return null;
        }

        Task Refresh() => UpdateAsync(host.ReadDeviceAccessAsync, "正在读取授权设置…");

        async Task PollApproval()
        {
            var active = host.PendingAccessApproval;
            if (active is null && pendingTrustFingerprint is { } expected)
            {
                if (closed || !host.IsRunning || Stopwatch.GetElapsedTime(pendingTrustAt) > TimeSpan.FromSeconds(5))
                    pendingTrustFingerprint = null;
                else if (!updating && approvalDialog is null)
                {
                    await UpdateAsync(host.ReadDeviceAccessAsync, null);
                    if (verified?.TrustedDevices?.Any(device => device.Fingerprint == expected) == true)
                        pendingTrustFingerprint = null;
                }
            }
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
            // The status menu brings this window forward before presenting a modal approval.
            if (!IsActive || WindowState == WindowState.Minimized) return;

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
            dialog.Content = new Border { Classes = { "matte-dialog" }, Child = new StackPanel { Spacing = 14, Children =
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
                var decision = await ShowMatteDialogAsync<string?>(dialog, radius: 28);
                if (closed || deadline.IsCancellationRequested || host.PendingAccessApproval?.Id != active.Id) return;
                deadline.Cancel();
                var snapshot = await host.DecideDeviceAccessAsync(active.Id, decision ?? "deny", lifetime.Token);
                if (closed) return;
                verified = snapshot;
                // Enrollment commits only after the local approval reply is sent.
                if (decision == "trust")
                {
                    pendingTrustFingerprint = active.Fingerprint;
                    pendingTrustAt = Stopwatch.GetTimestamp();
                }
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
        trusted.SelectionChanged += (_, _) => Sync();
        revokeTrust.Click += async (_, _) =>
        {
            if (!revokeTrust.IsEnabled || trusted.SelectedItem is not MacHostTrustedDevice device) return;
            if (!await ConfirmHostActionAsync("撤销设备信任",
                $"「{device.Name}」下次连接需要密码或机主批准。原有串流配对会保留。", "撤销信任"))
                return;
            await UpdateAsync(token => host.RevokeDeviceTrustAsync(device.Fingerprint, token), "正在撤销设备信任…");
        };
        save.Click += async (_, _) =>
        {
            if (!save.IsEnabled) return;
            bool useAccess = enabled.IsChecked == true;
            string? replacement = string.IsNullOrEmpty(password.Text) ? null : password.Text;
            var result = await UpdateAsync(token => saveAccessAsync(useAccess, replacement, token), "正在保存授权设置…", saving: true);
            if (result is null) return;
            password.Text = "";
            feedback.Text = replacement is null ? "已保存授权设置。" : "连接密码已保存。";
            Sync();
            await saved(result);
        };
        var view = HostCard("设备授权", status, enabled,
            routeHint, Label("连接密码（8 至 128 字符）", password), validation,
            Flow(save, refresh), feedback, fingerprintField, trustedField);
        routeHint.IsVisible = false;
        Sync();
        return (view, Sync, () => verified is { Enabled: true, HasPassword: true }, Refresh, PollApproval, message =>
        {
            routeHint.Text = message;
            routeHint.IsVisible = !string.IsNullOrEmpty(message);
        });
    }
}
