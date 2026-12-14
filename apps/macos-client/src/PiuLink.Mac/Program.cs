using System.Globalization;
using System.Runtime.InteropServices;
using System.Text;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Dialogs;
using Avalonia.Markup.Xaml;
using PiuLink.Client.Core.Networking;

namespace PiuLink.Mac;

internal static class Program
{
    [STAThread]
    public static int Main(string[] args)
    {
        ConfigureLinuxOpenSsl();
        if (args.Length > 0 && string.Equals(args[0], "--terminal-attach", StringComparison.Ordinal))
        {
            return RunTerminalAttach(args);
        }
        PiuLink.Diagnostics.DiagnosticUpload.Initialize(
            DesktopPlatform.Logs,
            OperatingSystem.IsMacOS() ? "macos-client" : "linux-client");
        if (OperatingSystem.IsMacOS() || OperatingSystem.IsLinux())
        {
            if (args.FirstOrDefault() == "--probe-host")
                return MacClientProbe.RunAsync(args, Console.Out).GetAwaiter().GetResult();
            if (args.FirstOrDefault() == "--probe" ||
                (OperatingSystem.IsMacOS() && args.FirstOrDefault() is "--check" or "--ports" or "--set-port"))
                return MacConnectionCli.RunAsync(args, Console.Out, Console.Error).GetAwaiter().GetResult();
        }
        if (OperatingSystem.IsMacOS())
        {
            MacDesktopStartup.WaitForDisplay();
        }
        var builder = AppBuilder.Configure<App>().UsePlatformDetect().LogToTrace();
        // Xvfb and some remote desktops share a D-Bus session with the physical display.
        // Keep the file chooser in the same display as the sending window.
        if (OperatingSystem.IsLinux()) builder.UseManagedSystemDialogs();
        return builder.StartWithClassicDesktopLifetime(args);
    }

    private static void ConfigureLinuxOpenSsl()
    {
        if (!OperatingSystem.IsLinux() ||
            !string.IsNullOrEmpty(Environment.GetEnvironmentVariable("CLR_OPENSSL_VERSION_OVERRIDE")))
            return;
        string multiarch = RuntimeInformation.ProcessArchitecture == Architecture.Arm64
            ? "/usr/lib/aarch64-linux-gnu"
            : "/usr/lib/x86_64-linux-gnu";
        if (!File.Exists(Path.Combine(multiarch, "libssl.so.3")) &&
            File.Exists(Path.Combine(multiarch, "libssl.so.4")))
        {
            setenv("CLR_OPENSSL_VERSION_OVERRIDE", "4", 1);
            Environment.SetEnvironmentVariable("CLR_OPENSSL_VERSION_OVERRIDE", "4");
        }
    }

    [DllImport("libc", SetLastError = true)]
    private static extern int setenv(string name, string value, int overwrite);

    private static int RunTerminalAttach(string[] args)
    {
        string? host = null;
        int port = HostEndpoint.DefaultSunshineHttpPort;
        string? sessionId = null;
        string? title = null;

        for (var i = 1; i < args.Length; i++)
        {
            var flag = args[i];
            if (i + 1 >= args.Length) break;
            switch (flag)
            {
                case "--host":
                    host = args[++i];
                    break;
                case "--port":
                    if (!int.TryParse(args[++i], NumberStyles.Integer, CultureInfo.InvariantCulture, out port) || port is <= 0 or > 65535)
                    {
                        Console.Error.WriteLine("[PiuLink] 无效的端口号。");
                        return 2;
                    }
                    break;
                case "--session":
                    sessionId = args[++i];
                    break;
                case "--title":
                    title = args[++i];
                    break;
            }
        }

        if (string.IsNullOrWhiteSpace(host) || string.IsNullOrWhiteSpace(sessionId))
        {
            Console.Error.WriteLine("用法: --terminal-attach --host <host> --port <port> --session <id> [--title <title>]");
            return 2;
        }

        var endpoint = new HostEndpoint(host.Trim(), port);
        var shortId = sessionId.Length > 8 ? sessionId[..8] : sessionId;
        var displayName = string.IsNullOrWhiteSpace(title) ? endpoint.Host : title.Trim();

        try
        {
            Console.OutputEncoding = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false);
        }
        catch (IOException)
        {
        }

        SetTerminalTitle($"PiuLink 终端 · #{shortId} · {displayName}");
        Console.WriteLine("────────────────────────────────────────────────────────────");
        Console.WriteLine($"  PiuLink 远程终端 · #{shortId} · {displayName}");
        Console.WriteLine("  关闭此窗口仅断开本机连接，远端会话仍保持运行");
        Console.WriteLine("────────────────────────────────────────────────────────────");

        using var cts = new CancellationTokenSource();
        using var sigTerm = !OperatingSystem.IsWindows()
            ? PosixSignalRegistration.Create(PosixSignal.SIGTERM, ctx => { ctx.Cancel = true; cts.Cancel(); })
            : null;
        using var sigHup = !OperatingSystem.IsWindows()
            ? PosixSignalRegistration.Create(PosixSignal.SIGHUP, ctx => { ctx.Cancel = true; cts.Cancel(); })
            : null;

        try
        {
            return LocalConsoleTerminalBridge.RunAsync(
                endpoint,
                sessionId,
                meta =>
                {
                    var metaShort = string.IsNullOrWhiteSpace(meta.ShortId) ? shortId : meta.ShortId;
                    var metaTitle = string.IsNullOrWhiteSpace(meta.Title) ? displayName : meta.Title;
                    var modeTag = meta.IsAdmin ? " [管理员]" : "";
                    SetTerminalTitle($"PiuLink 终端 · #{metaShort} · {metaTitle}{modeTag}");
                },
                cts.Token).GetAwaiter().GetResult();
        }
        catch (OperationCanceledException) when (cts.IsCancellationRequested)
        {
            return 0;
        }
        catch (HostTerminalException ex)
        {
            Console.Error.WriteLine();
            Console.Error.WriteLine($"[PiuLink] 远程终端连接失败：{ex.Message}");
            return 1;
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine();
            Console.Error.WriteLine($"[PiuLink] 远程终端异常中断：{ex.Message}");
            return 1;
        }
    }

    private static void SetTerminalTitle(string title)
    {
        try
        {
            var clean = SanitizeOscTitle(title);
            Console.Write($"\x1b]0;{clean}\x07");
            Console.Out.Flush();
        }
        catch (IOException)
        {
        }
    }

    private static string SanitizeOscTitle(string value)
    {
        var sb = new StringBuilder(value.Length);
        foreach (var ch in value)
        {
            if (ch >= 0x20 && ch != 0x7f)
                sb.Append(ch);
        }
        return sb.ToString();
    }
}

public sealed partial class App : Application
{
    public override void Initialize()
    {
        AvaloniaXamlLoader.Load(this);
        Name = "PiuLink";
        RequestedThemeVariant = Avalonia.Styling.ThemeVariant.Light;
    }
    public override void OnFrameworkInitializationCompleted()
    {
        if (ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
        {
            var connectTarget = OperatingSystem.IsMacOS() ? desktop.Args switch
            {
                ["--connect-host", var t] => t,
#if DEBUG
                ["--connect-host", var t, "--connect-password", _] => t,
#endif
                _ => null
            } : null;
#if DEBUG
            var connectPassword = OperatingSystem.IsMacOS() && desktop.Args is ["--connect-host", _, "--connect-password", var pwd] ? pwd : null;
#else
            string? connectPassword = null;
#endif
            var window = new MainWindow {
                StartupHostProbe = OperatingSystem.IsMacOS() && desktop.Args is ["--check-host", var address] ? address : null,
                StartupConnectHost = connectTarget,
                StartupConnectPassword = connectPassword
            };
            desktop.MainWindow = window;
            if (OperatingSystem.IsMacOS())
            {
                desktop.ShutdownMode = ShutdownMode.OnMainWindowClose;
                if (TryGetFeature(typeof(IActivatableLifetime)) is IActivatableLifetime activation)
                {
                    void Reopen(object? sender, ActivatedEventArgs args)
                    {
                        if (args.Kind == ActivationKind.Reopen) window.RevealMacWindow();
                    }
                    activation.Activated += Reopen;
                    window.Closed += (_, _) => activation.Activated -= Reopen;
                }
            }
        }
        base.OnFrameworkInitializationCompleted();
    }
}
