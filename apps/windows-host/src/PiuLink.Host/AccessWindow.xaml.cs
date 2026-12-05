using System.Windows;
using System.Windows.Threading;
using PiuLink.Desktop;
using PiuLink.Host.Core.Sunshine;
using PiuLink.Host.Services;
using PiuLink.Rendezvous;

namespace PiuLink.Host;

public partial class AccessWindow : Window
{
    private readonly MainWindow _local;
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromSeconds(1) };
    private readonly CancellationTokenSource _closed = new();

    internal AccessWindow(MainWindow local)
    {
        _local = local;
        InitializeComponent();
        FluidWindowMotion.Attach(this, RootCard);
        LegacyPinSection.Visibility = PairedDisplaySecurity.IsRustHost ? Visibility.Collapsed : Visibility.Visible;
        Refresh();
        _timer.Tick += (_, _) => Refresh();
        _timer.Start();
        Closed += (_, _) => { _timer.Stop(); _closed.Cancel(); _closed.Dispose(); };
    }

    private void OpenMainWindow_Click(object sender, RoutedEventArgs e)
    {
        _local.ShowFromTray();
        Close();
    }

    private void Refresh()
    {
        var (enabled, link, request) = _local.InvitationState;
        Share.Content = link != null ? "复制邀请链接" : enabled ? "正在准备邀请…" : "开启邀请";
        Share.IsEnabled = link != null || !enabled;
        Stop.Visibility = enabled ? Visibility.Visible : Visibility.Collapsed;
        NetworkRequest.Visibility = request != null ? Visibility.Visible : Visibility.Collapsed;
        NetworkRequest.Content = request;
        NetworkRequest.Tag = _local.PendingNetworkRequest;
    }

    private async void Share_Click(object sender, RoutedEventArgs e)
    {
        try {
            if (!_local.ConfirmShareInvite()) return;
            var link = _local.InvitationState.Link;
            if (link == null) { _local.EnableInvitation(); InviteFeedback.Text = "等待连接服务就绪后，点「复制邀请链接」。"; }
            else {
                var result = await DesktopClipboard.CopyAsync(this, link, _closed.Token);
                InviteFeedback.Text = result == CopyResult.Copied ? "已复制。将链接发给对方即可。" : "未能复制，请重试。";
            }
        } catch (Exception) { InviteFeedback.Text = "邀请暂时无法使用，请检查网络后再试。"; }
        Refresh();
    }

    private void Stop_Click(object sender, RoutedEventArgs e)
    {
        try { _local.DisableInvitation(); InviteFeedback.Text = "已关闭邀请，旧链接将在约 90 秒内失效。已确认的设备仍可连接。"; }
        catch (Exception) { InviteFeedback.Text = "没有成功关闭邀请，请重试。"; }
        Refresh();
    }

    private async void Allow_Click(object sender, RoutedEventArgs e)
    {
        if (!SunshineApiClient.IsValidPairingPin(Digits.Text.Trim()) || string.IsNullOrWhiteSpace(DeviceName.Text)) {
            PairFeedback.Text = "请填写设备名称和四位数字。"; return;
        }
        Allow.IsEnabled = false;
        try { await _local.AllowNewDeviceAsync(Digits.Text.Trim(), DeviceName.Text.Trim()); Digits.Clear(); PairFeedback.Text = "已允许这台设备连接。"; }
        catch (Exception) { PairFeedback.Text = "确认失败。请让对方重新发起连接，并输入新显示的数字。"; }
        finally { Allow.IsEnabled = true; }
    }

    private void NetworkRequest_Click(object sender, RoutedEventArgs e)
    {
        if (NetworkRequest.Tag is TaskCompletionSource<bool> request && ReferenceEquals(request, _local.PendingNetworkRequest))
            request.TrySetResult(true);
    }
}

public partial class MainWindow
{
    private AccessWindow? _accessCenter;
    private TaskCompletionSource<bool>? _nativeNetworkRequest;
    private Guid _nativeNetworkRequestId;
    internal (bool Enabled, string? Link, string? Request) InvitationState =>
        (_inviteSession != null, _publishedInvite?.Link, _punchApproval != null ? PunchApproval.Content as string : null);
    internal void ShowAccessCenter()
    {
        if (OpenIntegrated("Access")) return;
        if (_accessCenter == null) {
            _accessCenter = new AccessWindow(this);
            _accessCenter.Closed += (_, _) => _accessCenter = null;
        }
        _accessCenter.Show();
        _accessCenter.Activate();
    }
    internal TaskCompletionSource<bool>? PendingNetworkRequest => _punchApproval;

    internal (bool Ready, bool Enabled, string? Link, Guid? ApprovalId, string? ApprovalLabel, ulong InvitationPresentations) NativeAccessState()
    {
        var request = PendingNetworkRequest;
        if (!ReferenceEquals(request, _nativeNetworkRequest))
        {
            _nativeNetworkRequest = request;
            _nativeNetworkRequestId = request == null ? Guid.Empty : Guid.NewGuid();
        }
        var (enabled, link, label) = InvitationState;
        var pending = request != null && !request.Task.IsCompleted ? _nativeNetworkRequestId : (Guid?)null;
        return (ReadSunshineCredential() != null, enabled, link, pending, pending != null ? label : null, _nativeInvitationPresentations);
    }

    internal bool ApproveNativeNetworkRequest(Guid id)
    {
        if (id == Guid.Empty || id != _nativeNetworkRequestId || _nativeNetworkRequest is not { } pending ||
            !ReferenceEquals(pending, PendingNetworkRequest))
            return false;
        return pending.TrySetResult(true);
    }
    internal void EnableInvitation()
    {
        if (_inviteSession != null) return;
        var service = InvitePreferences.Service;
        var owner = InvitePublisher.NewOwner();
        new WindowsCredentialStore().Write(InviteCredential, new(service == HostInvite.Base ? "enabled" : service, owner));
        _ = MaintainInviteAsync(owner, service);
    }
    internal async Task<bool> EnableInvitationAndWaitAsync(CancellationToken token)
    {
        EnableInvitation();
        return await WaitForPublishedInviteAsync(token);
    }
    internal async Task<bool> RotateInvitationAndWaitAsync(CancellationToken token)
    {
        DisableInvitation();
        EnableInvitation();
        return await WaitForPublishedInviteAsync(token);
    }
    private async Task<bool> WaitForPublishedInviteAsync(CancellationToken token)
    {
        for (var attempt = 0; attempt < 60; attempt++)
        {
            if (_publishedInvite is not null)
                return true;
            if (_inviteSession is null || _inviteSession.IsCancellationRequested || token.IsCancellationRequested)
                return false;
            await Task.Delay(50, token);
        }
        return _publishedInvite is not null;
    }
    internal void DisableInvitation()
    {
        StopInvite_Click(this, new RoutedEventArgs());
        if (_inviteSession != null) throw new InvalidOperationException();
    }
    internal Task AllowNewDeviceAsync(string pin, string name, CancellationToken cancellationToken = default)
    {
        var credential = ReadSunshineCredential() ?? throw new InvalidOperationException("串流服务尚未就绪。");
        return _sunshineApi.SubmitPinAsync(pin, name, credential.Username, credential.Secret, cancellationToken);
    }
}
