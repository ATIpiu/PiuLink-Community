using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Path = Avalonia.Controls.Shapes.Path;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private static readonly IBrush HostCanvas = HostBrush("#101113");
    private static readonly IBrush HostRail = HostBrush("#151619");
    private static readonly IBrush HostDivider = HostBrush("#26282D");
    private static readonly IBrush HostControl = HostBrush("#2A2C32");
    private static readonly IBrush HostMuted = HostBrush("#9E9FA7");
    private static readonly IBrush HostText = HostBrush("#F4F4F6");
    private static readonly IBrush HostOnline = HostBrush("#30D158");

    private static IBrush HostBrush(string color) => new SolidColorBrush(Color.Parse(color));

    private static Path HostNavigationIcon(string geometry, double size = 17) => new()
    {
        Data = Geometry.Parse(geometry),
        Width = size,
        Height = size,
        Stretch = Stretch.Uniform,
        Stroke = HostText,
        StrokeThickness = 1.45,
        VerticalAlignment = VerticalAlignment.Center,
        HorizontalAlignment = HorizontalAlignment.Center,
    };

    private static Control HostOverview(Control controls, Control qr, Control inviteActions, Control inviteOptions)
    {
        var inviteHeading = new TextBlock { Text = "邀请连接", Classes = { "client-section-title" } };
        qr.HorizontalAlignment = HorizontalAlignment.Left;
        qr.VerticalAlignment = VerticalAlignment.Top;
        inviteActions.VerticalAlignment = VerticalAlignment.Center;
        var actions = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("Auto,*"), ColumnSpacing = 14,
            Children = { qr, inviteActions },
        };
        Grid.SetColumn(inviteActions, 1);
        var invite = new Border
        {
            Classes = { "card", "host-overview", "host-invitation" },
            Child = new StackPanel { Spacing = 14, Children = { inviteHeading, actions, inviteOptions } },
        };
        var host = new Border
        {
            Classes = { "card", "host-overview", "host-identity" },
            Child = controls,
        };
        return new MacBentoPanel([], twoColumnWidth: 690, leftRatio: 0.52)
        {
            Children = { host, invite },
        };
    }

    private static TextBlock HostGroupHeader(string text) => new()
    {
        Text = text,
        FontSize = 12,
        FontWeight = FontWeight.SemiBold,
        Foreground = HostMuted,
        Margin = new Thickness(4, 0, 0, 0),
    };

    private static Border HostCard(string title, params Control[] content)
    {
        var stack = new StackPanel
        {
            Spacing = 8,
            Children = { new TextBlock { Text = title, FontSize = 15, FontWeight = FontWeight.SemiBold } },
        };
        stack.Children.AddRange(content);
        return new Border
        {
            Classes = { "card", "host-detail" }, Child = stack,
        };
    }

    private static Border HostStatusPill(Control child) => new()
    {
        Padding = new Thickness(10, 4),
        Background = HostControl,
        BorderBrush = HostBrush("#24FFFFFF"),
        BorderThickness = new Thickness(1),
        CornerRadius = new CornerRadius(12),
        Child = child,
    };

    private static Control HostPairedDeviceRow(MacHostDevice device, Func<MacHostDevice, Task> toggle,
        Func<MacHostDevice, Task> revoke)
    {
        var icon = new Border
        {
            Width = 32, Height = 32, CornerRadius = new CornerRadius(10),
            Background = HostBrush("#2E3037"), VerticalAlignment = VerticalAlignment.Center,
            Child = HostNavigationIcon("M3,4 H15 V13 H3 Z M11,16 H17 V8 H15"),
        };
        DockPanel.SetDock(icon, Dock.Left);
        var toggleButton = new Button { Content = device.Enabled ? "停用设备" : "启用设备" };
        var revokeButton = new Button { Content = "撤销配对" };
        AutomationProperties.SetName(toggleButton, $"{toggleButton.Content} {device.DisplayName}");
        AutomationProperties.SetName(revokeButton, $"撤销 {device.DisplayName} 的配对");
        toggleButton.Click += async (_, _) => await toggle(device);
        revokeButton.Click += async (_, _) => await revoke(device);
        var actions = Flow(toggleButton, revokeButton);
        DockPanel.SetDock(actions, Dock.Bottom);
        var identity = new StackPanel
        {
            Margin = new Thickness(10, 0, 0, 0), Spacing = 3, VerticalAlignment = VerticalAlignment.Center,
            Children =
            {
                new TextBlock { Text = device.DisplayName, TextWrapping = TextWrapping.Wrap, FontWeight = FontWeight.SemiBold },
                new TextBlock { Text = device.Enabled ? "已授权" : "已停用", FontSize = 11.5, Foreground = HostMuted },
            },
        };
        return new Border
        {
            Background = HostBrush("#23252A"), BorderBrush = HostBrush("#1EFFFFFF"), BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(13), Padding = new Thickness(14, 10), Margin = new Thickness(0, 4),
            Child = new DockPanel { Children = { actions, icon, identity } },
        };
    }

    private static StackPanel WorkspaceBrand(string role)
    {
        // Same connected portal mark as PLRailMark on iOS, scaled to a 20-point viewbox.
        var portal = HostNavigationIcon("M8.75,6.84 L5.94,5.2 C4.77,4.51 3.63,5.35 3.63,6.68 V13.32 C3.63,14.65 4.77,15.49 5.94,14.8 L8.75,13.16 Z " +
            "M11.25,6.84 L14.06,5.2 C15.23,4.51 16.37,5.35 16.37,6.68 V13.32 C16.37,14.65 15.23,15.49 14.06,14.8 L11.25,13.16 Z M8.75,10 H11.25", 17);
        portal.StrokeLineCap = PenLineCap.Round;
        portal.StrokeJoin = PenLineJoin.Round;
        var mark = new Border
        {
            Classes = { "workspace-mark" }, Width = 34, Height = 34, Child = portal,
        };
        return new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 10,
            Classes = { "workspace-brand" },
            Children =
            {
                mark,
                new StackPanel
                {
                    VerticalAlignment = VerticalAlignment.Center,
                    Children =
                    {
                        new TextBlock { Text = "PiuLink", FontSize = 15.5, FontWeight = FontWeight.SemiBold },
                        new TextBlock { Text = role, FontSize = 11.5, Foreground = HostMuted },
                    },
                },
            },
        };
    }

    private static (Control View, StackPanel Navigation, ContentControl Content, TextBlock Title, TextBlock Subtitle,
        ScrollViewer Scroll, Button Refresh) CreateHostWorkspace(Action returnToClient)
    {
        var navigation = new StackPanel { Spacing = 3, Margin = new Thickness(10, 0) };
        var brand = WorkspaceBrand("主机端");
        brand.Margin = new Thickness(18, 20, 14, 22);
        var back = ClientButton("返回连接", returnToClient);
        back.Classes.AddRange(["client-rail-action", "host-compact"]);
        back.Margin = new Thickness(10, 8, 10, 14);
        DockPanel.SetDock(back, Dock.Bottom);
        var rail = new DockPanel
        {
            Children = { brand, back, new ScrollViewer { Content = navigation } },
        };
        DockPanel.SetDock(brand, Dock.Top);
        var sidebar = new Border
        {
            Background = HostRail, BorderBrush = HostDivider, BorderThickness = new Thickness(0, 0, 1, 0),
            Child = rail,
        };

        var title = new TextBlock { FontSize = 28, FontWeight = FontWeight.SemiBold, Foreground = HostText };
        var subtitle = new TextBlock { FontSize = 12.5, Foreground = HostMuted, TextWrapping = TextWrapping.Wrap };
        var refresh = new Button { Content = HostNavigationIcon("M16,6 A7,7 0 1 0 17,12 M16,2 V7 H11", 15),
            Classes = { "window-header-action" }, Width = 36, Height = 36, Padding = new Thickness(0),
            HorizontalContentAlignment = HorizontalAlignment.Center };
        AutomationProperties.SetName(refresh, "刷新状态");
        ToolTip.SetTip(refresh, "刷新状态");
        DockPanel.SetDock(refresh, Dock.Right);
        var heading = new DockPanel
        {
            Margin = new Thickness(26, 22, 24, 18),
            Children = { refresh, new StackPanel { Spacing = 2, Margin = new Thickness(0, 0, 14, 0), Children = { title, subtitle } } },
        };
        DockPanel.SetDock(heading, Dock.Top);
        var content = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var scroll = new ScrollViewer { Content = content, Margin = new Thickness(26, 0, 24, 18),
            HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Disabled };
        var viewport = new DockPanel { Children = { heading, scroll } };
        var workspace = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("184,*"),
            Background = HostCanvas,
            Children = { sidebar, viewport },
        };
        Grid.SetColumn(viewport, 1);
        workspace.SizeChanged += (_, size) => workspace.ColumnDefinitions[0].Width =
            new GridLength(size.NewSize.Width < 780 ? 166 : 184);
        return (workspace, navigation, content, title, subtitle, scroll, refresh);
    }
}
