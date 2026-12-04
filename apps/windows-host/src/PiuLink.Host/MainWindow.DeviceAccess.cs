using System.IO;
using PiuLink.Host.Core.Access;
using PiuLink.Host.Services;

namespace PiuLink.Host;

public partial class MainWindow
{
    private DeviceAccessCoordinator? _deviceAccess;
    private int _approvalShowing;
    private long _lastApproval;
    private ulong _nativeInvitationPresentations;
    private const string FraudWarning = "远程连接可查看并操作桌面。请勿按陌生客服指示开启远控、转账或展示验证码。";

    internal bool ConfirmShareInvite() => !DeviceAccessRequested() || ConfirmAccess("分享连接邀请",
        "收到链接的人可以请求远程连接。请先核实收件人的身份。", "继续分享", true);

    private void OnInvitationPresented(string tag) => Dispatcher.BeginInvoke(new Action(() =>
    {
        if (_publishedInvite is { } invitation && InviteQrWindow.CreateInvitationTag(invitation) == tag)
            _nativeInvitationPresentations = unchecked(_nativeInvitationPresentations + 1);
        if (_inviteQrWindow is not { IsVisible: true } qr || qr.InvitationTag != tag) return;
        qr.Close();
        InviteStatus.Text = "已收到这张邀请的连接请求，二维码已收起。";
    }));

    private void NotifyAuthorized(string name, string method) => Dispatcher.BeginInvoke(new Action(() =>
        _trayIcon.ShowBalloonTip(6000, "PiuLink · 连接已授权", $"{name} · {method}。{FraudWarning}",
            System.Windows.Forms.ToolTipIcon.Info)));

    private async Task<OwnerDecision> ApproveDeviceAsync(string name, string fingerprint, CancellationToken token)
    {
        if (Interlocked.CompareExchange(ref _approvalShowing, 1, 0) != 0) return OwnerDecision.Decline;
        try
        {
            var now = Environment.TickCount64;
            if (_lastApproval != 0 && now - _lastApproval < 4000) return OwnerDecision.Decline;
            _lastApproval = now;
            return await Dispatcher.InvokeAsync(async () =>
            {
                if (token.IsCancellationRequested) return OwnerDecision.Decline;
                var owner = InteractionWindow;
                if (_trayIcon.Visible && (!owner.IsActive || owner.WindowState == System.Windows.WindowState.Minimized))
                    _trayIcon.ShowBalloonTip(6000, "PiuLink · 远程连接请求", "请在本机确认是否允许这次远程连接。",
                        System.Windows.Forms.ToolTipIcon.Info);

                OwnerConfirmationMode? trustedMode = null;
                bool allowed = ConfirmAccess("远程连接请求", $"{name} 请求操作这台电脑。设备标识 {fingerprint[..12]}。仅允许本次会在断开后失效。信任后，这台设备可再次免密连接。",
                    "仅允许本次", false, token, mode => trustedMode = mode);
                if (!allowed) return OwnerDecision.Decline;
                if (trustedMode is not { } mode) return OwnerDecision.AllowOnce;
                return await CompleteOwnerConfirmationAsync(mode, token) && !token.IsCancellationRequested
                    ? OwnerDecision.TrustDevice : OwnerDecision.Decline;
            }, System.Windows.Threading.DispatcherPriority.Normal, token).Task.Unwrap().ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested)
        {
            return OwnerDecision.Decline;
        }
        finally { Volatile.Write(ref _approvalShowing, 0); }
    }

    private bool ConfirmAccess(string title, string message, string action, bool canHide, CancellationToken token = default,
        Action<OwnerConfirmationMode>? selectTrust = null, OwnerConfirmationMode? mode = null)
    {
        if (canHide &&
            Microsoft.Win32.Registry.GetValue(@"HKEY_CURRENT_USER\Software\ATIPiu Labs\PiuLink Host", "HideInvitationFraudNotice", 0) is int flag && flag == 1) return true;
        var body = new System.Windows.Controls.StackPanel();
        var card = new System.Windows.Controls.Border
        {
            CornerRadius = new System.Windows.CornerRadius(18),
            BorderThickness = new System.Windows.Thickness(1),
            Padding = new System.Windows.Thickness(20, 18, 20, 18),
            Margin = new System.Windows.Thickness(14),
            Child = body
        };
        card.SetResourceReference(System.Windows.Controls.Border.BackgroundProperty, "FrostedCardGradientBrush");
        card.SetResourceReference(System.Windows.Controls.Border.BorderBrushProperty, "GlassRimBrush");
        var dialog = new System.Windows.Window { Title = title, Content = card, Width = selectTrust is null ? 440 : 520,
            SizeToContent = System.Windows.SizeToContent.Height, ResizeMode = System.Windows.ResizeMode.NoResize,
            WindowStartupLocation = System.Windows.WindowStartupLocation.CenterScreen, Topmost = true, UseLayoutRounding = true };
        PiuLink.Desktop.FluidWindowMotion.Attach(dialog, card);
        var owner = InteractionWindow;
        if (owner.IsVisible && owner.WindowState != System.Windows.WindowState.Minimized) dialog.Owner = owner;
        body.Children.Add(new System.Windows.Controls.TextBlock { Text = message, TextWrapping = System.Windows.TextWrapping.Wrap, FontSize = 16 });
        body.Children.Add(new System.Windows.Controls.TextBlock { Text = "反诈骗提醒 · " + FraudWarning, TextWrapping = System.Windows.TextWrapping.Wrap, Margin = new System.Windows.Thickness(0, 12, 0, 12) });
        var hide = new System.Windows.Controls.CheckBox { Content = "下次不再显示邀请提醒" };
        if (canHide) body.Children.Add(hide);
        var deny = new System.Windows.Controls.Button { Content = canHide ? "取消" : "拒绝", IsCancel = true };
        var allow = new System.Windows.Controls.Button { Content = action };
        var localHint = new System.Windows.Controls.TextBlock { TextWrapping = System.Windows.TextWrapping.Wrap };
        bool AcceptLocalInput(OwnerConfirmationMode? confirmation)
        {
            if (confirmation != OwnerConfirmationMode.LocalClick || OwnerConfirmation.IsConsoleClick()) return true;
            localHint.Text = "请使用这台电脑的鼠标、键盘或触摸屏确认。";
            return false;
        }
        allow.Click += (_, _) =>
        {
            if (selectTrust is not null || AcceptLocalInput(mode)) dialog.DialogResult = true;
        };
        if (selectTrust is null)
        {
            if (mode is OwnerConfirmationMode.LocalClick or OwnerConfirmationMode.Blocked)
            {
                localHint.Text = mode == OwnerConfirmationMode.LocalClick
                    ? "此电脑未启用可用的 Windows Hello。请在本机核对后确认。"
                    : "Windows 身份验证暂不可用，可仅允许本次连接。";
                body.Children.Add(localHint);
            }
            body.Children.Add(Buttons(deny, allow));
        }
        else
        {
            OwnerConfirmationMode? trustMode = null;
            var trust = new System.Windows.Controls.Button
            {
                Visibility = System.Windows.Visibility.Collapsed
            };
            body.Children.Add(localHint);
            body.Children.Add(Buttons(deny, allow, trust));
            trust.Click += (_, _) =>
            {
                if (token.IsCancellationRequested || trustMode is not { } selected ||
                    selected == OwnerConfirmationMode.Blocked || !AcceptLocalInput(selected)) return;
                selectTrust(selected);
                dialog.DialogResult = true;
            };

            // Offer a one-time decision as soon as the dialog is rendered. The
            // Windows Hello probe controls only the permanent trust action.
            async void CheckTrustAvailability(object? sender, EventArgs args)
            {
                dialog.ContentRendered -= CheckTrustAvailability;
                using var probeLifetime = CancellationTokenSource.CreateLinkedTokenSource(token);
                void CancelProbe(object? closedSender, EventArgs closedArgs) => probeLifetime.Cancel();
                dialog.Closed += CancelProbe;
                try
                {
                    var result = await OwnerConfirmation.GetModeAsync().WaitAsync(probeLifetime.Token);
                    if (probeLifetime.IsCancellationRequested || !dialog.IsVisible) return;
                    trustMode = result;
                    _ = _log.InfoAsync("access.owner_confirmation_mode", "access", "Selected device trust confirmation mode",
                        fields: new Dictionary<string, object?> { ["mode"] = result.ToString() });
                    localHint.Text = result switch
                    {
                        OwnerConfirmationMode.LocalClick => "请在这台电脑上核对并确认。",
                        OwnerConfirmationMode.Blocked => "Windows 身份验证暂不可用，可仅允许本次连接。",
                        _ => ""
                    };
                    trust.Content = result == OwnerConfirmationMode.LocalClick ? "在本机信任设备" : "使用 Windows 验证并信任设备";
                    if (result != OwnerConfirmationMode.Blocked) trust.Visibility = System.Windows.Visibility.Visible;
                }
                catch (OperationCanceledException) when (probeLifetime.IsCancellationRequested) { }
                finally
                {
                    dialog.Closed -= CancelProbe;
                }
            }
            dialog.ContentRendered += CheckTrustAvailability;
        }
        using var registration = token.Register(() => Dispatcher.BeginInvoke(new Action(() => { if (dialog.IsVisible) dialog.Close(); })));
        if (token.IsCancellationRequested || dialog.ShowDialog() != true || token.IsCancellationRequested) return false;
        if (canHide && hide.IsChecked == true)
            Microsoft.Win32.Registry.SetValue(@"HKEY_CURRENT_USER\Software\ATIPiu Labs\PiuLink Host", "HideInvitationFraudNotice", 1);
        return true;
    }

    private readonly object _deviceAccessInitialization = new();

    private static bool DeviceAccessRequested()
    {
        try
        {
            return File.Exists(Path.Combine(PairedDisplaySecurity.EngineDirectory, "piulink-device-access.required"));
        }
        catch (IOException) { return false; }
    }

    private DeviceAccessCoordinator GetDeviceAccess()
    {
        lock (_deviceAccessInitialization)
            return _deviceAccess ??= new(_sunshineApi,
                ReadSunshineCredential,
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "PiuLink", "Access", "devices-v1.json"), ApproveDeviceAsync, NotifyAuthorized, OnInvitationPresented);
    }
}
