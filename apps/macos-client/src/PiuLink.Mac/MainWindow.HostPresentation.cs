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

    private static Border HostHero(Control leading, Control qr)
    {
        var layout = new Grid
        {
            RowDefinitions = new RowDefinitions("Auto,Auto"),
            ColumnDefinitions = new ColumnDefinitions("*,Auto"),
            Children = { leading, qr },
        };
        qr.VerticalAlignment = VerticalAlignment.Center;
        qr.HorizontalAlignment = HorizontalAlignment.Left;
        Grid.SetColumn(qr, 1);
        qr.Margin = new Thickness(22, 0, 0, 0);
        var hero = new Border
        {
            Padding = new Thickness(20, 16),
            CornerRadius = new CornerRadius(20),
            BorderThickness = new Thickness(1),
            BorderBrush = HostBrush("#26FFFFFF"),
            ClipToBounds = true,
            Background = new LinearGradientBrush
            {
                StartPoint = new RelativePoint(0, 0, RelativeUnit.Relative),
                EndPoint = new RelativePoint(1, 1, RelativeUnit.Relative),
                GradientStops =
                {
                    new GradientStop(Color.Parse("#24272D"), 0),
                    new GradientStop(Color.Parse("#1E2025"), 0.55),
                    new GradientStop(Color.Parse("#191B1F"), 1),
                },
            },
            Child = layout,
        };
        hero.SizeChanged += (_, args) =>
        {
            bool narrow = args.NewSize.Width < 520;
            int column = narrow ? 0 : 1;
            if (Grid.GetColumn(qr) == column) return;
            Grid.SetColumn(qr, column);
            Grid.SetRow(qr, narrow ? 1 : 0);
            qr.HorizontalAlignment = narrow ? HorizontalAlignment.Center : HorizontalAlignment.Left;
            qr.Margin = narrow ? new Thickness(0, 12, 0, 0) : new Thickness(22, 0, 0, 0);
        };
        return hero;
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
            Background = HostBrush("#1C1E22"), BorderBrush = HostBrush("#34363C"), BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(16), Padding = new Thickness(16, 14), Child = stack,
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

    private static (Control View, StackPanel Navigation, ContentControl Content, TextBlock Title, TextBlock Subtitle,
        ScrollViewer Scroll, Button Refresh) CreateHostWorkspace(Action returnToClient)
    {
        var navigation = new StackPanel { Spacing = 3, Margin = new Thickness(10, 0) };
        var mark = new Border
        {
            Width = 34, Height = 34, CornerRadius = new CornerRadius(10), Background = HostControl,
            Child = HostNavigationIcon("M2,2 H18 V14 H2 Z M10,14 V18 M6,18 H14", 19),
        };
        var brand = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 10, Margin = new Thickness(18, 16, 14, 18),
            Children =
            {
                mark,
                new StackPanel
                {
                    VerticalAlignment = VerticalAlignment.Center,
                    Children =
                    {
                        new TextBlock { Text = "PiuLink", FontSize = 15.5, FontWeight = FontWeight.SemiBold },
                        new TextBlock { Text = "主机端", FontSize = 11.5, Foreground = HostMuted },
                    },
                },
            },
        };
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

        var title = new TextBlock { FontSize = 22, FontWeight = FontWeight.SemiBold, Foreground = HostText };
        var subtitle = new TextBlock { FontSize = 12.5, Foreground = HostMuted, TextWrapping = TextWrapping.Wrap };
        var refresh = new Button { Content = "↻", FontSize = 17, MinWidth = 36, MinHeight = 36 };
        AutomationProperties.SetName(refresh, "刷新状态");
        ToolTip.SetTip(refresh, "刷新状态");
        DockPanel.SetDock(refresh, Dock.Right);
        var heading = new DockPanel
        {
            Margin = new Thickness(26, 14, 24, 14),
            Children = { refresh, new StackPanel { Spacing = 2, Margin = new Thickness(0, 0, 14, 0), Children = { title, subtitle } } },
        };
        DockPanel.SetDock(heading, Dock.Top);
        var content = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var scroll = new ScrollViewer { Content = content, Margin = new Thickness(26, 0, 24, 18) };
        var viewport = new DockPanel { Children = { heading, scroll } };
        var workspace = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("196,*"),
            Background = HostCanvas,
            Children = { sidebar, viewport },
        };
        Grid.SetColumn(viewport, 1);
        return (workspace, navigation, content, title, subtitle, scroll, refresh);
    }
}
