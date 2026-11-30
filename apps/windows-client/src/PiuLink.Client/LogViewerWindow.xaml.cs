using System.Diagnostics;
using System.IO;
using System.Windows;
using PiuLink.Desktop;

namespace PiuLink.Client;

public partial class LogViewerWindow : Window
{
    private int _revision;
    private readonly Action _clearLogs;

    public LogViewerWindow() : this(ClientLog.Clear) { }

    internal LogViewerWindow(Action clearLogs)
    {
        _clearLogs = clearLogs;
        InitializeComponent();
        Loaded += async (_, _) => await RefreshAsync();
    }
    internal async Task RefreshAsync()
    {
        int revision = ++_revision;
        try {
            var text = await Task.Run(ClientLog.ReadRecent);
            if (revision == _revision) LogText.Text = string.IsNullOrWhiteSpace(text) ? "暂时没有日志。" : text;
        } catch (Exception error) { if (revision == _revision) LogText.Text = "读取失败：" + error.Message; }
    }
    private async void Refresh_Click(object sender, RoutedEventArgs e)
    {
        LogStatus.Visibility = Visibility.Collapsed;
        await RefreshAsync();
    }
    private async void Copy_Click(object sender, RoutedEventArgs e)
    {
        var result = await DesktopClipboard.CopyAsync(Window.GetWindow(LogText) ?? this, LogText.Text);
        if (result != CopyResult.Canceled)
            ShowStatus(result == CopyResult.Copied ? "已复制日志。" : "复制失败，可再次点击「复制」。");
    }
    private void Upload_Click(object sender, RoutedEventArgs e) =>
        PiuLink.Diagnostics.DiagnosticUploadDialog.ShowFor(Window.GetWindow(LogText) ?? this);

    private void OpenFolder_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            Directory.CreateDirectory(ClientLog.DirectoryPath);
            Process.Start(new ProcessStartInfo(ClientLog.DirectoryPath) { UseShellExecute = true });
        }
        catch (Exception error) { ShowStatus("无法打开日志目录：" + error.Message); }
    }

    private async void Clear_Click(object sender, RoutedEventArgs e)
    {
        if (DesktopDialog.Show(Window.GetWindow(LogText) ?? this, "这会永久删除本机保存的客户端日志。",
            "清空客户端日志？", MessageBoxButton.OKCancel, MessageBoxImage.Warning,
            MessageBoxResult.Cancel, primaryLabel: "清空日志") != MessageBoxResult.OK) return;
        try
        {
            _clearLogs();
            await RefreshAsync();
            ShowStatus("已清空本机客户端日志。");
        }
        catch (Exception error) { ShowStatus("清空日志失败：" + error.Message); }
    }

    private void ShowStatus(string message)
    {
        LogStatus.Text = message;
        LogStatus.Visibility = Visibility.Visible;
    }
}
