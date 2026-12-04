using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;

namespace PiuLink.Desktop;

internal static class WindowChrome
{
    private static bool _useDark;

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

            // Matte Glass light palette vs dark graphite (COLORREF 0x00BBGGRR):
            // Light Background #DCE5E7 -> 0x00E7E5DC, Border #BAC7CA -> 0x00CAC7BA, Text #24323A -> 0x003A3224
            const int borderColorAttribute = 34;
            int borderColor = _useDark ? 0x003C3634 : 0x00CAC7BA;
            _ = DwmSetWindowAttribute(handle, borderColorAttribute, ref borderColor, sizeof(int));

            const int captionColorAttribute = 35;
            int captionColor = _useDark ? 0x00131110 : 0x00E7E5DC;
            _ = DwmSetWindowAttribute(handle, captionColorAttribute, ref captionColor, sizeof(int));

            const int textColorAttribute = 36;
            int textColor = _useDark ? 0x00F6F4F4 : 0x003A3224;
            _ = DwmSetWindowAttribute(handle, textColorAttribute, ref textColor, sizeof(int));
        }
    }

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr window, int attribute, ref int value, int size);
}
