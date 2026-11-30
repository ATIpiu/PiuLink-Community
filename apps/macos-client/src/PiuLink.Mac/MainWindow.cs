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
    private readonly JsonHostRepository repository = new(Path.Combine(DesktopPlatform.Config, "hosts.json"));
    private readonly CancellationTokenSource lifetime = new();
    private readonly StackPanel controls = new() { Spacing = 14 };
    private readonly ComboBox hosts = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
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
    private readonly CheckBox windowed = new() { Content = "窗口模式", IsChecked = true };
    private readonly CheckBox audioOnHost = new() { Content = "两端同时播放声音" };
    private readonly Button connect;
    private readonly Button refreshApps;
    private readonly Button pair;

    private List<HostProfile> saved = [];
    private (Guid HostId, HostEndpoint Endpoint, string Permit, long Issued)? pendingPermit;
    private bool loaded;
    private bool busy;
    private bool closed;
    private LinuxFileSendWindow? fileWindow;

    public MainWindow()
    {
        Title = $"PiuLink · {DesktopPlatform.Name}"; Width = 740; Height = 820; MinWidth = 520; MinHeight = 500;
        var root = new StackPanel { Margin = new Thickness(28), Spacing = 14 };
        root.Children.Add(new TextBlock { Text = "连接", FontSize = 28, FontWeight = FontWeight.SemiBold });
        root.Children.Add(new TextBlock { Classes = { "hint" }, Text = $"PiuLink for {DesktopPlatform.Name} · {typeof(MainWindow).Assembly.GetName().Version?.ToString(3)} 预览版" });
        root.Children.Add(controls);

        controls.Children.Add(Card("添加电脑", address, name,
            Flow(Action("添加主机", () => AddHost(false), "resolve"),
                Action("用邀请链接打洞", () => AddHost(true), "p2p"))));
        var manage = new Expander
        {
            Header = "管理已保存的电脑",
            Content = Flow(Action("移除所选主机", RemoveHost),
                Action("断开 P2P 连接", async () =>
                {
                    await HostEndpoint.DisconnectInviteAsync(SelectedHost().InviteLink);
                    status.Text = "P2P 连接已关闭。";
                }))
        };
        controls.Children.Add(Card("我的电脑", hosts, manage));

        connect = Action("开始串流", Stream, "stream");
        connect.Classes.Add("connect");
        refreshApps = Action("刷新应用", RefreshApps, "host");
        pair = Action("首次配对", Pair, "pair");
        controls.Children.Add(Card("桌面与应用", apps, Flow(connect, refreshApps, pair), accessNotice));
        status.Classes.Add("hint");
        root.Children.Add(status);
        var updateButton = new Button { Content = "检查更新" };
        PiuLink.Updates.UpdateInfo? offeredUpdate = null;
        var chooseBase = new Button { Content = "选择旧安装包", IsVisible = false };
        string? previousInstaller = null;
        chooseBase.Click += async (_, _) => {
            var files = await StorageProvider.OpenFilePickerAsync(new Avalonia.Platform.Storage.FilePickerOpenOptions {
                Title = "选择以前下载的 PiuLink 安装包", AllowMultiple = false
            });
            if (files.Count == 1 && files[0].Path.IsFile) {
                previousInstaller = files[0].Path.LocalPath;
                status.Text = $"将复用 {System.IO.Path.GetFileName(previousInstaller)}。";
            }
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
        root.Children.Add(Flow(updateButton, chooseBase));
        if (OperatingSystem.IsLinux())
        {
            var fileButton = new Button { Content = "发送文件" };
            var fileHint = new TextBlock { Classes = { "hint" } };
            void CheckLocalHost()
            {
                fileButton.IsEnabled = File.Exists(LinuxFileSendWindow.HostTool);
                fileHint.Text = fileButton.IsEnabled ? "发送到与本机配对的手机或平板。"
                    : "在本机安装 PiuLink Linux Host 后，可向配对的手机或平板发送文件。";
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
            root.Children.Add(Card("文件传输", fileHint, fileButton));
        }

        var options = new StackPanel { Spacing = 12 };
        options.Children.Add(Row(Label("分辨率", resolution), Label("帧率", fps), Label("码率 kbps", bitrate)));
        options.Children.Add(windowed);
        options.Children.Add(audioOnHost);
        options.Children.Add(Flow(keyMappingsButton));
        options.Children.Add(new TextBlock { Text = $"{EngineName}路径", FontWeight = FontWeight.SemiBold });
        options.Children.Add(new TextBlock { Classes = { "hint" }, Text = OperatingSystem.IsLinux()
            ? "整合版默认使用随包安装的接收引擎，也可填写其他兼容引擎的绝对路径。"
            : "可使用随包引擎或“应用程序”中的 Moonlight，也可指定可执行文件。" });
        options.Children.Add(engine);
        options.Children.Add(Action("查看日志", ShowLogs));
        var settings = new Expander { Header = "串流设置", Content = options, HorizontalContentAlignment = HorizontalAlignment.Stretch };
        root.Children.Add(settings);
        // Engine path and format controls must share the connection's busy state.
        controls.PropertyChanged += (_, change) =>
        {
            if (change.Property == IsEnabledProperty) settings.IsEnabled = controls.IsEnabled;
        };
        Content = new ScrollViewer { Content = root };

        hosts.SelectionChanged += (_, _) =>
        {
            accessNotice.IsVisible = false;
            apps.ItemsSource = null; apps.SelectedIndex = -1;
            if (hosts.SelectedIndex >= 0 && hosts.SelectedIndex < saved.Count)
            {
                var host = SelectedHost();
                var recent = host.RecentApplications?.Where(n => !string.IsNullOrWhiteSpace(n) && !n.StartsWith('-'))
                    .Distinct(StringComparer.Ordinal).ToArray() ?? [];
                apps.ItemsSource = recent;
                apps.SelectedIndex = recent.Length > 0 ? 0 : -1;
                status.Text = recent.Length > 0 ? "已选中上次使用的应用，可直接开始串流。" : "刷新应用后即可连接。";
                var profile = host.StreamSettings;
                SelectOption(resolution, profile?.Resolution ?? "1920x1080");
                SelectOption(fps, (profile?.FramesPerSecond ?? 60).ToString());
                SelectOption(bitrate, (profile?.BitrateKbps ?? 20000).ToString());
                windowed.IsChecked = profile == null || profile.DisplayMode == "windowed";
                audioOnHost.IsChecked = profile?.PlayAudioOnHost ?? false;
            }
            UpdateControls();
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
        UpdateControls();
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
        if (!box.Items.Contains(value)) box.Items.Add(value);
        box.SelectedItem = value;
    }
    private static StackPanel Row(params Control[] children)
    {
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12 };
        foreach (var child in children) row.Children.Add(child);
        return row;
    }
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

    private async Task<bool> ConfirmPeer(bool pairing, string? compare = null)
    {
        var host = SelectedHost();
        var prompt = new Window
        {
            Title = pairing ? "核对配对设备" : "核对本次连接",
            SizeToContent = SizeToContent.Height, Width = 420, CanResize = false,
            WindowStartupLocation = WindowStartupLocation.CenterOwner
        };
        var cancel = new Button { Content = "取消", IsCancel = true };
        var proceed = new Button { Content = pairing ? "确认配对" : "连接此电脑" };
        cancel.Click += (_, _) => prompt.Close(false);
        proceed.Click += (_, _) => prompt.Close(true);
        prompt.Content = new StackPanel
        {
            Margin = new Thickness(24), Spacing = 12,
            Children =
            {
                new TextBlock { Text = host.Name, FontSize = 20, TextWrapping = TextWrapping.Wrap },
                new TextBlock { Text = compare == null ? host.Address : $"请与主机首页核对设备标识 {compare}，一致后再继续。", TextWrapping = TextWrapping.Wrap },
                new TextBlock { Text = pairing
                    ? "反诈骗提醒：配对会保存设备关系。请通过熟悉的联系方式核对电脑主人，只与自己或认识的人配对。"
                    : "反诈骗提醒：请核对目标电脑。有人以退款、贷款或办案为由要求远程操作时，请取消连接。",
                    TextWrapping = TextWrapping.Wrap },
                Flow(cancel, proceed)
            }
        };
        return await prompt.ShowDialog<bool>(this);
    }

    private static StackPanel Label(string text, Control control) => new()
    { Spacing = 6, Children = { new TextBlock { Text = text }, control } };
    private Button Action(string text, Func<Task> action, string? stage = null)
    {
        var button = new Button { Content = text, MinHeight = 40 };
        button.Click += async (_, _) => await Run(action, stage);
        return button;
    }
    private void UpdateControls()
    {
        controls.IsEnabled = loaded && !busy;
        bool selected = hosts.SelectedIndex >= 0;
        pair.IsEnabled = refreshApps.IsEnabled = selected;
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
        hosts.ItemsSource = saved.Select(h => $"{h.Name} · {h.Address}").ToArray();
        hosts.SelectedIndex = selected.HasValue ? saved.FindIndex(h => h.Id == selected) : saved.Count > 0 ? 0 : -1;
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
        var endpoint = await HostEndpoint.ResolveAsync(input, token: lifetime.Token, useP2p: useP2p);
        var title = name.Text?.Trim();
        if (string.IsNullOrEmpty(title)) title = IsTunnelEndpoint(endpoint.Host) && invite != null ? $"Host {invite.HostId.ToString("N")[..8]}" : endpoint.Host;
        var existing = saved.FirstOrDefault(h => invite != null && h.InviteLink == invite.Link)
            ?? saved.FirstOrDefault(h => HostEndpoint.Parse(h.Address).MoonlightTarget.Equals(endpoint.MoonlightTarget, StringComparison.OrdinalIgnoreCase) && (invite == null || h.InviteLink == null));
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
        await HostEndpoint.DisconnectInviteAsync(host.InviteLink);
        var next = saved.Where(h => h.Id != host.Id).ToList();
        await repository.SaveAsync(next, lifetime.Token);
        saved = next; RenderHosts(); status.Text = "已移除本机的主机记录。";
    }
    private async Task<(string? Password, bool Once)?> ChooseAccess(UnixAccessTarget target, string status)
    {
        var dialog = new Window
        {
            Title = "连接授权", SizeToContent = SizeToContent.Height, Width = 430, CanResize = false,
            WindowStartupLocation = WindowStartupLocation.CenterOwner
        };
        var password = new TextBox { PasswordChar = '●', MaxLength = 128, Watermark = "连接密码" };
        var submit = new Button { Content = "使用密码", IsEnabled = false };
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
        dialog.Content = new StackPanel { Margin = new Thickness(22), Spacing = 12, Children =
        {
            new TextBlock { Text = $"{SelectedHost().Name} · {target.Fingerprint[..16]}", TextWrapping = TextWrapping.Wrap },
            new TextBlock { Text = prompt,
                TextWrapping = TextWrapping.Wrap }, password, Flow(cancel, submit, once)
        }};
        int choice = await dialog.ShowDialog<int>(this);
        string? value = choice == 1 ? password.Text : null;
        password.Text = "";
        return choice == 0 ? null : (value, choice == 2);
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
        var profile = (host.StreamSettings ?? StreamProfile.Default) with
        {
            Resolution = (string)resolution.SelectedItem!, FramesPerSecond = int.Parse((string)fps.SelectedItem!),
            BitrateKbps = int.Parse((string)bitrate.SelectedItem!), PlayAudioOnHost = audioOnHost.IsChecked == true,
            DisplayMode = windowed.IsChecked == true ? "windowed" :
                host.StreamSettings?.DisplayMode == "borderless" ? "borderless" : "fullscreen"
        };
        profile.Validate();
        if (string.IsNullOrWhiteSpace(app) || app.StartsWith("-", StringComparison.Ordinal))
            throw new ArgumentException("请选择有效的应用。");
        using var companion = new HostCompanionClient();
        string? permit = await RequestPermit(endpoint);
        if (permit != null) await companion.PrepareAsync(endpoint, null, profile, lifetime.Token, permit);
        Process launched;
        try { launched = Engine().LaunchExternalStream(endpoint, app, profile); }
        catch
        {
            if (permit != null) await companion.AbortAsync(endpoint);
            throw;
        }
        using var process = launched;
        status.Text = $"正在启动 {EngineName}…";
        var exit = process.WaitForExitAsync(lifetime.Token);
        if (await Task.WhenAny(exit, Task.Delay(750, lifetime.Token)) == exit) {
            await exit;
            if (permit != null) await companion.AbortAsync(endpoint);
            throw new IOException($"{EngineName} 启动后立即退出（{process.ExitCode}）。请检查引擎路径、配对和串流参数。");
        }
        status.Text = $"{EngineName} 正在运行。";
        var next = saved.Select(h => h.Id == host.Id ? h with {
            StreamSettings = profile, RecentApplications = [app], LastConnectedAt = DateTimeOffset.UtcNow, Address = endpoint.MoonlightTarget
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

    private Task<HostEndpoint> ResolveSelectedAsync()
    {
        var host = SelectedHost();
        return HostEndpoint.ResolveAsync(host.InviteLink ?? host.Address, host.Address, lifetime.Token,
            useP2p: host.InviteLink != null && IsTunnelEndpoint(host.Address));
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
        var clear = new Button { Content = "清空" };
        clear.Click += (_, _) => { LocalLog.Clear(); text.Text = "暂时没有日志。"; };
        window = new Window
        {
            Title = "PiuLink 日志", Width = 860, Height = 600,
            Content = new Grid
            {
                Margin = new Thickness(20), RowDefinitions = RowDefinitions.Parse("Auto,*"),
                Children =
                {
                    new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10, Children = { refresh, clear, upload } },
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
