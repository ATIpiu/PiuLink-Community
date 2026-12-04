using System.Diagnostics;
using System.Security.Cryptography;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;
using PiuLink.Client.Core.Storage;
using PiuLink.Client.Core.Streaming;

namespace PiuLink.Mac;

public sealed class MainWindow : Window
{
    private readonly JsonHostRepository repository;
    private readonly CancellationTokenSource lifetime = new();
    private readonly StackPanel controls = new() { Spacing = 14 };
    private readonly ComboBox hosts = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ComboBox managedHosts = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ComboBox apps = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox name = new() { Watermark = "主机备注（可选）" };
    private readonly TextBox address = new() { Watermark = "Host 邀请链接、IP 或 Tailscale 地址" };
    private static string EngineName => OperatingSystem.IsLinux() ? "串流引擎" : "Moonlight";
    private readonly TextBox engine = new() { Text = DesktopPlatform.FindEngine(), Watermark = $"{EngineName}可执行文件路径" };
    private readonly TextBlock status = new() { TextWrapping = TextWrapping.Wrap, Text = "正在读取主机…" };
    private readonly TextBlock accessNotice = new() { IsVisible = false, TextWrapping = TextWrapping.Wrap };
    private readonly ComboBox resolution = Options("1920x1080", "1280x720", "2560x1440", "3840x2160");
    private readonly ComboBox fps = Options("60", "30", "120");
    private readonly ComboBox bitrate = Options("20000", "10000", "40000", "80000");
    private readonly ComboBox displayMode = LabeledOptions(("windowed", "窗口"), ("fullscreen", "全屏"), ("borderless", "无边框窗口"));
    private readonly ComboBox codec = LabeledOptions(("auto", "自动"), ("H.264", "H.264（兼容）"), ("HEVC", "HEVC"), ("AV1", "AV1"));
    private readonly ComboBox audioMode = LabeledOptions(("stereo", "立体声"), ("5.1-surround", "5.1 环绕声"), ("7.1-surround", "7.1 环绕声"));
    private readonly CheckBox hdr = new() { Content = "高动态范围画面（HDR）" };
    private readonly CheckBox vsync = new() { Content = "减少画面撕裂" };
    private readonly CheckBox framePacing = new() { Content = "减少画面抖动" };
    private readonly CheckBox desktopMouse = new() { Content = "为桌面操作优化鼠标" };
    private readonly CheckBox muteOnBlur = new() { Content = "切到其他窗口时静音" };
    private readonly CheckBox multipleGamepads = new() { Content = "允许多个手柄" };
    private readonly CheckBox audioOnHost = new() { Content = "两端同时播放声音" };
    private readonly ComboBox hostDisplay = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBlock displayHint = new() { Classes = { "hint" } };
    private readonly Button connect;
    private readonly Button refreshApps;
    private readonly Button pair;
    private readonly Button remove;
    private readonly Button disconnectInvite;
    private readonly Button saveSettings;
    private readonly Button refreshDisplays;

    private List<HostProfile> saved = [];
    private (Guid HostId, HostEndpoint Endpoint, string Permit, long Issued)? pendingPermit;
    private bool loaded;
    private bool busy;
    private bool closed;
    private LinuxFileSendWindow? fileWindow;
    private HostDisplayInventory? displayInventory;
    private int? configuredCustomPort;
    private readonly TextBox customPortInput = new() { Watermark = "48989", Width = 120 };
    private readonly CheckBox customPortToggle = new() { Content = "启用高级自定义连接端口（默认 48989）" };
    private RadioButton? homeNavButton;
    private RadioButton? devicesNavButton;
    private RadioButton? settingsNavButton;
    private RadioButton? supportNavButton;
    private sealed record DisplayChoice(string? Id, string Label)
    {
        public override string ToString() => Label;
    }
    private sealed record SettingChoice(string Value, string Label)
    {
        public override string ToString() => Label;
    }

    private static string CustomPortPath => Path.Combine(DesktopPlatform.Config, "custom-port.txt");

    private int? GetConfiguredCustomPort()
    {
        if (configuredCustomPort.HasValue) return configuredCustomPort;
        try
        {
            if (File.Exists(CustomPortPath) &&
                int.TryParse(File.ReadAllText(CustomPortPath).Trim(), out var port) &&
                port is >= LanHostDiscoveryService.MinCustomPort and <= LanHostDiscoveryService.MaxCustomPort)
            {
                configuredCustomPort = port;
                return port;
            }
        }
        catch { }
        return null;
    }

    private int GetConfiguredDefaultPort() => GetConfiguredCustomPort() ?? HostEndpoint.DefaultSunshineHttpPort;

    private void SaveConfiguredCustomPort(int? port)
    {
        if (port is int value && value is < LanHostDiscoveryService.MinCustomPort or > LanHostDiscoveryService.MaxCustomPort)
        {
            throw new ArgumentOutOfRangeException(nameof(port),
                $"自定义端口须在 {LanHostDiscoveryService.MinCustomPort} 到 {LanHostDiscoveryService.MaxCustomPort} 之间。");
        }
        Directory.CreateDirectory(DesktopPlatform.Config);
        if (port is int valid)
        {
            File.WriteAllText(CustomPortPath, $"{valid}\n");
            configuredCustomPort = valid;
        }
        else
        {
            if (File.Exists(CustomPortPath)) File.Delete(CustomPortPath);
            configuredCustomPort = null;
        }
    }

    public MainWindow() : this(new JsonHostRepository(Path.Combine(DesktopPlatform.Config, "hosts.json"))) { }

    internal MainWindow(JsonHostRepository repository)
    {
        this.repository = repository;
        Title = $"PiuLink · {DesktopPlatform.Name}"; Width = 980; Height = 720; MinWidth = 640; MinHeight = 500;
        var home = Page("远程控制", "选择已保存的电脑和应用，开始远程连接。");
        var devices = Page("我的设备", "添加主机、发现局域网设备或管理保存的记录。");
        var settings = Page("画面、声音与输入", "为所选电脑选择串流参数。");
        var support = Page("帮助与更新", $"PiuLink for {DesktopPlatform.Name} · {typeof(MainWindow).Assembly.GetName().Version?.ToString(3)} 预览版");
        var deviceControls = new StackPanel { Spacing = 14 };

        deviceControls.Children.Add(Card("添加电脑", Label("主机地址或邀请链接", address), Label("显示名称", name),
            Flow(Action("添加主机", () => AddHost(false), "resolve", primary: true),
                Action("用邀请链接打洞", () => AddHost(true), "p2p"))));
        remove = Action("移除所选主机", RemoveHost);
        disconnectInvite = Action("断开 P2P 连接", async () =>
        {
            await HostEndpoint.DisconnectInviteAsync(SelectedHost().InviteLink);
            status.Text = "P2P 连接已关闭。";
        });
        deviceControls.Children.Add(Card("设备管理", Label("已保存的电脑", managedHosts),
            Flow(Action("发现设备", DiscoverHosts), disconnectInvite, remove)));
        devices.Children.Add(deviceControls);

        connect = Action("开始串流", Stream, "stream", primary: true);
        refreshApps = Action("刷新应用", RefreshApps, "host");
        pair = Action("首次配对", Pair, "pair");
        var quickAddButton = new Button { Content = "新建连接 / 发现", MinHeight = 36 };
        quickAddButton.Click += (_, _) => { if (devicesNavButton != null) devicesNavButton.IsChecked = true; };
        var quickDiscoverButton = new Button { Content = "发现局域网电脑", MinHeight = 36 };
        quickDiscoverButton.Click += async (_, _) => await Run(DiscoverHosts);
        controls.Children.Add(Card("控制端 · 连接电脑", Label("电脑", hosts), Label("应用", apps),
            Flow(connect, refreshApps, pair, quickAddButton, quickDiscoverButton), accessNotice));

        var lanPreview = LocalLanAddressSummary();
        var hostSideStack = new StackPanel { Spacing = 10 };
        hostSideStack.Children.Add(new TextBlock
        {
            Text = $"本机地址：{lanPreview} · 默认端口 {HostEndpoint.DefaultSunshineHttpPort}",
            Classes = { "hint" }
        });
        if (OperatingSystem.IsLinux())
        {
            var fileButton = new Button { Content = "发送文件到手机或平板" };
            var fileHint = new TextBlock { Classes = { "hint" } };
            void CheckLocalHost()
            {
                fileButton.IsEnabled = File.Exists(LinuxFileSendWindow.HostTool);
                fileHint.Text = fileButton.IsEnabled ? "本机 Linux Host 已安装，可随时向配对设备发送文件或开启被控邀请。"
                    : "在本机安装 PiuLink Linux Host 后，可将当前电脑作为被控端共享并互传文件。";
            }
            fileButton.Click += (_, _) =>
            {
                if (fileWindow != null) { fileWindow.Activate(); return; }
                fileWindow = new LinuxFileSendWindow();
                fileWindow.Closed += (_, _) => fileWindow = null;
                fileWindow.Show(this);
            };
            CheckLocalHost();
            Activated += (_, _) => CheckLocalHost();
            hostSideStack.Children.Add(fileHint);
            hostSideStack.Children.Add(fileButton);
        }
        else
        {
            hostSideStack.Children.Add(new TextBlock
            {
                Classes = { "hint" },
                Text = "在被控电脑安装并打开 PiuLink Host 后，可生成二维码与 P2P 邀请链接，并开启公网直连或设置访问密码。"
            });
            var toSettings = new Button { Content = "配置高级连接端口" };
            toSettings.Click += (_, _) => { if (settingsNavButton != null) settingsNavButton.IsChecked = true; };
            hostSideStack.Children.Add(toSettings);
        }
        var hostSideCard = new Border { Classes = { "card" }, Child = new StackPanel
        {
            Spacing = 12,
            Children =
            {
                new TextBlock { Text = "被控端 · 邀请与被连接", FontSize = 18, FontWeight = FontWeight.SemiBold },
                hostSideStack
            }
        }};
        var homeSplit = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("1.1*,16,0.9*")
        };
        Grid.SetColumn(controls, 0);
        Grid.SetColumn(hostSideCard, 2);
        homeSplit.Children.Add(controls);
        homeSplit.Children.Add(hostSideCard);
        home.Children.Add(homeSplit);
        status.Classes.Add("hint");
        Avalonia.Automation.AutomationProperties.SetLiveSetting(status, Avalonia.Automation.AutomationLiveSetting.Polite);
        var updateButton = new Button { Content = "检查更新" };
        PiuLink.Updates.UpdateInfo? offeredUpdate = null;
        var chooseBase = new Button { Content = "选择旧安装包", IsVisible = false };
        string? previousInstaller = null;
        chooseBase.Click += async (_, _) => {
            chooseBase.IsEnabled = updateButton.IsEnabled = false;
            try
            {
                var files = await StorageProvider.OpenFilePickerAsync(new Avalonia.Platform.Storage.FilePickerOpenOptions {
                    Title = "选择以前下载的 PiuLink 安装包", AllowMultiple = false
                });
                if (!closed && files.Count == 1 && files[0].Path.IsFile) {
                    previousInstaller = files[0].Path.LocalPath;
                    status.Text = $"将复用 {System.IO.Path.GetFileName(previousInstaller)}。";
                }
            }
            catch (Exception error) { if (!closed) status.Text = "无法选择旧安装包：" + error.Message; }
            finally { chooseBase.IsEnabled = updateButton.IsEnabled = true; }
        };
        updateButton.Click += async (_, _) => {
            updateButton.IsEnabled = false;
            chooseBase.IsEnabled = false;
            try {
                var channel = PiuLink.Updates.ReleaseDownload.Channel(false);
                if (offeredUpdate == null) {
                    offeredUpdate = await PiuLink.Updates.ReleaseDownload.CheckAsync(channel);
                    status.Text = offeredUpdate == null ? "当前已是最新版本。" : $"发现 {offeredUpdate.Version} 版，可复用本机旧安装包。";
                } else {
                    var prepared = await PiuLink.Updates.ReleaseDownload.PrepareAsync(channel, offeredUpdate, previousInstaller);
                    string preparedVersion = offeredUpdate.Version;
                    offeredUpdate = null;
                    previousInstaller = null;
                    status.Text = $"已校验 {preparedVersion} 安装包，下载 {prepared.Downloaded / 1048576.0:F1} MiB，复用 {prepared.Reused / 1048576.0:F1} MiB。文件位于 {prepared.Path}";
                    try {
                        System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(
                            System.IO.Path.GetDirectoryName(prepared.Path)!) { UseShellExecute = true });
                    } catch (Exception launchError) when (launchError is System.ComponentModel.Win32Exception or InvalidOperationException) {
                        status.Text += " 请手动打开上述路径。";
                    }
                }
            } catch (Exception error) {
                offeredUpdate = null;
                status.Text = "更新未完成：" + error.Message;
            }
            finally {
                chooseBase.IsVisible = offeredUpdate != null;
                chooseBase.IsEnabled = true;
                updateButton.Content = offeredUpdate == null ? "检查更新" : "下载更新";
                updateButton.IsEnabled = true;
            }
        };
        var keyMappingsButton = new Button { Content = "键盘按键映射" };
        keyMappingsButton.Click += async (_, _) =>
        {
            try { await Engine().OpenKeyboardMappingsAsync(); }
            catch (Exception error) { status.Text = error.Message; }
        };
        support.Children.Add(Card("软件更新", Flow(updateButton, chooseBase)));

        var options = new StackPanel { Spacing = 12 };
        saveSettings = Action("保存到所选电脑", SaveStreamSettings, primary: true);
        refreshDisplays = Action("读取主机屏幕", RefreshDisplays, "host");
        options.Children.Add(Flow(Label("分辨率", resolution), Label("帧率", fps), Label("码率 kbps", bitrate)));
        options.Children.Add(Flow(Label("窗口模式", displayMode), Label("视频编解码器", codec)));
        options.Children.Add(Flow(hdr, vsync, framePacing));
        options.Children.Add(Label("声道", audioMode));
        options.Children.Add(Flow(audioOnHost, muteOnBlur));
        options.Children.Add(Flow(desktopMouse, multipleGamepads));
        options.Children.Add(Flow(keyMappingsButton));
        options.Children.Add(new TextBlock { Text = $"{EngineName}路径", FontWeight = FontWeight.SemiBold });
        options.Children.Add(new TextBlock { Classes = { "hint" }, Text = OperatingSystem.IsLinux()
            ? "整合版默认使用随包安装的接收引擎，也可填写其他兼容引擎的绝对路径。"
            : "可使用随包引擎或“应用程序”中的 Moonlight，也可指定可执行文件。" });
        options.Children.Add(engine);
        settings.Children.Add(Card("串流设置", options));

        var initialPort = GetConfiguredCustomPort();
        customPortToggle.IsChecked = initialPort.HasValue;
        customPortInput.Text = (initialPort ?? HostEndpoint.DefaultSunshineHttpPort).ToString();
        customPortInput.IsEnabled = initialPort.HasValue;
        var applyCustomPortButton = new Button { Content = "保存端口" };
        var portHint = new TextBlock
        {
            Classes = { "hint" },
            Text = initialPort is int activePort
                ? $"当前已启用自定义端口 {activePort}（未启用时默认 {HostEndpoint.DefaultSunshineHttpPort}）。"
                : $"一般无需修改。默认使用 PiuLink 专用端口 {HostEndpoint.DefaultSunshineHttpPort}。"
        };
        customPortToggle.IsCheckedChanged += (_, _) =>
        {
            bool on = customPortToggle.IsChecked == true;
            customPortInput.IsEnabled = on;
            if (!on)
            {
                SaveConfiguredCustomPort(null);
                customPortInput.Text = HostEndpoint.DefaultSunshineHttpPort.ToString();
                portHint.Text = $"已恢复默认端口 {HostEndpoint.DefaultSunshineHttpPort}。";
                status.Text = portHint.Text;
            }
        };
        applyCustomPortButton.Click += (_, _) =>
        {
            if (customPortToggle.IsChecked != true)
            {
                SaveConfiguredCustomPort(null);
                portHint.Text = $"已恢复默认端口 {HostEndpoint.DefaultSunshineHttpPort}。";
                status.Text = portHint.Text;
                return;
            }
            if (!int.TryParse(customPortInput.Text?.Trim(), out var parsed) ||
                parsed is < LanHostDiscoveryService.MinCustomPort or > LanHostDiscoveryService.MaxCustomPort)
            {
                portHint.Text = $"请输入 {LanHostDiscoveryService.MinCustomPort} 到 {LanHostDiscoveryService.MaxCustomPort} 之间的端口。";
                status.Text = portHint.Text;
                return;
            }
            SaveConfiguredCustomPort(parsed);
            portHint.Text = $"已保存自定义端口 {parsed}（扫描与裸 IP 连接优先使用此端口）。";
            status.Text = portHint.Text;
        };
        settings.Children.Add(Card("高级自定义连接端口", portHint, customPortToggle, Flow(customPortInput, applyCustomPortButton)));

        var displays = Card("主机屏幕", Label("连接时使用的屏幕", hostDisplay), displayHint, Flow(refreshDisplays));
        settings.Children.Add(displays);
        settings.Children.Add(Flow(saveSettings));
        support.Children.Add(Card("诊断", Action("查看日志", ShowLogs)));
        // Engine path and format controls must share the connection's busy state.
        controls.PropertyChanged += (_, change) =>
        {
            if (change.Property == IsEnabledProperty)
                options.IsEnabled = displays.IsEnabled = deviceControls.IsEnabled = controls.IsEnabled;
        };
        Content = Workspace(("远程控制", home), ("我的设备", devices), ("串流设置", settings), ("帮助与更新", support));

        hosts.SelectionChanged += (_, _) =>
        {
            managedHosts.SelectedIndex = hosts.SelectedIndex;
            accessNotice.IsVisible = false;
            apps.ItemsSource = null; apps.SelectedIndex = -1;
            var profile = hosts.SelectedIndex >= 0 && hosts.SelectedIndex < saved.Count ? SelectedHost().StreamSettings : null;
            ApplyStreamSettings(profile);
            displayInventory = null;
            SetDisplayChoices(hosts.SelectedIndex >= 0 ? SelectedHost().DisplayId : null);
            if (hosts.SelectedIndex >= 0 && hosts.SelectedIndex < saved.Count)
            {
                var host = SelectedHost();
                var recent = host.RecentApplications?.Where(n => !string.IsNullOrWhiteSpace(n) && !n.StartsWith('-'))
                    .Distinct(StringComparer.Ordinal).ToArray() ?? [];
                apps.ItemsSource = recent;
                apps.SelectedIndex = recent.Length > 0 ? 0 : -1;
                status.Text = recent.Length > 0 ? "已选中上次使用的应用，可直接开始串流。" : "刷新应用后即可连接。";
            }
            UpdateControls();
        };
        managedHosts.SelectionChanged += (_, _) =>
        {
            if (managedHosts.SelectedIndex >= 0) hosts.SelectedIndex = managedHosts.SelectedIndex;
        };
        apps.SelectionChanged += (_, _) => UpdateControls();
        Opened += async (_, _) => await Run(async () =>
        {
            await LocalLog.WriteAsync($"{DesktopPlatform.Name} client started");
            saved = (await repository.LoadAsync(lifetime.Token)).ToList();
            loaded = true; RenderHosts(saved.MaxBy(h => h.LastConnectedAt)?.Id);
            if (saved.Count == 0) status.Text = "添加主机后点击“首次配对”。已配对的主机可直接刷新应用。";
        });
        Closed += (_, _) => { closed = true; lifetime.Cancel(); };
        SetDisplayChoices(null);
        UpdateControls();
    }

    private static StackPanel Page(string title, string description) => new()
    {
        MaxWidth = 820, Margin = new Thickness(26, 24, 26, 20), Spacing = 16,
        Children = {
            new TextBlock { Text = title, Classes = { "page-title" } },
            new TextBlock { Text = description, Classes = { "hint" } }
        }
    };

    private Control Workspace(params (string Label, Control Page)[] pages)
    {
        var viewport = new ScrollViewer { Content = pages[0].Page };
        var panel = new Grid { ColumnDefinitions = new ColumnDefinitions("172,*"), RowDefinitions = new RowDefinitions("Auto,*,Auto") };
        var nav = new StackPanel { Spacing = 7 };
        nav.Children.Add(new TextBlock { Text = "PiuLink", Classes = { "brand" } });
        var sidebar = new Border { Classes = { "sidebar" }, Child = nav };
        Grid.SetRowSpan(sidebar, 3);
        panel.Children.Add(sidebar);
        for (var i = 0; i < pages.Length; i++)
        {
            var (label, page) = pages[i];
            var item = new RadioButton { Classes = { "route" }, Content = label, GroupName = "Workspace",
                IsChecked = ReferenceEquals(page, pages[0].Page) };
            item.IsCheckedChanged += (_, _) =>
            {
                if (item.IsChecked != true) return;
                viewport.Content = page;
                viewport.Offset = default;
            };
            nav.Children.Add(item);
            if (i == 0) homeNavButton = item;
            else if (i == 1) devicesNavButton = item;
            else if (i == 2) settingsNavButton = item;
            else if (i == 3) supportNavButton = item;
        }
        var headerNew = new Button { Content = "+ 新连接", MinHeight = 32, Padding = new Thickness(12, 4) };
        headerNew.Click += (_, _) => { if (devicesNavButton != null) devicesNavButton.IsChecked = true; };
        var splitMenu = new MenuFlyout();
        var clientItem = new MenuItem { Header = "客户端设置（画面与自定义端口）" };
        clientItem.Click += (_, _) => { if (settingsNavButton != null) settingsNavButton.IsChecked = true; };
        var hostItem = new MenuItem { Header = "被控端指引与设备入口" };
        hostItem.Click += (_, _) => { if (homeNavButton != null) homeNavButton.IsChecked = true; };
        splitMenu.Items.Add(clientItem);
        splitMenu.Items.Add(hostItem);
        var headerSettings = new Button { Content = "设置 ▾", MinHeight = 32, Padding = new Thickness(12, 4), Flyout = splitMenu };
        headerSettings.PointerEntered += (_, _) => splitMenu.ShowAt(headerSettings, true);
        var headerBar = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            HorizontalAlignment = HorizontalAlignment.Right,
            Spacing = 8,
            Margin = new Thickness(26, 12, 26, 0),
            Children = { headerNew, headerSettings }
        };
        Grid.SetColumn(headerBar, 1);
        Grid.SetRow(headerBar, 0);
        panel.Children.Add(headerBar);

        Grid.SetColumn(viewport, 1);
        Grid.SetRow(viewport, 1);
        panel.Children.Add(viewport);
        var footer = new Border { Classes = { "status" }, Child = new ScrollViewer { MaxHeight = 96, Content = status } };
        Grid.SetColumn(footer, 1);
        Grid.SetRow(footer, 2);
        panel.Children.Add(footer);
        return panel;
    }

    private static string LocalLanAddressSummary()
    {
        try
        {
            var ips = System.Net.NetworkInformation.NetworkInterface.GetAllNetworkInterfaces()
                .Where(n => n.OperationalStatus == System.Net.NetworkInformation.OperationalStatus.Up &&
                            n.NetworkInterfaceType != System.Net.NetworkInformation.NetworkInterfaceType.Loopback)
                .SelectMany(n => n.GetIPProperties().UnicastAddresses)
                .Select(a => a.Address)
                .Where(a => a.AddressFamily == System.Net.Sockets.AddressFamily.InterNetwork && !System.Net.IPAddress.IsLoopback(a))
                .Select(a => a.ToString())
                .Distinct()
                .ToArray();
            return ips.Length > 0 ? string.Join(" · ", ips) : "局域网待就绪";
        }
        catch { return "局域网待就绪"; }
    }

    private static Border Card(string title, params Control[] children)
    {
        var stack = new StackPanel { Spacing = 12 };
        stack.Children.Add(new TextBlock { Text = title, FontSize = 18, FontWeight = FontWeight.SemiBold });
        foreach (var child in children) stack.Children.Add(child);
        return new Border { Classes = { "card" }, Child = stack };
    }

    private static ComboBox Options(params string[] items)
    {
        var box = new ComboBox { MinWidth = 100 };
        foreach (var item in items) box.Items.Add(item);
        box.SelectedIndex = 0;
        return box;
    }
    private static void SelectOption(ComboBox box, string value)
    {
        var item = box.Items.FirstOrDefault(item => OptionValue(item) == value);
        if (item == null) box.Items.Add(item = value);
        box.SelectedItem = item;
    }
    private static ComboBox LabeledOptions(params (string Value, string Label)[] choices)
    {
        var box = new ComboBox { MinWidth = 100 };
        foreach (var choice in choices) box.Items.Add(new SettingChoice(choice.Value, choice.Label));
        box.SelectedIndex = 0;
        return box;
    }

    private static string? OptionValue(object? item) => item is SettingChoice option ? option.Value : item as string;
    private static WrapPanel Flow(params Control[] children)
    {
        var panel = new WrapPanel();
        foreach (var child in children)
        {
            child.Margin = new Thickness(0, 0, 8, 6);
            panel.Children.Add(child);
        }
        return panel;
    }

    private Task<bool> ConfirmPeer(bool pairing, string? compare = null)
    {
        var host = SelectedHost();
        var address = compare == null ? host.Address : $"请与主机首页核对设备标识 {compare}，一致后再继续。";
        var warning = pairing
            ? "反诈骗提醒：配对会保存设备关系。请通过熟悉的联系方式核对电脑主人，只与自己或认识的人配对。"
            : "反诈骗提醒：请核对目标电脑。有人以退款、贷款或办案为由要求远程操作时，请取消连接。";
        return ConfirmAsync(this, pairing ? "核对配对设备" : "核对本次连接",
            $"{host.Name}\n{address}\n\n{warning}", pairing ? "确认配对" : "连接此电脑");
    }

    private static StackPanel Label(string text, Control control)
    {
        var label = new TextBlock { Text = text };
        Avalonia.Automation.AutomationProperties.SetLabeledBy(control, label);
        return new StackPanel { Spacing = 6, Children = { label, control } };
    }
    private Button Action(string text, Func<Task> action, string? stage = null, bool primary = false)
    {
        var button = new Button { Content = text, MinHeight = 40 };
        if (primary) button.Classes.Add("connect");
        button.Click += async (_, _) => await Run(action, stage);
        return button;
    }
    private void UpdateControls()
    {
        controls.IsEnabled = loaded && !busy;
        bool selected = hosts.SelectedIndex >= 0;
        pair.IsEnabled = refreshApps.IsEnabled = remove.IsEnabled = refreshDisplays.IsEnabled = selected;
        saveSettings.IsEnabled = selected && loaded && !busy;
        disconnectInvite.IsEnabled = selected && SelectedHost().InviteLink != null;
        connect.IsEnabled = selected && apps.SelectedItem is string;
    }
    private async Task Run(Func<Task> action, string? stage = null)
    {
        if (busy || closed) return;
        busy = true; UpdateControls();
        try { await action(); }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
        catch (OperationCanceledException) when (!lifetime.IsCancellationRequested && !closed) { status.Text = "操作已取消或等待超时。"; }
        catch (Exception error) {
            if (stage != null) PiuLink.Diagnostics.DiagnosticUpload.ConnectionFailure(stage, error);
            await LocalLog.WriteAsync("Operation failed: " + error);
            if (!closed) {
                status.Text = "未完成：" + error.Message;
                if (error is PublicConnectionException) {
                    var dialog = new Window { Title = "跨网连接失败", Width = 440, SizeToContent = SizeToContent.Height,
                        CanResize = false, WindowStartupLocation = WindowStartupLocation.CenterOwner };
                    var close = new Button { Content = "关闭", IsDefault = true, IsCancel = true };
                    close.Click += (_, _) => dialog.Close();
                    dialog.Content = new StackPanel { Margin = new Thickness(22), Spacing = 14, Children = {
                        new TextBlock { Text = error.Message, TextWrapping = TextWrapping.Wrap }, close
                    }};
                    await dialog.ShowDialog(this);
                }
            }
        }
        finally { busy = false; if (!closed) UpdateControls(); }
    }
    private HostProfile SelectedHost() => hosts.SelectedIndex >= 0 && hosts.SelectedIndex < saved.Count
        ? saved[hosts.SelectedIndex] : throw new InvalidOperationException("请先选择主机。");
    private MoonlightQtCommandService Engine()
    {
        var path = engine.Text?.Trim();
        if (string.IsNullOrEmpty(path) || !Path.IsPathFullyQualified(path) || !File.Exists(path))
            throw new IOException($"找不到{EngineName}。请在「串流设置」中填写可执行文件的完整路径。");
        return new(path);
    }
    private void RenderHosts(Guid? selected = null)
    {
        var names = saved.Select(h => $"{h.Name} · {h.Address}").ToArray();
        hosts.ItemsSource = managedHosts.ItemsSource = names;
        hosts.SelectedIndex = selected.HasValue ? saved.FindIndex(h => h.Id == selected) : saved.Count > 0 ? 0 : -1;
        managedHosts.SelectedIndex = hosts.SelectedIndex;
        UpdateControls();
    }

    private async Task DiscoverHosts()
    {
        status.Text = "正在查找局域网中的电脑…";
        var found = await new LanHostDiscoveryService().DiscoverAsync(lifetime.Token, GetConfiguredCustomPort());
        var known = new HashSet<string>(saved.Select(host => host.Address), StringComparer.OrdinalIgnoreCase);
        var additions = found.Where(host => known.Add(host.Address))
            .Select(host => new HostProfile(Guid.NewGuid(), host.Name, host.Address, DateTimeOffset.UtcNow)).ToArray();
        if (additions.Length != 0)
        {
            var next = saved.Concat(additions).ToList();
            await repository.SaveAsync(next, lifetime.Token);
            saved = next;
            RenderHosts(additions[0].Id);
        }
        status.Text = found.Count == 0 ? "附近没有找到可连接的电脑。" :
            additions.Length == 0 ? "发现的电脑已在列表中。" : $"已发现并添加 {additions.Length} 台电脑。";
    }
    private async Task AddHost(bool useP2p)
    {
        var input = address.Text?.Trim() ?? "";
        if (PresentationInvite.Parse(input) is { } presentation)
        {
            bool opened;
            try { opened = await Launcher.LaunchUriAsync(presentation); }
            catch (Exception error) when (error is System.ComponentModel.Win32Exception or InvalidOperationException)
            {
                opened = false;
            }
            if (!opened) throw new IOException("无法打开浏览器。");
            address.Clear();
            status.Text = "已在浏览器打开远程演示。";
            return;
        }
        var invite = PiuLink.Rendezvous.HostInvite.Parse(input);
        if (useP2p && invite == null) throw new ArgumentException("请粘贴 Host 的完整邀请链接。");
        var endpoint = await HostEndpoint.ResolveAsync(input, token: lifetime.Token, useP2p: useP2p, defaultPort: GetConfiguredDefaultPort());
        var title = name.Text?.Trim();
        if (string.IsNullOrEmpty(title)) title = IsTunnelEndpoint(endpoint.Host) && invite != null ? $"Host {invite.HostId.ToString("N")[..8]}" : endpoint.Host;
        var existing = saved.FirstOrDefault(h => invite != null && h.InviteLink == invite.Link)
            ?? saved.FirstOrDefault(h => HostEndpoint.Parse(h.Address, GetConfiguredDefaultPort()).MoonlightTarget.Equals(endpoint.MoonlightTarget, StringComparison.OrdinalIgnoreCase) && (invite == null || h.InviteLink == null));
        if (existing != null && invite == null)
            throw new ArgumentException("该地址已经添加，请从列表选择主机。");
        var host = existing == null ? new HostProfile(Guid.NewGuid(), title, endpoint.MoonlightTarget, DateTimeOffset.UtcNow, InviteLink: invite?.Link)
            : existing with { Address = endpoint.MoonlightTarget, InviteLink = invite?.Link };
        var next = (existing == null ? saved.Append(host) : saved.Select(h => h.Id == host.Id ? host : h)).ToList();
        await repository.SaveAsync(next, lifetime.Token);
        saved = next; RenderHosts(host.Id); name.Text = ""; address.Text = "";
        status.Text = "主机已保存。首次使用请配对。";
    }
    private async Task RemoveHost()
    {
        var host = SelectedHost();
        if (!await ConfirmAsync(this, "移除电脑", $"移除「{host.Name}」在这台设备上的已保存记录？", "移除记录")) return;
        await HostEndpoint.DisconnectInviteAsync(host.InviteLink);
        var next = saved.Where(h => h.Id != host.Id).ToList();
        await repository.SaveAsync(next, lifetime.Token);
        saved = next; RenderHosts(); status.Text = "已移除本机的主机记录。";
    }

    private static async Task<bool> ConfirmAsync(Window owner, string title, string message, string action)
    {
        var dialog = new Window { Title = title, Width = 440, SizeToContent = SizeToContent.Height,
            CanResize = false, WindowStartupLocation = WindowStartupLocation.CenterOwner };
        var cancel = new Button { Content = "取消", IsCancel = true, IsDefault = true };
        var proceed = new Button { Content = action, Classes = { "connect" } };
        cancel.Click += (_, _) => dialog.Close(false);
        proceed.Click += (_, _) => dialog.Close(true);
        dialog.Opened += (_, _) => cancel.Focus();
        dialog.Content = new Border { Classes = { "dialog" }, Child = new StackPanel
        {
            Spacing = 16, Children =
            {
                new TextBlock { Text = title, Classes = { "dialog-title" } },
                new TextBlock { Text = message, Classes = { "hint" } },
                Flow(cancel, proceed),
            }
        }};
        return await dialog.ShowDialog<bool>(owner);
    }
    private async Task<(string? Password, bool Once)?> ChooseAccess(UnixAccessTarget target, string status)
    {
        var dialog = new Window
        {
            Title = "连接授权", SizeToContent = SizeToContent.Height, Width = 430, CanResize = false,
            WindowStartupLocation = WindowStartupLocation.CenterOwner
        };
        var password = new TextBox { PasswordChar = '●', MaxLength = 128, Watermark = "连接密码" };
        var submit = new Button { Content = "使用密码", IsEnabled = false, Classes = { "connect" } };
        var once = new Button { Content = "请求主机授权" };
        var cancel = new Button { Content = "取消", IsCancel = true };
        password.TextChanged += (_, _) => submit.IsEnabled = !string.IsNullOrEmpty(password.Text);
        submit.Click += (_, _) => dialog.Close(1);
        once.Click += (_, _) => dialog.Close(2);
        cancel.Click += (_, _) => dialog.Close(0);
        var prompt = status switch
        {
            "PasswordRejected" => "密码不正确，可重试或请求主机授权。",
            "ApprovalTimedOut" => "等待主机确认已超时。可输入连接密码继续，也可以再次请求主机授权。",
            "ApprovalInterrupted" => "未收到主机的授权回复。可输入连接密码继续，也可以再次请求主机授权。",
            _ => "输入连接密码，或请电脑主人授权。"
        };
        dialog.Content = new Border { Classes = { "dialog" }, Child = new StackPanel { Spacing = 14, Children =
        {
            new TextBlock { Text = $"{SelectedHost().Name} · {target.Fingerprint[..16]}", Classes = { "dialog-title" } },
            new TextBlock { Text = prompt,
                Classes = { "hint" } }, Label("连接密码", password), Flow(cancel, once, submit)
        }}};
        dialog.Opened += (_, _) => password.Focus();
        try
        {
            int choice = await dialog.ShowDialog<int>(this);
            return choice == 0 ? null : (choice == 1 ? password.Text : null, choice == 2);
        }
        finally { password.Text = ""; }
    }

    private async Task<string?> RequestPermit(HostEndpoint endpoint)
    {
        var host = SelectedHost();
        var prior = pendingPermit;
        pendingPermit = null;
        if (prior is { } p && p.HostId == host.Id && p.Endpoint == endpoint && Environment.TickCount64 - p.Issued < 25_000)
            return p.Permit;
        var target = await UnixAccessTarget.FindAsync(endpoint, host, Engine(), lifetime.Token);
        if (target == null) return null;
        if (target.CompareOnHost && !await ConfirmPeer(false, target.Fingerprint[..16]))
            throw new OperationCanceledException();
        status.Text = "正在向主机申请连接，请留意被控电脑上的确认窗口…";
        var result = await target.AuthorizeAsync(null, false, lifetime.Token);
        while (result.CanEnterPassword)
        {
            var decision = await ChooseAccess(target, result.Status);
            if (decision == null) throw new OperationCanceledException();
            status.Text = decision.Value.Once ? "正在等待电脑主人确认连接…" : "正在核验连接密码…";
            result = await target.AuthorizeAsync(decision.Value.Password, decision.Value.Once, lifetime.Token);
        }
        if (result.Status != "Authorized" || result.LaunchPermit == null)
            throw new IOException(result.Status == "Declined" ? "主机没有允许本次连接。" : "主机未授权此设备。");
        if (host.AccessHostKey != target.Fingerprint)
        {
            var next = saved.Select(h => h.Id == host.Id ? h with { AccessHostKey = target.Fingerprint } : h).ToList();
            await repository.SaveAsync(next, lifetime.Token);
            saved = next;
        }
        var method = result.Method switch { "trusted" => "信任设备免密", "once" => "主机仅允许本次", _ => "密码已验证" };
        accessNotice.Text = $"{host.Name} · {target.Fingerprint[..16]} · {method}。请勿向陌生人共享验证码。";
        accessNotice.IsVisible = true;
        return result.LaunchPermit;
    }

    private async Task Pair()
    {
        if (!await ConfirmPeer(true)) return;
        var endpoint = await ResolveSelectedAsync();
        var permit = await RequestPermit(endpoint);
        if (permit != null)
        {
            pendingPermit = (SelectedHost().Id, endpoint, permit, Environment.TickCount64);
            await RefreshApps();
            return;
        }
        var service = Engine();
        var pin = RandomNumberGenerator.GetInt32(10000).ToString("D4");
        status.Text = $"配对码 {pin}。在 Windows Host 的配对页输入，或在 Linux Host 执行 piulink-host pin。等待最多 120 秒…";
        var result = await service.PairAsync(endpoint, pin, TimeSpan.FromSeconds(120), lifetime.Token);
        if (!result.IsSuccess) throw new InvalidOperationException("配对失败，请确认主机地址和 PIN。" + result.StandardError);
        await RefreshApps();
    }
    private async Task RefreshApps()
    {
        var endpoint = await ResolveSelectedAsync();
        var selected = apps.SelectedItem as string;
        status.Text = "正在获取应用…";
        var result = await Engine().ListAppsAsync(endpoint, TimeSpan.FromSeconds(20), lifetime.Token);
        if (!result.IsSuccess) throw new InvalidOperationException("获取应用失败，请确认主机在线、已配对且网络可达。");
        var names = MoonlightProcessService.ParseAppList(result.StandardOutput);
        apps.ItemsSource = names;
        apps.SelectedItem = names.FirstOrDefault(n => n == selected) ?? names.FirstOrDefault();
        status.Text = names.Count > 0 ? "选择应用即可连接。" : "主机尚未发布应用，请在 Host 中检查应用设置。";
    }
    private async Task Stream()
    {
        if (!await ConfirmPeer(false)) return;
        var endpoint = await ResolveSelectedAsync();
        var app = apps.SelectedItem as string ?? throw new InvalidOperationException("请先刷新并选择应用。");
        var host = SelectedHost();
        var profile = ReadStreamSettings(host);
        if (string.IsNullOrWhiteSpace(app) || app.StartsWith("-", StringComparison.Ordinal))
            throw new ArgumentException("请选择有效的应用。");
        using var companion = new HostCompanionClient();
        string? permit = await RequestPermit(endpoint);
        var displayId = (hostDisplay.SelectedItem as DisplayChoice)?.Id;
        HostDisplay? display = null;
        if (displayId != null)
        {
            var currentDisplays = await companion.GetInventoryAsync(endpoint, lifetime.Token);
            display = HostCompanionClient.ResolveStreamDisplay(currentDisplays, displayId, profile);
        }
        bool prepared = permit != null || display != null;
        if (prepared) await companion.PrepareAsync(endpoint, display, profile, lifetime.Token, permit);
        Process launched;
        try { launched = Engine().LaunchExternalStream(endpoint, app, profile); }
        catch
        {
            if (prepared) await companion.AbortAsync(endpoint);
            throw;
        }
        using var process = launched;
        status.Text = $"正在启动 {EngineName}…";
        var exit = process.WaitForExitAsync(lifetime.Token);
        if (await Task.WhenAny(exit, Task.Delay(750, lifetime.Token)) == exit) {
            await exit;
            if (prepared) await companion.AbortAsync(endpoint);
            throw new IOException($"{EngineName} 启动后立即退出（{process.ExitCode}）。请检查引擎路径、配对和串流参数。");
        }
        status.Text = $"{EngineName} 正在运行。";
        var next = saved.Select(h => h.Id == host.Id ? h with {
            StreamSettings = profile, DisplayId = displayId, RecentApplications = [app],
            LastConnectedAt = DateTimeOffset.UtcNow, Address = endpoint.MoonlightTarget
        } : h).ToList();
        try { await repository.SaveAsync(next, lifetime.Token); saved = next; }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            status.Text = $"{EngineName} 正在运行。本次串流设置未能保存。";
            await LocalLog.WriteAsync("Could not save stream preferences: " + error.Message);
        }
        await exit;
        if (process.ExitCode != 0) PiuLink.Diagnostics.DiagnosticUpload.ConnectionFailure("ended", value:process.ExitCode);
        status.Text = process.ExitCode == 0 ? "串流已结束。" : "串流未正常结束，请检查主机和网络后重试。";
    }

    private async Task RefreshDisplays()
    {
        var endpoint = await ResolveSelectedAsync();
        status.Text = "正在读取主机屏幕…";
        using var companion = new HostCompanionClient();
        var selected = (hostDisplay.SelectedItem as DisplayChoice)?.Id;
        displayInventory = await companion.GetInventoryAsync(endpoint, lifetime.Token);
        SetDisplayChoices(selected);
        status.Text = $"已读取 {displayInventory.Displays.Length} 块屏幕。";
    }

    private void SetDisplayChoices(string? selected)
    {
        var choices = new List<DisplayChoice> { new(null, "主机自动选择") };
        if (displayInventory != null)
            choices.AddRange(displayInventory.Displays.Select(display => new DisplayChoice(display.DeviceId, display.Label)));
        if (!string.IsNullOrEmpty(selected) && !choices.Any(choice => string.Equals(choice.Id, selected, StringComparison.OrdinalIgnoreCase)))
            choices.Add(new DisplayChoice(selected, displayInventory == null ? "上次保存的屏幕" : "上次保存的屏幕已断开"));
        hostDisplay.ItemsSource = choices;
        hostDisplay.SelectedItem = choices.FirstOrDefault(choice => string.Equals(choice.Id, selected, StringComparison.OrdinalIgnoreCase)) ?? choices[0];
        hostDisplay.IsEnabled = displayInventory != null;
        displayHint.Text = displayInventory == null ? "配对后读取主机屏幕，再选择具体屏幕。" : "将使用所选屏幕建立下次连接。";
    }

    private void ApplyStreamSettings(StreamProfile? savedProfile)
    {
        var profile = savedProfile ?? StreamProfile.Default with { Resolution = "1920x1080", DisplayMode = "windowed" };
        SelectOption(resolution, profile.Resolution);
        SelectOption(fps, profile.FramesPerSecond.ToString());
        SelectOption(bitrate, profile.BitrateKbps.ToString());
        SelectOption(displayMode, profile.DisplayMode);
        SelectOption(codec, profile.VideoCodec);
        SelectOption(audioMode, profile.AudioConfiguration);
        hdr.IsChecked = profile.EnableHdr;
        vsync.IsChecked = profile.EnableVsync;
        framePacing.IsChecked = profile.FramePacing;
        desktopMouse.IsChecked = profile.DesktopMouseMode;
        audioOnHost.IsChecked = profile.PlayAudioOnHost;
        muteOnBlur.IsChecked = profile.MuteOnFocusLoss;
        multipleGamepads.IsChecked = profile.MultiController;
    }

    private StreamProfile ReadStreamSettings(HostProfile host)
    {
        var profile = (host.StreamSettings ?? StreamProfile.Default) with
        {
            Resolution = (string)resolution.SelectedItem!,
            FramesPerSecond = int.Parse((string)fps.SelectedItem!),
            BitrateKbps = int.Parse((string)bitrate.SelectedItem!),
            DisplayMode = OptionValue(displayMode.SelectedItem)!,
            VideoCodec = OptionValue(codec.SelectedItem)!,
            AudioConfiguration = OptionValue(audioMode.SelectedItem)!,
            EnableHdr = hdr.IsChecked == true,
            EnableVsync = vsync.IsChecked == true,
            FramePacing = framePacing.IsChecked == true,
            DesktopMouseMode = desktopMouse.IsChecked == true,
            PlayAudioOnHost = audioOnHost.IsChecked == true,
            MuteOnFocusLoss = muteOnBlur.IsChecked == true,
            MultiController = multipleGamepads.IsChecked == true
        };
        profile.Validate();
        return profile;
    }

    private async Task SaveStreamSettings()
    {
        var host = SelectedHost();
        var profile = ReadStreamSettings(host);
        var displayId = (hostDisplay.SelectedItem as DisplayChoice)?.Id;
        var next = saved.Select(item => item.Id == host.Id ? item with { StreamSettings = profile, DisplayId = displayId } : item).ToList();
        await repository.SaveAsync(next, lifetime.Token);
        saved = next;
        status.Text = $"已保存「{host.Name}」的串流设置，下次连接生效。";
    }

    private Task<HostEndpoint> ResolveSelectedAsync()
    {
        var host = SelectedHost();
        return HostEndpoint.ResolveAsync(host.InviteLink ?? host.Address, host.Address, lifetime.Token,
            useP2p: host.InviteLink != null && IsTunnelEndpoint(host.Address),
            defaultPort: GetConfiguredDefaultPort());
    }

    private static bool IsTunnelEndpoint(string address) =>
        System.Net.IPAddress.TryParse(address, out var ip) && System.Net.IPAddress.IsLoopback(ip);

    private Task ShowLogs()
    {
        var text = new TextBox
        {
            Text = string.IsNullOrWhiteSpace(LocalLog.ReadAll()) ? "暂时没有日志。" : LocalLog.ReadAll(),
            IsReadOnly = true,
            AcceptsReturn = true,
            TextWrapping = TextWrapping.NoWrap,
            FontFamily = FontFamily.Parse("Menlo, monospace")
        };
        var refresh = new Button { Content = "刷新" };
        refresh.Click += (_, _) => text.Text = LocalLog.ReadAll();
        var upload = new Button { Content = "上传连接与崩溃日志" };
        Window? window = null;
        upload.Click += async (_, _) => { if (window != null) await ShowDiagnosticUpload(window); };
        var clear = new Button { Content = "清空日志…" };
        clear.Click += async (_, _) =>
        {
            if (window == null || !await ConfirmAsync(window, "清空日志", "要删除这台设备上保存的 PiuLink 日志吗？", "清空日志")) return;
            try { LocalLog.Clear(); text.Text = "暂时没有日志。"; }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { text.Text = "无法清空日志：" + error.Message; }
        };
        window = new Window
        {
            Title = "PiuLink 日志", Width = 860, Height = 600,
            Content = new Grid
            {
                Margin = new Thickness(20), RowDefinitions = RowDefinitions.Parse("Auto,*"),
                Children =
                {
                    Flow(refresh, clear, upload),
                    text
                }
            }
        };
        Grid.SetRow(text, 1);
        window.Show(this);
        return Task.CompletedTask;
    }

    private static Task ShowDiagnosticUpload(Window owner)
    {
        var description = new TextBox
        {
            Watermark = "问题描述（可选）", MinHeight = 100, AcceptsReturn = true,
            TextWrapping = TextWrapping.Wrap, MaxLength = PiuLink.Diagnostics.DiagnosticUpload.MaxDescriptionLength
        };
        var status = new TextBlock { TextWrapping = TextWrapping.Wrap };
        var cancel = new Button { Content = "取消", IsCancel = true };
        var send = new Button { Content = "上传" };
        var dialog = new Window
        {
            Title = "上传诊断日志", Width = 520, SizeToContent = SizeToContent.Height,
            CanResize = false, WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new StackPanel
            {
                Margin = new Thickness(22), Spacing = 12, Children =
                {
                    new TextBlock { Text = "描述遇到的问题", FontSize = 22 },
                    new TextBlock
                    {
                        Text = "用了什么设备和功能？当时做了什么？遇到了什么？\n例如：Linux 笔记本打开 P2P 邀请，切换网络后提示连接超时。",
                        TextWrapping = TextWrapping.Wrap
                    },
                    description,
                    new TextBlock { Text = "描述随日志摘要发送。请勿填写密码、配对码或私人邀请链接。", TextWrapping = TextWrapping.Wrap },
                    status,
                    new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10, HorizontalAlignment = HorizontalAlignment.Right,
                        Children = { cancel, send } }
                }
            }
        };
        bool sending = false;
        dialog.Closing += (_, e) => e.Cancel = sending;
        cancel.Click += (_, _) => dialog.Close();
        send.Click += async (_, _) =>
        {
            sending = true;
            send.IsEnabled = cancel.IsEnabled = description.IsEnabled = false;
            status.Text = "上传中…";
            try
            {
                status.Text = "报告编号  " + await PiuLink.Diagnostics.DiagnosticUpload.SendAsync(description.Text);
                cancel.Content = "关闭";
                send.IsVisible = false;
            }
            catch (Exception error)
            {
                status.Text = "上传失败。" + error.Message;
                send.IsEnabled = description.IsEnabled = true;
            }
            finally
            {
                sending = false;
                cancel.IsEnabled = true;
            }
        };
        return dialog.ShowDialog(owner);
    }
}
