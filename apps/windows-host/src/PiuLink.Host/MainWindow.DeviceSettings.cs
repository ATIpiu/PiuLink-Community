using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Interop;
using PiuLink.Host.Core.Access;
using PiuLink.Host.Services;
using Windows.Security.Credentials.UI;
using Button = System.Windows.Controls.Button;
using CheckBox = System.Windows.Controls.CheckBox;
using ListBox = System.Windows.Controls.ListBox;

namespace PiuLink.Host;

public partial class MainWindow
{
    private FrameworkElement? _identityFields;

    private FrameworkElement BuildDeviceAccessSettings()
    {
        var password = new PasswordBox { MaxLength = 128 };
        var passwordStatus = new TextBlock();
        var plain = new System.Windows.Controls.TextBox { MaxLength = 128, IsUndoEnabled = false, Visibility = Visibility.Collapsed };
        var reveal = new Button { Content = "显示", MinHeight = 28, MinWidth = 44, Padding = new Thickness(6, 2, 6, 2),
            Margin = new Thickness(0, 4, 4, 4), HorizontalAlignment = System.Windows.HorizontalAlignment.Right };
        AutomationProperties.SetName(reveal, "显示连接密码");
        var address = new TextBlock { FontSize = 16, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap };
        var fingerprint = new TextBlock { FontFamily = new System.Windows.Media.FontFamily("Consolas"), TextWrapping = TextWrapping.Wrap };
        var remainingAddresses = new TextBlock { TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 4, 0, 4) };
        var addressOptions = Disclosure(HostSymbol.Address, Stack(remainingAddresses));
        addressOptions.Header = "其他网络地址";
        const double labelColumnWidth = 88;
        static Grid Field(string caption, FrameworkElement content)
        {
            var row = new Grid { Margin = new Thickness(0, 8, 0, 8) };
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(labelColumnWidth) });
            row.ColumnDefinitions.Add(new ColumnDefinition { MaxWidth = 420 });
            var label = new TextBlock { Text = caption, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 12, 0), TextWrapping = TextWrapping.Wrap };
            label.SetResourceReference(TextBlock.ForegroundProperty, "MutedBrush");
            row.Children.Add(label);
            Grid.SetColumn(content, 1);
            row.Children.Add(content);
            return row;
        }
        
        bool loaded = false;
        bool masking = false;
        void Mask()
        {
            masking = true;
            if (plain.Visibility == Visibility.Visible) password.Password = plain.Text;
            plain.Clear();
            plain.Visibility = Visibility.Collapsed;
            password.Visibility = Visibility.Visible;
            reveal.Content = "显示";
            AutomationProperties.SetName(reveal, "显示连接密码");
            masking = false;
        }
        reveal.Click += async (_, _) => {
            if (plain.Visibility == Visibility.Visible) { Mask(); return; }
            if (password.Password.Length == 0) { passwordStatus.Text = "请先在框内输入连接密码并保存。"; return; }
            if (!await ConfirmSettingsChangeAsync("显示连接密码", "允许在这台电脑上显示连接密码。") || !password.IsVisible || !password.IsEnabled) return;
            plain.Text = password.Password;
            plain.Visibility = Visibility.Visible;
            password.Visibility = Visibility.Collapsed;
            reveal.Content = "隐藏";
            AutomationProperties.SetName(reveal, "隐藏连接密码");
        };
        var save = new Button { Content = "保存密码", IsEnabled = false, Visibility = Visibility.Collapsed };
        bool saving = false;
        void Edited()
        {
            if (!loaded || saving || masking) return;
            passwordStatus.Text = "密码已修改，保存后生效。";
            save.Visibility = Visibility.Visible;
            save.IsEnabled = true;
        }
        password.PasswordChanged += (_, _) => Edited();
        plain.TextChanged += (_, _) => { if (plain.IsVisible) Edited(); };
        var allowPublic = new CheckBox { Content = "允许公网直连", MinHeight = 32, VerticalContentAlignment = VerticalAlignment.Center };
        allowPublic.ToolTip = "允许其他网络上的设备直接连接。关闭后仍可在同一局域网连接。";
        AutomationProperties.SetHelpText(allowPublic, (string)allowPublic.ToolTip);
        var publicStatus = new TextBlock { TextWrapping = TextWrapping.Wrap, Visibility = Visibility.Collapsed };
        publicStatus.SetResourceReference(TextBlock.ForegroundProperty, "WarningBrush");
        var prepareRecovery = new Button { Content = "生成或更换恢复码" };
        var useRecovery = new Button { Content = "使用恢复码开启" };
        var revokeRecovery = new Button { Content = "作废恢复码" };
        var recoveryStatus = new TextBlock { TextWrapping = TextWrapping.Wrap };
        var recoverySettings = Disclosure(HostSymbol.Shield, Stack(recoveryStatus, Buttons(prepareRecovery, useRecovery, revokeRecovery)));
        recoverySettings.Header = "公网直连恢复码";
        bool changingPublic = false;
        recoverySettings.Expanded += (_, _) => RefreshRecovery();

        void PublicMessage(string message)
        {
            publicStatus.Text = message;
            publicStatus.Visibility = Visibility.Visible;
        }

        void RefreshRecovery()
        {
            allowPublic.IsEnabled = prepareRecovery.IsEnabled = !changingPublic;
            useRecovery.IsEnabled = revokeRecovery.IsEnabled = false;
            if (!recoverySettings.IsExpanded) return;
            try
            {
                var prepared = GetDeviceAccess().Authority.HasPublicRecoveryCode;
                useRecovery.IsEnabled = !changingPublic && prepared && allowPublic.IsChecked != true;
                revokeRecovery.IsEnabled = !changingPublic && prepared;
                recoveryStatus.Text = prepared
                    ? "已准备一个一次性恢复码。离开电脑后可以用它开启公网直连。"
                    : "可提前准备一个一次性恢复码，供离开电脑后开启公网直连。";
            }
            catch (Exception error)
            {
                recoveryStatus.Text = "暂时无法读取恢复码状态。";
                _ = _log.ErrorAsync("access.public_recovery_status_failed", "access", "Could not read public access recovery status", error);
            }
        }

        async Task ChangePublicAsync(Func<Task> change)
        {
            if (changingPublic) return;
            changingPublic = true;
            publicStatus.Visibility = Visibility.Collapsed;
            RefreshRecovery();
            try { await change(); }
            catch (Exception error)
            {
                PublicMessage("操作失败。请在「本机服务与诊断」查看运行日志。");
                _ = _log.ErrorAsync("access.public_settings_failed", "access", "Could not change public access settings", error);
            }
            finally
            {
                changingPublic = false;
                allowPublic.IsChecked = _deviceAccess?.PublicEnabled == true;
                RefreshRecovery();
            }
        }

        async Task ApplyPublicAsync(bool enable)
        {
            await GetDeviceAccess().SetPublicAsync(enable, CancellationToken.None);
            RefreshInviteRoute();
        }
        var devices = new ListBox { HorizontalAlignment = System.Windows.HorizontalAlignment.Stretch, DisplayMemberPath = nameof(ConnectedDevice.DisplayLabel) };
        devices.SetResourceReference(StyleProperty, "SegmentedPillListBoxStyle");
        var deviceStatus = new TextBlock();
        var trust = new Button { Content = "设为信任", IsEnabled = false };
        var remove = new Button { Content = "移除", IsEnabled = false };
        var refresh = new Button { Content = "刷新" };

        void Refresh()
        {
            try
            {
                var previous = (devices.SelectedItem as ConnectedDevice)?.KeyFingerprint;
                var access = GetDeviceAccess();
                allowPublic.IsChecked = access.PublicEnabled;
                RefreshRecovery();
                var addresses = System.Net.NetworkInformation.NetworkInterface.GetAllNetworkInterfaces()
                    .Where(n => n.OperationalStatus == System.Net.NetworkInformation.OperationalStatus.Up &&
                        n.NetworkInterfaceType != System.Net.NetworkInformation.NetworkInterfaceType.Loopback)
                    .OrderByDescending(n => n.GetIPProperties().GatewayAddresses.Count != 0 &&
                        n.GetIPProperties().UnicastAddresses.Any(a => a.Address.AddressFamily == System.Net.Sockets.AddressFamily.InterNetwork &&
                            IsLanAddress(a.Address)))
                    .SelectMany(n => n.GetIPProperties().UnicastAddresses).Select(a => a.Address)
                    .Where(a => a.AddressFamily == System.Net.Sockets.AddressFamily.InterNetwork).Distinct().ToArray();
                address.Text = addresses.FirstOrDefault()?.ToString() ?? "—";
                remainingAddresses.Text = string.Join("   ·   ", addresses.Skip(1));
                addressOptions.Visibility = addresses.Length > 1 ? Visibility.Visible : Visibility.Collapsed;
                fingerprint.Text = access.HostKey[..16];
                if (!loaded)
                {
                    var credentialTarget = "PiuLink/ConnectionPassword/" + access.HostKey;
                    var saved = new WindowsCredentialStore().Read(credentialTarget);
                    if (saved is not null && access.Authority.MatchesConfiguredPassword(saved.Secret)) password.Password = saved.Secret;
                    else if (access.Authority.HasPassword) passwordStatus.Text = "已有密码继续有效。重新输入并保存后可查看。";
                    loaded = true;
                }
                var rows = access.Authority.GetDevices();
                devices.ItemsSource = rows;
                devices.SelectedItem = rows.FirstOrDefault(device => device.KeyFingerprint == previous);
                if (devices.SelectedItem is null) deviceStatus.Text = $"已连接 {rows.Length} 台设备";
            }
            catch (Exception error) { deviceStatus.Text = "设备列表暂不可用。"; _ = _log.WriteAsync(error.GetType().Name); }
        }

        devices.SelectionChanged += (_, _) =>
        {
            var selected = devices.SelectedItem as ConnectedDevice;
            trust.IsEnabled = remove.IsEnabled = selected is not null;
            trust.Content = selected?.Trusted == true ? "取消信任" : "设为信任";
            if (selected is not null) deviceStatus.Text = selected.Trusted ? "已信任 · 验证设备身份后免密" : "每次连接需授权 · 可由主机仅允许本次";
        };
        refresh.Click += (_, _) => Refresh();
        save.Click += async (_, _) =>
        {
            Mask();
            string candidate = password.Password;
            if (!DeviceAccessAuthority.ValidPassword(candidate)) {
                passwordStatus.Text = "请输入 8 到 128 个字符，不能全为空白或包含控制字符。";
                return;
            }
            saving = true;
            bool applied = false;
            password.IsEnabled = reveal.IsEnabled = save.IsEnabled = false;
            try
            {
                if (!await ConfirmSettingsChangeAsync("保存连接密码", "更改其他设备连接这台电脑时使用的密码。")) { passwordStatus.Text = "未更改连接密码。"; return; }
                var access = GetDeviceAccess();
                await access.SetPasswordAsync(candidate, CancellationToken.None);
                applied = true;
                try { new WindowsCredentialStore().Write("PiuLink/ConnectionPassword/" + access.HostKey, new("local", candidate)); }
                catch (System.ComponentModel.Win32Exception) { passwordStatus.Text = "密码已生效，Windows 未能保存可查看的副本。"; return; }
                passwordStatus.Text = "连接密码已保存。";
            }
            catch (ArgumentException) { passwordStatus.Text = "请输入 8 到 128 个字符的密码。"; }
            catch (Exception error) { passwordStatus.Text = "保存密码失败，请稍后重试。"; _ = _log.WriteAsync(error.GetType().Name); }
            finally {
                saving = false;
                password.IsEnabled = reveal.IsEnabled = true;
                save.IsEnabled = !applied;
                save.Visibility = applied ? Visibility.Collapsed : Visibility.Visible;
            }
        };
        allowPublic.Click += async (_, _) => await ChangePublicAsync(async () =>
        {
            bool enable = allowPublic.IsChecked == true;
            if (!await ConfirmSettingsChangeAsync(enable ? "允许公网直连" : "关闭公网直连",
                    enable ? "允许从公网地址请求连接这台电脑。" : "停止从公网地址请求直连。"))
            {
                PublicMessage("公网直连设置未更改。请完成 Windows 身份验证或在本机确认。");
                return;
            }
            await ApplyPublicAsync(enable);
        });
        prepareRecovery.Click += async (_, _) => await ChangePublicAsync(async () =>
        {
            if (!await ConfirmSettingsChangeAsync("生成一次性恢复码", "生成后请由电脑机主妥善保存。使用新恢复码将替换旧码。", warnBeforeHello: true))
                return;
            var code = new System.Windows.Controls.TextBox { Text = GetDeviceAccess().Authority.PreparePublicRecoveryCode(), IsReadOnly = true, IsUndoEnabled = false };
            var close = new Button { Content = "关闭", IsCancel = true };
            var dialog = PiuLink.Desktop.DesktopDialog.Create(InteractionWindow, "一次性恢复码",
                Stack(new TextBlock { Text = "此码只显示一次。请保存到自己的密码管理器。", TextWrapping = TextWrapping.Wrap }, code, close));
            try { dialog.ShowDialog(); }
            finally { code.Clear(); }
        });
        useRecovery.Click += async (_, _) => await ChangePublicAsync(async () =>
        {
            var input = new PasswordBox { MaxLength = 32 };
            var confirm = new Button { Content = "开启公网直连", IsDefault = true };
            var cancel = new Button { Content = "取消", IsCancel = true };
            var dialog = PiuLink.Desktop.DesktopDialog.Create(InteractionWindow, "使用一次性恢复码",
                Stack(new TextBlock { Text = "输入机主此前保存的恢复码。开启后，公网设备可以请求连接。", TextWrapping = TextWrapping.Wrap },
                    input, Buttons(cancel, confirm)));
            confirm.Click += (_, _) => dialog.DialogResult = true;
            dialog.Loaded += (_, _) => input.Focus();
            try
            {
                if (dialog.ShowDialog() != true) return;
                if (!await GetDeviceAccess().EnablePublicWithRecoveryCodeAsync(input.Password, CancellationToken.None))
                {
                    PublicMessage("恢复码无效或已使用，公网直连设置未更改。");
                    return;
                }
                RefreshInviteRoute();
                _ = _log.InfoAsync("access.public_recovery_used", "access", "Public direct access enabled using a recovery code");
            }
            finally { input.Clear(); }
        });
        revokeRecovery.Click += async (_, _) => await ChangePublicAsync(async () =>
        {
            if (await ConfirmSettingsChangeAsync("作废恢复码", "之前保存的恢复码将立即失效。"))
                GetDeviceAccess().Authority.RevokePublicRecoveryCode();
        });
        trust.Click += async (_, _) =>
        {
            if (devices.SelectedItem is not ConnectedDevice selected) return;
            trust.IsEnabled = false;
            try
            {
                var action = selected.Trusted ? "取消信任" : "设为信任";
                var effect = selected.Trusted ? "下次连接需要重新授权。" : "以后它可以免密远控这台电脑。只信任自己管理的设备。";
                if (!await ConfirmSettingsChangeAsync(action, $"{selected.Name} · 设备标识 {selected.KeyFingerprint[..12]}。{effect}", !selected.Trusted)) {
                    deviceStatus.Text = "设备信任状态未更改。";
                    return;
                }
                if (!await GetDeviceAccess().ChangeTrustAsync(selected.KeyFingerprint, !selected.Trusted, CancellationToken.None))
                    deviceStatus.Text = "设备信任状态未能更新。";
                else Refresh();
            }
            catch (Exception error) { deviceStatus.Text = "设备信任状态未能更新。"; _ = _log.WriteAsync(error.GetType().Name); }
            finally { trust.IsEnabled = devices.SelectedItem is not null; }
        };
        remove.Click += async (_, _) =>
        {
            if (devices.SelectedItem is not ConnectedDevice selected) return;
            remove.IsEnabled = false;
            try
            {
                if (!await ConfirmSettingsChangeAsync("移除设备", $"{selected.Name} · 设备标识 {selected.KeyFingerprint[..12]}。将删除这台设备的连接记录。")) { deviceStatus.Text = "设备记录已保留。"; return; }
                if (!await GetDeviceAccess().RemoveAsync(selected.KeyFingerprint, CancellationToken.None))
                    deviceStatus.Text = "无法移除此设备。";
                else Refresh();
            }
            catch (Exception error) { deviceStatus.Text = "无法移除此设备。"; _ = _log.WriteAsync(error.GetType().Name); }
            finally { remove.IsEnabled = devices.SelectedItem is not null; }
        };

        var passwordControls = new Grid();
        passwordControls.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        passwordControls.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        foreach (System.Windows.Controls.Control field in new System.Windows.Controls.Control[] { password, plain }) {
            field.Height = 40;
            field.Padding = new Thickness(10, 3, 60, 3);
            field.VerticalContentAlignment = VerticalAlignment.Center;
        }
        save.HorizontalAlignment = System.Windows.HorizontalAlignment.Left;
        save.Margin = new Thickness(0, 6, 0, 0);
        Grid.SetRow(save, 1);
        passwordControls.Children.Add(password);
        passwordControls.Children.Add(plain);
        passwordControls.Children.Add(reveal);
        passwordControls.Children.Add(save);
        var actions = Buttons(refresh, trust, remove);
        actions.HorizontalAlignment = System.Windows.HorizontalAlignment.Left;
        var trustSettings = Disclosure(HostSymbol.Shield, Stack(
            Field("已连接设备", devices),
            Field("授权状态", deviceStatus),
            Field("设备操作", actions)));
        trustSettings.Header = "已连接设备与信任";
        trustSettings.Expanded += (_, _) => Refresh();
        AutomationProperties.SetName(devices, "已连接设备");
        var passwordFields = Stack(passwordControls, passwordStatus);
        _identityFields = Stack(Heading("本机地址与标识"), Field("本机 IP", address), Field("主机标识", fingerprint), addressOptions);
        _identityFields.Focusable = true;
        System.Windows.Input.KeyboardNavigation.SetIsTabStop(_identityFields, false);
        AutomationProperties.SetName(_identityFields, "本机地址与标识");
        var settings = Stack(
            Heading("连接权限"), allowPublic, publicStatus, recoverySettings,
            Field("连接密码", passwordFields),
            _identityFields, trustSettings);
        AutomationProperties.SetName(password, "连接密码");
        AutomationProperties.SetName(plain, "连接密码（可见）");
        AutomationProperties.SetLiveSetting(passwordStatus, AutomationLiveSetting.Polite);
        AutomationProperties.SetLiveSetting(publicStatus, AutomationLiveSetting.Polite);
        passwordStatus.TextWrapping = TextWrapping.Wrap;
        passwordStatus.SetResourceReference(TextBlock.ForegroundProperty, "MutedBrush");
        settings.IsVisibleChanged += (_, _) => { if (settings.IsVisible) Refresh(); else Mask(); };
        return settings;
    }

    private static bool IsLanAddress(System.Net.IPAddress address)
    {
        var bytes = address.GetAddressBytes();
        return bytes.Length == 4 && (bytes[0] == 10 || (bytes[0] == 192 && bytes[1] == 168) ||
            (bytes[0] == 172 && bytes[1] >= 16 && bytes[1] <= 31));
    }

    internal enum NativeDeviceResult { Changed, Declined, Stale }

    internal ConnectedDevice[] NativeAuthorizedDevices() => GetDeviceAccess().Authority.GetDevices();

    internal async Task<NativeDeviceResult> ChangeNativeDeviceAsync(
        string fingerprint, bool? trusted, CancellationToken token)
    {
        var access = GetDeviceAccess();
        var device = access.Authority.GetDevices().FirstOrDefault(row => row.KeyFingerprint == fingerprint);
        if (device is null || trusted == device.Trusted) return NativeDeviceResult.Stale;
        var action = trusted switch { true => "设为信任", false => "取消信任", null => "移除设备" };
        var effect = trusted switch {
            true => "这台设备以后可以免密远控本机。只信任自己管理的设备。",
            false => "这台设备下次连接需要重新授权。",
            null => "这台设备的连接和文件传输配对会被移除。"
        };
        var displayName = new string(device.Name.Select(character =>
            char.IsControl(character) || character is '\u061c' or '\u200e' or '\u200f' or
            >= '\u202a' and <= '\u202e' or >= '\u2066' and <= '\u2069' ? ' ' : character).ToArray());
        if (!await ConfirmSettingsChangeAsync(action, $"{displayName} · 设备标识 {fingerprint[..12]}。{effect}",
            warnBeforeHello: true, cancellationToken: token))
            return NativeDeviceResult.Declined;
        token.ThrowIfCancellationRequested();
        var changed = trusted is bool decision
            ? await access.ChangeTrustAsync(fingerprint, decision, token, expectedTrust: device.Trusted)
            : await access.RemoveAsync(fingerprint, token, expectedTrust: device.Trusted);
        return changed ? NativeDeviceResult.Changed : NativeDeviceResult.Stale;
    }

    private async Task<bool> ConfirmSettingsChangeAsync(string action, string description, bool warnBeforeHello = false,
        CancellationToken cancellationToken = default)
    {
        var mode = await OwnerConfirmation.GetModeAsync();
        if (cancellationToken.IsCancellationRequested) return false;
        if (mode == OwnerConfirmationMode.Blocked) {
            if (!cancellationToken.CanBeCanceled)
                PiuLink.Desktop.DesktopDialog.Show(InteractionWindow, "Windows 身份验证暂不可用。请稍后重试或检查系统策略。", action);
            return false;
        }
        if ((mode == OwnerConfirmationMode.LocalClick || warnBeforeHello) &&
            !ConfirmAccess(action, description, action, false, cancellationToken, mode: mode)) return false;
        if (cancellationToken.IsCancellationRequested) return false;
        return await CompleteOwnerConfirmationAsync(mode, cancellationToken) && !cancellationToken.IsCancellationRequested;
    }

    private async Task<bool> CompleteOwnerConfirmationAsync(OwnerConfirmationMode mode, CancellationToken cancellationToken)
    {
        try {
            cancellationToken.ThrowIfCancellationRequested();
            // A local confirmation applies only to the capability shown in that dialog.
            if (mode == OwnerConfirmationMode.LocalClick)
                return await OwnerConfirmation.GetModeAsync().WaitAsync(cancellationToken) == OwnerConfirmationMode.LocalClick;
            if (mode != OwnerConfirmationMode.WindowsHello || !OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22000)) return false;
            var handle = new WindowInteropHelper(InteractionWindow).EnsureHandle();
            var verification = await UserConsentVerifierInterop.RequestVerificationForWindowAsync(handle,
                "验证 Windows 用户身份以更改 PiuLink 连接权限。").AsTask(cancellationToken);
            if (verification != UserConsentVerificationResult.Verified)
                _ = _log.InfoAsync("access.hello_result", "access", "Windows Hello did not verify",
                    fields: new Dictionary<string, object?> { ["result"] = verification.ToString() });
            return verification == UserConsentVerificationResult.Verified;
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested) { return false; }
        catch (Exception error)
        {
            _ = _log.ErrorAsync("access.hello_failed", "access", "Could not request Windows Hello verification", error,
                fields: new Dictionary<string, object?> { ["hresult"] = $"0x{error.HResult:X8}" });
            return false;
        }
    }
}
