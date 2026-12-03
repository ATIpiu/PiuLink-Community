using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using PiuLink.Desktop;
using PiuLink.Host.Core.Sunshine;
using PiuLink.Host.Localization;
using PiuLink.Host.Services;
using PiuLink.Rendezvous;
using Button = System.Windows.Controls.Button;
using Color = System.Windows.Media.Color;
using FontFamily = System.Windows.Media.FontFamily;

namespace PiuLink.Host;

public partial class MainWindow
{
    private TrayFlyoutWindow? _trayFlyout;
    private bool _pairedDevicesLoading;

    internal sealed record AuthorizedDeviceEntry(
        string Id,
        string Name,
        string Badge,
        string Subtitle,
        bool IsDeviceAccessRecord,
        bool IsEnginePairing);

    private void InitializeUiEnhancements()
    {
        ApplyRustHostPresentation();
        UpdateCaptionState();
        RenderDisplayTopologyVisual(null);
    }

    private void MinimizeWindow_Click(object sender, RoutedEventArgs e) =>
        WindowState = WindowState.Minimized;

    private void MaximizeWindow_Click(object sender, RoutedEventArgs e) =>
        WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;

    private void CloseWindow_Click(object sender, RoutedEventArgs e) =>
        Close();

    private void UpdateCaptionState()
    {
        if (MaximizeWindowGlyph is null || WindowRootGrid is null) return;
        var maximized = WindowState == WindowState.Maximized;
        MaximizeWindowGlyph.Text = maximized ? "\uE923" : "\uE922";
        MaximizeWindowButton.ToolTip = maximized ? "向下还原" : "最大化";
        WindowRootGrid.Margin = maximized ? new Thickness(7) : new Thickness(0);
    }

    private void ApplyRustHostPresentation()
    {
        if (!PairedDisplaySecurity.IsRustHost) return;
        SunshineInstallCard.Visibility = Visibility.Collapsed;
        PinRow.Visibility = Visibility.Collapsed;
        LegacyEngineConnectRow.Visibility = Visibility.Collapsed;
    }

    internal static BitmapImage? CreateInviteQrBitmap(string? link)
    {
        if (string.IsNullOrWhiteSpace(link)) return null;
        try
        {
            var png = QRCoder.PngByteQRCodeHelper.GetQRCode(link, QRCoder.QRCodeGenerator.ECCLevel.M, 8);
            using var stream = new MemoryStream(png);
            var image = new BitmapImage();
            image.BeginInit();
            image.CacheOption = BitmapCacheOption.OnLoad;
            image.StreamSource = stream;
            image.EndInit();
            image.Freeze();
            return image;
        }
        catch
        {
            return null;
        }
    }

    private void UpdateOverviewQr(HostInvite? invite)
    {
        if (OverviewQrCard is null || OverviewQrImage is null) return;
        var bitmap = CreateInviteQrBitmap(invite?.Link);
        if (bitmap is null)
        {
            OverviewQrImage.Source = null;
            OverviewQrCard.Visibility = Visibility.Collapsed;
            return;
        }

        OverviewQrImage.Source = bitmap;
        OverviewQrCard.Visibility = Visibility.Visible;
    }

    private void OverviewQrCard_Click(object sender, RoutedEventArgs e) =>
        ShowInviteQr(sender, new RoutedEventArgs());

    private void DeclinePunch_Click(object sender, RoutedEventArgs e) =>
        _punchApproval?.TrySetResult(false);

    private void UpdateLiveSessionBanner(SunshineOverview? overview)
    {
        if (LiveSessionBanner is null) return;
        if (overview is { HasActiveStreams: true, ActiveStreamCount: > 0 })
        {
            var activeDisplay = SelectedDisplayDetailText?.Text;
            if (string.IsNullOrWhiteSpace(activeDisplay) || activeDisplay.Contains("尚未选择", StringComparison.Ordinal))
            {
                activeDisplay = "正在采集桌面画面";
            }

            LiveSessionBanner.Background = ResourceBrush("SuccessFillBrush");
            LiveSessionBanner.BorderBrush = new SolidColorBrush(Color.FromArgb(0x66, 0x9E, 0xD6, 0xB5));
            LiveSessionIconSurface.Background = new SolidColorBrush(Color.FromArgb(0x33, 0x9E, 0xD6, 0xB5));
            LiveSessionDot.Background = ResourceBrush("SuccessBrush");
            LiveSessionTitle.Text = overview.ActiveStreamCount > 1
                ? $"{LocalizationService.Instance.Translate("Session.LiveTitle")} · {overview.ActiveStreamCount} 台设备"
                : LocalizationService.Instance.Translate("Session.LiveTitle");
            LiveSessionDetail.Text = $"{activeDisplay} · 断开后自动还原物理屏幕与默认录音输入";
            DisconnectActiveStreamButton.Content = LocalizationService.Instance.Translate("Session.DisconnectNow");
            LiveSessionBanner.Visibility = Visibility.Visible;
            _trayFlyout?.RefreshFromHost();
            return;
        }

        if (overview is { HasRetainedApplication: true })
        {
            LiveSessionBanner.Background = ResourceBrush("WarningFillBrush");
            LiveSessionBanner.BorderBrush = new SolidColorBrush(Color.FromArgb(0x66, 0xF1, 0xCC, 0x94));
            LiveSessionIconSurface.Background = new SolidColorBrush(Color.FromArgb(0x33, 0xF1, 0xCC, 0x94));
            LiveSessionDot.Background = ResourceBrush("WarningBrush");
            LiveSessionTitle.Text = LocalizationService.Instance.Translate("Session.RetainedTitle");
            LiveSessionDetail.Text = "客户端已断开，但上一个会话尚未完全释放。可立即清理以便新设备重连。";
            DisconnectActiveStreamButton.Content = "释放残留会话";
            LiveSessionBanner.Visibility = Visibility.Visible;
            _trayFlyout?.RefreshFromHost();
            return;
        }

        LiveSessionBanner.Visibility = Visibility.Collapsed;
        _trayFlyout?.RefreshFromHost();
    }

    internal async Task DisconnectActiveOrRetainedSessionAsync(bool confirmWhenStreaming = true)
    {
        var credential = ReadSunshineCredential();
        if (credential is null) return;

        if (confirmWhenStreaming && _sunshineOverview is { HasActiveStreams: true, ActiveStreamCount: > 0 })
        {
            var answer = DesktopDialog.Show(
                InteractionWindow,
                "确定要立即断开当前正在进行的远程串流连接吗？断开后本机将自动恢复原有多显示器布局。",
                "断开远程串流",
                MessageBoxButton.YesNo,
                MessageBoxImage.Warning,
                MessageBoxResult.No);
            if (answer != MessageBoxResult.Yes) return;
        }

        DisconnectActiveStreamButton.IsEnabled = false;
        try
        {
            await _sunshineApi.CloseCurrentApplicationAsync(credential.Username, credential.Secret);
            await Task.Delay(TimeSpan.FromMilliseconds(450));
            var fresh = await GetSunshineOverviewWithRetryAsync(credential);
            RenderSunshineOverview(fresh);
            await _log.WriteAsync("Disconnected active or retained session from Host UI.");
        }
        catch (Exception ex)
        {
            await _log.WriteAsync($"Disconnect session from Host UI failed: {DescribeExceptionForLog(ex)}");
            DesktopDialog.Show(
                InteractionWindow,
                $"未能立即结束当前会话：{ex.Message}",
                "PiuLink",
                MessageBoxButton.OK,
                MessageBoxImage.Warning);
        }
        finally
        {
            DisconnectActiveStreamButton.IsEnabled = true;
        }
    }

    private async void DisconnectActiveStream_Click(object sender, RoutedEventArgs e) =>
        await DisconnectActiveOrRetainedSessionAsync(confirmWhenStreaming: true);

    private void RenderDisplayTopologyVisual(SunshineDisplayState? state)
    {
        if (DisplayTopologyHost is null) return;
        DisplayTopologyHost.Children.Clear();

        if (state is null || state.Displays.Count == 0)
        {
            DisplayTopologyHost.Children.Add(new TextBlock
            {
                Text = _sunshineAuthenticated
                    ? "当前尚未检测到活动显示器，请点击右上角「刷新」重新枚举。"
                    : "串流服务就绪后，这里将按比例展示物理屏幕与超级屏幕的实时采集拓扑。",
                Foreground = ResourceBrush("MutedBrush"),
                FontSize = 13,
                Margin = new Thickness(8, 12, 8, 12),
                TextWrapping = TextWrapping.Wrap
            });
            return;
        }

        var ordered = state.Displays
            .OrderBy(d => d.Bounds?.X ?? (d.IsPrimary ? 0 : 10000))
            .ThenByDescending(d => d.IsPrimary)
            .ThenBy(d => d.IsVirtual)
            .ToArray();

        var index = 1;
        foreach (var display in ordered)
        {
            var isSelected = !string.IsNullOrWhiteSpace(state.SelectedDeviceId) &&
                             string.Equals(display.DeviceId, state.SelectedDeviceId, StringComparison.OrdinalIgnoreCase);
            var isPortrait = display.Width.HasValue && display.Height.HasValue && display.Height.Value > display.Width.Value;
            var cardWidth = isPortrait ? 108.0 : 164.0;
            var cardHeight = isPortrait ? 142.0 : 102.0;

            var tile = new Border
            {
                Width = cardWidth,
                MinHeight = cardHeight,
                CornerRadius = new CornerRadius(12),
                Margin = new Thickness(8, 6, 8, 6),
                Padding = new Thickness(12, 10, 12, 10),
                Background = isSelected
                    ? new SolidColorBrush(Color.FromArgb(0x24, 0xEA, 0xBC, 0xA2))
                    : ResourceBrush("PanelBrush"),
                BorderBrush = isSelected
                    ? ResourceBrush("PrimaryBrush")
                    : display.IsVirtual
                        ? new SolidColorBrush(Color.FromArgb(0x88, 0xC8, 0xCF, 0xDC))
                        : ResourceBrush("BorderBrush"),
                BorderThickness = new Thickness(isSelected ? 2 : 1)
            };

            var stack = new StackPanel { VerticalAlignment = VerticalAlignment.Center };

            var badgeRow = new WrapPanel { Margin = new Thickness(0, 0, 0, 6) };
            badgeRow.Children.Add(CreateTopologyBadge($"#{index}", isSelected ? "PrimaryBrush" : "MutedBrush"));
            if (display.IsVirtual)
            {
                badgeRow.Children.Add(CreateTopologyBadge("超级屏幕", "WarmAccentBrush"));
            }
            else if (display.IsPrimary)
            {
                badgeRow.Children.Add(CreateTopologyBadge("主屏", "TextBrush"));
            }
            if (isSelected)
            {
                badgeRow.Children.Add(CreateTopologyBadge(state.ExclusiveDisplay ? "独占采集" : "当前采集", "SuccessBrush"));
            }
            stack.Children.Add(badgeRow);

            var name = string.IsNullOrWhiteSpace(display.FriendlyName) ? display.DisplayName : display.FriendlyName;
            stack.Children.Add(new TextBlock
            {
                Text = name,
                FontSize = 13,
                FontWeight = FontWeights.SemiBold,
                Foreground = ResourceBrush("TextBrush"),
                TextTrimming = TextTrimming.CharacterEllipsis
            });

            var resText = display.Width.HasValue && display.Height.HasValue
                ? $"{display.Width}×{display.Height}" + (display.RefreshRate.HasValue ? $" · {display.RefreshRate.Value:0.##}Hz" : "")
                : UiText("Inactive");
            stack.Children.Add(new TextBlock
            {
                Text = resText,
                FontFamily = new FontFamily("Cascadia Mono, Consolas"),
                FontSize = 11.5,
                Foreground = isSelected ? ResourceBrush("PrimaryBrush") : ResourceBrush("MutedBrush"),
                Margin = new Thickness(0, 3, 0, 0)
            });

            tile.Child = stack;
            DisplayTopologyHost.Children.Add(tile);
            index++;
        }
    }

    private Border CreateTopologyBadge(string text, string foregroundKey)
    {
        var pill = new Border
        {
            Background = ResourceBrush("ControlBrush"),
            CornerRadius = new CornerRadius(6),
            Padding = new Thickness(6, 1.5, 6, 1.5),
            Margin = new Thickness(0, 0, 5, 3)
        };
        pill.Child = new TextBlock
        {
            Text = text,
            FontSize = 10.5,
            FontWeight = FontWeights.SemiBold,
            Foreground = ResourceBrush(foregroundKey)
        };
        return pill;
    }

    private async void RefreshPairedDevices_Click(object sender, RoutedEventArgs e) =>
        await RefreshPairedDevicesListAsync();

    private async Task RefreshPairedDevicesListAsync()
    {
        if (_pairedDevicesLoading || PairedDevicesItemsControl is null) return;
        _pairedDevicesLoading = true;
        RefreshPairedDevicesButton.IsEnabled = false;
        try
        {
            var entries = new List<AuthorizedDeviceEntry>();

            if (ReadSunshineCredential() is { } credential && _sunshineAuthenticated)
            {
                try
                {
                    var engineDevices = await _sunshineApi.GetPairedDevicesAsync(credential.Username, credential.Secret);
                    foreach (var device in engineDevices)
                    {
                        var shortId = device.Id.Length > 12 ? device.Id[..12] : device.Id;
                        entries.Add(new AuthorizedDeviceEntry(
                            device.Id,
                            string.IsNullOrWhiteSpace(device.Name) ? "已配对客户端" : device.Name,
                            "串流证书",
                            $"ID · {shortId}…",
                            IsDeviceAccessRecord: false,
                            IsEnginePairing: true));
                    }
                }
                catch (Exception ex)
                {
                    await _log.WriteAsync($"Paired devices fetch skipped: {DescribeExceptionForLog(ex)}");
                }
            }

            if (DeviceAccessRequested())
            {
                try
                {
                    foreach (var connected in GetDeviceAccess().Authority.GetDevices())
                    {
                        var shortFp = connected.KeyFingerprint.Length > 12
                            ? connected.KeyFingerprint[..12]
                            : connected.KeyFingerprint;
                        entries.Add(new AuthorizedDeviceEntry(
                            connected.KeyFingerprint,
                            string.IsNullOrWhiteSpace(connected.Name) ? "直连设备" : connected.Name,
                            connected.Trusted ? "受信免密" : "单次记录",
                            $"公钥指纹 · {shortFp}…",
                            IsDeviceAccessRecord: true,
                            IsEnginePairing: false));
                    }
                }
                catch (Exception ex)
                {
                    await _log.WriteAsync($"DeviceAccess list fetch skipped: {DescribeExceptionForLog(ex)}");
                }
            }

            PairedDevicesItemsControl.ItemsSource = entries;
            SunshineClientsCountText.Text = entries.Count.ToString();
            PairedDevicesEmptyPanel.Visibility = entries.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
            PairedDevicesItemsControl.Visibility = entries.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
            RevokeAllDevicesButton.Visibility = entries.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
        }
        finally
        {
            RefreshPairedDevicesButton.IsEnabled = true;
            _pairedDevicesLoading = false;
        }
    }

    private async void RevokeSingleDevice_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button { Tag: AuthorizedDeviceEntry entry }) return;
        var confirm = DesktopDialog.Show(
            InteractionWindow,
            $"确定要移除「{entry.Name}」的连接授权吗？\n\n移除后，该设备下次连接此电脑需要重新配对确认。",
            "移除设备授权",
            MessageBoxButton.YesNo,
            MessageBoxImage.Warning,
            MessageBoxResult.No);
        if (confirm != MessageBoxResult.Yes) return;

        await RevokeAuthorizedEntryAsync(entry);
        await RefreshPairedDevicesListAsync();
        if (ReadSunshineCredential() is { } credential && _sunshineAuthenticated)
        {
            try
            {
                RenderSunshineOverview(await _sunshineApi.GetOverviewAsync(credential.Username, credential.Secret));
            }
            catch { }
        }
    }

    private async void RevokeAllDevices_Click(object sender, RoutedEventArgs e)
    {
        if (PairedDevicesItemsControl.ItemsSource is not IReadOnlyList<AuthorizedDeviceEntry> entries || entries.Count == 0)
            return;

        var confirm = DesktopDialog.Show(
            InteractionWindow,
            $"确定要清空全部 {entries.Count} 台已配对与授信设备吗？\n\n清空后，所有手机、平板和电脑客户端都需要重新配对。",
            "清空全部设备",
            MessageBoxButton.YesNo,
            MessageBoxImage.Warning,
            MessageBoxResult.No);
        if (confirm != MessageBoxResult.Yes) return;

        RevokeAllDevicesButton.IsEnabled = false;
        try
        {
            foreach (var entry in entries.ToArray())
            {
                await RevokeAuthorizedEntryAsync(entry);
            }
        }
        finally
        {
            RevokeAllDevicesButton.IsEnabled = true;
        }

        await RefreshPairedDevicesListAsync();
        if (ReadSunshineCredential() is { } credential && _sunshineAuthenticated)
        {
            try
            {
                RenderSunshineOverview(await _sunshineApi.GetOverviewAsync(credential.Username, credential.Secret));
            }
            catch { }
        }
    }

    private async Task RevokeAuthorizedEntryAsync(AuthorizedDeviceEntry entry)
    {
        try
        {
            if (entry.IsEnginePairing && ReadSunshineCredential() is { } credential)
            {
                await _sunshineApi.RevokePairingAsync(entry.Id, credential.Username, credential.Secret);
            }
            else if (entry.IsDeviceAccessRecord && DeviceAccessRequested())
            {
                await GetDeviceAccess().RemoveAsync(entry.Id, CancellationToken.None);
            }
        }
        catch (Exception ex)
        {
            await _log.WriteAsync($"Failed to revoke device {entry.Name}: {DescribeExceptionForLog(ex)}");
            DesktopDialog.Show(
                InteractionWindow,
                $"未能移除设备「{entry.Name}」：{ex.Message}",
                "移除设备失败",
                MessageBoxButton.OK,
                MessageBoxImage.Warning);
        }
    }

    internal void ShowTrayFlyout()
    {
        if (SystemParameters.HighContrast)
        {
            OpenSuiteHome();
            return;
        }

        _trayFlyout ??= new TrayFlyoutWindow(this);
        _trayFlyout.ShowNearTray();
    }

    internal (string Title, bool Ready, bool Streaming, string SubStatus, bool InviteActive) GetTraySummary()
    {
        var ready = _snapshot?.IsReady == true;
        var streaming = _sunshineOverview is { HasActiveStreams: true, ActiveStreamCount: > 0 };
        var title = streaming
            ? "正在远程串流"
            : ready
                ? "此电脑已就绪"
                : _snapshot is null
                    ? "正在检查服务…"
                    : "有待处理项";
        var network = _snapshot?.Tailscale.State == Core.Models.ComponentState.Ready
            ? $"Tailscale · {_snapshot.TailscaleIp ?? "已连接"}"
            : "局域网与直连通道就绪";
        return (title, ready, streaming, network, _publishedInvite is not null);
    }

    internal async Task CopyOrStartInviteFromTrayAsync()
    {
        if (_publishedInvite is { } invite && _inviteSession is { } session)
        {
            await DesktopClipboard.CopyAsync(InteractionWindow, invite.Link, session.Token);
            return;
        }

        ShowFromTray();
        OverviewNavButton.IsChecked = true;
        Invite_Click(InviteButton, new RoutedEventArgs());
    }
}
