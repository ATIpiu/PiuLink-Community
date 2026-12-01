using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using PiuLink.Client;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;
using PiuLink.Client.Core.Storage;
using PiuLink.Client.Core.Streaming;

internal static class Program
{
    [STAThread]
    private static void Main(string[] args)
    {
        if (args is ["--local-host-identity"] or ["--installed-local-invite"])
        {
            try
            {
                if (args[0] == "--installed-local-invite") LocalInviteTests.CheckInstalledAsync().GetAwaiter().GetResult();
                else LocalInviteTests.CheckStateSelection();
            }
            catch (Exception error) { Console.Error.WriteLine(error); Environment.Exit(1); }
            return;
        }
        if (args is ["--stream-host-cleanup"])
        {
            try { VerifyStreamHostCleanupAsync().GetAwaiter().GetResult(); }
            catch (Exception error) { Console.Error.WriteLine(error); Environment.Exit(1); }
            return;
        }
        try { Run(args); }
        catch (Exception error) { Console.Error.WriteLine(error); Environment.Exit(1); }
    }

    private static async Task VerifyStreamHostCleanupAsync()
    {
        foreach (var failQuit in new[] { false, true })
        {
            var quit = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var display = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var displayStarted = false;
            var routeClosed = false;
            var failures = new List<string>();
            var cleanup = StreamHostCleanup.RunAsync(() => quit.Task,
                () => { displayStarted = true; return display.Task; },
                () => { routeClosed = true; return Task.CompletedTask; },
                message => { failures.Add(message); return Task.CompletedTask; });
            if (!displayStarted || routeClosed)
                throw new InvalidOperationException("Display abort must start while Host quit is still pending.");
            if (failQuit)
                quit.SetException(new IOException("Synthetic Host quit failure."));
            else
                quit.SetResult();
            if (cleanup.IsCompleted || routeClosed)
                throw new InvalidOperationException("P2P route closed before display abort completed.");
            display.SetResult();
            var success = await cleanup.WaitAsync(TimeSpan.FromSeconds(5));
            if (!routeClosed || success == failQuit || failures.Count != (failQuit ? 1 : 0))
                throw new InvalidOperationException("P2P route must close once quit and display abort have settled.");
        }
        Console.WriteLine("PASS Host quit and display abort run concurrently while the P2P route stays open.");
        Console.WriteLine("PASS A failed Host quit still closes the P2P route and reports the failure.");
    }

    private static void Run(string[] args)
    {
        var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
        app.Resources.MergedDictionaries.Add(new ResourceDictionary
        {
            Source = new Uri("pack://application:,,,/PiuLink.Client;component/Themes/PiuLinkTheme.xaml")
        });
        SynchronizationContext.SetSynchronizationContext(new DispatcherSynchronizationContext(Dispatcher.CurrentDispatcher));
        bool disconnectOnly = args is ["--home-disconnect"];
        var requestedDirectory = disconnectOnly ? null : args.FirstOrDefault();
        string directory = Path.GetFullPath(requestedDirectory ?? Path.Combine(Path.GetTempPath(), "piulink-ui-" + Guid.NewGuid()));
        Directory.CreateDirectory(directory);
        var repository = new JsonHostRepository(Path.Combine(directory, "hosts.json"));
        var window = new MainWindow(repository);
        var type = typeof(MainWindow);
        void Set(string field, object? value) => type.GetField(field, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(window, value);
        object? Invoke(string name, params object?[] values) => type.GetMethod(name, BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(window, values);
        T Control<T>(string name) where T : FrameworkElement => (T)window.FindName(name);
        void Check(bool condition, string message) { if (!condition) throw new Exception(message); Console.WriteLine("PASS " + message); }
        void Pump(Task task) {
            var limit = DateTime.UtcNow.AddSeconds(10);
            while (!task.IsCompleted && DateTime.UtcNow < limit) {
                var frame = new DispatcherFrame();
                Dispatcher.CurrentDispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() => frame.Continue = false));
                Dispatcher.PushFrame(frame);
                Thread.Sleep(1);
            }
            if (!task.IsCompleted) throw new TimeoutException("UI save did not finish");
            task.GetAwaiter().GetResult();
        }
        void Save() => Pump((Task)Invoke("SaveDraftsAsync")!);
        var disconnect = Control<Button>("HomeDisconnectButton");
        var homeConnect = Control<Button>("RemoteButton");
        Invoke("UpdateStreamAction");
        Check(disconnect.Visibility == Visibility.Collapsed && homeConnect.Visibility == Visibility.Visible,
            "idle home shows Connect and hides End stream");
        var session = new StopRecordingSession();
        Set("_activeStream", session);
        Invoke("UpdateStreamAction");
        Check(disconnect.Visibility == Visibility.Visible && disconnect.IsEnabled && homeConnect.Visibility == Visibility.Collapsed,
            "active stream exposes the home End stream action");
        disconnect.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        disconnect.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Check(session.StopCount == 1 && !disconnect.IsEnabled, "repeated home clicks stop the session once");
        // Viewer exit precedes Host quit and display cleanup. The home action must stay disabled in this interval.
        Set("_activeStream", null);
        Invoke("UpdateStreamAction");
        Check(disconnect.Visibility == Visibility.Visible && !disconnect.IsEnabled && homeConnect.Visibility == Visibility.Collapsed,
            "pending host cleanup keeps Connect hidden after viewer exit");
        Set("_disconnectRequestedAt", null);
        Invoke("UpdateStreamAction");
        Check(disconnect.Visibility == Visibility.Collapsed && homeConnect.Visibility == Visibility.Visible && homeConnect.IsEnabled,
            "finished cleanup restores the home Connect action");
        if (disconnectOnly) { window.Close(); return; }
        var first = new HostProfile(Guid.NewGuid(), "测试电脑：长名称仍应完整保留", "127.0.0.1", DateTimeOffset.UtcNow);
        var second = new HostProfile(Guid.NewGuid(), "另一台电脑", "127.0.0.2", DateTimeOffset.UtcNow);
        window.Hosts.Add(first); window.Hosts.Add(second);
        Control<ListBox>("HostsList").ItemsSource = window.Hosts;
        Set("_hostsLoaded", true);
        void Select(HostProfile host, HostDisplayInventory inventory, string? id) {
            // No Loaded event or network probe; exercise the actual controls and persistence.
            Set("_closed", true);
            Control<ListBox>("HostsList").SelectedItem = host;
            Invoke("UpdateSelectionState");
            Set("_displayInventory", inventory);
            Invoke("RenderDisplays", id);
            Set("_closed", false);
        }
        HostDisplayInventory Inventory(string id, int fps, int width) => new(false,
            [new(0, id, "虚拟屏幕", false, true, width, 1080, true, 100, [100, 125, 150], [new(width,1080,fps)]),
             new(1, "physical", "主显示器", true, false, 1920, 1080, false, 150, [100, 125, 150, 175])],
            [new(width, 1080)], [fps], true, true);

        Select(first, Inventory("virtual-a", 144, 3440), "");
        Check(Control<ComboBox>("DisplayScaleCombo").IsEnabled &&
              Control<ComboBox>("DisplayScaleCombo").Items.OfType<ComboBoxItem>()
                  .Select(item => item.Tag?.ToString()).SequenceEqual(["0", "100", "125", "150", "175"]),
            "screen settings expose Host-supported Windows scale percentages");
        Control<CheckBox>("ShareClipboardCheckBox").IsChecked = false;
        Control<ComboBox>("BitrateCombo").SelectedIndex = 2;
        Console.WriteLine("Save feedback: " + Control<TextBlock>("SettingsSaveStatus").Text);
        Save();
        var saved = repository.LoadAsync().GetAwaiter().GetResult().Single(host => host.Id == first.Id);
        Check(saved.StreamSettings!.BitrateKbps == 40000, "idle parameter change persists without opening an application");
        Check(saved.DisplayId == "", "automatic display strategy remains automatic in saved profile");
        Check(!saved.StreamSettings!.ShareClipboard, "clipboard preference is saved for the selected remote computer");
        Select(second, Inventory("virtual-b", 60, 1920), "virtual-b");
        var fpsTags = Control<ComboBox>("FpsCombo").Items.OfType<ComboBoxItem>().Select(item => item.Tag?.ToString()).ToArray();
        Check(fpsTags.SequenceEqual(new[] { "60" }), "host B virtual modes exclude host A options");
        Select(first, Inventory("virtual-a", 144, 3440), "");
        Check(((StreamProfile)Invoke("ReadProfile")!).BitrateKbps == 40000, "switching hosts retains saved edits");
        Invoke("RenderDisplays", "removed-guid");
        Check(Control<TextBlock>("ScreenStatusText").Text.Contains("已断开"), "missing monitor is explicitly marked unavailable");
        Check(((ComboBoxItem)Control<ComboBox>("HostDisplayCombo").SelectedItem).Tag?.ToString() == "removed-guid", "missing explicit target cannot silently become automatic");
        Control<ComboBox>("FpsCombo").SelectedIndex = 3;
        Save();
        var records = repository.LoadAsync().GetAwaiter().GetResult();
        Check(records.Single(host => host.Id == first.Id).StreamSettings!.FramesPerSecond == 120 &&
            records.Single(host => host.Id == second.Id).StreamSettings is null, "saving another field does not overwrite another host profile");
        Invoke("UpdateStreamAction");
        Check(Control<Button>("ApplySettingsButton").Visibility == Visibility.Collapsed,
            "idle settings rely on autosave instead of presenting a redundant save action");

        Select(first, Inventory("virtual-a", 144, 3440), "virtual-a");
        Invoke("CaptureSettingsDraft", first); Save();
        Set("_displayInventory", Inventory("virtual-a", 60, 1920));
        Invoke("RenderDisplays", "virtual-a");
        Check(((StreamProfile)Invoke("ReadProfile")!).FramesPerSecond == 60, "changed host capabilities update the visible frame rate");
        Invoke("ApplyAndReconnect_Click", Control<Button>("ApplySettingsButton"), new RoutedEventArgs());
        Save();
        var adjusted = repository.LoadAsync().GetAwaiter().GetResult().Single(host => host.Id == first.Id);
        Check(adjusted.StreamSettings!.FramesPerSecond == 60 && adjusted.StreamSettings.Resolution == "1920x1080",
            "explicit save persists the visible fallback instead of an obsolete draft");
        Invoke("RenderDisplays", "removed-again");
        Invoke("ApplyAndReconnect_Click", Control<Button>("ApplySettingsButton"), new RoutedEventArgs());
        Save();
        Check(repository.LoadAsync().GetAwaiter().GetResult().Single(host => host.Id == first.Id).DisplayId == "removed-again",
            "saving another preference retains the missing explicit target until the user reselects");

        Set("_displayInventory", null);
        Invoke("UpdateSelectionState");
        Invoke("BeginDisplayInventoryLoad");
        Check(!Control<ComboBox>("HostDisplayCombo").IsEnabled &&
              !Control<CheckBox>("GatherWindowsCheckBox").IsEnabled &&
              Control<TextBlock>("DisplayCapabilityHint").Text.Contains("正在查找对方的屏幕"),
            "display controls remain unavailable while another Host capability set is loading");

        Set("_displayInventory", new HostDisplayInventory(false,
            [new(1, "physical", "主显示器", true, false, 1920, 1080, false)],
            [], [], false));
        Invoke("RenderDisplays", "physical");
        Check(!Control<CheckBox>("GatherWindowsCheckBox").IsEnabled &&
              Control<TextBlock>("DisplayCapabilityHint").Text.Contains("尚不支持"),
            "unsupported Host capability disables window gathering and explains why");

        Set("_displayInventory", new HostDisplayInventory(false,
            [new(0, "virtual-only", "虚拟屏幕", false, true, null, null, true, Modes: [new(2560,1440,120)])],
            [new(2560, 1440)], [120], true));
        Invoke("RenderDisplays", "");
        Check(Control<ComboBox>("ResolutionCombo").Items.OfType<ComboBoxItem>().Select(item => item.Tag?.ToString()).SequenceEqual(["2560x1440"]) &&
              Control<ComboBox>("FpsCombo").Items.OfType<ComboBoxItem>().Select(item => item.Tag?.ToString()).SequenceEqual(["120"]) &&
              !Control<CheckBox>("GatherWindowsCheckBox").IsEnabled &&
              Control<TextBlock>("ScreenStatusText").Text.Contains("虚拟屏幕"),
            "automatic display uses the Host virtual screen and its supported modes when no physical screen exists");

        var hostFile = Path.Combine(directory, "hosts.json");
        var savedBytes = File.ReadAllBytes(hostFile);
        var damagedBytes = System.Text.Encoding.UTF8.GetBytes("[incomplete");
        File.WriteAllBytes(hostFile, damagedBytes);
        Set("_hostsLoaded", false);
        try
        {
            Pump((Task)Invoke("MergeDiscoveredHostsAsync", (object)new[] { new DiscoveredHost("New Host", "127.0.0.7") })!);
            throw new Exception("Discovery overwrote a failed host load");
        }
        catch (InvalidOperationException) { }
        Check(File.ReadAllBytes(hostFile).SequenceEqual(damagedBytes) && window.Hosts.Count == 2,
            "discovery preserves the original bytes and host list after a failed load");
        File.WriteAllBytes(hostFile, savedBytes);
        Set("_hostsLoaded", true);

        Set("_updatingMetadata", true);
        window.OpenSection("Devices");
        void Click(string name) => Control<Button>(name).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        async Task WaitForAsync(Func<bool> ready)
        {
            while (!ready()) await Task.Delay(10);
        }
        Click("AddDeviceButton");
        var form = Control<Border>("AddHostPanel");
        var nameInput = Control<TextBox>("HostNameInput");
        var hostInput = Control<TextBox>("HostAddressInput");
        var formError = Control<TextBlock>("AddHostError");
        nameInput.Text = "待保存";
        Click("AddDeviceButton");
        Check(form.Visibility == Visibility.Visible && nameInput.Text == "待保存",
            "opening the add form again preserves the draft");
        Click("SaveHostButton");
        Pump(WaitForAsync(() => formError.Visibility == Visibility.Visible));
        Check(form.Visibility == Visibility.Visible && window.Hosts.Count == 2,
            "saving a blank address keeps the form open and shows the error");
        Click("CancelAddHostButton");
        Check(form.Visibility == Visibility.Collapsed, "cancel closes the add form");
        Click("AddDeviceButton");
        Check(nameInput.Text.Length == 0 && formError.Visibility == Visibility.Collapsed,
            "opening a new form clears the canceled draft and its error");
        nameInput.Text = "  本地测试设备  ";
        hostInput.Text = "127.0.0.7";
        Click("SaveHostButton");
        Pump(WaitForAsync(() => formError.Visibility == Visibility.Visible));
        Check(formError.Text.Contains("正在使用的这台电脑") && form.Visibility == Visibility.Visible,
            "the add form rejects the local computer and leaves the address editable");
        hostInput.Text = "192.0.2.7:48000";
        Click("SaveHostButton");
        Pump(WaitForAsync(() => form.Visibility == Visibility.Collapsed || formError.Visibility == Visibility.Visible));
        Check(form.Visibility == Visibility.Collapsed, "valid address saves and closes the form");
        Check(repository.LoadAsync().GetAwaiter().GetResult().Any(host => host.Name == "本地测试设备" &&
              host.Address == "192.0.2.7:48000"), "save adds the normalized device to the repository");
        var screenStatus = Control<TextBlock>("ScreenStatusText").Text;
        Pump((Task)Invoke("MergeDiscoveredHostsAsync", (object)new[] {
            new DiscoveredHost("Default port", "192.0.2.7"),
            new DiscoveredHost("Duplicate result", "192.0.2.7"),
            new DiscoveredHost("Already present", "127.0.0.1"),
        })!);
        var discoveryStatus = Control<TextBlock>("DeviceDiscoveryStatus");
        Check(discoveryStatus.Visibility == Visibility.Visible && discoveryStatus.Text.Contains("添加 1 台") &&
              window.Hosts.Count(host => host.Address == "192.0.2.7") == 1 &&
              Control<TextBlock>("ScreenStatusText").Text == screenStatus,
            "discovery deduplicates its results, preserves distinct ports and reports on the devices page");
        Pump((Task)Invoke("MergeDiscoveredHostsAsync", (object)Array.Empty<DiscoveredHost>())!);
        Check(discoveryStatus.Text.Contains("没有找到"), "an empty discovery result is shown on the devices page");
        Set("_updatingMetadata", false);
        window.OpenSection("Home");

        window.WindowStyle = WindowStyle.SingleBorderWindow;
        window.WindowState = WindowState.Maximized;
        Set("_qtMoonlight", new PiuLink.Client.Core.Streaming.MoonlightQtCommandService(Environment.ProcessPath!));
        Pump((Task)Invoke("StartAppAsync", first with { Address = "https://invalid.invalid" }, "Desktop", 0, false, false)!);
        Check(window.WindowState == WindowState.Maximized && window.WindowStyle == WindowStyle.SingleBorderWindow,
            "failed stream preparation preserves maximized window and frame");

        // Render actual WPF content at the minimum supported width, without showing a desktop window.
        window.Applications.Add("Desktop"); window.Applications.Add("一个较长的应用名称");
        Control<TextBlock>("EngineStatusText").Text = "串流内核已就绪";
        var content = (FrameworkElement)window.Content;
        content.Measure(new Size(964, 710)); content.Arrange(new Rect(0, 0, 964, 710)); content.UpdateLayout();
        Check(Control<ScrollViewer>("HomePage").Visibility == Visibility.Visible, "narrow window opens on remote control");
        Set("_appearanceReady", false); // exercise controls without changing the user's appearance preferences
        Invoke("SelectSettingsTab", "Picture");
        foreach (var theme in new[] { "Day", "Night" })
        foreach (var layout in new[] { "A", "B" })
        {
            foreach (var (name, value) in new[] { ("LayoutChoice", layout), ("ThemeChoice", theme) })
            {
                var combo = Control<ComboBox>(name);
                combo.SelectedItem = combo.Items.OfType<ComboBoxItem>().Single(i => Equals(i.Tag, value));
            }
            var before = (StreamProfile)Invoke("ReadProfile")!;
            Invoke("ApplyAppearance");
            content.Measure(new Size(964, 710)); content.Arrange(new Rect(0, 0, 964, 710)); content.UpdateLayout();
            foreach (var name in new[] { "VideoRows", "AudioRows" })
            {
                var group = Control<StackPanel>(name);
                var lastRow = (FrameworkElement)group.Children[group.Children.Count - 1];
                var bottom = lastRow.TranslatePoint(new Point(0, lastRow.ActualHeight), group).Y;
                var section = (Border)((StackPanel)group.Parent).Parent;
                var sectionBottom = lastRow.TranslatePoint(new Point(0, lastRow.ActualHeight), section).Y;
                Check(lastRow.ActualHeight >= 62 && bottom <= group.ActualHeight + 1 && sectionBottom <= section.ActualHeight + 1,
                    $"{theme}/{layout} shows the complete final row in {name}");
            }
            Check(Control<ListBox>("ResolutionSegments").Visibility == (layout == "B" ? Visibility.Visible : Visibility.Collapsed)
                  && Control<CheckBox>("MuteOnFocusLossCheckBox").IsEnabled
                  && Equals(before, Invoke("ReadProfile")), theme + "/" + layout + " preserves media preferences");
        }
        var more = Control<System.Windows.Controls.Primitives.ToggleButton>("MoreHostActions");
        var extraActions = (WrapPanel)Control<Button>("SshHostButton").Parent;
        Check(extraActions.Visibility == Visibility.Collapsed, "secondary host actions start collapsed");
        more.IsChecked = true;
        Check(extraActions.Visibility == Visibility.Visible, "expanding host actions reveals SSH and device management");
        more.IsChecked = false;
        var primary = new Button { Content = "连接", Style = (Style)app.FindResource("PrimaryButtonStyle") };
        primary.Measure(new Size(120, 48));
        primary.Arrange(new Rect(0, 0, 120, 48));
        static TextBlock? FindLabel(DependencyObject visual)
        {
            if (visual is TextBlock label) return label;
            for (int i = 0; i < VisualTreeHelper.GetChildrenCount(visual); i++)
                if (FindLabel(VisualTreeHelper.GetChild(visual, i)) is { } child) return child;
            return null;
        }
        Check(FindLabel(primary)?.Foreground == app.FindResource("OnAccentBrush"),
            "the rendered primary button label uses the current theme foreground");
        void CaptureSettings(string section, string fileName, int width, int height)
        {
            window.OpenSection(section);
            content.Measure(new Size(width, height));
            content.Arrange(new Rect(0, 0, width, height));
            content.UpdateLayout();
            var bitmap = new RenderTargetBitmap(width, height, 96, 96, PixelFormats.Pbgra32);
            bitmap.Render(content);
            var encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(bitmap));
            using var file = File.Create(Path.Combine(directory, fileName));
            encoder.Save(file);
        }
        CaptureSettings("Common", "client-980.png", 964, 710);
        CaptureSettings("Advanced", "advanced-760.png", 744, 502);
        foreach (var tab in Control<WrapPanel>("AdvancedSections").Children.OfType<RadioButton>())
        {
            var bounds = tab.TransformToAncestor(content).TransformBounds(new Rect(tab.RenderSize));
            Check(bounds.Width > 0 && bounds.Left >= 0 && bounds.Right <= content.ActualWidth,
                "advanced category fits at minimum width: " + tab.Content);
        }
        CaptureSettings("Appearance", "appearance-980.png", 964, 710);
        Set("_updatingMetadata", true);
        Set("_hostsLoaded", false);
        window.Hosts.Clear();
        window.ShowActivated = false;
        window.WindowState = WindowState.Normal;
        window.Show();
        Pump(WaitForAsync(() => window.IsLoaded && (bool)type.GetField("_hostsLoaded",
            BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(window)!));
        foreach (var route in new[] { "Devices", "Common", "Tuning", "Startup", "Access", "Screen", "Network", "Service", "Appearance", "Support" })
        {
            var option = Control<RadioButton>(route + "Tab");
            option.IsChecked = true;
            Check(Control<ScrollViewer>("SettingsScroll").IsVisible &&
                  Equals(Control<TextBlock>("SectionHeading").Text, option.GroupName == "AdvancedDestination" ? Control<RadioButton>("AdvancedTab").Content : option.Content),
                "loaded Client navigation opens " + route);
        }
        Control<RadioButton>("HomeNav").IsChecked = true;
        Check(Control<ScrollViewer>("HomePage").IsVisible, "loaded Client navigation returns home");
        Set("_closed", true); Set("_closingAfterSave", true); window.Close();
        var local = new LocalSections();
        var shell = new MainWindow(local);
        var windows = Application.Current.Windows.Count;
        var manageAccess = (Button)shell.FindName("ManageAccessButton");
        var settingsOptions = (ContentControl)shell.FindName("SettingsAccessOptions");
        Check(manageAccess.IsEnabled && settingsOptions.Content == null, "home provides a dedicated access settings action");
        var advanced = (WrapPanel)shell.FindName("AdvancedSections");
        var commonTab = (RadioButton)shell.FindName("CommonTab");
        var advancedTab = (RadioButton)shell.FindName("AdvancedTab");
        var appearanceTab = (RadioButton)shell.FindName("AppearanceTab");
        var navigation = (Panel)commonTab.Parent;
        Check(advancedTab.Parent == navigation && appearanceTab.Parent == navigation &&
              navigation.Children[navigation.Children.Count - 1] == appearanceTab &&
              commonTab.Style == advancedTab.Style && advancedTab.Style == appearanceTab.Style,
              "common, advanced and appearance share a navigation level and style, with appearance last");
        shell.OpenSection("Common");
        Check(advanced.Visibility == Visibility.Collapsed &&
              ((FrameworkElement)shell.FindName("KeyboardMappingRow")).Visibility == Visibility.Visible,
              "common settings expose client-wide key mappings without requiring a selected host");
        bool InGroup(string control, string group)
        {
            for (var node = (DependencyObject)shell.FindName(control); node != null; node = LogicalTreeHelper.GetParent(node))
                if (ReferenceEquals(node, shell.FindName(group))) return true;
            return false;
        }
        foreach (var control in new[] { "DesktopMouseCheckBox", "CaptureSystemKeysCombo", "DisplayModeCombo", "ResolutionCombo", "FpsCombo", "MuteOnFocusLossCheckBox", "HostDisplayCombo", "ShareClipboardCheckBox" })
            Check(InGroup(control, "CommonGroup"), control + " is on the common settings page");
        foreach (var control in new[] { "CodecCombo", "GamepadDeadzoneCombo", "DisplayScaleCombo" })
            Check(InGroup(control, "TuningGroup"), control + " is on the advanced device page");
        foreach (var route in new[] { "Access", "Startup", "Screen", "Network", "Service", "Access" }) {
            shell.OpenSection(route);
            Check(ReferenceEquals(settingsOptions.Content, route == "Access" ? local.GetAccessOptions() : null),
                "device management moves only to access settings");
            var presenter = (ContentControl)shell.FindName("LocalSettingsBody");
            Check(ReferenceEquals(local.GetSection(route), presenter.Content) &&
                  ((RadioButton)shell.FindName(route + "Tab")).IsChecked == true &&
                  Application.Current.Windows.Count == windows, route + " presents the live settings inside the shell");
        }
        shell.OpenSection("Advanced");
        Check(advanced.Visibility == Visibility.Visible && advancedTab.IsChecked == true &&
              ((RadioButton)shell.FindName("ServiceTab")).IsChecked == true,
              "advanced settings remember the last subsection after returning from access");
        shell.OpenSection("Appearance");
        Check(((FrameworkElement)shell.FindName("LanguageRow")).Visibility == Visibility.Visible &&
              ReferenceEquals(((ContentControl)shell.FindName("LocalLanguageBody")).Content, local.GetSection("Language")),
              "appearance presents the suite's existing local language control");
        Check(advanced.Visibility == Visibility.Collapsed && appearanceTab.IsChecked == true,
              "appearance opens directly without revealing advanced categories");
        foreach (var route in new[] { "Devices", "Input", "Picture", "Common", "Tuning", "Appearance", "Support" }) {
            string destination = route is "Picture" or "Input" ? "Common" : route;
            shell.OpenSection(route);
            Check(((UIElement)shell.FindName("LocalSettingsBody")).Visibility == Visibility.Collapsed &&
                  ((RadioButton)shell.FindName(destination + "Tab")).IsChecked == true,
                  route + " selects the matching navigation item and hides local controls");
        }
        shell.OpenSection("Home");
        Check(((UIElement)shell.FindName("HomePage")).Visibility == Visibility.Visible, "home shortcut returns to remote control");
        Check(settingsOptions.Content == null && manageAccess.IsEnabled, "home restores the access settings action");
        var home = (FrameworkElement)shell.Content;
        var address = (TextBox)shell.FindName("ConnectAddress");
        var connect = (Button)shell.FindName("RemoteButton");
        foreach (int width in new[] { 760, 980, 1180 }) {
            var size = new Size(width, 720);
            home.Measure(size);
            home.Arrange(new Rect(size));
            home.UpdateLayout();
            Point inputStart = address.TranslatePoint(new Point(), home);
            Point buttonStart = connect.TranslatePoint(new Point(), home);
            Check(Math.Abs(inputStart.Y - buttonStart.Y) < 1 &&
                  Math.Abs(address.ActualHeight - connect.ActualHeight) < 1 &&
                  address.ActualWidth > 0 && buttonStart.X + connect.ActualWidth <= width &&
                  Math.Abs(buttonStart.X - inputStart.X - address.ActualWidth - 8) < 1,
                  $"address and connect share a row without overlap at {width}");
        }
        var recentlyConnected = (ItemsControl)shell.FindName("HomeRecentHosts");
        var allDevices = (Button)shell.FindName("AllDevicesButton");
        var now = DateTimeOffset.UtcNow;
        for (int i = 0; i < 4; i++)
            shell.Hosts.Add(new HostProfile(Guid.NewGuid(), "设备 " + i, "192.0.2." + (10 + i), now.AddDays(-10),
                LastConnectedAt: now.AddMinutes(-i)));
        Check(recentlyConnected.Items.Count == 3 && ReferenceEquals(recentlyConnected.Items[0], shell.Hosts[0]) &&
              allDevices.Visibility == Visibility.Visible, "home surfaces the three most recently connected devices");
        shell.Hosts[3] = shell.Hosts[3] with { LastConnectedAt = now.AddMinutes(1) };
        Check(ReferenceEquals(recentlyConnected.Items[0], shell.Hosts[3]), "reconnecting promotes a device immediately");
        allDevices.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Check(((RadioButton)shell.FindName("DevicesTab")).IsChecked == true &&
              ((ListBox)shell.FindName("HostsList")).Items.Count == 4, "all saved devices remain reachable");
        shell.Hosts.Clear();
        shell.OpenSection("Home");
        Check(recentlyConnected.Items.IsEmpty && allDevices.Visibility == Visibility.Collapsed &&
              ((TextBlock)shell.FindName("NoDevicesHint")).Visibility == Visibility.Visible,
              "clearing device history returns home to its empty state");
        var guideLink = (Button)shell.FindName("GuideFromHome");
        guideLink.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        var guide = (Expander)shell.FindName("BeginnerGuide");
        var topics = (StackPanel)shell.FindName("GuideTopics");
        Check(((RadioButton)shell.FindName("SupportTab")).IsChecked == true && guide.IsExpanded,
            "home opens the offline guide inside Help");
        Check(topics.Children.OfType<Expander>().Count() == 7 &&
              topics.Children.OfType<Expander>().All(topic => ((StackPanel)topic.Content).Children.Count >= 2),
            "Help includes each complete topic from the shared publication");
        foreach (int width in new[] { 760, 980, 1180 }) {
            foreach (Expander topic in topics.Children) topic.IsExpanded = true;
            var size = new Size(width, 720);
            home.Measure(size);
            home.Arrange(new Rect(size));
            home.UpdateLayout();
            var right = guide.TranslatePoint(new Point(guide.ActualWidth, 0), home).X;
            Check(guide.ActualWidth > 200 && right <= width &&
                  topics.Children.OfType<Expander>().All(topic => topic.ActualWidth <= guide.ActualWidth),
                  $"expanded help topics fit the support column at {width}");
        }
        if (!SystemParameters.HighContrast)
        {
            int clearCount = 0;
            var logs = (LogViewerWindow)Activator.CreateInstance(typeof(LogViewerWindow), BindingFlags.Instance | BindingFlags.NonPublic,
                null, [new Action(() => clearCount++)], null)!;
            var logContent = (FrameworkElement)logs.Content;
            logContent.Measure(new Size(320, 380));
            logContent.Arrange(new Rect(0, 0, 320, 380));
            logContent.UpdateLayout();
            var toolbar = (WrapPanel)logs.FindName("LogActions");
            var buttons = toolbar.Children.OfType<Button>().ToArray();
            var buttonBounds = buttons.Select(button => new Rect(button.TranslatePoint(new Point(), toolbar), button.RenderSize)).ToArray();
            Check(buttonBounds.Length == 5 && buttonBounds.All(bounds => bounds.Width > 0 && bounds.Right <= toolbar.ActualWidth) &&
                  buttonBounds.Select(bounds => bounds.Y).Distinct().Count() > 1, "all log actions fit a narrow embedded log panel");
            foreach (bool accept in new[] { false, true })
            {
                var verifyClear = Dispatcher.CurrentDispatcher.InvokeAsync(() =>
                {
                    var modal = app.Windows.OfType<Window>().Single(item => item.IsVisible);
                    try
                    {
                        var confirmGrid = (Grid)((Border)modal.Content).Child;
                        var actions = confirmGrid.Children.OfType<WrapPanel>().Single().Children.OfType<Button>().ToArray();
                        Check(modal.Title == "清空客户端日志？" && actions[0].IsDefault && actions[0].IsCancel,
                            "clearing local logs prompts with cancel as the default");
                        if (accept) actions[1].RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                    }
                    finally { if (modal.IsVisible) modal.Close(); }
                }, DispatcherPriority.ApplicationIdle);
                ((Button)logs.FindName("ClearLogsButton")).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                verifyClear.Task.GetAwaiter().GetResult();
                Check(clearCount == (accept ? 1 : 0), accept ? "confirm clears logs once" : "close preserves existing logs");
            }
            Pump(WaitForAsync(() => ((TextBlock)logs.FindName("LogStatus")).Visibility == Visibility.Visible));
            logs.Close();
            var showDialog = type.Assembly.GetType("PiuLink.Desktop.DesktopDialog")!
                .GetMethod("Show", BindingFlags.Static | BindingFlags.NonPublic)!;
            foreach (bool accept in new[] { false, true })
            {
                var verify = Dispatcher.CurrentDispatcher.InvokeAsync(() =>
                {
                    var modal = app.Windows.OfType<Window>().Single(item => item.Title == "验证确认弹窗");
                    try
                    {
                        var surface = (Border)modal.Content;
                        var contentGrid = (Grid)surface.Child;
                        var body = contentGrid.Children.OfType<ScrollViewer>().Single();
                        var actions = contentGrid.Children.OfType<WrapPanel>().Single().Children.OfType<Button>().ToArray();
                        Check(body.ExtentHeight > body.ViewportHeight && actions[0].IsDefault &&
                              actions[0].IsCancel && !actions[1].IsDefault &&
                              actions.All(button => button.ActualHeight >= 40),
                            "long confirmation scrolls and leaves the full action row reachable with Cancel as default");
                        if (accept)
                        {
                            var preview = new RenderTargetBitmap((int)Math.Ceiling(surface.ActualWidth),
                                (int)Math.Ceiling(surface.ActualHeight), 96, 96, PixelFormats.Pbgra32);
                            var canvas = new DrawingVisual();
                            using (var drawing = canvas.RenderOpen())
                            {
                                var bounds = new Rect(surface.RenderSize);
                                drawing.DrawRectangle(modal.Background, null, bounds);
                                drawing.DrawRectangle(new VisualBrush(surface)
                                {
                                    ViewboxUnits = BrushMappingMode.Absolute,
                                    Viewbox = bounds,
                                    Stretch = Stretch.Fill,
                                }, null, bounds);
                            }
                            preview.Render(canvas);
                            var dialogEncoder = new PngBitmapEncoder();
                            dialogEncoder.Frames.Add(BitmapFrame.Create(preview));
                            using var file = File.Create(Path.Combine(directory, "desktop-confirmation.png"));
                            dialogEncoder.Save(file);
                            actions[1].RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                        }
                    }
                    finally
                    {
                        if (modal.IsVisible) modal.Close();
                    }
                }, DispatcherPriority.ApplicationIdle);
                var result = (MessageBoxResult)showDialog.Invoke(null, [
                    shell, string.Join("\n", Enumerable.Repeat("这里是一行长内容。", 50)), "验证确认弹窗",
                    MessageBoxButton.YesNo, MessageBoxImage.Warning, MessageBoxResult.No, "继续"
                ])!;
                verify.Task.GetAwaiter().GetResult();
                Check(result == (accept ? MessageBoxResult.Yes : MessageBoxResult.No),
                    accept ? "primary action accepts confirmation" : "closing the window declines confirmation");
            }
        }
        shell.Close();
        Console.WriteLine("UI evidence: " + directory);
    }
    private sealed class StopRecordingSession : IStreamSession
    {
        public int StopCount { get; private set; }
        public void Stop() => StopCount++;
        public int ExitCode => 0;
        public Task WaitForExitAsync(CancellationToken token = default) => Task.CompletedTask;
        public ValueTask DisposeAsync() => ValueTask.CompletedTask;
        public int MousePosition(short x, short y, short width, short height) => 0;
        public int MouseMove(short x, short y) => 0;
        public int MouseButton(int action, int button) => 0;
        public int Scroll(short amount) => 0;
        public int HScroll(short amount) => 0;
        public int Keyboard(short key, int action, byte modifiers) => 0;
    }

    private sealed class LocalSections : PiuLink.Desktop.ILocalSettings
    {
        private readonly Dictionary<string, FrameworkElement> _sections = new();
        public FrameworkElement GetAccessOptions() => GetSection("AccessOptions");
        public FrameworkElement GetSection(string section)
        {
            if (!_sections.TryGetValue(section, out var body))
                _sections[section] = body = new TextBox();
            return body;
        }
    }
}
