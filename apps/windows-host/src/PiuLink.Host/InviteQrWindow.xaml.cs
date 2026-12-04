using System.IO;
using System.Security.Cryptography;
using System.Windows;
using System.Windows.Media.Imaging;
using PiuLink.Desktop;
using PiuLink.Rendezvous;

namespace PiuLink.Host;

internal partial class InviteQrWindow : Window
{
    internal string? InvitationTag { get; }

    internal InviteQrWindow(HostInvite invitation)
    {
        InitializeComponent();
        FluidWindowMotion.Attach(this, RootCard);
        MaxHeight = SystemParameters.WorkArea.Height;
        InvitationTag = CreateInvitationTag(invitation);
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

    internal static string? CreateInvitationTag(HostInvite invitation)
    {
        if (invitation.AccessSecret is not { } secret) return null;
        var bytes = Convert.FromHexString(secret);
        try { return Convert.ToHexString(SHA256.HashData(bytes)); }
        finally { CryptographicOperations.ZeroMemory(bytes); }
    }
}
