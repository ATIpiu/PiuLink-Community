using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using Microsoft.Win32;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;

namespace PiuLink.Client;

internal sealed class FileTransferWindow : Window
{
    private readonly HostProfile _host;
    private readonly string _inbox = GetInboxPath();
    private readonly CancellationTokenSource _lifetime = new();
    private readonly Button _send = new() { Content = "选择并发送文件" };
    private readonly Button _receive = new() { Content = "允许此主机发送文件" };
    private readonly Button _cancel = new() { Content = "取消发送", IsEnabled = false };
    private readonly ProgressBar _progress = new() { Maximum = 100, Height = 7, Margin = new Thickness(0, 15, 0, 8) };
    private readonly TextBlock _status = new() { TextWrapping = TextWrapping.Wrap };
    private readonly TextBlock _receiveStatus = new() { TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 14, 0, 4) };
    private PairedFileTransfer? _transfer;
    private CancellationTokenSource? _sendCancellation;
    private Task? _active;
    private bool _receiving;
    private bool _closed;
    private bool _allowClose;

    public FileTransferWindow(HostProfile host)
    {
        _host = host;
        Title = "文件传输 · " + host.Name;
        Width = 530;
        MinHeight = 200;
        SizeToContent = SizeToContent.Height;
        ResizeMode = ResizeMode.NoResize;
        WindowStartupLocation = WindowStartupLocation.CenterOwner;
        ShowInTaskbar = false;

        var root = new StackPanel { Margin = new Thickness(24) };
        root.Children.Add(new TextBlock { Text = host.Name, FontSize = 19, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap });
        var row = new WrapPanel { Margin = new Thickness(0, 14, 0, 0) };
        var folder = new Button { Content = "打开接收文件夹" };
        foreach (var button in new[] { _send, _receive, _cancel, folder })
        {
            button.Padding = new Thickness(9, 4, 9, 4);
            button.MinHeight = 32;
            button.Margin = new Thickness(0, 0, 8, 6);
            row.Children.Add(button);
        }
        root.Children.Add(row);
        root.Children.Add(_progress);
        root.Children.Add(_status);
        root.Children.Add(_receiveStatus);
        _receiveStatus.Text = "接收仅在此窗口打开期间有效。";
        Content = root;

        _send.Click += SendFiles_Click;
        _receive.Click += ReceiveFiles_Click;
        _cancel.Click += (_, _) => _sendCancellation?.Cancel();
        folder.Click += (_, _) => OpenInbox();
    }

    private async void SendFiles_Click(object sender, RoutedEventArgs e)
    {
        var picker = new OpenFileDialog { Multiselect = true, CheckFileExists = true, Title = "选择要发送的文件" };
        if (picker.ShowDialog(this) != true) return;
        using var cancellation = CancellationTokenSource.CreateLinkedTokenSource(_lifetime.Token);
        _sendCancellation = cancellation;
        _cancel.IsEnabled = true;
        try
        {
            await StartOperationAsync(async token =>
            {
                var transfer = await GetTransferAsync(token);
                await transfer.SendAsync(picker.FileNames, token, new Progress<FileSendProgress>(ShowProgress));
                if (!_closed) _status.Text = $"主机已确认保存 {picker.FileNames.Length} 个文件。";
            }, cancellation.Token, "正在连接已配对主机…");
        }
        finally
        {
            _sendCancellation = null;
            _cancel.IsEnabled = false;
        }
    }

    private async void ReceiveFiles_Click(object sender, RoutedEventArgs e)
    {
        await StartOperationAsync(async token =>
        {
            var transfer = await GetTransferAsync(token);
            await transfer.StartReceiverAsync(_inbox, new Progress<string>(path =>
            {
                if (!_closed) _receiveStatus.Text = "已接收 " + Path.GetFileName(path);
            }), token);
            _receiving = true;
            if (!_closed)
            {
                _status.Text = "";
                _receiveStatus.Text = "正在接收。请在主机端选择此电脑并发送文件。";
            }
        }, _lifetime.Token, "正在向主机登记本机接收地址…");
    }

    private async Task StartOperationAsync(Func<CancellationToken, Task> operation, CancellationToken token, string status)
    {
        if (_active != null || _closed) return;
        _send.IsEnabled = false;
        _receive.IsEnabled = false;
        _status.Text = status;
        _progress.Value = 0;
        try
        {
            _active = operation(token);
            await _active;
        }
        catch (OperationCanceledException)
        {
            if (!_closed) _status.Text = token.IsCancellationRequested ? "传输操作已取消。" : "连接主机超时。";
        }
        catch (Exception error)
        {
            if (!_closed) _status.Text = error.Message;
        }
        finally
        {
            _active = null;
            if (!_closed)
            {
                _send.IsEnabled = true;
                _receive.IsEnabled = !_receiving;
            }
        }
    }

    private async Task<PairedFileTransfer> GetTransferAsync(CancellationToken token)
    {
        if (_transfer != null) return _transfer;
        var endpoint = await RemoteComputer.ResolveAsync(_host.InviteLink ?? _host.Address, _host.Address, token);
        return _transfer = await PairedFileTransfer.OpenAsync(endpoint, token);
    }

    private void ShowProgress(FileSendProgress update)
    {
        if (_closed || _sendCancellation == null || _sendCancellation.IsCancellationRequested) return;
        _progress.Value = update.Size == 0 ? (update.Saved ? 100 : 0) : 100.0 * update.BytesSent / update.Size;
        _status.Text = $"{update.Number}/{update.TotalFiles}  {update.Name}" +
            (update.Saved ? " · 主机已保存" : update.BytesSent == update.Size ? " · 等待主机确认保存" : "");
    }

    private void OpenInbox()
    {
        try
        {
            Directory.CreateDirectory(_inbox);
            Process.Start(new ProcessStartInfo(_inbox) { UseShellExecute = true });
        }
        catch (Exception error) { _receiveStatus.Text = error.Message; }
    }

    protected override async void OnClosing(CancelEventArgs e)
    {
        base.OnClosing(e);
        if (_allowClose) return;
        e.Cancel = true;
        if (_closed) return;
        _closed = true;
        _lifetime.Cancel();
        try { if (_active != null) await _active; }
        catch (Exception) { /* The operation already owns its UI status. */ }
        try { if (_transfer != null) await _transfer.DisposeAsync(); }
        catch (Exception error) { await ClientLog.WriteAsync("File transfer receiver stopped: " + error.GetType().Name); }
        finally
        {
            _lifetime.Dispose();
            _allowClose = true;
            _ = Dispatcher.BeginInvoke(Close);
        }
    }

    private static string GetInboxPath()
    {
        var downloadsId = new Guid("374DE290-123F-4565-9164-39C4925E467B");
        var result = SHGetKnownFolderPath(downloadsId, 0, IntPtr.Zero, out var value);
        try
        {
            return Path.Combine(result == 0 && Marshal.PtrToStringUni(value) is { Length: > 0 } downloads ? downloads :
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads"), "PiuLink");
        }
        finally { Marshal.FreeCoTaskMem(value); }
    }

    [DllImport("shell32.dll", ExactSpelling = true)]
    private static extern int SHGetKnownFolderPath(in Guid id, uint flags, IntPtr token, out IntPtr path);
}
