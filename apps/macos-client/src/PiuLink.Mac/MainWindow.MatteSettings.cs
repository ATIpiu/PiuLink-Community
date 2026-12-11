using System.Text.Json;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private sealed record MacAppearance(bool Transparent, bool ReducedMotion, string Theme = "light");
    private MacAppearance appearance = new(true, false, "light");

    private static string NormalizeMacTheme(string? raw) => raw?.Trim().ToLowerInvariant() switch
    {
        "dark" => "dark",
        "system" => "system",
        _ => "light",
    };
    private MacMatteWallpaper? macWallpaper;
    private ComboBox? macThemeSelector;
    private ToggleSwitch? macGlassSwitch;
    private ToggleSwitch? macMotionSwitch;
    private Action? refreshMacSettingsSummary;
    private string AppearancePath => Path.Combine(Path.GetDirectoryName(repository.FilePath)!, "matte-appearance.json");

    private void ReadMacAppearance()
    {
        try
        {
            if (File.Exists(AppearancePath))
            {
                var loaded = JsonSerializer.Deserialize<MacAppearance>(File.ReadAllText(AppearancePath));
                if (loaded != null) appearance = loaded with { Theme = NormalizeMacTheme(loaded.Theme) };
            }
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or JsonException)
        {
            _ = LocalLog.WriteAsync("Could not load the Mac appearance preference.");
        }
        ApplyMacAppearance();
    }

    private void ApplyMacAppearance()
    {
        bool solid = !appearance.Transparent || MacPageMotion.ReduceTransparency();
        Classes.Set("matte-solid", solid);
        if (macWallpaper != null) macWallpaper.IsVisible = !solid;
        Classes.Set("matte-reduced-motion", appearance.ReducedMotion);
        if (macThemeSelector != null) SelectOption(macThemeSelector, NormalizeMacTheme(appearance.Theme));
        if (macGlassSwitch != null && macGlassSwitch.IsChecked != appearance.Transparent) macGlassSwitch.IsChecked = appearance.Transparent;
        if (macMotionSwitch != null && macMotionSwitch.IsChecked != appearance.ReducedMotion) macMotionSwitch.IsChecked = appearance.ReducedMotion;
        SyncMacThemeVariant();
        refreshMacSettingsSummary?.Invoke();
        RefreshWebMatte();
    }

    private void SaveMacAppearance(MacAppearance updated)
    {
        appearance = updated;
        ApplyMacAppearance();
        var path = AppearancePath;
        var temporary = path + "-" + Guid.NewGuid().ToString("N");
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(temporary, JsonSerializer.Serialize(appearance));
            File.Move(temporary, path, overwrite: true);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            _ = LocalLog.WriteAsync("Could not save the Mac appearance preference.");
            status.Text = "外观设置未能保存。";
        }
        finally
        {
            try { File.Delete(temporary); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
        }
    }

    private Control CreateMacApplicationSettings(Control diagnostics, Control updates)
    {
        var themeSelector = LabeledOptions(("light", "浅色"), ("dark", "深色"), ("system", "跟随系统"));
        macThemeSelector = themeSelector;
        SelectOption(themeSelector, NormalizeMacTheme(appearance.Theme));
        themeSelector.SelectionChanged += (_, _) =>
        {
            var nextTheme = NormalizeMacTheme(OptionValue(themeSelector.SelectedItem));
            if (nextTheme != NormalizeMacTheme(appearance.Theme))
                SaveMacAppearance(appearance with { Theme = nextTheme });
        };
        var themeRow = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 12,
            Children =
            {
                new TextBlock { Text = "界面主题", VerticalAlignment = VerticalAlignment.Center },
                themeSelector,
            },
        };
        var glass = new ToggleSwitch
        {
            Content = "雾面玻璃透明效果", IsChecked = appearance.Transparent
        };
        var motion = new ToggleSwitch
        {
            Content = "减少动态效果", IsChecked = appearance.ReducedMotion
        };
        macGlassSwitch = glass;
        macMotionSwitch = motion;
        glass.IsCheckedChanged += (_, _) =>
        {
            var updated = appearance with { Transparent = glass.IsChecked == true };
            if (updated != appearance) SaveMacAppearance(updated);
        };
        motion.IsCheckedChanged += (_, _) =>
        {
            var updated = appearance with { ReducedMotion = motion.IsChecked == true };
            if (updated != appearance) SaveMacAppearance(updated);
        };

        TextBlock SummaryValue() => new() { TextWrapping = TextWrapping.Wrap, VerticalAlignment = VerticalAlignment.Center };
        var summaryDevice = SummaryValue();
        var summaryVideo = SummaryValue();
        var summaryAudioInput = SummaryValue();
        var summaryOffice = SummaryValue();
        var summaryAppearance = SummaryValue();

        static Grid SummaryRow(string labelText, TextBlock valueBlock)
        {
            var row = new Grid
            {
                ColumnDefinitions = new ColumnDefinitions("104,*"),
                ColumnSpacing = 12,
                Margin = new Thickness(0, 2),
            };
            var label = new TextBlock
            {
                Text = labelText,
                Classes = { "client-label" },
                VerticalAlignment = VerticalAlignment.Top,
                Margin = new Thickness(0, 1, 0, 0),
            };
            row.Children.Add(label);
            Grid.SetColumn(valueBlock, 1);
            row.Children.Add(valueBlock);
            return row;
        }

        void UpdateSettingsSummary()
        {
            var host = hosts.SelectedIndex >= 0 && hosts.SelectedIndex < saved.Count ? saved[hosts.SelectedIndex] : null;
            var profile = host?.StreamSettings ?? StreamProfile.Default;
            var extras = ReadWebStreamExtras(host?.Id);

            summaryDevice.Text = host != null
                ? $"{host.DisplayName}（{host.Address}）"
                : "尚未选择设备（当前展示默认串流配置）";

            var bitrateModeText = !profile.AutoBitrate ? "固定" : profile.AutoBitratePreference switch
            {
                "quality" => "自动 · 画质优先",
                "stable" => "自动 · 稳定优先",
                _ => "自动 · 均衡",
            };
            var codecText = profile.VideoCodec switch
            {
                "auto" => "自动编码",
                "H.264" => "H.264",
                _ => profile.VideoCodec,
            };
            var colorRangeText = profile.ColorRange switch
            {
                "full" => "完整色彩",
                "limited" => "受限色彩",
                _ => "自动色彩",
            };
            var videoExtras = new List<string> { colorRangeText };
            if (profile.EnableHdr) videoExtras.Add("HDR");
            if (profile.EnableYuv444) videoExtras.Add("4:4:4");
            if (profile.DisplayScalePercent > 0) videoExtras.Add($"缩放 {profile.DisplayScalePercent}%");
            if (profile.ContentAdaptive) videoExtras.Add("内容自适应");
            if (profile.HoldQualityOnLoss) videoExtras.Add("丢包保画质");
            summaryVideo.Text = $"{profile.Resolution} · {profile.FramesPerSecond} FPS · {profile.BitrateKbps / 1000} Mbps（{bitrateModeText}）· {codecText} · {string.Join(" · ", videoExtras)}";

            var displayModeText = profile.DisplayMode switch
            {
                "fullscreen" => "全屏",
                "borderless" => "无边框窗口",
                _ => "窗口",
            };
            var audioText = profile.AudioConfiguration switch
            {
                "5.1-surround" => "5.1 环绕声",
                "7.1-surround" => "7.1 环绕声",
                _ => "立体声",
            };
            var sysKeysText = profile.CaptureSystemKeys switch
            {
                "never" => "不捕获系统热键",
                "always" => "始终捕获系统热键",
                _ => "仅全屏捕获系统热键",
            };
            var inputParts = new List<string> { displayModeText, audioText, sysKeysText };
            if (profile.DesktopMouseMode) inputParts.Add("桌面鼠标");
            inputParts.Add($"手柄死区 {profile.GamepadDeadzonePercent}%");
            if (profile.BackgroundGamepad) inputParts.Add("后台手柄");
            if (profile.SwapGamepadFaceButtons) inputParts.Add("交换手柄键位");
            if (extras.AutoMicrophoneOnDemand) inputParts.Add("按需麦克风");
            summaryAudioInput.Text = string.Join(" · ", inputParts);

            bool clipboardOn = OperatingSystem.IsMacOS() ? profile.MacClipboardOptIn : profile.ShareClipboard;
            var officeParts = new List<string>
            {
                clipboardOn ? "剪贴板同步已开" : "剪贴板同步已关",
                extras.ClipboardPrivacyFilter ? "隐私保护已开" : "隐私保护已关",
                extras.VirtualFileDrag ? "虚拟文件拖拽已开" : "虚拟文件拖拽已关",
            };
            if (profile.GatherWindows) officeParts.Add("自动归集窗口");
            summaryOffice.Text = string.Join(" · ", officeParts);

            var themeText = NormalizeMacTheme(appearance.Theme) switch
            {
                "dark" => "深色主题",
                "system" => "跟随系统主题",
                _ => "浅色主题",
            };
            var customPort = ConfiguredCustomPort();
            var portText = customPort.HasValue
                ? $"自定义发现端口 {customPort.Value}（默认 {HostEndpoint.DefaultSunshineHttpPort}）"
                : $"默认连接端口 {HostEndpoint.DefaultSunshineHttpPort}";
            summaryAppearance.Text = $"{themeText} · {(appearance.Transparent ? "雾面透明" : "实色底板")}" +
                $"{(appearance.ReducedMotion ? " · 减少动效" : "")} · {portText}";
        }

        refreshMacSettingsSummary = UpdateSettingsSummary;
        hosts.SelectionChanged += (_, _) => UpdateSettingsSummary();
        UpdateSettingsSummary();

        var summaryPanel = new StackPanel
        {
            Spacing = 6,
            Children =
            {
                SummaryRow("当前设备", summaryDevice),
                SummaryRow("画面与编码", summaryVideo),
                SummaryRow("窗口与输入", summaryAudioInput),
                SummaryRow("办公与剪贴板", summaryOffice),
                SummaryRow("外观与端口", summaryAppearance),
            },
        };

        var stream = ClientButton("进入画面与输入", () => macClientRoutes["画面与输入"].IsChecked = true, primary: true);
        var devices = ClientButton("管理已保存设备", () => macClientRoutes["我的设备"].IsChecked = true);
        devices.Classes.Add("client-secondary");
        var keyMappings = ClientButton("键盘按键映射", () => _ = OpenKeyMappingsAsync());
        keyMappings.Classes.Add("client-secondary");
        var quickNavControls = new List<Control> { stream, devices, keyMappings };
        if (!IsAppStoreBuild)
        {
            var hostSettingsBtn = ClientButton("本机被控设置", () =>
            {
                if (macHostRoute is { } route) route.IsChecked = true;
            });
            hostSettingsBtn.Classes.Add("client-secondary");
            quickNavControls.Add(hostSettingsBtn);
        }

        var open = ClientButton("关于 PiuLink", ShowCommunityAbout, primary: true);
        var community = new StackPanel { Spacing = 12, Children = { CreateCommunityStrip(), open } };
        var streamOverview = new StackPanel
        {
            Spacing = 12,
            Children =
            {
                ClientCard("当前串流与办公配置概览", summaryPanel),
                ClientCard("快速跳转", Flow(quickNavControls.ToArray())),
            },
        };
        var tabs = new TabControl
        {
            Classes = { "matte-settings" },
            TabStripPlacement = Dock.Top,
            Items =
            {
                new TabItem { Header = "串流", Content = streamOverview },
                new TabItem { Header = "外观", Content = ClientCard("主题与雾面动效", themeRow, glass, motion) },
                new TabItem { Header = "诊断", Content = diagnostics },
            }
        };
        tabs.SelectionChanged += (_, _) => UpdateSettingsSummary();
        if (!IsAppStoreBuild) tabs.Items.Add(new TabItem { Header = "更新", Content = updates });
        tabs.Items.Add(new TabItem { Header = "社区", Content = ClientCard("开源与交流", community) });
        return tabs;
    }
}
