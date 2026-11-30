using System.Reflection;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media.Imaging;
using Avalonia.Threading;
using Avalonia.VisualTree;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Storage;
using PiuLink.Mac;

internal static class Program
{
    [STAThread]
    public static int Main(string[] args)
    {
        AppBuilder.Configure<App>().UsePlatformDetect().SetupWithoutStarting();
        var directory = Path.GetFullPath(args.FirstOrDefault() ?? Path.Combine(Path.GetTempPath(), "piulink-desktop-" + Guid.NewGuid()));
        Directory.CreateDirectory(directory);
        using var stop = new CancellationTokenSource(TimeSpan.FromSeconds(45));
        int result = 1;
        Dispatcher.UIThread.Post(async () =>
        {
            try { await CheckAsync(directory, stop.Token); result = 0; }
            catch (Exception error) { Console.Error.WriteLine(error); }
            finally { stop.Cancel(); }
        });
        Dispatcher.UIThread.MainLoop(stop.Token);
        return result;
    }

    private static async Task CheckAsync(string directory, CancellationToken token)
    {
        var repository = new JsonHostRepository(Path.Combine(directory, "hosts.json"));
        var first = new HostProfile(Guid.NewGuid(), "示例主机 A", "192.0.2.1", DateTimeOffset.UtcNow,
            RecentApplications: ["Desktop"], DisplayId: "previous-screen",
            StreamSettings: StreamProfile.Default with { DisplayMode = "borderless", EnableHdr = true });
        var second = new HostProfile(Guid.NewGuid(), "示例主机 B", "192.0.2.2", DateTimeOffset.UtcNow.AddDays(-1));
        await repository.SaveAsync([first, second], token);
        var window = (MainWindow)Activator.CreateInstance(typeof(MainWindow),
            BindingFlags.Instance | BindingFlags.NonPublic, null, [repository], null)!;
        try
        {
            window.Show();
            T Field<T>(string name) => (T)typeof(MainWindow).GetField(name, BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(window)!;
            T Control<T>(string label) where T : ContentControl =>
                window.GetVisualDescendants().OfType<T>().Single(item => Equals(item.Content, label));
            void Route(string label) => Control<RadioButton>(label).IsChecked = true;
            await WaitAsync(() => Field<Button>("connect").IsEffectivelyEnabled, token);
            Check(Field<ComboBox>("hosts").SelectedIndex == 0, "recent computer and app restore");
            foreach (var (route, heading) in new[] { ("我的设备", "我的设备"), ("串流设置", "画面、声音与输入"),
                         ("帮助与更新", "帮助与更新"), ("远程控制", "远程控制") })
            {
                Route(route);
                await Dispatcher.UIThread.InvokeAsync(() => { }, DispatcherPriority.Background);
                Check(window.GetVisualDescendants().OfType<TextBlock>().Any(text => text.Classes.Contains("page-title") && text.Text == heading),
                    "navigation displays " + heading);
            }
            Route("我的设备");
            Field<ComboBox>("managedHosts").SelectedIndex = 1;
            Check(Field<ComboBox>("hosts").SelectedIndex == 1 && !Field<Button>("disconnectInvite").IsEnabled,
                "management selection synchronizes and disables P2P disconnect for a direct host");
            Route("串流设置");
            var codec = Field<ComboBox>("codec");
            codec.SelectedItem = codec.Items.Single(item => item?.ToString() == "HEVC");
            Field<CheckBox>("muteOnBlur").IsChecked = true;
            Field<Button>("saveSettings").RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            await WaitAsync(() => Field<TextBlock>("status").Text?.Contains("已保存") == true, token);
            var saved = await repository.LoadAsync(token);
            Check(saved.Single(host => host.Id == second.Id).StreamSettings is { VideoCodec: "HEVC", MuteOnFocusLoss: true } &&
                  saved.Single(host => host.Id == first.Id).StreamSettings is { DisplayMode: "borderless", EnableHdr: true },
                "explicit save persists only the selected host");
            Route("我的设备");
            Field<ComboBox>("managedHosts").SelectedIndex = 0;
            Route("串流设置");
            Check(Field<ComboBox>("displayMode").SelectedItem?.ToString() == "无边框窗口" && Field<CheckBox>("hdr").IsChecked == true,
                "switching hosts restores their independent settings");
            var displayPicker = Field<ComboBox>("hostDisplay");
            Check(!displayPicker.IsEnabled && displayPicker.SelectedItem?.ToString() == "上次保存的屏幕",
                "stored explicit screen remains selected until host inventory is available");
            var setDisplayChoices = typeof(MainWindow).GetMethod("SetDisplayChoices", BindingFlags.NonPublic | BindingFlags.Instance)!;
            typeof(MainWindow).GetField("displayInventory", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(window,
                new PiuLink.Client.Core.Networking.HostDisplayInventory(false,
                    [new(0, "current-screen", "测试屏幕", true, false, 1920, 1080, false)], [], []));
            setDisplayChoices.Invoke(window, ["previous-screen"]);
            Check(displayPicker.IsEnabled && displayPicker.SelectedItem?.ToString() == "上次保存的屏幕已断开",
                "missing explicit screen remains visible instead of silently switching");
            displayPicker.SelectedIndex = 1;
            Field<Button>("saveSettings").RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            await WaitAsync(() => Field<Button>("saveSettings").IsEffectivelyEnabled, token);
            Check((await repository.LoadAsync(token)).Single(host => host.Id == first.Id).DisplayId == "current-screen",
                "choosing a display saves its stable identifier");
            Route("我的设备");
            Field<Button>("remove").RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            await WaitAsync(() => window.OwnedWindows.Count != 0, token);
            var dialog = window.OwnedWindows.Single();
            var cancel = dialog.GetVisualDescendants().OfType<Button>().Single(button => Equals(button.Content, "取消"));
            Check(cancel.IsDefault && cancel.IsCancel, "removal confirmation defaults to Cancel");
            cancel.RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            await WaitAsync(() => Field<Button>("remove").IsEffectivelyEnabled, token);
            Check((await repository.LoadAsync(token)).Count == 2, "cancel keeps both saved computers");
            var add = Control<Button>("添加主机");
            Field<TextBox>("address").Text = "192.0.2.3";
            Field<TextBox>("name").Text = "示例主机 C";
            add.RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            await WaitAsync(() => Field<TextBlock>("status").Text?.Contains("主机已保存") == true, token);
            Check((await repository.LoadAsync(token)).Any(host => host.Address == "192.0.2.3"), "add button saves an explicit address");
            Field<Button>("remove").RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            await WaitAsync(() => window.OwnedWindows.Count != 0, token);
            window.OwnedWindows.Single().GetVisualDescendants().OfType<Button>()
                .Single(button => Equals(button.Content, "移除记录"))
                .RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            await WaitAsync(() => Field<TextBlock>("status").Text?.Contains("已移除") == true, token);
            Check((await repository.LoadAsync(token)).Count == 2, "confirm removes only the selected fixture");
            Field<ComboBox>("managedHosts").SelectedIndex = 0;

            window.Width = 640;
            Route("远程控制");
            await Dispatcher.UIThread.InvokeAsync(() => { }, DispatcherPriority.Background);
            var size = window.ClientSize;
            Check(size.Width >= 640 && Field<Button>("connect").Bounds.Width >= 80, "compact workspace keeps the primary action usable");
            foreach (var (section, imageName) in new[] { ("远程控制", "desktop-workspace"), ("我的设备", "desktop-devices"),
                         ("串流设置", "desktop-settings"), ("帮助与更新", "desktop-support") })
            {
                Route(section);
                await Dispatcher.UIThread.InvokeAsync(() => { }, DispatcherPriority.Background);
                var grid = (Grid)window.Content!;
                var viewport = grid.Children.OfType<ScrollViewer>().Single();
                Check(viewport.Bounds.Right <= size.Width + 1 && viewport.Extent.Width <= viewport.Viewport.Width + 1,
                    section + " fits the compact content column");
                using var image = new RenderTargetBitmap(PixelSize.FromSize(size, 1), new Vector(96, 96));
                image.Render(window);
                image.Save(Path.Combine(directory, imageName + ".png"));
            }
        }
        finally { window.Close(); }
    }

    private static async Task WaitAsync(Func<bool> ready, CancellationToken token)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(6));
        while (!ready()) await Task.Delay(20, timeout.Token);
    }

    private static void Check(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
        Console.WriteLine("PASS " + message);
    }
}
