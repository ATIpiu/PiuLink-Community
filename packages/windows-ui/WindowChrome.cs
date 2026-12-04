using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;

namespace PiuLink.Desktop;

internal static class WindowChrome
{
    private static bool _useDark = true;

    internal static void Register()
    {
        EventManager.RegisterClassHandler(typeof(Window), FrameworkElement.LoadedEvent,
            new RoutedEventHandler(Apply));
    }

    private static void Apply(object sender, RoutedEventArgs args) => ApplyToWindow((Window)sender);
    internal static void SetDark(Window window, bool dark)
    {
        _useDark = dark;
        ApplyToWindow(window);
    }

    private static void ApplyToWindow(Window window)
    {
        if (window.AllowsTransparency || !OperatingSystem.IsWindowsVersionAtLeast(10, 0, 19041) || SystemParameters.HighContrast) return;
        var handle = new WindowInteropHelper(window).Handle;
        if (handle == IntPtr.Zero) return;
        const int useImmersiveDarkMode = 20;
        int enabled = _useDark ? 1 : 0;
        _ = DwmSetWindowAttribute(handle, useImmersiveDarkMode, ref enabled, sizeof(int));

        if (OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22000))
        {
            const int windowCornerPreference = 33;
            int round = 2; // DWMWCP_ROUND
            _ = DwmSetWindowAttribute(handle, windowCornerPreference, ref round, sizeof(int));

            // Neutral Space-Gray / Graphite DWM colors (COLORREF 0x00BBGGRR):
            // Background rgb(16,17,19) = #101113 -> 0x00131110
            // Sidebar    rgb(21,22,25) = #151619 -> 0x00191615
            // Border     rgb(52,54,60) = #34363C -> 0x003C3634
            const int borderColorAttribute = 34;
            int borderColor = _useDark ? 0x003C3634 : 0x00D0D0D0;
            _ = DwmSetWindowAttribute(handle, borderColorAttribute, ref borderColor, sizeof(int));

            const int captionColorAttribute = 35;
            int captionColor = _useDark ? 0x00131110 : unchecked((int)0xFFFFFFFF);
            _ = DwmSetWindowAttribute(handle, captionColorAttribute, ref captionColor, sizeof(int));

            const int textColorAttribute = 36;
            int textColor = _useDark ? 0x00F6F4F4 : unchecked((int)0xFFFFFFFF);
            _ = DwmSetWindowAttribute(handle, textColorAttribute, ref textColor, sizeof(int));
        }
    }

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr window, int attribute, ref int value, int size);
}
