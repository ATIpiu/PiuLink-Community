using System.Windows;
using PiuLink.Client.Core.Models;

namespace PiuLink.Client;

public partial class MainWindow
{
    private void OpenFileTransfer_Click(object sender, RoutedEventArgs e) => OpenFileTransfer(SelectedHost);

    private void OpenFileTransfer(HostProfile? host)
    {
        if (host == null || _closed) return;
        var dialog = new FileTransferWindow(host) { Owner = this };
        dialog.ShowDialog();
    }
}
