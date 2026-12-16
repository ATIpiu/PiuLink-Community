using System.Diagnostics;
using System.Globalization;
using System.Net;
using System.Text;
using System.Text.RegularExpressions;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Layout;
using Avalonia.Media;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;

namespace PiuLink.Mac;

internal sealed class TerminalSessionWindow : Window
{
    private static readonly Regex AnsiEscapeRegex = new(
        @"\x1B(?:\][^\x07\x1B]*(?:\x07|\x1B\\)|\[[0-?]*[ -/]*[@-~]|[@-Z\\-_])",
        RegexOptions.Compiled);

    private readonly HostProfile device;
    private readonly HostEndpoint endpoint;
    private readonly HostTerminalClient terminalClient = new();
    private readonly CancellationTokenSource lifetime = new();

    private readonly TextBlock subtitleText = new() { Classes = { "muted" }, FontSize = 12 };
    private readonly Button refreshBtn = new() { Content = "刷新", Classes = { "secondary-matte" } };
    private readonly Border errorBanner = new()
    {
        Background = new SolidColorBrush(Color.Parse("#B3F4E7E1")),
        BorderBrush = new SolidColorBrush(Color.Parse("#40934D45")),
        BorderThickness = new Thickness(1),
        CornerRadius = new CornerRadius(12),
        Padding = new Thickness(14, 10),
        IsVisible = false
    };
    private readonly TextBlock errorBannerText = new()
    {
        Foreground = new SolidColorBrush(Color.Parse("#934D45")),
        FontSize = 13,
        TextWrapping = TextWrapping.Wrap
    };

    private readonly RadioButton standardModeRadio = new()
    {
        Content = "标准模式",
        GroupName = "TerminalMode",
        IsChecked = true,
        VerticalAlignment = VerticalAlignment.Center
    };
    private readonly RadioButton adminModeRadio = new()
    {
        Content = "管理员模式",
        GroupName = "TerminalMode",
        IsChecked = false,
        VerticalAlignment = VerticalAlignment.Center
    };
    private readonly CheckBox openRemoteWindowCheck = new()
    {
        Content = "同步打开远端终端窗口",
        IsChecked = true,
        VerticalAlignment = VerticalAlignment.Center
    };
    private readonly Button createAndAttachBtn = new()
    {
        Content = "新建并连接",
        Classes = { "accent-primary" }
    };

    private readonly TextBlock liveHeader = new() { Text = "运行中会话", FontSize = 15, FontWeight = FontWeight.SemiBold };
    private readonly StackPanel liveList = new() { Spacing = 10 };
    private readonly TextBlock historyHeader = new() { Text = "历史会话", FontSize = 15, FontWeight = FontWeight.SemiBold, Margin = new Thickness(0, 8, 0, 0) };
    private readonly StackPanel historyList = new() { Spacing = 10 };

    private TerminalSessionListResponse currentList;
    private bool busy;
    private bool closed;

    internal TerminalSessionWindow(HostProfile device, HostEndpoint endpoint, TerminalSessionListResponse initialList)
    {
        this.device = device;
        this.endpoint = endpoint;
        currentList = initialList;

        Title = $"远程终端 · {device.Name}";
        Width = 680;
        Height = 620;
        MinWidth = 540;
        MinHeight = 460;
        Background = new SolidColorBrush(Color.Parse("#F4F6F1"));
        WindowStartupLocation = WindowStartupLocation.CenterOwner;

        errorBanner.Child = errorBannerText;

        var headerGrid = new Grid
        {
            ColumnDefinitions = ColumnDefinitions.Parse("*,Auto"),
            ColumnSpacing = 12
        };
        headerGrid.Children.Add(new StackPanel
        {
            Spacing = 3,
            Children =
            {
                new TextBlock { Text = "远程终端", FontSize = 24, FontWeight = FontWeight.SemiBold },
                subtitleText
            }
        });
        Grid.SetColumn(refreshBtn, 1);
        refreshBtn.VerticalAlignment = VerticalAlignment.Center;
        headerGrid.Children.Add(refreshBtn);

        var modeRow = new WrapPanel
        {
            ItemSpacing = 16,
            LineSpacing = 8,
            VerticalAlignment = VerticalAlignment.Center,
            Children = { standardModeRadio, adminModeRadio }
        };

        var createRow = new Grid
        {
            ColumnDefinitions = ColumnDefinitions.Parse("*,Auto"),
            ColumnSpacing = 12
        };
        createRow.Children.Add(openRemoteWindowCheck);
        Grid.SetColumn(createAndAttachBtn, 1);
        createRow.Children.Add(createAndAttachBtn);

        var createCard = new Border
        {
            Background = new SolidColorBrush(Color.Parse("#CCFFFFFF")),
            BorderBrush = new SolidColorBrush(Color.Parse("#33607F81")),
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(16),
            Padding = new Thickness(16),
            Child = new StackPanel
            {
                Spacing = 12,
                Children =
                {
                    new TextBlock { Text = "新建会话", FontSize = 14, FontWeight = FontWeight.SemiBold },
                    modeRow,
                    createRow
                }
            }
        };

        var bodyStack = new StackPanel
        {
            Margin = new Thickness(24),
            Spacing = 14,
            Children =
            {
                headerGrid,
                errorBanner,
                createCard,
                liveHeader,
                liveList,
                historyHeader,
                historyList
            }
        };

        Content = new ScrollViewer
        {
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
            Content = bodyStack
        };

        refreshBtn.Click += async (_, _) => await RunOperationAsync(RefreshSessionsAsync);
        createAndAttachBtn.Click += async (_, _) => await RunOperationAsync(CreateAndAttachAsync);

        Closed += (_, _) =>
        {
            closed = true;
            lifetime.Cancel();
            lifetime.Dispose();
            terminalClient.Dispose();
        };

        RenderSessions();
    }

    private void ShowError(string? message)
    {
        if (string.IsNullOrWhiteSpace(message))
        {
            errorBanner.IsVisible = false;
            errorBannerText.Text = "";
        }
        else
        {
            errorBannerText.Text = message;
            errorBanner.IsVisible = true;
        }
    }

    private void SetBusy(bool value)
    {
        busy = value;
        refreshBtn.IsEnabled = !busy;
        createAndAttachBtn.IsEnabled = !busy;
        standardModeRadio.IsEnabled = !busy;
        adminModeRadio.IsEnabled = !busy && currentList.SupportsAdmin;
        openRemoteWindowCheck.IsEnabled = !busy;
    }

    private async Task RunOperationAsync(Func<CancellationToken, Task> action)
    {
        if (closed || busy) return;
        SetBusy(true);
        ShowError(null);
        try
        {
            await action(lifetime.Token);
        }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested)
        {
        }
        catch (HostTerminalException ex)
        {
            if (!closed)
            {
                var detail = ex.StatusCode == HttpStatusCode.Forbidden &&
                             string.Equals(ex.ErrorCode, "admin_elevation_denied", StringComparison.OrdinalIgnoreCase)
                    ? $"管理员权限被拒绝：{ex.Message}"
                    : ex.Message;
                ShowError(detail);
            }
        }
        catch (Exception ex)
        {
            if (!closed) ShowError(ex.Message);
        }
        finally
        {
            if (!closed)
            {
                SetBusy(false);
                RenderSessions();
            }
        }
    }

    private async Task RefreshSessionsAsync(CancellationToken token)
    {
        currentList = await terminalClient.ListSessionsAsync(endpoint, token);
    }

    private async Task CreateAndAttachAsync(CancellationToken token)
    {
        var isAdmin = adminModeRadio.IsChecked == true && currentList.SupportsAdmin;
        var request = new CreateTerminalSessionRequest(
            Mode: isAdmin ? "admin" : "standard",
            OpenLocalWindow: openRemoteWindowCheck.IsChecked == true);
        var created = await terminalClient.CreateSessionAsync(endpoint, request, token);
        LaunchLocalTerminalAttach(endpoint, created.Id, BuildWindowTitle(created));
        try
        {
            currentList = await terminalClient.ListSessionsAsync(endpoint, token);
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            await LocalLog.WriteAsync("Post-create session refresh failed: " + ex.Message);
        }
    }

    private void RenderSessions()
    {
        var platformLabel = string.IsNullOrWhiteSpace(currentList.Platform) ? "远端主机" : currentList.Platform;
        var shellLabel = string.IsNullOrWhiteSpace(currentList.DefaultShell) ? "默认 Shell" : currentList.DefaultShell;
        subtitleText.Text = $"{device.Name} ({endpoint.Host}) · {platformLabel} · {shellLabel}";

        adminModeRadio.IsEnabled = !busy && currentList.SupportsAdmin;
        if (!currentList.SupportsAdmin)
        {
            adminModeRadio.IsChecked = false;
            standardModeRadio.IsChecked = true;
            ToolTip.SetTip(adminModeRadio, "当前远端主机不支持管理员模式");
        }
        else
        {
            ToolTip.SetTip(adminModeRadio, "在远端主机上以管理员权限启动终端会话");
        }

        var sessions = currentList.Sessions ?? [];
        var live = sessions.Where(s => s.IsLive).OrderByDescending(s => s.LastActiveAtUtc).ToList();
        var history = sessions.Where(s => !s.IsLive).OrderByDescending(s => s.LastActiveAtUtc).ToList();

        liveHeader.Text = $"运行中会话 ({live.Count})";
        liveList.Children.Clear();
        if (live.Count == 0)
        {
            liveList.Children.Add(EmptyHintCard("暂无运行中的会话，可在上方新建并连接。"));
        }
        else
        {
            foreach (var session in live)
                liveList.Children.Add(BuildLiveSessionCard(session));
        }

        historyHeader.Text = $"历史会话 ({history.Count})";
        historyList.Children.Clear();
        if (history.Count == 0)
        {
            historyList.Children.Add(EmptyHintCard("暂无历史会话记录。"));
        }
        else
        {
            foreach (var session in history)
                historyList.Children.Add(BuildHistorySessionCard(session));
        }
    }

    private Control BuildLiveSessionCard(TerminalSessionInfo session)
    {
        var shortId = FormatShortId(session);
        var title = string.IsNullOrWhiteSpace(session.Title) ? (string.IsNullOrWhiteSpace(session.Shell) ? "终端会话" : session.Shell) : session.Title;

        var topRow = new WrapPanel
        {
            ItemSpacing = 8,
            LineSpacing = 4,
            VerticalAlignment = VerticalAlignment.Center,
            Children =
            {
                BuildPillBadge($"#{shortId}", "#E6ECEA", "#24323A", monospace: true),
                new TextBlock { Text = title, FontSize = 14, FontWeight = FontWeight.SemiBold, VerticalAlignment = VerticalAlignment.Center },
                BuildModeBadge(session.IsAdmin)
            }
        };

        var metaParts = new List<string> { $"最近活跃 {FormatRelativeTime(session.LastActiveAtUtc)}" };
        if (session.AttachedClients > 0) metaParts.Add($"已连接 {session.AttachedClients}");
        if (session.LocalWindowOpen) metaParts.Add("远端窗口已打开");
        var metaText = new TextBlock
        {
            Text = string.Join(" · ", metaParts),
            Classes = { "muted" },
            FontSize = 12
        };

        var resumeBtn = new Button { Content = "继续会话", Classes = { "accent-primary" }, IsEnabled = !busy };
        resumeBtn.Click += async (_, _) => await RunOperationAsync(_ =>
        {
            LaunchLocalTerminalAttach(endpoint, session.Id, BuildWindowTitle(session));
            return Task.CompletedTask;
        });

        var remoteWindowBtn = new Button { Content = "远端窗口", Classes = { "secondary-matte" }, IsEnabled = !busy };
        remoteWindowBtn.Click += async (_, _) => await RunOperationAsync(async ct =>
        {
            await terminalClient.OpenLocalWindowAsync(endpoint, session.Id, ct);
            currentList = await terminalClient.ListSessionsAsync(endpoint, ct);
        });

        var terminateBtn = new Button { Content = "结束会话", Classes = { "danger-matte" }, IsEnabled = !busy };
        terminateBtn.Click += async (_, _) =>
        {
            if (!await ConfirmActionAsync("结束远程终端会话", $"确定要结束会话 #{shortId}（{title}）吗？正在运行的命令将被终止。", "结束会话"))
                return;
            await RunOperationAsync(async ct =>
            {
                await terminalClient.DeleteSessionAsync(endpoint, session.Id, removeHistory: false, ct);
                currentList = await terminalClient.ListSessionsAsync(endpoint, ct);
            });
        };

        var actions = new WrapPanel
        {
            ItemSpacing = 8,
            LineSpacing = 6,
            Margin = new Thickness(0, 4, 0, 0),
            Children = { resumeBtn, remoteWindowBtn, terminateBtn }
        };

        var stack = new StackPanel { Spacing = 6, Children = { topRow, metaText } };
        var preview = CleanPreview(session.Preview);
        if (!string.IsNullOrWhiteSpace(preview))
        {
            stack.Children.Add(new Border
            {
                Background = new SolidColorBrush(Color.Parse("#F0F4F2")),
                BorderBrush = new SolidColorBrush(Color.Parse("#22324E58")),
                BorderThickness = new Thickness(1),
                CornerRadius = new CornerRadius(8),
                Padding = new Thickness(10, 6),
                Child = new TextBlock
                {
                    Text = preview,
                    FontFamily = FontFamily.Parse("Menlo, Consolas, monospace"),
                    FontSize = 11,
                    Foreground = new SolidColorBrush(Color.Parse("#3C4F57")),
                    TextTrimming = TextTrimming.CharacterEllipsis,
                    MaxLines = 2,
                    TextWrapping = TextWrapping.Wrap
                }
            });
        }
        stack.Children.Add(actions);

        return WrapCard(stack);
    }

    private Control BuildHistorySessionCard(TerminalSessionInfo session)
    {
        var shortId = FormatShortId(session);
        var title = string.IsNullOrWhiteSpace(session.Title) ? (string.IsNullOrWhiteSpace(session.Shell) ? "终端会话" : session.Shell) : session.Title;
        var exitCode = session.ExitCode;
        var exitText = exitCode.HasValue ? $"退出码 {exitCode.Value}" : "已结束";
        var exitBg = exitCode is null or 0 ? "#E3EFE8" : "#F4E3DF";
        var exitFg = exitCode is null or 0 ? "#35634C" : "#934D45";

        var topRow = new WrapPanel
        {
            ItemSpacing = 8,
            LineSpacing = 4,
            VerticalAlignment = VerticalAlignment.Center,
            Children =
            {
                BuildPillBadge($"#{shortId}", "#E6ECEA", "#24323A", monospace: true),
                new TextBlock { Text = title, FontSize = 14, FontWeight = FontWeight.SemiBold, VerticalAlignment = VerticalAlignment.Center },
                BuildModeBadge(session.IsAdmin),
                BuildPillBadge(exitText, exitBg, exitFg)
            }
        };

        var timeText = new TextBlock
        {
            Text = $"结束时间 {FormatAbsoluteTime(session.LastActiveAtUtc)}",
            Classes = { "muted" },
            FontSize = 12
        };

        var viewBtn = new Button { Content = "查看记录", Classes = { "secondary-matte" }, IsEnabled = !busy };
        viewBtn.Click += async (_, _) => await RunOperationAsync(async ct =>
        {
            var transcript = await terminalClient.GetTranscriptAsync(endpoint, session.Id, ct);
            ShowTranscriptDialog(session, transcript);
        });

        var deleteBtn = new Button { Content = "删除记录", Classes = { "danger-matte" }, IsEnabled = !busy };
        deleteBtn.Click += async (_, _) =>
        {
            if (!await ConfirmActionAsync("删除历史终端记录", $"确定要永久删除会话 #{shortId}（{title}）的历史输出记录吗？", "删除记录"))
                return;
            await RunOperationAsync(async ct =>
            {
                await terminalClient.DeleteSessionAsync(endpoint, session.Id, removeHistory: true, ct);
                currentList = await terminalClient.ListSessionsAsync(endpoint, ct);
            });
        };

        var actions = new WrapPanel
        {
            ItemSpacing = 8,
            LineSpacing = 6,
            Margin = new Thickness(0, 4, 0, 0),
            Children = { viewBtn, deleteBtn }
        };

        return WrapCard(new StackPanel { Spacing = 6, Children = { topRow, timeText, actions } });
    }

    private async Task<bool> ConfirmActionAsync(string title, string message, string confirmLabel)
    {
        var cancelBtn = new Button { Content = "取消", Classes = { "secondary-matte" } };
        var okBtn = new Button { Content = confirmLabel, Classes = { "danger-matte" } };
        var dialog = new Window
        {
            Title = title,
            Width = 420,
            SizeToContent = SizeToContent.Height,
            CanResize = false,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new Border
            {
                Padding = new Thickness(20),
                Child = new StackPanel
                {
                    Spacing = 14,
                    Children =
                    {
                        new TextBlock { Text = title, FontSize = 15, FontWeight = FontWeight.SemiBold },
                        new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap, Classes = { "muted" } },
                        new StackPanel
                        {
                            Orientation = Orientation.Horizontal,
                            HorizontalAlignment = HorizontalAlignment.Right,
                            Spacing = 8,
                            Children = { cancelBtn, okBtn }
                        }
                    }
                }
            }
        };
        cancelBtn.Click += (_, _) => dialog.Close(false);
        okBtn.Click += (_, _) => dialog.Close(true);
        return await dialog.ShowDialog<bool>(this);
    }

    private void ShowTranscriptDialog(TerminalSessionInfo session, TerminalTranscriptResponse transcript)
    {
        var shortId = string.IsNullOrWhiteSpace(transcript.ShortId) ? FormatShortId(session) : transcript.ShortId;
        var decoded = StripAnsi(transcript.DecodeUtf8());
        if (string.IsNullOrEmpty(decoded))
            decoded = "（无输出记录）";

        var textBox = new TextBox
        {
            Text = decoded,
            IsReadOnly = true,
            AcceptsReturn = true,
            TextWrapping = TextWrapping.NoWrap,
            FontFamily = FontFamily.Parse("Menlo, Consolas, monospace"),
            FontSize = 12,
            Background = new SolidColorBrush(Color.Parse("#FFFFFF"))
        };
        ScrollViewer.SetHorizontalScrollBarVisibility(textBox, ScrollBarVisibility.Auto);
        ScrollViewer.SetVerticalScrollBarVisibility(textBox, ScrollBarVisibility.Auto);

        var copyBtn = new Button { Content = "复制记录", Classes = { "secondary-matte" } };
        var closeBtn = new Button { Content = "关闭", Classes = { "accent-primary" } };
        var copyHint = new TextBlock { Classes = { "muted" }, FontSize = 12, VerticalAlignment = VerticalAlignment.Center };

        var headerInfo = new TextBlock
        {
            Text = $"#{shortId} · {session.Title} · {(session.IsAdmin ? "管理员模式" : "标准模式")}" +
                   (transcript.ExitCode.HasValue ? $" · 退出码 {transcript.ExitCode.Value}" : ""),
            FontSize = 13,
            FontWeight = FontWeight.SemiBold,
            VerticalAlignment = VerticalAlignment.Center
        };

        var dialog = new Window
        {
            Title = $"会话记录 · #{shortId}",
            Width = 820,
            Height = 560,
            MinWidth = 520,
            MinHeight = 380,
            Background = new SolidColorBrush(Color.Parse("#F3F7F5")),
            WindowStartupLocation = WindowStartupLocation.CenterOwner
        };

        copyBtn.Click += async (_, _) =>
        {
            if (dialog.Clipboard != null)
            {
                await dialog.Clipboard.SetTextAsync(decoded);
                copyHint.Text = "已复制到剪贴板。";
            }
        };
        closeBtn.Click += (_, _) => dialog.Close();

        var toolbar = new Grid
        {
            ColumnDefinitions = ColumnDefinitions.Parse("*,Auto"),
            ColumnSpacing = 12
        };
        toolbar.Children.Add(headerInfo);
        var btnWrap = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 8,
            Children = { copyHint, copyBtn, closeBtn }
        };
        Grid.SetColumn(btnWrap, 1);
        toolbar.Children.Add(btnWrap);

        var layout = new Grid
        {
            Margin = new Thickness(20),
            RowDefinitions = RowDefinitions.Parse("Auto,*"),
            RowSpacing = 12,
            Children = { toolbar, textBox }
        };
        Grid.SetRow(textBox, 1);
        dialog.Content = layout;
        dialog.Show(this);
    }

    private string BuildWindowTitle(TerminalSessionInfo session)
    {
        var label = string.IsNullOrWhiteSpace(session.Title) ? device.Name : $"{device.Name} · {session.Title}";
        return label;
    }

    internal static void LaunchLocalTerminalAttach(HostEndpoint endpoint, string sessionId, string? title)
    {
        var commandArgs = BuildAttachCommandArgs(endpoint, sessionId, title);
        if (OperatingSystem.IsMacOS())
        {
            var shellCommand = string.Join(" ", commandArgs.Select(QuotePosixArg));
            var escaped = EscapeAppleScriptString(shellCommand);
            var script = $"tell application \"Terminal\"\n  activate\n  do script \"{escaped}\"\nend tell";
            var startInfo = new ProcessStartInfo("osascript") { UseShellExecute = false };
            startInfo.ArgumentList.Add("-e");
            startInfo.ArgumentList.Add(script);
            if (Process.Start(startInfo) == null)
                throw new IOException("无法启动 macOS 终端应用。");
        }
        else if (OperatingSystem.IsLinux())
        {
            if (!TryLaunchLinuxTerminal(commandArgs) && !TryLaunchProcess("xterm", ["-e", .. commandArgs]))
            {
                var printable = string.Join(" ", commandArgs.Select(QuotePosixArg));
                throw new IOException($"未找到可用系统终端，请手动执行：{printable}");
            }
        }
        else if (OperatingSystem.IsWindows())
        {
            var startInfo = new ProcessStartInfo(commandArgs[0]) { UseShellExecute = true };
            for (var i = 1; i < commandArgs.Length; i++)
                startInfo.ArgumentList.Add(commandArgs[i]);
            if (Process.Start(startInfo) == null)
                throw new IOException("无法启动本地终端进程。");
        }
        else
        {
            throw new PlatformNotSupportedException("当前平台暂不支持启动外部终端窗口。");
        }
    }

    internal static string[] BuildAttachCommandArgs(HostEndpoint endpoint, string sessionId, string? title)
    {
        var args = new List<string>();
        var processPath = Environment.ProcessPath;
        var fileName = Path.GetFileNameWithoutExtension(processPath ?? "");
        var isDotnetHost = string.Equals(fileName, "dotnet", StringComparison.OrdinalIgnoreCase);

        if (!string.IsNullOrWhiteSpace(processPath) && !isDotnetHost)
        {
            args.Add(processPath);
        }
        else
        {
            var dotnetExe = string.IsNullOrWhiteSpace(processPath) ? "dotnet" : processPath;
            var assemblyLocation = typeof(Program).Assembly.Location;
            if (string.IsNullOrWhiteSpace(assemblyLocation))
                assemblyLocation = Path.Combine(AppContext.BaseDirectory, "PiuLink.Mac.dll");
            args.Add(dotnetExe);
            args.Add(assemblyLocation);
        }

        args.Add("--terminal-attach");
        args.Add("--host");
        args.Add(endpoint.Host);
        args.Add("--port");
        args.Add(endpoint.Port.ToString(CultureInfo.InvariantCulture));
        args.Add("--session");
        args.Add(sessionId);
        if (!string.IsNullOrWhiteSpace(title))
        {
            args.Add("--title");
            args.Add(title.Trim());
        }

        return [.. args];
    }

    internal static bool TryLaunchLinuxTerminal(string[] commandArgs)
    {
        foreach (var (exe, prefix) in new (string, string[])[]
        {
            ("x-terminal-emulator", ["-e"]),
            ("gnome-terminal", ["--"]),
            ("konsole", ["-e"])
        })
        {
            if (TryLaunchProcess(exe, [.. prefix, .. commandArgs])) return true;
        }
        return false;
    }

    internal static bool TryLaunchProcess(string fileName, string[] args)
    {
        try
        {
            var info = new ProcessStartInfo(fileName) { UseShellExecute = false };
            foreach (var arg in args) info.ArgumentList.Add(arg);
            return Process.Start(info) != null;
        }
        catch (Exception ex) when (ex is System.ComponentModel.Win32Exception or InvalidOperationException)
        {
            return false;
        }
    }

    private static string QuotePosixArg(string arg) =>
        "'" + arg.Replace("'", "'\\''", StringComparison.Ordinal) + "'";

    private static string EscapeAppleScriptString(string value) =>
        value.Replace("\\", "\\\\", StringComparison.Ordinal)
             .Replace("\"", "\\\"", StringComparison.Ordinal);

    private static Border WrapCard(Control child) => new()
    {
        Background = new SolidColorBrush(Color.Parse("#CCFFFFFF")),
        BorderBrush = new SolidColorBrush(Color.Parse("#33607F81")),
        BorderThickness = new Thickness(1),
        CornerRadius = new CornerRadius(14),
        Padding = new Thickness(14),
        Child = child
    };

    private static Border EmptyHintCard(string text) => new()
    {
        Background = new SolidColorBrush(Color.Parse("#70FFFFFF")),
        BorderBrush = new SolidColorBrush(Color.Parse("#22324E58")),
        BorderThickness = new Thickness(1),
        CornerRadius = new CornerRadius(12),
        Padding = new Thickness(14, 12),
        Child = new TextBlock { Text = text, Classes = { "muted" }, FontSize = 13 }
    };

    private static Border BuildModeBadge(bool isAdmin) =>
        isAdmin
            ? BuildPillBadge("管理员", "#F0E2DD", "#974A45")
            : BuildPillBadge("标准", "#E3ECE9", "#3D5964");

    private static Border BuildPillBadge(string text, string backgroundHex, string foregroundHex, bool monospace = false) => new()
    {
        Background = new SolidColorBrush(Color.Parse(backgroundHex)),
        CornerRadius = new CornerRadius(6),
        Padding = new Thickness(7, 2),
        VerticalAlignment = VerticalAlignment.Center,
        Child = new TextBlock
        {
            Text = text,
            FontSize = 11,
            FontWeight = FontWeight.Medium,
            Foreground = new SolidColorBrush(Color.Parse(foregroundHex)),
            FontFamily = monospace ? FontFamily.Parse("Menlo, Consolas, monospace") : FontFamily.Default
        }
    };

    private static string FormatShortId(TerminalSessionInfo session) =>
        !string.IsNullOrWhiteSpace(session.ShortId)
            ? session.ShortId
            : (session.Id.Length > 8 ? session.Id[..8] : session.Id);

    private static string FormatRelativeTime(DateTimeOffset timestamp)
    {
        var elapsed = DateTimeOffset.UtcNow - timestamp.ToUniversalTime();
        if (elapsed < TimeSpan.FromMinutes(1)) return "刚刚";
        if (elapsed < TimeSpan.FromHours(1)) return $"{(int)elapsed.TotalMinutes} 分钟前";
        if (elapsed < TimeSpan.FromDays(1)) return $"{(int)elapsed.TotalHours} 小时前";
        return FormatAbsoluteTime(timestamp);
    }

    private static string FormatAbsoluteTime(DateTimeOffset timestamp) =>
        timestamp.ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture);

    private static string StripAnsi(string text) =>
        string.IsNullOrEmpty(text) ? "" : AnsiEscapeRegex.Replace(text, "");

    private static string CleanPreview(string? preview)
    {
        if (string.IsNullOrWhiteSpace(preview)) return "";
        var stripped = StripAnsi(preview).Replace("\r\n", "\n", StringComparison.Ordinal).Replace('\r', '\n');
        var lines = stripped.Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        return lines.Length == 0 ? "" : string.Join("\n", lines.TakeLast(2));
    }
}
