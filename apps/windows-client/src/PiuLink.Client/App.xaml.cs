namespace PiuLink.Client;

public partial class App : System.Windows.Application
{
    private PiuLink.Host.Services.SingleInstanceService? _instance;
    protected override async void OnStartup(System.Windows.StartupEventArgs e)
    {
        base.OnStartup(e);
        ShutdownMode = System.Windows.ShutdownMode.OnExplicitShutdown;
        if (e.Args is ["--transfer-profile", var profileId] && Guid.TryParse(profileId, out var requestedProfile))
        {
            try
            {
                var saved = await new PiuLink.Client.Core.Storage.JsonHostRepository().LoadAsync();
                var selected = saved.SingleOrDefault(entry => entry.Id == requestedProfile)
                    ?? throw new InvalidOperationException("该设备已从列表移除。");
                var transfer = new FileTransferWindow(selected);
                MainWindow = transfer;
                ShutdownMode = System.Windows.ShutdownMode.OnMainWindowClose;
                transfer.Show();
            }
            catch (Exception error)
            {
                System.Windows.MessageBox.Show(error.Message, "PiuLink 文件传输");
                Shutdown(1);
            }
            return;
        }
        var nativeClient = System.IO.Path.Combine(AppContext.BaseDirectory, "PiuLink.Client.Rust.exe");
        if (System.IO.File.Exists(nativeClient))
        {
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(nativeClient) { UseShellExecute = false });
            Shutdown();
            return;
        }
        var host = System.IO.Path.GetFullPath(System.IO.Path.Combine(AppContext.BaseDirectory, "..", "PiuLink Host", "PiuLink.Host.exe"));
        if (System.IO.File.Exists(host) &&
            Version.TryParse(System.Diagnostics.FileVersionInfo.GetVersionInfo(host).FileVersion, out var version) &&
            version >= new Version(0, 2, 153))
        {
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(host, "--desktop") { UseShellExecute = false });
            Shutdown();
            return;
        }
        var user = System.Security.Principal.WindowsIdentity.GetCurrent().User!.Value;
        _instance = new PiuLink.Host.Services.SingleInstanceService($"ATIPiuLabs.PiuLink.Desktop.{user}.{System.Diagnostics.Process.GetCurrentProcess().SessionId}");
        if (!_instance.IsPrimary) { await _instance.ActivateExistingAsync(); Shutdown(); return; }
        var window = new MainWindow();
        MainWindow = window;
        _instance.Listen(() => Dispatcher.BeginInvoke(new Action(() => {
            if (window.WindowState == System.Windows.WindowState.Minimized) window.WindowState = System.Windows.WindowState.Normal;
            window.Show(); window.Activate();
        })));
        ShutdownMode = System.Windows.ShutdownMode.OnMainWindowClose;
        window.Show();
    }

    private static readonly Lazy<bool> Diagnostics = new(() => {
        PiuLink.Diagnostics.DiagnosticUpload.Initialize(ClientLog.DirectoryPath, "windows-client");
        return true;
    });

    internal static void EnsureDiagnostics() => _ = Diagnostics.Value;

    public App()
    {
        EnsureDiagnostics();
        PiuLink.Desktop.UpdateRestart.Register("--restarted-after-update");
        PiuLink.Desktop.WindowChrome.Register();
        DispatcherUnhandledException += (_, args) =>
        {
            ClientLog.ErrorSync("app.ui_unhandled", "app", "Unhandled UI error", args.Exception);
        };
        AppDomain.CurrentDomain.UnhandledException += (_, args) =>
        {
            ClientLog.ErrorSync("app.process_unhandled", "app", "Unhandled process error", args.ExceptionObject as Exception);
        };
    }
    protected override void OnExit(System.Windows.ExitEventArgs e)
    {
        _instance?.Dispose();
        ClientLog.Drain();
        base.OnExit(e);
    }
}
