using System.Runtime.InteropServices;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Dialogs;
using Avalonia.Markup.Xaml;

namespace PiuLink.Mac;

internal static class Program
{
    [STAThread]
    public static int Main(string[] args)
    {
        ConfigureLinuxOpenSsl();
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
