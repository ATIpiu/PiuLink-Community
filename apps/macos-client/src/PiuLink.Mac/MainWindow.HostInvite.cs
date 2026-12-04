using System.Security.Cryptography;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Threading;
using PiuLink.Rendezvous;
using QRCoder;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    internal static HostInvite? VisibleHostInviteQr(bool available, MacHostInvitation? active,
        (Guid Id, HostInvite Link)? created, bool externalReady, long now) =>
        available && active is not null && active.ExpiresAtUnixSeconds > now &&
        created is { } candidate && candidate.Id == active.Id && (!active.IsExternal || externalReady)
            ? candidate.Link : null;

    internal static byte[] EncodeHostInviteQr(HostInvite invite) =>
        PngByteQRCodeHelper.GetQRCode(invite.Link, QRCodeGenerator.ECCLevel.M, 8);

    internal static string? ChooseDirectInviteAddress(IReadOnlyList<string> addresses, string? current, IReadOnlyList<string> preferred) =>
        current is not null && addresses.Contains(current, StringComparer.Ordinal) ? current :
        preferred.FirstOrDefault(candidate => addresses.Contains(candidate, StringComparer.Ordinal)) ?? addresses.FirstOrDefault();

    private (Control View, Control QrCard, Control Options, Action<bool> Sync, Func<Task> Refresh, Func<Task> StopExternalAsync,
        Action<Action<bool>> SetAccessRoute, Func<bool, Task> ShowLocalQr) CreateHostInviteCard(
        MacHostRuntime host, Func<bool> accessEnabled, Func<bool> hasAccessPassword, Func<bool> canShowQr,
        SemaphoreSlim inviteChanges)
    {
        var address = new ComboBox { PlaceholderText = "选择接收方能访问的地址" };
        var addressField = Label("邀请地址", address);
        var external = new CheckBox { Content = "外部 P2P 邀请", IsChecked = false };
        var status = HostHint("");
        var feedback = HostHint("");
        var refresh = new Button { Content = "刷新邀请状态" };
        var create = new Button { Content = "创建直连邀请" };
        var copy = new Button { Content = "复制邀请链接" };
        var revoke = new Button { Content = "撤销邀请" };
        var copyQuick = new Button { Content = "复制连接邀请", Classes = { "host-compact", "client-secondary" } };
        var scanQuick = new Button { Content = "扫码配对", Classes = { "connect", "host-compact" } };
        var closeQuick = new Button { Content = "关闭邀请", Classes = { "host-compact" }, IsVisible = false };
        var qrTitle = new TextBlock { Text = "连接二维码", FontWeight = FontWeight.SemiBold, TextAlignment = TextAlignment.Center };
        var qrHint = new TextBlock { Classes = { "hint" }, FontSize = 11, TextAlignment = TextAlignment.Center };
        var qrPlaceholder = new Button
        {
            Classes = { "host-qr-placeholder" },
            Content = new StackPanel
            {
                Spacing = 7,
                Children = { HostNavigationIcon("M2,2 H8 V8 H2 Z M12,2 H18 V8 H12 Z M2,12 H8 V18 H2 Z M12,12 H15 V15 H18 V18 H12 Z", 24), qrTitle, qrHint },
            },
            HorizontalContentAlignment = HorizontalAlignment.Center,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            VerticalContentAlignment = VerticalAlignment.Center,
            MinHeight = 120,
        };
        AutomationProperties.SetName(qrPlaceholder, "二维码配对卡");
        var qrImage = new Image { Width = 114, Height = 114 };
        AutomationProperties.SetName(qrImage, "当前连接邀请二维码");
        RenderOptions.SetBitmapInterpolationMode(qrImage, BitmapInterpolationMode.None);
        var qrLive = new StackPanel { Spacing = 6, IsVisible = false, Children =
        {
            new Border { Background = Brushes.White, Padding = new Thickness(6), CornerRadius = new CornerRadius(12), Child = qrImage },
            new TextBlock { Text = "手机 PiuLink 扫码", Classes = { "hint" }, FontSize = 11, TextAlignment = TextAlignment.Center },
        } };
        var qrContent = new Panel { Children = { qrPlaceholder, qrLive } };
        var qrCard = new Border
        {
            Name = "HostInviteQrCard",
            Width = 144, Padding = new Thickness(9), CornerRadius = new CornerRadius(18),
            Background = new SolidColorBrush(Color.Parse("#25272D")), BorderBrush = new SolidColorBrush(Color.Parse("#24FFFFFF")),
            BorderThickness = new Thickness(1), Child = qrContent,
        };
        var details = new Expander { Header = "邀请设置", Classes = { "host-disclosure" } };
        Action<bool> showAccess = _ => details.IsExpanded = true;
        HostInvite? displayedQr = null;
        Bitmap? qrBitmap = null;
        MacHostInviteState? snapshot = null;
        (Guid Id, HostInvite Link)? copyable = null;
        (Guid Id, CancellationTokenSource Lifetime)? registration = null;
        Task registrationCompletion = Task.CompletedTask;
        bool externalReady = false;
        bool busy = false;
        bool confirmedAccess = false;
        long accessRevision = host.DeviceAccessRevision;

        MacHostInvitation? ActiveInvitation() => snapshot?.Invitation is { IsActive: true } invite ? invite : null;

        void ShowQr(HostInvite? invite)
        {
            if (ReferenceEquals(displayedQr, invite)) return;
            qrImage.Source = null;
            qrLive.IsVisible = false;
            qrPlaceholder.IsVisible = true;
            qrBitmap?.Dispose();
            qrBitmap = null;
            displayedQr = null;
            if (invite is null) return;

            using var png = new MemoryStream(EncodeHostInviteQr(invite));
            qrBitmap = new Bitmap(png);
            qrImage.Source = qrBitmap;
            qrLive.IsVisible = true;
            qrPlaceholder.IsVisible = false;
            displayedQr = invite;
        }

        Closed += (_, _) => ShowQr(null);

        void StopRegistration()
        {
            var current = registration;
            registration = null;
            externalReady = false;
            current?.Lifetime.Cancel();
        }

        async Task StopRegistrationAsync()
        {
            StopRegistration();
            await registrationCompletion;
        }

        void UpdateControls(bool optedInToAccess)
        {
            bool running = host.IsRunning;
            bool authorized = running && optedInToAccess;
            long currentRevision = host.DeviceAccessRevision;
            if (accessRevision != currentRevision)
            {
                accessRevision = currentRevision;
                if (snapshot is not null) snapshot = snapshot with { Invitation = null };
                feedback.Text = "";
            }
            if (!running || (confirmedAccess && !authorized))
            {
                snapshot = null;
                copyable = null;
                if (address.ItemsSource is not null) address.ItemsSource = null;
                if (external.IsChecked == true) external.IsChecked = false;
                feedback.Text = "";
            }
            confirmedAccess = authorized;
            if (snapshot?.Invitation is { IsActive: false })
            {
                snapshot = snapshot with { Invitation = null };
                if (!busy) feedback.Text = "邀请已到期。";
            }
            var active = ActiveInvitation();
            if (copyable?.Id != active?.Id) copyable = null;
            int httpPort = host.HttpPort;
            bool standardPort = httpPort == MacHostPortConfig.DefaultHttpPort;
            bool directPort = standardPort || httpPort == MacHostPortConfig.LegacyHttpPort;
            bool canRegister = authorized && hasAccessPassword() && standardPort;
            if (registration is { } current && (current.Id != active?.Id || !canRegister))
            {
                StopRegistration();
                copyable = null;
            }
            bool available = running && !busy;
            bool externalSelected = external.IsChecked == true;
            external.IsEnabled = available && canRegister;
            addressField.IsVisible = !externalSelected;
            address.IsEnabled = available && authorized && directPort && !externalSelected && snapshot?.Addresses.Length > 0;
            refresh.IsEnabled = available;
            create.IsEnabled = externalSelected ? available && canRegister && snapshot is not null
                : address.IsEnabled && address.SelectedItem is string;
            create.Content = externalSelected ? "开启外部邀请" : active is null ? "创建直连邀请" : "生成新邀请";
            copy.IsEnabled = available && authorized && copyable is not null && (active?.IsExternal != true || externalReady);
            copyQuick.IsEnabled = scanQuick.IsEnabled = qrPlaceholder.IsEnabled = available && directPort;
            qrHint.Text = !running ? "启动主机后可扫码" : !directPort ? "自定义端口请使用连接地址"
                : !authorized ? "需要启用设备授权" : "点击显示二维码";
            ShowQr(VisibleHostInviteQr(available && authorized && canShowQr(), active, copyable, externalReady,
                DateTimeOffset.UtcNow.ToUnixTimeSeconds()));
            revoke.IsEnabled = available && active is not null;
            closeQuick.IsEnabled = revoke.IsEnabled;
            closeQuick.IsVisible = active is not null;
            status.Text = !running ? "启动主机后可创建邀请。"
                : !directPort ? "自定义端口请在客户端手动添加本机连接地址。"
                : !authorized ? "请先启用设备授权，再创建邀请。"
                : snapshot is null ? "请刷新以获取可用地址和邀请状态。"
                : active is { } invitation
                    ? $"{(invitation.IsExternal ? externalReady ? "外部 P2P 已就绪" : "外部 P2P 尚未就绪"
                        : $"邀请地址 {invitation.Addresses[0]}")} · {DateTimeOffset.FromUnixTimeSeconds(invitation.ExpiresAtUnixSeconds).ToLocalTime():HH:mm:ss} 到期"
                    : snapshot.Addresses.Length == 0 ? "未找到可用于邀请的局域网或虚拟组网 IPv4 地址。"
                    : "当前没有有效的邀请。";
            status.IsVisible = running;
            external.Content = !standardPort ? "外部 P2P 邀请（使用默认串流端口时可用）"
                : authorized && !canRegister ? "外部 P2P 邀请（需设置连接密码）" : "外部 P2P 邀请";
            feedback.IsVisible = !string.IsNullOrEmpty(feedback.Text);
        }

        void Sync() => UpdateControls(accessEnabled());

        async Task MaintainExternalInviteAsync(MacHostInvitation invitation, string owner, HostInvite link)
        {
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            var remaining = DateTimeOffset.FromUnixTimeSeconds(invitation.ExpiresAtUnixSeconds) - DateTimeOffset.UtcNow;
            if (remaining <= TimeSpan.Zero) return;
            deadline.CancelAfter(remaining);
            registration = (invitation.Id, deadline);
            try
            {
                await MacHostP2pInvite.RunAsync(host, invitation.Id, owner, link, ready => Dispatcher.UIThread.Post(() =>
                {
                    if (closed || deadline.IsCancellationRequested || registration?.Lifetime != deadline) return;
                    externalReady = ready;
                    feedback.Text = ready ? "邀请已就绪。在客户端粘贴链接后选择「用邀请链接打洞」。" : "正在连接外部 P2P 邀请服务…";
                    Sync();
                }), deadline.Token);
            }
            catch (OperationCanceledException) when (deadline.IsCancellationRequested) { }
            catch (Exception) { }
            finally
            {
                if (registration?.Lifetime == deadline)
                {
                    registration = null;
                    externalReady = false;
                    copyable = null;
                    if (!closed)
                    {
                        feedback.Text = deadline.IsCancellationRequested ? "外部邀请已到期。" : "外部 P2P 邀请服务已停止。可重新开启邀请。";
                        Sync();
                    }
                }
            }
        }

        void SetSnapshot(MacHostInviteState next)
        {
            var selected = address.SelectedItem as string;
            snapshot = next;
            address.ItemsSource = next.Addresses.Distinct(StringComparer.Ordinal).ToList();
            address.SelectedItem = ChooseDirectInviteAddress(next.Addresses, selected, MacHostRuntime.GetConnectionAddresses().Preferred);
        }

        async Task RunAsync(Func<Task> action, string progress)
        {
            if (closed || busy || !host.IsRunning) return;
            busy = true;
            feedback.Text = progress;
            Sync();
            try { await action(); }
            catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
            catch (Exception)
            {
                if (!closed)
                {
                    StopRegistration();
                    snapshot = null;
                    copyable = null;
                    address.ItemsSource = null;
                    feedback.Text = "无法完成邀请操作。请刷新状态后重试。";
                }
            }
            finally
            {
                busy = false;
                if (!closed) Sync();
            }
        }

        Task Refresh() => RunAsync(async () =>
        {
            var next = await host.ListInvitesAsync(lifetime.Token);
            if (closed) return;
            SetSnapshot(next);
            feedback.Text = "";
        }, "正在读取邀请状态…");

        address.SelectionChanged += (_, _) => Sync();
        external.IsCheckedChanged += (_, _) => Sync();
        refresh.Click += async (_, _) => await Refresh();
        async Task CreateAsync()
        {
            if (!create.IsEnabled) return;
            bool useExternal = external.IsChecked == true;
            var selected = useExternal ? null : address.SelectedItem as string;
            if (!useExternal && selected is null) return;
            var previousId = ActiveInvitation()?.Id;
            if (useExternal && !await ConfirmAsync(this, "开启外部 P2P 邀请",
                previousId.HasValue ? "PiuLink 将向邀请服务登记连接信息。新邀请会使当前邀请失效。" :
                    "PiuLink 将向邀请服务登记连接信息。接收方需要提供此邀请和连接密码。", "开启外部邀请")) return;
            if (!useExternal && previousId.HasValue && !await ConfirmAsync(this, "生成新邀请",
                "生成新邀请后，当前邀请会立即失效。", "生成新邀请")) return;
            if (closed || !create.IsEnabled || useExternal != (external.IsChecked == true) ||
                (useExternal ? !hasAccessPassword() : !Equals(selected, address.SelectedItem)) ||
                (ActiveInvitation()?.Id is { } currentId && currentId != previousId)) return;
            long revision = host.DeviceAccessRevision;
            await RunAsync(async () =>
            {
                await inviteChanges.WaitAsync(lifetime.Token);
                try
                {
                    if (host.DeviceAccessRevision != revision)
                    {
                        feedback.Text = "设备授权设置已更新。请重新创建邀请。";
                        return;
                    }
                    await StopRegistrationAsync();
                    var next = useExternal ? await host.CreateExternalInviteAsync(lifetime.Token)
                        : await host.CreateInviteAsync(selected!, lifetime.Token);
                    if (closed) return;
                    var invitation = next.Invitation!;
                    var owner = useExternal ? Convert.ToHexString(RandomNumberGenerator.GetBytes(32)).ToLowerInvariant() : null;
                    var link = invitation.CreateLink(selected, owner);
                    SetSnapshot(next with { Invitation = invitation with { Secret = null } });
                    copyable = (invitation.Id, link);
                    if (useExternal)
                    {
                        feedback.Text = "正在连接外部 P2P 邀请服务…";
                        registrationCompletion = MaintainExternalInviteAsync(invitation, owner!, link);
                    }
                    else feedback.Text = "邀请已创建。复制后可在客户端的「添加电脑」中粘贴。";
                }
                finally { inviteChanges.Release(); }
            }, "正在创建邀请…");
        }
        async Task CopyAsync()
        {
            if (!copy.IsEnabled || copyable is not { } current) return;
            await RunAsync(async () =>
            {
                var next = await host.ListInvitesAsync(lifetime.Token);
                if (closed) return;
                SetSnapshot(next);
                if (!accessEnabled() || ActiveInvitation()?.Id != current.Id)
                {
                    feedback.Text = "该邀请已失效。请创建新邀请。";
                    return;
                }
                if (next.Invitation is { IsExternal: true } && (!externalReady || !hasAccessPassword()))
                {
                    feedback.Text = "外部 P2P 邀请服务暂未就绪。";
                    return;
                }
                if (Clipboard is not { } clipboard)
                {
                    feedback.Text = "无法访问剪贴板。";
                    return;
                }
                await clipboard.SetTextAsync(current.Link.Link);
                if (!closed) feedback.Text = next.Invitation?.IsExternal == true
                    ? "已复制。接收方在客户端粘贴链接后选择「用邀请链接打洞」。"
                    : "已复制邀请链接。仅分享给预期的接收方。";
            }, "正在核对邀请状态…");
        }
        async Task QuickInviteAsync(bool copyLink)
        {
            if (!host.IsRunning || busy || closed) return;
            if (!accessEnabled())
            {
                showAccess(copyLink);
                return;
            }
            if (snapshot is null) await Refresh();
            if (copyable is null && ActiveInvitation()?.IsExternal != true)
            {
                external.IsChecked = false;
                await CreateAsync();
            }
            if (copyLink && copy.IsEnabled) await CopyAsync();
            if (displayedQr is null) details.IsExpanded = true;
        }
        create.Click += async (_, _) => await CreateAsync();
        copy.Click += async (_, _) => await CopyAsync();
        copyQuick.Click += async (_, _) => await QuickInviteAsync(copyLink: true);
        scanQuick.Click += async (_, _) => await QuickInviteAsync(copyLink: false);
        qrPlaceholder.Click += async (_, _) => await QuickInviteAsync(copyLink: false);
        async Task RevokeAsync()
        {
            if (!revoke.IsEnabled || ActiveInvitation() is not { } invite ||
                !await ConfirmAsync(this, "撤销邀请", "撤销后，已复制的邀请链接会立即失效。", "撤销邀请") ||
                ActiveInvitation()?.Id != invite.Id) return;
            await RunAsync(async () =>
            {
                var next = await host.RevokeInviteAsync(invite.Id, lifetime.Token);
                if (closed) return;
                await StopRegistrationAsync();
                SetSnapshot(next);
                copyable = null;
                feedback.Text = "已撤销邀请。";
            }, "正在撤销邀请…");
        }
        revoke.Click += async (_, _) => await RevokeAsync();
        closeQuick.Click += async (_, _) => await RevokeAsync();

        details.Content = new StackPanel { Spacing = 8, Children =
        {
            HostHint("直连邀请使用局域网或虚拟组网。外部 P2P 使用邀请服务。邀请有效期为两分钟。"),
            addressField, external, Flow(create, copy, revoke, refresh),
        } };
        var inviteActions = new StackPanel { Spacing = 7, HorizontalAlignment = HorizontalAlignment.Left };
        foreach (var button in new[] { scanQuick, copyQuick, closeQuick })
        {
            button.HorizontalAlignment = HorizontalAlignment.Stretch;
            button.HorizontalContentAlignment = HorizontalAlignment.Center;
            inviteActions.Children.Add(button);
        }
        var view = new StackPanel { Spacing = 7, VerticalAlignment = VerticalAlignment.Center,
            Children = { inviteActions, status, feedback } };
        Sync();
        return (view, qrCard, details, UpdateControls, Refresh, StopRegistrationAsync, action => showAccess = action, QuickInviteAsync);
    }
}
