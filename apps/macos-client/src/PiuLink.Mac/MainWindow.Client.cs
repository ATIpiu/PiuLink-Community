using Avalonia;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Threading;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private RadioButton? macDevicesRoute;

    private string MacClientIdleStatus() => hosts.SelectedIndex < 0 ? "尚未保存电脑。"
        : apps.SelectedIndex >= 0 ? "已选择应用，可以启动串流。"
        : "首次连接请配对或向主机申请授权。已有配对可刷新应用列表。";

    private Control CreateMacClientControls()
    {
        var targetName = new TextBlock { Classes = { "client-target-name" } };
        var targetAddress = new SelectableTextBlock { Classes = { "client-target-address" } };
        var targetLabel = new TextBlock { Text = "目标电脑", Classes = { "client-target-label" } };
        var emptyHint = new TextBlock
        {
            Text = "输入主机地址或邀请链接即可添加。",
            Classes = { "hint" }
        };
        var add = new Button { Content = "添加电脑", Classes = { "connect", "client-primary" }, MinHeight = 44 };
        add.Click += (_, _) =>
        {
            if (macDevicesRoute is null) return;
            macDevicesRoute.IsChecked = true;
            Dispatcher.UIThread.Post(() => address.Focus());
        };
        connect.Classes.Add("client-primary");
        connect.MinHeight = 44;
        pair.Content = "配对或授权";
        pair.MinHeight = 44;

        var primaryActions = Flow(connect, pair);
        liveStreamModeButton.Click += async (_, _) => await OpenActiveStreamModeAsync();
        var emptyActions = Flow(add);
        var statusSummary = new TextBlock { Classes = { "client-status-text" } };
        statusSummary.Bind(TextBlock.TextProperty, new Binding(nameof(TextBlock.Text)) { Source = status });
        Avalonia.Automation.AutomationProperties.SetLiveSetting(statusSummary,
            Avalonia.Automation.AutomationLiveSetting.Polite);
        var connectionStatus = new Border { Classes = { "client-status" }, Child = statusSummary };
        var target = new Border
        {
            Classes = { "client-target" },
            Child = new StackPanel
            {
                Spacing = 10,
                Children = { targetLabel, targetName, targetAddress, emptyHint, primaryActions, emptyActions,
                    connectionStatus, liveStreamModeButton, accessNotice }
            }
        };

        var fields = new Grid { ColumnDefinitions = new ColumnDefinitions("*,*"), ColumnSpacing = 14 };
        var hostChoice = Label("选择电脑", hosts);
        var appChoice = Label("应用", apps);
        fields.Children.Add(hostChoice);
        Grid.SetColumn(appChoice, 1);
        fields.Children.Add(appChoice);
        var choices = Card("电脑与应用", fields, Flow(refreshApps));
        choices.Classes.Add("client-choices");

        void RefreshTarget()
        {
            var selected = hosts.SelectedIndex >= 0 && hosts.SelectedIndex < saved.Count ? saved[hosts.SelectedIndex] : null;
            bool hasHost = selected is not null;
            bool hasApp = apps.SelectedIndex >= 0;
            targetLabel.IsVisible = hasHost;
            targetName.Text = selected?.Name ?? "添加一台电脑";
            targetAddress.Text = selected?.Address;
            targetAddress.IsVisible = hasHost;
            primaryActions.IsVisible = hasHost;
            connect.IsVisible = hasApp;
            pair.Classes.Set("connect", !hasApp);
            pair.Classes.Set("client-primary", !hasApp);
            emptyHint.IsVisible = emptyActions.IsVisible = !hasHost;
            choices.IsVisible = hasHost;
            connectionStatus.IsVisible = hasHost || !loaded;
        }

        hosts.SelectionChanged += (_, _) => RefreshTarget();
        apps.SelectionChanged += (_, _) => RefreshTarget();
        status.PropertyChanged += (_, change) =>
        {
            if (change.Property == TextBlock.TextProperty) RefreshTarget();
        };
        RefreshTarget();
        return new StackPanel { Spacing = 16, Children = { target, choices } };
    }
}
