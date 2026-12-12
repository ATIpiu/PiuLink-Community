using System.Runtime.InteropServices;
using NAudio.CoreAudioApi;

namespace PiuLink.Host.Services;

// Captures pre-stream default render endpoints so virtual audio drivers or stream crashes
// never leave the host's default speakers stranded on disconnect.
internal sealed record SessionSpeakerRoute(Dictionary<Role, string> Original)
{
    private static readonly Role[] Roles = [Role.Console, Role.Multimedia, Role.Communications];

    internal static SessionSpeakerRoute? Capture()
    {
        using var devices = new MMDeviceEnumerator();
        var original = new Dictionary<Role, string>();
        foreach (var role in Roles)
        {
            try
            {
                using var endpoint = devices.GetDefaultAudioEndpoint(DataFlow.Render, role);
                if (!string.IsNullOrWhiteSpace(endpoint.ID))
                {
                    original.Add(role, endpoint.ID);
                }
            }
            catch (COMException e) when (e.HResult == unchecked((int)0x80070490)) { /* No default yet. */ }
        }
        return original.Count == 0 ? null : new(original);
    }

    internal static bool IsVirtualSpeakerName(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return false;
        return name.Contains("Steam Streaming Speakers", StringComparison.OrdinalIgnoreCase) ||
               name.Contains("SteamStreamingSpeakers", StringComparison.OrdinalIgnoreCase) ||
               name.Contains("PiuLink", StringComparison.OrdinalIgnoreCase) ||
               name.Contains("VB-Audio", StringComparison.OrdinalIgnoreCase) ||
               name.Contains("Virtual", StringComparison.OrdinalIgnoreCase);
    }

    internal bool Restore()
    {
        using var devices = new MMDeviceEnumerator();
        var policy = CreatePolicy();
        var allRestored = true;
        try
        {
            foreach (var (role, old) in Original)
            {
                string? currentId = null;
                try
                {
                    using var current = devices.GetDefaultAudioEndpoint(DataFlow.Render, role);
                    currentId = current.ID;
                }
                catch (COMException e) when (e.HResult == unchecked((int)0x80070490)) { /* No default yet. */ }

                if (string.Equals(currentId, old, StringComparison.OrdinalIgnoreCase)) continue;

                try
                {
                    using var previous = devices.GetDevice(old);
                    if (previous.State != DeviceState.Active) continue;
                }
                catch (COMException) { continue; } // Original hardware was unplugged.

                try
                {
                    Marshal.ThrowExceptionForHR(policy.SetDefaultEndpoint(old, role));
                }
                catch (COMException)
                {
                    allRestored = false;
                }
            }
            return allRestored;
        }
        finally
        {
            Marshal.ReleaseComObject(policy);
        }
    }

    private static IPolicyConfig CreatePolicy() => (IPolicyConfig)Activator.CreateInstance(Type.GetTypeFromCLSID(
        new Guid("870af99c-171d-4f9e-af0d-e63df40c2bc9"), true)!)!;

    [ComImport, Guid("f8679f50-850a-41cf-9c72-430f290290c8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IPolicyConfig
    {
        void GetMixFormat(); void GetDeviceFormat(); void ResetDeviceFormat(); void SetDeviceFormat();
        void GetProcessingPeriod(); void SetProcessingPeriod(); void GetShareMode(); void SetShareMode();
        void GetPropertyValue(); void SetPropertyValue();
        [PreserveSig] int SetDefaultEndpoint([MarshalAs(UnmanagedType.LPWStr)] string id, Role role);
    }
}
