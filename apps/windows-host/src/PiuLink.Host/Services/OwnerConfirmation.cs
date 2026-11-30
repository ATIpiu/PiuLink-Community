using System.Runtime.InteropServices;
using Windows.Security.Credentials.UI;

namespace PiuLink.Host.Services;

internal enum OwnerConfirmationMode { WindowsHello, LocalClick, Blocked }

internal static class OwnerConfirmation
{
    internal static OwnerConfirmationMode ForAvailability(UserConsentVerifierAvailability availability) =>
        availability switch {
            UserConsentVerifierAvailability.Available => OwnerConfirmationMode.WindowsHello,
            UserConsentVerifierAvailability.DeviceNotPresent or UserConsentVerifierAvailability.NotConfiguredForUser
                => OwnerConfirmationMode.LocalClick,
            _ => OwnerConfirmationMode.Blocked
        };

    internal static async Task<OwnerConfirmationMode> GetModeAsync()
    {
        if (!OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22000)) return OwnerConfirmationMode.LocalClick;
        try { return ForAvailability(await UserConsentVerifier.CheckAvailabilityAsync()); }
        catch (Exception) { return OwnerConfirmationMode.Blocked; }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct InputSource { public uint DeviceType; public uint Origin; }

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool GetCurrentInputMessageSource(out InputSource source);

    // Evaluate synchronously inside the affirmative button's input handler.
    // IMO_HARDWARE with a keyboard, mouse, touch or pen. An automation Invoke has no such input.
    internal static bool IsConsoleClick() =>
        !System.Windows.Forms.SystemInformation.TerminalServerSession &&
        GetCurrentInputMessageSource(out var source) && source.Origin == 1 && source.DeviceType is 1 or 2 or 4 or 8;
}
