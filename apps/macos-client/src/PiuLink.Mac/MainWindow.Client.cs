using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private RadioButton? macDevicesRoute;
    private StackPanel? macClientRecent;

    private string MacClientIdleStatus() => hosts.SelectedIndex < 0 ? "尚未保存电脑。"
        : SelectedHost().AppAuthorizationRequired ? "请重新授权，然后刷新应用列表。"
        : apps.SelectedIndex >= 0 ? "已选择应用，可以启动串流。"
        : "首次连接请配对或向主机申请授权。已有配对可刷新应用列表。";

    private Control MacClientWorkspace((string Label, Control Page)[] pages)
    {
        var panel = new Grid { ColumnDefinitions = new ColumnDefinitions("206,*"), RowDefinitions = new RowDefinitions("*,Auto") };
        var viewport = new ScrollViewer
        {
            Content = pages[0].Page,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled
        };
        var footer = new Border
        {
            Classes = { "status", "client-footer" },
            Child = new ScrollViewer { MaxHeight = 96, Content = status }
        };
        var nav = new StackPanel { Spacing = 5 };
        nav.Children.Add(new TextBlock { Text = "PiuLink", Classes = { "brand" } });
        var discovery = Action("查找局域网设备", DiscoverHosts);
        discovery.Classes.Add("client-rail-action");
        controls.PropertyChanged += (_, change) =>
        {
            if (change.Property == IsEnabledProperty) discovery.IsEnabled = controls.IsEnabled;
        };
        var tools = new StackPanel { Spacing = 5, Children = { discovery } };
        hosts.PlaceholderText = "选择电脑";
        hosts.Classes.Add("client-device-picker");
        var devices = new StackPanel { Spacing = 8, Children =
        {
            new TextBlock { Text = "已保存的设备", Classes = { "client-label" } }, hosts
        } };
        var rail = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto"), RowSpacing = 20 };
        rail.Children.Add(nav);
        Grid.SetRow(devices, 1);
        rail.Children.Add(devices);
        Grid.SetRow(tools, 2);
        rail.Children.Add(tools);
        var sidebar = new Border { Classes = { "sidebar", "mac-sidebar" }, Child = rail };
        Grid.SetRowSpan(sidebar, 2);
        panel.Children.Add(sidebar);

        var hostWorkspace = new Grid
        {
            IsVisible = false,
            RowDefinitions = new RowDefinitions("Auto,*")
        };
        var returnButton = ClientButton("返回连接", () =>
        {
            nav.Children.OfType<RadioButton>().First().IsChecked = true;
        });
        var hostBar = new Border
        {
            Classes = { "client-mode-bar" },
            Child = new StackPanel
            {
                Orientation = Orientation.Horizontal, Spacing = 12,
                Children =
                {
                    returnButton,
                    new TextBlock { Text = "本机被控", VerticalAlignment = VerticalAlignment.Center }
                }
            }
        };
        var hostContent = new ContentControl
        {
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            VerticalContentAlignment = VerticalAlignment.Stretch
        };
        hostWorkspace.Children.Add(hostBar);
        Grid.SetRow(hostContent, 1);
        hostWorkspace.Children.Add(hostContent);
        Grid.SetColumn(hostWorkspace, 1);
        Grid.SetRowSpan(hostWorkspace, 2);
        panel.Children.Add(hostWorkspace);

        void SizeRail(double width) => panel.ColumnDefinitions[0].Width =
            new GridLength(hostWorkspace.IsVisible ? 0 : width < 780 ? 174 : 206);
        panel.SizeChanged += (_, change) => SizeRail(change.NewSize.Width);

        foreach (var (label, page) in pages)
        {
            var route = new RadioButton
            {
                Classes = { "route", "mac-route", "client-route" },
                Content = label,
                GroupName = "MacWorkspace",
                Tag = Geometry.Parse(label switch
                {
                    "连接" => "M1,2 H15 V11 H1 Z M5,14 H11 M8,11 V14",
                    "画面与输入" => "M2,4 H14 M2,8 H14 M2,12 H14 M6,2 V6 M10,6 V10 M5,10 V14",
                    "我的设备" => "M1,2 H11 V10 H1 Z M4,13 H8 M12,6 H15 V14 H12 Z",
                    HostRoute => "M2,2 H14 V11 H2 Z M5,14 H11 M8,11 V14 M6,6 H10 M8,4 V8",
                    _ => "M8,2 L14,5 V11 L8,14 L2,11 V5 Z M8,6 A2,2 0 1 0 8,10 A2,2 0 1 0 8,6"
                })
            };
            if (label == "我的设备") macDevicesRoute = route;
            if (label == HostRoute)
            {
                macHostRoute = route;
            }
            route.IsCheckedChanged += (_, _) =>
            {
                if (route.IsChecked != true) return;
                bool hostMode = label == HostRoute;
                hostContent.Content = hostMode ? page : null;
                hostWorkspace.IsVisible = hostMode;
                sidebar.IsVisible = viewport.IsVisible = footer.IsVisible = !hostMode;
                SizeRail(panel.Bounds.Width);
                if (!hostMode)
                {
                    viewport.Content = page;
                    viewport.Offset = default;
                    if (ReferenceEquals(page, pages[0].Page) && loaded && !busy)
                        status.Text = MacClientIdleStatus();
                }
                if (page.IsLoaded) _ = MacPageMotion.EnterAsync(page, lifetime.Token);
            };
            (label is HostRoute or "应用设置" ? tools : nav).Children.Add(route);
            if (ReferenceEquals(page, pages[0].Page)) route.IsChecked = true;
        }

        Grid.SetColumn(viewport, 1);
        panel.Children.Add(viewport);
        Grid.SetColumn(footer, 1);
        Grid.SetRow(footer, 1);
        panel.Children.Add(footer);
        return panel;
    }

    private Control CreateMacClientControls(Button sendFile, Button sendFolder)
    {
        var targetName = new TextBlock { Classes = { "client-target-name" } };
        var targetAddress = new SelectableTextBlock { Classes = { "client-target-address" } };
        var emptyHint = new TextBlock
        {
            Text = "查找局域网设备，或粘贴对方发来的连接码。",
            Classes = { "hint" }
        };
        var add = ClientButton("添加电脑", OpenMacAddDevice, primary: true);
        connect.Classes.Add("client-primary");
        pair.Content = "配对或授权";
        var primaryActions = Flow(connect, pair, sendFile, sendFolder);
        liveStreamModeButton.Click += async (_, _) => await OpenActiveStreamModeAsync();

        var local = ClientCard("本机被控",
            ClientIllustration("M1,3 H15 V12 H1 Z M5,15 H11 M8,12 V15 M4,7 H12 M8,5 V9"),
            new TextBlock { Classes = { "hint" }, Text = "在其他设备上用连接码或二维码连接这台 Mac。" },
            ClientButton("被控管理", () => { if (macHostRoute is { } route) route.IsChecked = true; }));
        var target = ClientCard("控制远端电脑", targetName, targetAddress, emptyHint, primaryActions, add, accessNotice);
        target.Classes.Add("client-target");

        macClientRecent = new StackPanel { Spacing = 5, IsVisible = false };

        var search = new TextBox { Watermark = "搜索应用", MaxLength = 128, Width = 150 };
        AutomationProperties.SetName(search, "搜索应用");
        var all = new RadioButton { Content = "全部", GroupName = "MacClientApps", IsChecked = true,
            Classes = { "route", "client-filter" } };
        var recent = new RadioButton { Content = "最近", GroupName = "MacClientApps",
            Classes = { "route", "client-filter" } };
        var appList = new ListBox { Classes = { "client-app-list" }, MaxHeight = 180 };
        AutomationProperties.SetName(appList, "远程应用");
        var appHint = new TextBlock { Classes = { "hint" } };
        var appStage = ClientCard("远程应用", Flow(all, recent, search, refreshApps), appList, appHint);

        bool updatingList = false;

        void RefreshAppList(bool chooseMatch = false)
        {
            if (updatingList) return;
            var selectedHost = hosts.SelectedIndex >= 0 && hosts.SelectedIndex < saved.Count ? saved[hosts.SelectedIndex] : null;
            var matches = apps.Items.OfType<string>()
                .Where(app => app.Contains(search.Text?.Trim() ?? "", StringComparison.OrdinalIgnoreCase) &&
                    (recent.IsChecked != true || selectedHost?.RecentApplications?.Contains(app, StringComparer.Ordinal) == true))
                .ToArray();
            updatingList = true;
            try
            {
                if (!appList.Items.OfType<string>().SequenceEqual(matches, StringComparer.Ordinal))
                    appList.ItemsSource = matches;
                if (chooseMatch && (apps.SelectedItem is not string current || !matches.Contains(current, StringComparer.Ordinal)))
                    apps.SelectedItem = matches.FirstOrDefault();
                appList.SelectedItem = apps.SelectedItem;
            }
            finally { updatingList = false; }
            appList.IsVisible = matches.Length != 0;
            appHint.IsVisible = matches.Length == 0;
            appHint.Text = selectedHost is null ? "添加电脑后可读取该电脑的应用。"
                : selectedHost.AppAuthorizationRequired || apps.Items.Count == 0 ? "配对或授权后，可刷新应用列表。"
                : "没有符合此筛选的应用。";
        }

        void RefreshTarget()
        {
            var selectedHost = hosts.SelectedIndex >= 0 && hosts.SelectedIndex < saved.Count ? saved[hosts.SelectedIndex] : null;
            bool hasHost = selectedHost is not null;
            bool hasApp = apps.SelectedIndex >= 0;
            targetName.Text = selectedHost?.Name ?? "添加一台电脑";
            targetAddress.Text = selectedHost?.Address;
            targetAddress.IsVisible = primaryActions.IsVisible = hasHost;
            connect.IsVisible = hasApp;
            pair.Classes.Set("connect", !hasApp);
            pair.Classes.Set("client-primary", !hasApp);
            emptyHint.IsVisible = add.IsVisible = !hasHost;
            RefreshAppList();
        }

        hosts.SelectionChanged += (_, _) => RefreshTarget();
        apps.SelectionChanged += (_, _) => RefreshTarget();
        apps.PropertyChanged += (_, change) =>
        {
            if (change.Property == ItemsControl.ItemsSourceProperty) RefreshAppList();
        };
        search.TextChanged += (_, _) => RefreshAppList(chooseMatch: true);
        all.IsCheckedChanged += (_, _) => { if (all.IsChecked == true) RefreshAppList(chooseMatch: true); };
        recent.IsCheckedChanged += (_, _) => { if (recent.IsChecked == true) RefreshAppList(chooseMatch: true); };
        appList.SelectionChanged += (_, _) =>
        {
            if (!updatingList && appList.SelectedItem is string application) apps.SelectedItem = application;
        };
        RefreshTarget();

        return new MacBentoPanel([macClientRecent, appStage], twoColumnWidth: 560, leftRatio: 0.41)
        {
            Children = { local, target, macClientRecent, appStage }
        };
    }

    private Control CreateMacClientSettings(Button keyMappings, Control displays)
    {
        var format = ClientCard("分辨率与高刷档位", Label("分辨率", resolution),
            ClientPresets(resolution, ("720p", "1280x720"), ("1080p", "1920x1080"), ("1440p", "2560x1440"), ("4K", "3840x2160")),
            Label("帧率", fps), ClientPresets(fps, ("30", "30"), ("60", "60"), ("90", "90"), ("120", "120")));
        var encoding = ClientCard("编码与码率", Label("视频编码", codec), Label("码率模式", bitrateMode), Label("码率 Kbps", bitrate));
        var output = ClientCard("窗口与声音", Label("窗口模式", displayMode), Label("声道", audioMode), keyMappings);
        var toggles = new WrapPanel { Orientation = Orientation.Horizontal };
        foreach (var toggle in new[] { hdr, yuv444, vsync, framePacing, audioOnHost, muteOnBlur, desktopMouse, multipleGamepads, macClipboard })
        {
            toggle.Classes.Add("client-toggle");
            toggles.Children.Add(toggle);
        }
        var features = ClientCard("串流功能", toggles);
        var advanced = new Expander
        {
            Header = "高级接收器设置",
            HorizontalAlignment = HorizontalAlignment.Stretch,
            Content = new StackPanel
            {
                Spacing = 10,
                Children =
                {
                    sharedRustReceiver,
                    new TextBlock { Classes = { "hint" }, Text = "已验证的 PiuLink 局域网连接优先使用共享 Rust，支持 H.264 或 HEVC SDR 和立体声。" },
                    Label($"{EngineName}路径", engine)
                }
            }
        };
        displays.Classes.Add("client-card");
        return new MacBentoPanel([features, advanced], twoColumnWidth: 560)
        {
            Children = { format, encoding, displays, output, features, advanced }
        };
    }

    private static WrapPanel ClientPresets(ComboBox target, params (string Label, string Value)[] presets)
    {
        var row = new WrapPanel();
        foreach (var (label, value) in presets)
        {
            var chip = ClientButton(label, () => SelectOption(target, value));
            chip.Classes.Add("client-chip");
            void Update() => chip.Classes.Set("selected", OptionValue(target.SelectedItem) == value);
            target.SelectionChanged += (_, _) => Update();
            Update();
            row.Children.Add(chip);
        }
        return row;
    }

    private void OpenMacAddDevice()
    {
        if (macDevicesRoute is null) return;
        macDevicesRoute.IsChecked = true;
        Dispatcher.UIThread.Post(() =>
        {
            address.BringIntoView();
            address.Focus();
        });
    }

    private void RefreshMacClientRecent()
    {
        if (macClientRecent is null) return;
        var recent = saved.Where(host => host.LastConnectedAt.HasValue)
            .OrderByDescending(host => host.LastConnectedAt).Take(3).ToArray();
        macClientRecent.IsVisible = recent.Length != 0;
        macClientRecent.Children.Clear();
        if (recent.Length == 0) return;
        macClientRecent.Children.Add(new TextBlock { Text = "最近连接", Classes = { "client-label" } });
        var row = new WrapPanel();
        foreach (var host in recent)
        {
            var choice = ClientButton(host.Name, () => hosts.SelectedIndex = saved.FindIndex(item => item.Id == host.Id));
            choice.Classes.Add("client-chip");
            ToolTip.SetTip(choice, host.Address);
            row.Children.Add(choice);
        }
        macClientRecent.Children.Add(row);
    }

    private void ShowMacClientHistory()
    {
        var list = new StackPanel { Spacing = 8 };
        var recent = saved.Where(host => host.LastConnectedAt.HasValue)
            .OrderByDescending(host => host.LastConnectedAt).ToArray();
        if (recent.Length == 0)
            list.Children.Add(new TextBlock { Classes = { "hint" }, Text = "还没有连接记录。" });
        foreach (var host in recent)
        {
            list.Children.Add(new TextBlock
            {
                Text = $"{host.Name} · {host.LastConnectedAt!.Value.LocalDateTime:g}",
                TextWrapping = TextWrapping.Wrap
            });
        }
        var dialog = new Window
        {
            Title = "连接历史", Width = 440, MaxHeight = 520, SizeToContent = SizeToContent.Height,
            CanResize = false, WindowStartupLocation = WindowStartupLocation.CenterOwner
        };
        var close = ClientButton("关闭", () => dialog.Close());
        close.IsCancel = true;
        dialog.Content = new Border
        {
            Classes = { "dialog" },
            Child = new StackPanel
            {
                Spacing = 16,
                Children =
                {
                    new TextBlock { Text = "每台电脑的最近一次连接", Classes = { "dialog-title" } },
                    new ScrollViewer { Content = list, MaxHeight = 360 },
                    close
                }
            }
        };
        _ = dialog.ShowDialog(this);
    }

    private static void SetClientPageHeader(StackPanel page, params Control[] actions)
    {
        var heading = (TextBlock)page.Children[0];
        page.Children.RemoveAt(0);
        heading.Margin = new Thickness(0, 0, 18, 2);
        var header = new WrapPanel { VerticalAlignment = VerticalAlignment.Center };
        header.Children.Add(heading);
        foreach (var action in actions)
        {
            action.Margin = new Thickness(0, 0, 8, 4);
            header.Children.Add(action);
        }
        page.Children.Insert(0, header);
    }

    private static Button ClientButton(string title, Action run, bool primary = false)
    {
        var button = new Button { Content = title };
        if (primary) button.Classes.AddRange(["connect", "client-primary"]);
        button.Click += (_, _) => run();
        return button;
    }

    private static Border ClientCard(string title, params Control[] children)
    {
        var card = Card(title, children);
        card.Classes.Add("client-card");
        return card;
    }

    private static Control ClientIllustration(string path) => new Border
    {
        Classes = { "client-illustration" },
        Child = new Avalonia.Controls.Shapes.Path
        {
            Data = Geometry.Parse(path), Stroke = Brush.Parse("#F4F4F6"), StrokeThickness = 0.9,
            Stretch = Stretch.Uniform, Width = 24, Height = 24
        }
    };
}
