using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.Text.Json;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using PiuLink.Client.Core.Networking;
using QRCoder;

namespace PiuLink.Mac;

public sealed partial class MainWindow
{
    private readonly Dictionary<string, RadioButton> linuxRoutes = new(StringComparer.Ordinal);
    private LinuxHostPanelState? linuxHostState;

    private sealed class LinuxHostPanelState
    {
        internal bool Available;
        internal bool Busy;
        internal bool EngineReady;
        internal int HttpPort = HostEndpoint.DefaultSunshineHttpPort;
        internal int? CustomPort;
        internal string? HostName;
        internal string? CaptureBackend;
        internal string? InputBackend;
        internal string? Encoder;
        internal string? Inbox;
        internal bool Tailscale;
        internal string? InviteLink;
        internal Bitmap? InviteQrBitmap;
        internal string StatusSummary = "正在检查本机被控状态…";
        internal string Feedback = "";
        internal Action? SyncUi;
    }

    private void SelectLinuxRoute(string label)
    {
        if (linuxRoutes.TryGetValue(label, out var route))
            route.IsChecked = true;
    }

    private void DisposeLinuxHostResources()
    {
        if (linuxHostState is null) return;
        linuxHostState.InviteLink = null;
        var previous = linuxHostState.InviteQrBitmap;
        linuxHostState.InviteQrBitmap = null;
        linuxHostState.SyncUi?.Invoke();
        previous?.Dispose();
    }

    private void AttachLinuxHomeHeader(StackPanel home)
    {
        if (home.Children.Count == 0) return;
        var title = home.Children[0];
        home.Children.RemoveAt(0);

        var clientSettings = new MenuItem { Header = "客户端设置" };
        clientSettings.Click += (_, _) => SelectLinuxRoute("串流设置");
        var hostSettings = new MenuItem { Header = "被控端设置" };
        hostSettings.Click += (_, _) => SelectLinuxRoute(HostRoute);

        var settingsButton = new Button
        {
            Content = "设置 ▾",
            Classes = { "window-header-action" },
            VerticalAlignment = VerticalAlignment.Center,
            Flyout = new MenuFlyout { Items = { clientSettings, hostSettings } },
        };
        AutomationProperties.SetName(settingsButton, "设置菜单");

        var header = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("*,Auto"),
            ColumnSpacing = 12,
        };
        header.Children.Add(title);
        Grid.SetColumn(settingsButton, 1);
        header.Children.Add(settingsButton);
        home.Children.Insert(0, header);
    }

    private Control CreateLinuxHomeSplitBody(Control leftControls)
    {
        var rightCard = CreateLinuxHomeHostCard();
        var split = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("1.15*,0.85*"),
            RowDefinitions = new RowDefinitions("Auto,Auto"),
            ColumnSpacing = 16,
            RowSpacing = 16,
        };
        split.Children.Add(leftControls);
        Grid.SetColumn(rightCard, 1);
        Grid.SetRow(rightCard, 0);
        split.Children.Add(rightCard);

        void UpdateLayout(double width)
        {
            bool stacked = width > 0 && width < 540;
            split.ColumnDefinitions = stacked
                ? new ColumnDefinitions("*")
                : new ColumnDefinitions("1.15*,0.85*");
            Grid.SetColumn(rightCard, stacked ? 0 : 1);
            Grid.SetRow(rightCard, stacked ? 1 : 0);
        }

        split.SizeChanged += (_, change) => UpdateLayout(change.NewSize.Width);
        return split;
    }

    private LinuxHostPanelState EnsureLinuxHostState() => linuxHostState ??= new LinuxHostPanelState();

    private Control CreateLinuxHomeHostCard()
    {
        var state = EnsureLinuxHostState();
        var portSummary = new TextBlock { FontWeight = FontWeight.SemiBold, TextWrapping = TextWrapping.Wrap };
        var serviceSummary = new TextBlock { Classes = { "hint" }, TextWrapping = TextWrapping.Wrap };
        var qrImage = new Image { Width = 132, Height = 132 };
        RenderOptions.SetBitmapInterpolationMode(qrImage, BitmapInterpolationMode.None);
        AutomationProperties.SetName(qrImage, "本机被控邀请二维码");
        var qrContainer = new Border
        {
            Background = Brushes.White,
            Padding = new Thickness(8),
            CornerRadius = new CornerRadius(12),
            HorizontalAlignment = HorizontalAlignment.Center,
            IsVisible = false,
            Child = qrImage,
        };
        var inviteBox = new TextBox
        {
            IsReadOnly = true,
            IsVisible = false,
            FontSize = 12,
            Watermark = "邀请链接",
            HorizontalAlignment = HorizontalAlignment.Stretch,
        };
        var feedbackText = new TextBlock { Classes = { "hint" }, IsVisible = false, TextWrapping = TextWrapping.Wrap };

        var generateButton = new Button { Content = "生成邀请与二维码", Classes = { "connect" }, MinHeight = 36 };
        var copyButton = new Button { Content = "复制邀请", MinHeight = 36, IsVisible = false };
        var closeButton = new Button { Content = "关闭邀请", MinHeight = 36, IsVisible = false };
        var refreshButton = new Button { Content = "刷新本机状态", MinHeight = 36 };
        var fileButton = new Button { Content = "文件传输", MinHeight = 36 };
        var hostSettingsButton = new Button { Content = "被控端设置", MinHeight = 36 };

        generateButton.Click += async (_, _) => await GenerateLinuxHostInviteAsync();
        copyButton.Click += async (_, _) => await CopyLinuxHostInviteAsync();
        closeButton.Click += async (_, _) => await DisableLinuxHostInviteAsync();
        refreshButton.Click += async (_, _) => await RefreshLinuxHostStatusAsync(quiet: false);
        fileButton.Click += (_, _) => OpenLinuxFileSendWindow();
        hostSettingsButton.Click += (_, _) => SelectLinuxRoute(HostRoute);

        Action? previousSync = state.SyncUi;
        state.SyncUi = () =>
        {
            previousSync?.Invoke();
            bool hasTool = state.Available || File.Exists(LinuxFileSendWindow.HostTool);
            bool hasInvite = !string.IsNullOrEmpty(state.InviteLink) && state.InviteQrBitmap is not null;
            portSummary.Text = state.CustomPort is { } custom
                ? $"HTTP 端口：{custom}（自定义）"
                : $"HTTP 端口：{state.HttpPort}（默认）";
            serviceSummary.Text = state.StatusSummary;

            qrImage.Source = hasInvite ? state.InviteQrBitmap : null;
            qrContainer.IsVisible = hasInvite;
            inviteBox.Text = state.InviteLink ?? "";
            inviteBox.IsVisible = hasInvite;

            generateButton.IsEnabled = state.Available && !state.Busy;
            copyButton.IsVisible = closeButton.IsVisible = hasInvite;
            copyButton.IsEnabled = closeButton.IsEnabled = !state.Busy;
            refreshButton.IsEnabled = !state.Busy;
            fileButton.IsEnabled = hasTool && !state.Busy;
            hostSettingsButton.IsEnabled = true;

            feedbackText.Text = state.Feedback;
            feedbackText.IsVisible = !string.IsNullOrEmpty(state.Feedback);
        };
        state.SyncUi();

        return Card("让此电脑被连接",
            portSummary,
            serviceSummary,
            qrContainer,
            inviteBox,
            Flow(generateButton, copyButton, closeButton),
            Flow(refreshButton, fileButton, hostSettingsButton),
            feedbackText);
    }

    private Control CreateLinuxHostPage()
    {
        var state = EnsureLinuxHostState();
        var page = Page(HostRoute, "管理本机被控服务、设备配对、连接邀请与监听端口。");
        page.MaxWidth = 920;

        var statusSummary = new TextBlock { FontWeight = FontWeight.SemiBold, TextWrapping = TextWrapping.Wrap };
        var detailText = new TextBlock { Classes = { "hint" }, TextWrapping = TextWrapping.Wrap };
        var refreshStatusButton = new Button { Content = "刷新本机状态", Classes = { "connect" } };
        var transferButton = new Button { Content = "文件传输" };
        refreshStatusButton.Click += async (_, _) => await RefreshLinuxHostStatusAsync(quiet: false);
        transferButton.Click += (_, _) => OpenLinuxFileSendWindow();

        var pinBox = new TextBox
        {
            MaxLength = 4,
            Watermark = "4 位配对码",
            MinWidth = 140,
            HorizontalAlignment = HorizontalAlignment.Left,
        };
        var pairDeviceButton = new Button { Content = "配对设备", Classes = { "connect" } };
        var pinFeedback = new TextBlock { Classes = { "hint" }, IsVisible = false, TextWrapping = TextWrapping.Wrap };
        pairDeviceButton.Click += async (_, _) =>
        {
            var code = pinBox.Text?.Trim() ?? "";
            if (code.Length != 4 || !code.All(char.IsAsciiDigit))
            {
                pinFeedback.Text = "请输入客户端显示的 4 位数字配对码。";
                pinFeedback.IsVisible = true;
                return;
            }
            pinFeedback.IsVisible = false;
            var ok = await SubmitLinuxHostPinAsync(code);
            if (ok && !closed)
            {
                pinBox.Text = "";
                pinFeedback.Text = "配对请求已提交。";
                pinFeedback.IsVisible = true;
            }
            else if (!closed && !string.IsNullOrEmpty(state.Feedback))
            {
                pinFeedback.Text = state.Feedback;
                pinFeedback.IsVisible = true;
            }
        };

        var qrImage = new Image { Width = 152, Height = 152 };
        RenderOptions.SetBitmapInterpolationMode(qrImage, BitmapInterpolationMode.None);
        AutomationProperties.SetName(qrImage, "本机被控邀请二维码");
        var qrContainer = new Border
        {
            Background = Brushes.White,
            Padding = new Thickness(8),
            CornerRadius = new CornerRadius(12),
            HorizontalAlignment = HorizontalAlignment.Left,
            IsVisible = false,
            Child = qrImage,
        };
        var inviteBox = new TextBox
        {
            IsReadOnly = true,
            IsVisible = false,
            FontSize = 12,
            Watermark = "邀请链接",
            HorizontalAlignment = HorizontalAlignment.Stretch,
        };
        var generateInviteButton = new Button { Content = "生成邀请与二维码", Classes = { "connect" } };
        var copyInviteButton = new Button { Content = "复制邀请", IsVisible = false };
        var closeInviteButton = new Button { Content = "关闭邀请", IsVisible = false };
        var inviteFeedback = new TextBlock { Classes = { "hint" }, IsVisible = false, TextWrapping = TextWrapping.Wrap };
        generateInviteButton.Click += async (_, _) => await GenerateLinuxHostInviteAsync();
        copyInviteButton.Click += async (_, _) => await CopyLinuxHostInviteAsync();
        closeInviteButton.Click += async (_, _) => await DisableLinuxHostInviteAsync();

        var customPortToggle = new CheckBox { Content = "启用自定义被控端 HTTP 端口（默认 48989）" };
        var customPortInput = new TextBox
        {
            Watermark = "48989",
            MaxLength = 5,
            Width = 140,
            HorizontalAlignment = HorizontalAlignment.Left,
        };
        var savePortButton = new Button { Content = "保存端口", Classes = { "connect" } };
        var resetPortButton = new Button { Content = $"恢复默认 {HostEndpoint.DefaultSunshineHttpPort}" };
        var portFeedback = new TextBlock { Classes = { "hint" }, IsVisible = false, TextWrapping = TextWrapping.Wrap };
        bool syncingPortControls = false;
        int? lastKnownCustomPort = int.MinValue;

        customPortToggle.IsCheckedChanged += (_, _) =>
        {
            if (syncingPortControls) return;
            bool enabled = customPortToggle.IsChecked == true;
            customPortInput.IsEnabled = enabled && state.Available && !state.Busy;
            savePortButton.IsEnabled = enabled && state.Available && !state.Busy;
        };

        savePortButton.Click += async (_, _) =>
        {
            var raw = customPortInput.Text?.Trim();
            if (!int.TryParse(raw, NumberStyles.None, CultureInfo.InvariantCulture, out var port) ||
                port is < LanHostDiscoveryService.MinCustomPort or > LanHostDiscoveryService.MaxCustomPort)
            {
                portFeedback.Text = $"端口必须在 {LanHostDiscoveryService.MinCustomPort} 到 {LanHostDiscoveryService.MaxCustomPort} 之间。";
                portFeedback.IsVisible = true;
                return;
            }
            var savedOk = await SaveLinuxHostPortAsync(port);
            if (!closed)
            {
                portFeedback.Text = state.Feedback;
                portFeedback.IsVisible = !string.IsNullOrEmpty(state.Feedback);
                if (savedOk) status.Text = state.Feedback;
            }
        };

        resetPortButton.Click += async (_, _) =>
        {
            var resetOk = await SaveLinuxHostPortAsync(null);
            if (!closed)
            {
                portFeedback.Text = state.Feedback;
                portFeedback.IsVisible = !string.IsNullOrEmpty(state.Feedback);
                if (resetOk) status.Text = state.Feedback;
            }
        };

        Action? previousSync = state.SyncUi;
        state.SyncUi = () =>
        {
            previousSync?.Invoke();
            bool hasTool = state.Available || File.Exists(LinuxFileSendWindow.HostTool);
            bool hasInvite = !string.IsNullOrEmpty(state.InviteLink) && state.InviteQrBitmap is not null;

            statusSummary.Text = state.StatusSummary;
            var details = new List<string>
            {
                $"HTTP 端口：{state.HttpPort}" + (state.CustomPort.HasValue ? "（自定义）" : "（默认）")
            };
            if (!string.IsNullOrWhiteSpace(state.HostName)) details.Add($"主机名：{state.HostName}");
            if (!string.IsNullOrWhiteSpace(state.CaptureBackend)) details.Add($"采集：{state.CaptureBackend}");
            if (!string.IsNullOrWhiteSpace(state.InputBackend)) details.Add($"输入：{state.InputBackend}");
            if (!string.IsNullOrWhiteSpace(state.Encoder)) details.Add($"编码：{state.Encoder}");
            if (state.Tailscale) details.Add("Tailscale：在线");
            if (!string.IsNullOrWhiteSpace(state.Inbox)) details.Add($"收件目录：{state.Inbox}");
            detailText.Text = string.Join(" · ", details);

            refreshStatusButton.IsEnabled = !state.Busy;
            transferButton.IsEnabled = hasTool && !state.Busy;

            pinBox.IsEnabled = state.Available && !state.Busy;
            pairDeviceButton.IsEnabled = state.Available && !state.Busy;

            qrImage.Source = hasInvite ? state.InviteQrBitmap : null;
            qrContainer.IsVisible = hasInvite;
            inviteBox.Text = state.InviteLink ?? "";
            inviteBox.IsVisible = hasInvite;
            generateInviteButton.IsEnabled = state.Available && !state.Busy;
            copyInviteButton.IsVisible = closeInviteButton.IsVisible = hasInvite;
            copyInviteButton.IsEnabled = closeInviteButton.IsEnabled = !state.Busy;
            inviteFeedback.Text = state.Feedback;
            inviteFeedback.IsVisible = !string.IsNullOrEmpty(state.Feedback);

            if (lastKnownCustomPort != state.CustomPort)
            {
                lastKnownCustomPort = state.CustomPort;
                syncingPortControls = true;
                customPortToggle.IsChecked = state.CustomPort.HasValue;
                customPortInput.Text = (state.CustomPort ?? HostEndpoint.DefaultSunshineHttpPort).ToString(CultureInfo.InvariantCulture);
                syncingPortControls = false;
            }
            customPortToggle.IsEnabled = state.Available && !state.Busy;
            bool customEnabled = customPortToggle.IsChecked == true;
            customPortInput.IsEnabled = state.Available && !state.Busy && customEnabled;
            savePortButton.IsEnabled = state.Available && !state.Busy && customEnabled;
            resetPortButton.IsEnabled = state.Available && !state.Busy;
        };
        state.SyncUi();

        page.Children.Add(Card("服务状态",
            statusSummary,
            detailText,
            Flow(refreshStatusButton, transferButton)));

        page.Children.Add(Card("配对设备",
            new TextBlock { Classes = { "hint" }, Text = "客户端显示 4 位配对码时，在此输入并确认配对。切勿按陌生人要求远程配对。" },
            Label("客户端配对码", pinBox),
            Flow(pairDeviceButton),
            pinFeedback));

        page.Children.Add(Card("连接邀请与二维码",
            new TextBlock { Classes = { "hint" }, Text = "生成直连或 P2P 邀请链接，供手机、平板或其他电脑扫码或粘贴连接。" },
            qrContainer,
            inviteBox,
            Flow(generateInviteButton, copyInviteButton, closeInviteButton),
            inviteFeedback));

        page.Children.Add(Card("被控端端口（高级）",
            new TextBlock { Classes = { "hint" }, Text = "默认使用 48989（管理端口 48990）。修改后请重启 piulink-host.service 使服务监听新端口。" },
            customPortToggle,
            Label("自定义 HTTP 端口", customPortInput),
            Flow(savePortButton, resetPortButton),
            portFeedback));

        return page;
    }

    private Control CreateLinuxClientPortCard()
    {
        var initialCustom = ConfiguredCustomPort();
        var useCustom = new CheckBox
        {
            Content = "使用自定义默认与发现端口",
            IsChecked = initialCustom.HasValue,
        };
        var portBox = new TextBox
        {
            Watermark = HostEndpoint.DefaultSunshineHttpPort.ToString(CultureInfo.InvariantCulture),
            MaxLength = 5,
            Width = 140,
            HorizontalAlignment = HorizontalAlignment.Left,
            Text = (initialCustom ?? HostEndpoint.DefaultSunshineHttpPort).ToString(CultureInfo.InvariantCulture),
            IsEnabled = initialCustom.HasValue,
        };
        var applyButton = new Button
        {
            Content = "应用端口",
            Classes = { "connect" },
            IsEnabled = initialCustom.HasValue,
        };
        var resetButton = new Button
        {
            Content = $"恢复默认 {HostEndpoint.DefaultSunshineHttpPort}",
        };
        var feedback = new TextBlock { Classes = { "hint" }, IsVisible = false, TextWrapping = TextWrapping.Wrap };
        bool syncing = false;

        void SyncState(string? message = null)
        {
            bool customEnabled = useCustom.IsChecked == true;
            portBox.IsEnabled = customEnabled;
            applyButton.IsEnabled = customEnabled;
            if (message is not null)
            {
                feedback.Text = message;
                feedback.IsVisible = message.Length > 0;
            }
        }

        useCustom.IsCheckedChanged += (_, _) =>
        {
            if (syncing) return;
            bool enabled = useCustom.IsChecked == true;
            if (!enabled && ConfiguredCustomPort().HasValue)
            {
                SaveConfiguredCustomPort(null);
                status.Text = $"客户端默认与发现端口已恢复为 {HostEndpoint.DefaultSunshineHttpPort}。";
                SyncState($"已恢复默认端口 {HostEndpoint.DefaultSunshineHttpPort}。");
                return;
            }
            SyncState(enabled ? "请输入 1024 到 65514 之间的端口号后点击“应用端口”。" : "");
        };

        applyButton.Click += (_, _) =>
        {
            var raw = portBox.Text?.Trim();
            if (!int.TryParse(raw, NumberStyles.None, CultureInfo.InvariantCulture, out var port) ||
                port is < LanHostDiscoveryService.MinCustomPort or > LanHostDiscoveryService.MaxCustomPort)
            {
                var error = $"端口必须在 {LanHostDiscoveryService.MinCustomPort} 到 {LanHostDiscoveryService.MaxCustomPort} 之间。";
                SyncState(error);
                status.Text = error;
                return;
            }
            SaveConfiguredCustomPort(port);
            var applied = $"客户端默认与发现端口已设为 {port}。";
            status.Text = applied;
            SyncState(applied);
        };

        resetButton.Click += (_, _) =>
        {
            syncing = true;
            useCustom.IsChecked = false;
            portBox.Text = HostEndpoint.DefaultSunshineHttpPort.ToString(CultureInfo.InvariantCulture);
            syncing = false;
            SaveConfiguredCustomPort(null);
            var resetMessage = $"客户端默认与发现端口已恢复为 {HostEndpoint.DefaultSunshineHttpPort}。";
            status.Text = resetMessage;
            SyncState(resetMessage);
        };

        return Card("默认与发现端口（高级）",
            new TextBlock { Classes = { "hint" }, Text = "默认使用 48989 发现与连接未指定端口的主机；仅当对方主机使用自定义端口时启用。" },
            useCustom,
            Label("默认 HTTP 端口", portBox),
            Flow(applyButton, resetButton),
            feedback);
    }

    private void OpenLinuxFileSendWindow()
    {
        if (fileWindow != null) { fileWindow.Activate(); return; }
        fileWindow = new LinuxFileSendWindow();
        fileWindow.Closed += (_, _) => fileWindow = null;
        fileWindow.Show(this);
    }

    private static string? ResolveLinuxHostTool()
    {
        var overridePath = Environment.GetEnvironmentVariable("PIULINK_HOST_CLI");
        if (!string.IsNullOrWhiteSpace(overridePath) && File.Exists(overridePath))
            return overridePath;
        if (File.Exists(LinuxFileSendWindow.HostTool))
            return LinuxFileSendWindow.HostTool;
        if (OperatingSystem.IsLinux())
        {
            foreach (var dir in (Environment.GetEnvironmentVariable("PATH") ?? "").Split(Path.PathSeparator))
            {
                if (string.IsNullOrWhiteSpace(dir)) continue;
                var candidate = Path.Combine(dir, "piulink-host");
                if (File.Exists(candidate)) return candidate;
            }
        }
        return null;
    }

    private async Task<(int ExitCode, string Stdout, string Stderr)> RunLinuxHostCliAsync(
        string[] args, CancellationToken token, string? stdinLine = null)
    {
        var tool = ResolveLinuxHostTool()
            ?? throw new FileNotFoundException("未检测到 piulink-host。");
        using var callTimeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        callTimeout.CancelAfter(TimeSpan.FromSeconds(20));
        var ct = callTimeout.Token;

        var start = new ProcessStartInfo(tool)
        {
            UseShellExecute = false,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            RedirectStandardInput = stdinLine is not null,
        };
        foreach (var arg in args) start.ArgumentList.Add(arg);

        using var process = Process.Start(start)
            ?? throw new IOException("无法启动 piulink-host。");
        using var killRegistration = ct.Register(() =>
        {
            try { if (!process.HasExited) process.Kill(entireProcessTree: true); }
            catch (Exception error) when (error is InvalidOperationException or Win32Exception) { }
        });

        if (stdinLine is not null)
        {
            await process.StandardInput.WriteLineAsync(stdinLine.AsMemory(), ct);
            process.StandardInput.Close();
        }

        var stdoutTask = process.StandardOutput.ReadToEndAsync(ct);
        var stderrTask = process.StandardError.ReadToEndAsync(ct);
        await Task.WhenAll(stdoutTask, stderrTask, process.WaitForExitAsync(ct));
        return (process.ExitCode, await stdoutTask, await stderrTask);
    }

    private async Task RefreshLinuxHostStatusAsync(bool quiet)
    {
        var state = EnsureLinuxHostState();
        if (closed || state.Busy) return;
        var tool = ResolveLinuxHostTool();
        if (tool is null)
        {
            state.Available = false;
            state.EngineReady = false;
            state.HttpPort = HostEndpoint.DefaultSunshineHttpPort;
            state.CustomPort = null;
            state.HostName = null;
            state.CaptureBackend = null;
            state.InputBackend = null;
            state.Encoder = null;
            state.Inbox = null;
            state.Tailscale = false;
            state.StatusSummary = "未安装 piulink-host（当前仅可使用客户端远程控制）。";
            if (!quiet) state.Feedback = "未在本机检测到 piulink-host。";
            state.SyncUi?.Invoke();
            return;
        }

        state.Busy = true;
        state.Available = true;
        if (!quiet) state.Feedback = "";
        state.SyncUi?.Invoke();
        try
        {
            var result = await RunLinuxHostCliAsync(["doctor"], lifetime.Token);
            if (closed) return;
            if (!TryApplyDoctorJson(state, result.Stdout))
            {
                state.EngineReady = false;
                state.StatusSummary = "无法解析 piulink-host doctor 输出。";
                if (!quiet)
                {
                    var message = FirstMeaningfulLine(result.Stderr) ?? "piulink-host 未返回有效的状态 JSON。";
                    state.Feedback = message;
                    status.Text = message;
                }
            }
            else if (!quiet)
            {
                state.Feedback = state.EngineReady
                    ? $"本机被控运行中（HTTP {state.HttpPort}）。"
                    : "已读取本机状态：被控服务当前未运行。";
            }
        }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
        catch (OperationCanceledException)
        {
            if (!closed)
            {
                state.StatusSummary = "读取本机状态超时。";
                if (!quiet) state.Feedback = "piulink-host doctor 超时，请稍后重试。";
            }
        }
        catch (Exception error) when (error is IOException or Win32Exception or JsonException)
        {
            if (!closed)
            {
                state.Available = ResolveLinuxHostTool() is not null;
                state.EngineReady = false;
                state.StatusSummary = state.Available ? "读取本机状态失败。" : "未安装 piulink-host（当前仅可使用客户端远程控制）。";
                if (!quiet) state.Feedback = error.Message;
            }
        }
        finally
        {
            state.Busy = false;
            if (!closed) state.SyncUi?.Invoke();
        }
    }

    private static bool TryApplyDoctorJson(LinuxHostPanelState state, string stdout)
    {
        if (string.IsNullOrWhiteSpace(stdout)) return false;
        try
        {
            using var doc = JsonDocument.Parse(stdout);
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object) return false;
            state.Available = true;
            state.EngineReady = root.TryGetProperty("engineReady", out var ready) && ready.ValueKind == JsonValueKind.True;
            state.CustomPort = root.TryGetProperty("customPort", out var custom) && custom.ValueKind == JsonValueKind.Number
                ? custom.GetInt32()
                : null;
            state.HttpPort = root.TryGetProperty("httpPort", out var http) && http.ValueKind == JsonValueKind.Number
                ? http.GetInt32()
                : state.CustomPort ?? HostEndpoint.DefaultSunshineHttpPort;
            state.HostName = root.TryGetProperty("host", out var host) && host.ValueKind == JsonValueKind.String
                ? host.GetString() : null;
            state.CaptureBackend = root.TryGetProperty("captureBackend", out var cap) && cap.ValueKind == JsonValueKind.String
                ? cap.GetString() : null;
            state.InputBackend = root.TryGetProperty("inputBackend", out var input) && input.ValueKind == JsonValueKind.String
                ? input.GetString() : null;
            state.Encoder = root.TryGetProperty("encoder", out var enc) && enc.ValueKind == JsonValueKind.String
                ? enc.GetString() : null;
            state.Inbox = root.TryGetProperty("inbox", out var inbox) && inbox.ValueKind == JsonValueKind.String
                ? inbox.GetString() : null;
            state.Tailscale = root.TryGetProperty("tailscale", out var ts) && ts.ValueKind == JsonValueKind.True;
            state.StatusSummary = state.EngineReady
                ? "被控服务运行中 · 可生成邀请或直接连接。"
                : "被控服务未运行（请启动 piulink-host.service）。";
            return true;
        }
        catch (JsonException)
        {
            return false;
        }
    }

    private async Task GenerateLinuxHostInviteAsync()
    {
        var state = EnsureLinuxHostState();
        if (closed || state.Busy) return;
        if (ResolveLinuxHostTool() is null)
        {
            state.Available = false;
            state.Feedback = "未检测到 piulink-host，无法生成邀请。";
            state.SyncUi?.Invoke();
            return;
        }

        state.Busy = true;
        state.Feedback = "正在生成邀请链接…";
        state.SyncUi?.Invoke();
        try
        {
            var result = await RunLinuxHostCliAsync(["invite"], lifetime.Token);
            if (closed) return;
            if (result.ExitCode != 0)
            {
                state.Feedback = FirstMeaningfulLine(result.Stderr) ?? "生成邀请失败。";
                return;
            }
            var link = FirstMeaningfulLine(result.Stdout);
            if (string.IsNullOrWhiteSpace(link))
            {
                state.Feedback = "piulink-host invite 未返回邀请链接。";
                return;
            }
            SetLinuxHostInviteQr(state, link);
            state.Feedback = state.EngineReady
                ? "邀请已生成，可扫码或复制发送。"
                : "邀请已生成，请确认 piulink-host.service 已启动。";
            status.Text = "已生成本机连接邀请与二维码。";
        }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
        catch (OperationCanceledException)
        {
            if (!closed) state.Feedback = "生成邀请超时，请检查网络与信令服务。";
        }
        catch (Exception error) when (error is IOException or Win32Exception)
        {
            if (!closed) state.Feedback = "生成邀请失败：" + error.Message;
        }
        finally
        {
            state.Busy = false;
            if (!closed) state.SyncUi?.Invoke();
        }
    }

    private void SetLinuxHostInviteQr(LinuxHostPanelState state, string? link)
    {
        var previous = state.InviteQrBitmap;
        state.InviteLink = link;
        if (string.IsNullOrWhiteSpace(link))
        {
            state.InviteQrBitmap = null;
        }
        else
        {
            var pngBytes = PngByteQRCodeHelper.GetQRCode(link, QRCodeGenerator.ECCLevel.M, 8);
            using var stream = new MemoryStream(pngBytes);
            state.InviteQrBitmap = new Bitmap(stream);
        }
        state.SyncUi?.Invoke();
        previous?.Dispose();
    }

    private async Task CopyLinuxHostInviteAsync()
    {
        var state = EnsureLinuxHostState();
        if (closed || string.IsNullOrWhiteSpace(state.InviteLink)) return;
        if (Clipboard is not { } clipboard)
        {
            state.Feedback = "当前环境无法访问剪贴板。";
            state.SyncUi?.Invoke();
            return;
        }
        await clipboard.SetTextAsync(state.InviteLink);
        if (!closed)
        {
            state.Feedback = "已复制邀请链接。";
            status.Text = "已复制本机邀请链接。";
            state.SyncUi?.Invoke();
        }
    }

    private async Task DisableLinuxHostInviteAsync()
    {
        var state = EnsureLinuxHostState();
        if (closed || state.Busy) return;
        if (ResolveLinuxHostTool() is null)
        {
            SetLinuxHostInviteQr(state, null);
            return;
        }

        state.Busy = true;
        state.Feedback = "正在关闭邀请…";
        state.SyncUi?.Invoke();
        try
        {
            var result = await RunLinuxHostCliAsync(["invite-off"], lifetime.Token);
            if (closed) return;
            if (result.ExitCode != 0)
            {
                state.Feedback = FirstMeaningfulLine(result.Stderr) ?? "关闭邀请失败。";
                return;
            }
            SetLinuxHostInviteQr(state, null);
            state.Feedback = "已关闭邀请（旧邀请约 90 秒内失效）。";
            status.Text = "已关闭本机连接邀请。";
        }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
        catch (OperationCanceledException)
        {
            if (!closed) state.Feedback = "关闭邀请超时。";
        }
        catch (Exception error) when (error is IOException or Win32Exception)
        {
            if (!closed) state.Feedback = "关闭邀请失败：" + error.Message;
        }
        finally
        {
            state.Busy = false;
            if (!closed) state.SyncUi?.Invoke();
        }
    }

    private async Task<bool> SubmitLinuxHostPinAsync(string pin)
    {
        var state = EnsureLinuxHostState();
        if (closed || state.Busy) return false;
        if (ResolveLinuxHostTool() is null)
        {
            state.Available = false;
            state.Feedback = "未检测到 piulink-host。";
            state.SyncUi?.Invoke();
            return false;
        }

        state.Busy = true;
        state.Feedback = "正在提交配对码…";
        state.SyncUi?.Invoke();
        try
        {
            var result = await RunLinuxHostCliAsync(["pin"], lifetime.Token, stdinLine: pin);
            if (closed) return false;
            if (result.ExitCode != 0)
            {
                state.Feedback = FirstMeaningfulLine(result.Stderr) ?? "配对失败，请确认被控服务正在运行。";
                return false;
            }
            state.Feedback = "配对码已提交。";
            status.Text = "已向本机被控服务提交配对码。";
            return true;
        }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { return false; }
        catch (OperationCanceledException)
        {
            if (!closed) state.Feedback = "提交配对码超时。";
            return false;
        }
        catch (Exception error) when (error is IOException or Win32Exception)
        {
            if (!closed) state.Feedback = "提交配对码失败：" + error.Message;
            return false;
        }
        finally
        {
            state.Busy = false;
            if (!closed) state.SyncUi?.Invoke();
        }
    }

    private async Task<bool> SaveLinuxHostPortAsync(int? port)
    {
        var state = EnsureLinuxHostState();
        if (closed || state.Busy) return false;
        if (ResolveLinuxHostTool() is null)
        {
            state.Available = false;
            state.Feedback = "未检测到 piulink-host。";
            state.SyncUi?.Invoke();
            return false;
        }

        state.Busy = true;
        state.Feedback = port.HasValue ? $"正在保存端口 {port.Value}…" : "正在恢复默认端口 48989…";
        state.SyncUi?.Invoke();
        try
        {
            var arg = port.HasValue ? port.Value.ToString(CultureInfo.InvariantCulture) : "default";
            var result = await RunLinuxHostCliAsync(["port", arg], lifetime.Token);
            if (closed) return false;
            if (result.ExitCode != 0)
            {
                state.Feedback = FirstMeaningfulLine(result.Stderr) ?? "保存被控端端口失败。";
                return false;
            }

            if (TryApplyPortJson(state, result.Stdout))
            {
                state.Feedback = state.CustomPort is { } savedPort
                    ? $"已保存被控端端口 {savedPort}。重启服务后生效。"
                    : $"已恢复默认被控端端口 {HostEndpoint.DefaultSunshineHttpPort}。重启服务后生效。";
            }
            else
            {
                state.CustomPort = port;
                state.HttpPort = port ?? HostEndpoint.DefaultSunshineHttpPort;
                state.Feedback = port.HasValue
                    ? $"已保存被控端端口 {port.Value}。重启服务后生效。"
                    : $"已恢复默认被控端端口 {HostEndpoint.DefaultSunshineHttpPort}。重启服务后生效。";
            }
            return true;
        }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { return false; }
        catch (OperationCanceledException)
        {
            if (!closed) state.Feedback = "保存端口超时。";
            return false;
        }
        catch (Exception error) when (error is IOException or Win32Exception)
        {
            if (!closed) state.Feedback = "保存端口失败：" + error.Message;
            return false;
        }
        finally
        {
            state.Busy = false;
            if (!closed) state.SyncUi?.Invoke();
        }
    }

    private static bool TryApplyPortJson(LinuxHostPanelState state, string stdout)
    {
        if (string.IsNullOrWhiteSpace(stdout)) return false;
        try
        {
            using var doc = JsonDocument.Parse(stdout);
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object) return false;
            state.CustomPort = root.TryGetProperty("customPort", out var custom) && custom.ValueKind == JsonValueKind.Number
                ? custom.GetInt32()
                : null;
            state.HttpPort = root.TryGetProperty("httpPort", out var http) && http.ValueKind == JsonValueKind.Number
                ? http.GetInt32()
                : state.CustomPort ?? HostEndpoint.DefaultSunshineHttpPort;
            return true;
        }
        catch (JsonException)
        {
            return false;
        }
    }

    private static string? FirstMeaningfulLine(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        return text.Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .LastOrDefault();
    }
}
