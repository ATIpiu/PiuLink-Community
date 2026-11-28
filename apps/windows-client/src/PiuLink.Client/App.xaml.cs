namespace PiuLink.Client;

public partial class App : System.Windows.Application
{
    private PiuLink.Host.Services.SingleInstanceService? _instance;
    protected override async void OnStartup(System.Windows.StartupEventArgs e)
    {
        base.OnStartup(e);
        ShutdownMode = System.Windows.ShutdownMode.OnExplicitShutdown;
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

    public App()
    {
        PiuLink.Diagnostics.DiagnosticUpload.Initialize(ClientLog.DirectoryPath, "windows-client");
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
