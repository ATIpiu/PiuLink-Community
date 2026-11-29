using System.IO;
using System.Security.Cryptography;
using System.Windows;
using System.Windows.Media.Imaging;
using PiuLink.Rendezvous;

namespace PiuLink.Host;

internal partial class InviteQrWindow : Window
{
    internal string? InvitationTag { get; }

    internal InviteQrWindow(HostInvite invitation)
    {
        InitializeComponent();
        MaxHeight = SystemParameters.WorkArea.Height;
        if (invitation.AccessSecret is { } secret) {
            var bytes = Convert.FromHexString(secret);
            try { InvitationTag = Convert.ToHexString(SHA256.HashData(bytes)); }
            finally { CryptographicOperations.ZeroMemory(bytes); }
        }
        var png = QRCoder.PngByteQRCodeHelper.GetQRCode(invitation.Link, QRCoder.QRCodeGenerator.ECCLevel.M, 8);
        using var stream = new MemoryStream(png);
        var image = new BitmapImage();
        image.BeginInit();
        image.CacheOption = BitmapCacheOption.OnLoad;
        image.StreamSource = stream;
        image.EndInit();
        image.Freeze();
        InviteImage.Source = image;
    }
}
