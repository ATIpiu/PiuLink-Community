using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Controls.Templates;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private RadioButton? macDevicesRoute;
    private Action? returnToClientConnection;
    private readonly TextBlock localHostStatus = new() { Classes = { "connection-card-status" } };
    private readonly Border localHostIndicator = new() { Width = 7, Height = 7, CornerRadius = new CornerRadius(4),
        VerticalAlignment = VerticalAlignment.Center };

    private string MacClientIdleStatus() => hosts.SelectedIndex < 0 ? "尚未保存电脑。"
        : SelectedHost().AppAuthorizationRequired ? "请重新授权，然后刷新应用列表。"
        : apps.SelectedIndex >= 0 ? "已选择应用，可以启动串流。"
        : "首次连接请配对或向主机申请授权。已有配对可刷新应用列表。";

    private Control MacClientWorkspace((string Label, Control Page)[] pages)
    {
        var panel = new Grid { ColumnDefinitions = new ColumnDefinitions("196,*"), RowDefinitions = new RowDefinitions("*,Auto") };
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
        var nav = new StackPanel { Spacing = 4, Children = { WorkspaceBrand("远程访问") } };
        var tools = new StackPanel { Spacing = 3 };
        hosts.PlaceholderText = "选择电脑";
        hosts.Classes.Add("client-device-picker");
        hosts.ItemTemplate = new FuncDataTemplate<string>((name, _) =>
        {
            var label = new TextBlock { Text = name, TextTrimming = TextTrimming.CharacterEllipsis };
            ToolTip.SetTip(label, name);
            return label;
        });
        var devices = new StackPanel { Spacing = 8, IsVisible = false, Children =
        {
            new TextBlock { Text = "已保存的设备", Classes = { "client-label" }, Margin = new Thickness(8, 0) }, hosts
        } };
        hosts.SelectionChanged += (_, _) => devices.IsVisible = hosts.SelectedIndex >= 0;
        var rail = new Grid { RowDefinitions = new RowDefinitions("Auto,*,Auto"), RowSpacing = 20 };
        rail.Children.Add(nav);
        Grid.SetRow(devices, 1);
        rail.Children.Add(devices);
        Grid.SetRow(tools, 2);
        rail.Children.Add(tools);
        var sidebar = new Border { Classes = { "sidebar", "mac-sidebar" }, Child = rail };
        Grid.SetRowSpan(sidebar, 2);
        panel.Children.Add(sidebar);

        returnToClientConnection = () =>
        {
            nav.Children.OfType<RadioButton>().First().IsChecked = true;
        };
        var hostContent = new ContentControl
        {
            IsVisible = false,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            VerticalContentAlignment = VerticalAlignment.Stretch
        };
        Grid.SetColumn(hostContent, 1);
        Grid.SetRowSpan(hostContent, 2);
        panel.Children.Add(hostContent);

        void SizeRail(double width) => panel.ColumnDefinitions[0].Width =
            new GridLength(hostContent.IsVisible ? 0 : width < 780 ? 166 : 184);
        panel.SizeChanged += (_, change) => SizeRail(change.NewSize.Width);

        foreach (var (label, page) in pages)
        {
            if (label != HostRoute) page.Classes.Add("mac-workspace-page");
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
                hostContent.IsVisible = hostMode;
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
            if (label == HostRoute) nav.Children.Add(new Border
            {
                Height = 1, Background = HostDivider, Margin = new Thickness(8, 6)
            });
            (label == "应用设置" ? tools : nav).Children.Add(route);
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
        var targetIdentity = new StackPanel { Spacing = 5, Children = { targetName, targetAddress } };
        var emptyHint = new TextBlock
        {
            Text = "查找同一网络中的电脑，或手动输入对方的地址或邀请链接。",
            Classes = { "hint" }
        };
        var add = ClientButton("添加电脑", OpenMacAddDevice, primary: true);
        var discover = Action("查找局域网设备", DiscoverHosts);
        discover.Classes.Add("client-secondary");
        var emptyActions = Flow(add, discover);
        connect.Classes.Add("client-primary");
        pair.Content = "配对或授权";
        pair.Classes.Add("client-secondary");
        var primaryActions = Flow(connect, pair);
        sendFile.Content = "发送文件";
        sendFile.Classes.Add("client-secondary");
        sendFolder.Classes.Add("client-secondary");
        var transfers = Flow(sendFile, sendFolder);
        var transferTray = new Border { Classes = { "client-file-actions" }, Child = transfers };
        liveStreamModeButton.Click += async (_, _) => await OpenActiveStreamModeAsync();

        var target = ConnectionCard("远程电脑", "M1,2 H15 V11 H1 Z M5,14 H11 M8,11 V14",
            targetIdentity, emptyHint, primaryActions, emptyActions, accessNotice);
        target.Classes.Add("client-target");

        var manageHost = ClientButton("管理本机被控", () =>
        {
            if (macHostRoute is { } route) route.IsChecked = true;
        });
        var local = ConnectionCard("本机被控", "M2,2 H14 V11 H2 Z M5,14 H11 M8,11 V14 M6,6 H10 M8,4 V8",
            new StackPanel { Spacing = 5, Children =
            {
                new TextBlock { Text = Environment.MachineName, Classes = { "client-target-name" } },
                new StackPanel { Orientation = Orientation.Horizontal, Spacing = 7,
                    Children = { localHostIndicator, localHostStatus } },
            } }, manageHost);
        local.Classes.Add("client-local-host");

        var search = new TextBox { Watermark = "搜索应用", MaxLength = 128, MinWidth = 96,
            Classes = { "client-app-search" } };
        AutomationProperties.SetName(search, "搜索应用");
        var all = new RadioButton { Content = "全部", GroupName = "MacClientApps", IsChecked = true,
            Classes = { "route", "client-filter" } };
        var recent = new RadioButton { Content = "最近", GroupName = "MacClientApps",
            Classes = { "route", "client-filter" } };
        var appList = new ListBox
        {
            Classes = { "client-app-list" }, MaxHeight = 254,
            ItemTemplate = new FuncDataTemplate<string>((name, _) =>
            {
                var label = new TextBlock { Text = name, VerticalAlignment = VerticalAlignment.Center,
                    TextTrimming = TextTrimming.CharacterEllipsis };
                label.FontWeight = FontWeight.Medium;
                ToolTip.SetTip(label, name);
                var row = new DockPanel { LastChildFill = true };
                var icon = ClientTileIcon(string.Equals(name, "Desktop", StringComparison.OrdinalIgnoreCase)
                    ? "M2,3 H16 V13 H2 Z M5,16 H13 M9,13 V16"
                    : "M2,3 H16 V15 H2 Z M2,6 H16", 30);
                icon.Margin = new Thickness(0, 0, 10, 0);
                row.Children.Add(icon);
                row.Children.Add(label);
                return row;
            })
        };
        AutomationProperties.SetName(appList, "远程应用");
        var appHint = new TextBlock { Classes = { "hint", "client-library-empty" } };
        refreshApps.Classes.Add("client-secondary");
        var filters = new Border
        {
            Classes = { "client-filter-group" },
            Child = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 2, Children = { all, recent } }
        };
        var libraryToolbar = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), ColumnSpacing = 10 };
        libraryToolbar.Children.Add(search);
        Grid.SetColumn(filters, 1);
        libraryToolbar.Children.Add(filters);
        var libraryHeading = new DockPanel { LastChildFill = true };
        DockPanel.SetDock(refreshApps, Dock.Right);
        libraryHeading.Children.Add(refreshApps);
        libraryHeading.Children.Add(new TextBlock { Text = "应用库", Classes = { "client-section-title" },
            VerticalAlignment = VerticalAlignment.Center });
        var appStage = new Border
        {
            Classes = { "card", "client-library" },
            Child = new StackPanel { Spacing = 12, Children = { libraryHeading, libraryToolbar, appList, appHint, transferTray } }
        };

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
            targetName.Text = selectedHost?.DisplayName ?? "还没有远程电脑";
            targetAddress.Text = selectedHost?.Address;
            targetAddress.IsVisible = primaryActions.IsVisible = hasHost;
            appStage.IsVisible = transferTray.IsVisible = hasHost;
            connect.IsVisible = hasApp;
            pair.Classes.Set("connect", !hasApp);
            pair.Classes.Set("client-primary", !hasApp);
            pair.Classes.Set("client-secondary", hasApp);
            emptyHint.IsVisible = emptyActions.IsVisible = !hasHost;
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

        return new MacBentoPanel([appStage], twoColumnWidth: 650, leftRatio: 0.56)
        {
            Children = { target, local, appStage }
        };
    }

    private static Border ConnectionCard(string title, string geometry, params Control[] content)
    {
        var heading = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 9,
            Children =
            {
                ClientTileIcon(geometry, 28),
                new TextBlock { Text = title, Classes = { "connection-card-label" },
                    VerticalAlignment = VerticalAlignment.Center },
            },
        };
        var body = new StackPanel { Spacing = 10, Children = { heading } };
        body.Children.AddRange(content);
        return new Border { Classes = { "card", "connection-card" }, Child = body };
    }

    private static Border ClientTileIcon(string geometry, double size) => new()
    {
        Classes = { "client-tile-icon" },
        Width = size,
        Height = size,
        HorizontalAlignment = HorizontalAlignment.Left,
        Child = new Avalonia.Controls.Shapes.Path
        {
            Data = Geometry.Parse(geometry),
            Width = size * .5,
            Height = size * .5,
            Stretch = Stretch.Uniform,
            Stroke = Brushes.WhiteSmoke,
            StrokeThickness = 1.25,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center
        }
    };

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

    private async Task EditMacDeviceRemarkAsync()
    {
        var host = SelectedHost();
        var dialog = new Window
        {
            Title = "编辑设备备注", Width = 430, SizeToContent = SizeToContent.Height,
            CanResize = false, WindowStartupLocation = WindowStartupLocation.CenterOwner,
        };
        var text = new TextBox { Text = host.Remark, MaxLength = 64, Watermark = host.Name };
        AutomationProperties.SetName(text, "设备备注");
        var save = ClientButton("保存备注", () => dialog.Close(true), primary: true);
        save.IsDefault = true;
        var cancel = ClientButton("取消", () => dialog.Close(false));
        cancel.IsCancel = true;
        dialog.Content = new Border
        {
            Classes = { "dialog" },
            Child = new StackPanel { Spacing = 14, Children =
            {
                new TextBlock { Text = host.Address, Classes = { "dialog-title" } },
                Label("备注（留空恢复原名称）", text), Flow(cancel, save),
            } },
        };
        dialog.Opened += (_, _) => text.Focus();
        if (!await dialog.ShowDialog<bool>(this) || closed) return;
        string? remark = text.Text?.Trim();
        if (string.IsNullOrEmpty(remark)) remark = null;
        if (remark == host.Remark) return;
        var next = saved.Select(item => item.Id == host.Id ? item with { Remark = remark } : item).ToList();
        await repository.SaveAsync(next, lifetime.Token);
        saved = next;
        var currentApps = apps.Items.OfType<string>().ToArray();
        var selectedApp = apps.SelectedItem;
        RenderHosts(host.Id);
        apps.ItemsSource = currentApps;
        apps.SelectedItem = selectedApp;
        status.Text = remark is null ? "已恢复设备原名称。" : "已保存设备备注。";
    }

    private void ShowMacClientHistory()
    {
        var dialog = new Window
        {
            Title = "连接历史", Width = 440, MaxHeight = 520, SizeToContent = SizeToContent.Height,
            CanResize = false, WindowStartupLocation = WindowStartupLocation.CenterOwner
        };
        var list = new StackPanel { Spacing = 8 };
        var recent = saved.Where(host => host.LastConnectedAt.HasValue)
            .OrderByDescending(host => host.LastConnectedAt).ToArray();
        if (recent.Length == 0)
            list.Children.Add(new TextBlock { Classes = { "hint" }, Text = "还没有连接记录。" });
        foreach (var host in recent)
        {
            var choice = new Button
            {
                HorizontalAlignment = HorizontalAlignment.Stretch,
                Content = new StackPanel
                {
                    Spacing = 4,
                    Children =
                    {
                        new TextBlock { Text = host.DisplayName, TextWrapping = TextWrapping.Wrap },
                        new TextBlock { Text = $"{host.LastConnectedAt!.Value.LocalDateTime:g}", Classes = { "hint" } }
                    }
                }
            };
            choice.Click += (_, _) =>
            {
                hosts.SelectedIndex = saved.FindIndex(item => item.Id == host.Id);
                dialog.Close();
            };
            list.Children.Add(choice);
        }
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
                    new TextBlock { Text = "连接历史", Classes = { "dialog-title" } },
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
        heading.Margin = new Thickness(0, 0, 12, 0);
        heading.VerticalAlignment = VerticalAlignment.Center;
        var header = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto") };
        var controls = new WrapPanel { VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Right };
        header.Children.Add(heading);
        header.Children.Add(controls);
        Grid.SetColumn(controls, 1);
        foreach (var action in actions)
        {
            action.Margin = new Thickness(6, 0, 0, 0);
            action.Classes.Add("window-header-action");
            controls.Children.Add(action);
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
}
