using System.IO;
using System.Reflection;
using PiuLink.Host.Core.Sunshine;
using System.Windows;
using System.Windows.Controls;
using PiuLink.Desktop;
using TextBlock = System.Windows.Controls.TextBlock;
using Button = System.Windows.Controls.Button;
using Panel = System.Windows.Controls.Panel;

namespace PiuLink.Host;

public partial class MainWindow : ILocalSettings
{
    private Window? _desktop;
    private InviteDialog? _inviteForm;
    private readonly Dictionary<string, FrameworkElement> _sections = new();
    private readonly ContentControl _inviteOptions = new();
    private readonly ContentControl _browserOptions = new();
    private readonly ContentControl _serviceLogs = new();
    private Window InteractionWindow => _desktop ?? this;

    internal bool OpenIntegrated(string section = "Home")
    {
        if (_desktop == null)
        {
            var clientDirectory = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "PiuLink Client"));
            var clientPath = Path.Combine(clientDirectory, "PiuLink.Client.dll");
            if (!File.Exists(clientPath)) return false;
            var assembly = Assembly.LoadFrom(clientPath);
            var type = assembly.GetType("PiuLink.Client.MainWindow", true)!;
            if (!typeof(ISuiteNavigation).IsAssignableFrom(type)) return false;
            Assembly.LoadFrom(Path.Combine(clientDirectory, "PiuLink.Client.Core.dll"));
            _desktop = (Window)Activator.CreateInstance(type, new object[] { this })!;
            _desktop.Closed += (_, _) => {
                _desktop = null;
                _inviteOptions.Content = null;
                _inviteForm?.Close();
                _inviteForm = null;
                _serviceLogs.Content = null;
                _webAccess?.Close();
                _browserOptions.Content = null;
            };
        }
        _desktop.Show();
        if (_desktop.WindowState == WindowState.Minimized) _desktop.WindowState = WindowState.Normal;
        ((ISuiteNavigation)_desktop).OpenSection(section);
        _desktop.Activate();
        return true;
    }

    public FrameworkElement GetSection(string section)
    {
        if (_sections.Count == 0) BuildSections();
        if (section == "Network") _ = LoadWakeOnLanStatusAsync();
        if (section == "Screen") {
            LoadVirtualDisplayStatus();
            if (_displayState == null) _ = LoadDisplaySettingsAsync();
        }
        return _sections[section];
    }

    private static FrameworkElement TakeBody(ContentControl source)
    {
        var body = (FrameworkElement)source.Content;
        source.Content = null;
        return body;
    }

    private static FrameworkElement TakeFromPanel(FrameworkElement element)
    {
        ((Panel)element.Parent).Children.Remove(element);
        return element;
    }

    private Expander Fold(string title, HostSymbol symbol, FrameworkElement body) =>
        new() { Header = title, Tag = symbol, Content = body, Style = (Style)FindResource("HostSection") };

    private static StackPanel Stack(params FrameworkElement[] controls)
    {
        var stack = new StackPanel();
        foreach (var control in controls) stack.Children.Add(control);
        return stack;
    }

    private void BuildSections()
    {
        _sections["Language"] = TakeFromPanel(LanguageSelector);
        _sections["Access"] = Stack(TakeFromPanel(InviteRow), _inviteOptions, TakeFromPanel(PinRow),
            TakeFromPanel(BrowserRow), _browserOptions, PairedDevicesSection());
        _sections["Screen"] = Stack(TakeBody(DisplaysPage), Fold("虚拟显示器", HostSymbol.VirtualDisplay, TakeBody(VirtualDisplayPage)));
        _sections["Network"] = Stack(TakeBody(WakeOnLanPage), Fold("专用网络", HostSymbol.PrivateNetwork, TakeBody(NetworkPage)));
        _sections["Service"] = Stack(TakeBody(DiagnosticsPage), _serviceLogs, Fold("本机连接状态", HostSymbol.Overview, TakeBody(OverviewPage)),
            Fold("远程服务", HostSymbol.Services, TakeBody(SunshinePage)), Fold("其他本机设置", HostSymbol.Configuration, TakeBody(AdvancedSettingsPage)));
    }

    private Expander PairedDevicesSection()
    {
        var devices = new System.Windows.Controls.ComboBox { MinWidth = 160, DisplayMemberPath = "Name" };
        var remove = new Button { Content = "移除配对", Margin = new Thickness(8, 0, 0, 0), IsEnabled = false };
        var refresh = new Button { Content = "刷新", Margin = new Thickness(8, 0, 0, 0) };
        var row = new WrapPanel();
        row.Children.Add(devices);
        row.Children.Add(refresh);
        row.Children.Add(remove);
        var status = new TextBlock { Margin = new Thickness(0, 6, 0, 0) };
        var section = Fold("已配对设备", HostSymbol.Shield, Stack(row, status));
        async Task Load()
        {
            row.IsEnabled = false;
            try {
                if (_sunshineCredential is not { } auth) { status.Text = "本机服务尚未就绪。"; return; }
                var paired = await _sunshineApi.GetPairedDevicesAsync(auth.Username, auth.Secret);
                devices.ItemsSource = paired;
                status.Text = $"已配对 {paired.Count} 台设备";
            }
            catch (Exception ex) { status.Text = ex.Message; }
            finally { row.IsEnabled = true; }
        }
        section.Expanded += async (_, _) => await Load();
        refresh.Click += async (_, _) => await Load();
        devices.SelectionChanged += (_, _) => remove.IsEnabled = devices.SelectedItem != null;
        remove.Click += async (_, _) => {
            if (devices.SelectedItem is not SunshineApiClient.PairedDevice selected || _sunshineCredential is not { } auth) return;
            if (System.Windows.MessageBox.Show(InteractionWindow, $"移除“{selected.Name}”后，需要重新配对才能连接。",
                "移除配对", MessageBoxButton.OKCancel, MessageBoxImage.Question, MessageBoxResult.Cancel) != MessageBoxResult.OK) return;
            row.IsEnabled = false;
            try { await _sunshineApi.RevokePairingAsync(selected.Id, auth.Username, auth.Secret); await Load(); }
            catch (Exception ex) { status.Text = ex.Message; }
            finally { row.IsEnabled = true; }
        };
        return section;
    }

    private void Reveal(FrameworkElement element)
    {
        for (DependencyObject? parent = element; parent != null; parent = LogicalTreeHelper.GetParent(parent))
            if (parent is Expander expander) expander.IsExpanded = true;
        element.Dispatcher.BeginInvoke(new Action(element.BringIntoView));
    }

    private void ShowInlineInvite(InviteDialog dialog, Action<bool>? completed = null)
    {
        _inviteForm?.Close();
        _inviteForm = dialog;
        _inviteOptions.Content = dialog.Embed(accepted => {
            _inviteOptions.Content = null;
            _inviteForm = null;
            dialog.Close();
            completed?.Invoke(accepted);
        });
        Reveal(_inviteOptions);
    }
}
