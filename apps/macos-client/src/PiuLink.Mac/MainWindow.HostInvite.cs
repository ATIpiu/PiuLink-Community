using Avalonia.Controls;
using PiuLink.Rendezvous;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private (Control View, Action<bool> Sync, Func<Task> Refresh) CreateHostInviteCard(MacHostRuntime host, Func<bool> accessEnabled)
    {
        var address = new ComboBox { PlaceholderText = "选择接收方能访问的地址" };
        var status = HostHint("");
        var feedback = HostHint("");
        var refresh = new Button { Content = "刷新邀请状态" };
        var create = new Button { Content = "创建直连邀请" };
        var copy = new Button { Content = "复制邀请链接" };
        var revoke = new Button { Content = "撤销邀请" };
        MacHostInviteState? snapshot = null;
        (Guid Id, HostInvite Link)? copyable = null;
        bool busy = false;
        bool confirmedAccess = false;

        MacHostInvitation? ActiveInvitation() => snapshot?.Invitation is { IsActive: true } invite ? invite : null;

        void UpdateControls(bool optedInToAccess)
        {
            bool running = host.IsRunning;
            bool authorized = running && optedInToAccess;
            if (!running || (confirmedAccess && !authorized))
            {
                snapshot = null;
                copyable = null;
                if (address.ItemsSource is not null) address.ItemsSource = null;
                feedback.Text = "";
            }
            confirmedAccess = authorized;
            var active = ActiveInvitation();
            if (copyable?.Id != active?.Id) copyable = null;
            bool available = running && !busy;
            address.IsEnabled = available && authorized && snapshot?.Addresses.Length > 0;
            refresh.IsEnabled = available;
            create.IsEnabled = address.IsEnabled && address.SelectedItem is string;
            create.Content = active is null ? "创建直连邀请" : "生成新邀请";
            copy.IsEnabled = available && authorized && copyable is not null;
            revoke.IsEnabled = available && active is not null;
            status.Text = !running ? "启动主机后可创建直连邀请。"
                : !authorized ? "请先启用设备授权，再创建邀请。"
                : snapshot is null ? "请刷新以获取可用地址和邀请状态。"
                : active is { } invitation
                    ? $"邀请地址 {invitation.Addresses[0]} · {DateTimeOffset.FromUnixTimeSeconds(invitation.ExpiresAtUnixSeconds).ToLocalTime():HH:mm:ss} 到期"
                    : snapshot.Addresses.Length == 0 ? "未找到可用于邀请的局域网或虚拟组网 IPv4 地址。"
                    : "当前没有有效的邀请。";
            feedback.IsVisible = !string.IsNullOrEmpty(feedback.Text);
        }

        void Sync() => UpdateControls(accessEnabled());

        void SetSnapshot(MacHostInviteState next)
        {
            var selected = address.SelectedItem as string;
            snapshot = next;
            address.ItemsSource = next.Addresses.Distinct(StringComparer.Ordinal).ToList();
            address.SelectedItem = next.Addresses.Contains(selected, StringComparer.Ordinal) ? selected : null;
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
        refresh.Click += async (_, _) => await Refresh();
        create.Click += async (_, _) =>
        {
            if (!create.IsEnabled || address.SelectedItem is not string selected) return;
            var previousId = ActiveInvitation()?.Id;
            if (previousId.HasValue && !await ConfirmAsync(this, "生成新邀请",
                "生成新邀请后，当前邀请会立即失效。", "生成新邀请")) return;
            if (closed || !create.IsEnabled || !Equals(selected, address.SelectedItem) ||
                (ActiveInvitation()?.Id is { } currentId && currentId != previousId)) return;
            await RunAsync(async () =>
            {
                var next = await host.CreateInviteAsync(selected, lifetime.Token);
                if (closed) return;
                SetSnapshot(next);
                var invitation = next.Invitation!;
                copyable = (invitation.Id, invitation.CreateLink(selected));
                snapshot = next with { Invitation = invitation with { Secret = null } };
                feedback.Text = "邀请已创建。复制后可在客户端的「添加电脑」中粘贴。";
            }, "正在创建邀请…");
        };
        copy.Click += async (_, _) =>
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
                if (Clipboard is not { } clipboard)
                {
                    feedback.Text = "无法访问剪贴板。";
                    return;
                }
                await clipboard.SetTextAsync(current.Link.Link);
                if (!closed) feedback.Text = "已复制邀请链接。仅分享给预期的接收方。";
            }, "正在核对邀请状态…");
        };
        revoke.Click += async (_, _) =>
        {
            if (!revoke.IsEnabled || ActiveInvitation() is not { } invite ||
                !await ConfirmAsync(this, "撤销邀请", "撤销后，已复制的邀请链接会立即失效。", "撤销邀请") ||
                ActiveInvitation()?.Id != invite.Id) return;
            await RunAsync(async () =>
            {
                var next = await host.RevokeInviteAsync(invite.Id, lifetime.Token);
                if (closed) return;
                SetSnapshot(next);
                copyable = null;
                feedback.Text = "已撤销邀请。";
            }, "正在撤销邀请…");
        };

        var view = Card("直连邀请", HostHint("选择接收方能访问的局域网或虚拟组网地址。邀请有效期为两分钟，客户端仍需通过设备授权。"),
            status, Label("邀请地址", address), feedback, Flow(create, copy, revoke, refresh));
        Sync();
        return (view, UpdateControls, Refresh);
    }
}
