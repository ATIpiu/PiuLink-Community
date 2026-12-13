using System.Runtime.InteropServices;
using NAudio.CoreAudioApi;

namespace PiuLink.Host.Services;

// The capture endpoint is installed independently of a stream. Only its default roles are leased.
internal sealed record SessionMicrophoneRoute(string Endpoint, Dictionary<Role,string> Original)
{
    private static readonly Role[] Roles = [Role.Console, Role.Multimedia, Role.Communications];
    // Windows may promote both new endpoints on first installation. Snapshot render and capture
    // in the interactive user's session and restore only roles promoted to our new device.
    internal static Dictionary<(DataFlow Flow, Role Role), string> CaptureInstallationDefaults()
    {
        using var devices = new MMDeviceEnumerator();
        var defaults = new Dictionary<(DataFlow, Role), string>();
        foreach (var flow in new[] { DataFlow.Capture, DataFlow.Render })
            foreach (var role in Roles) {
                try { using var d = devices.GetDefaultAudioEndpoint(flow, role); defaults.Add((flow, role), d.ID); }
                catch (COMException e) when (e.HResult == unchecked((int)0x80070490)) { /* No default yet. */ }
            }
        return defaults;
    }

    internal static void RestoreInstallationDefaults(Dictionary<(DataFlow Flow, Role Role), string> original)
    {
        using var devices = new MMDeviceEnumerator();
        var current = CaptureInstallationDefaults();
        var policy = CreatePolicy();
        try {
            foreach (var (role, old) in original) {
                if (!current.TryGetValue(role, out var now) || old == now || !VirtualMicrophoneDevice.OwnsEndpoint(now)) continue;
                try {
                    using var device = devices.GetDevice(old);
                    if (device.State == DeviceState.Active) Marshal.ThrowExceptionForHR(policy.SetDefaultEndpoint(old, role.Role));
                } catch (COMException e) when (e.HResult == unchecked((int)0x80070490)) { /* Unplugged during installation. */ }
            }
        } finally { Marshal.ReleaseComObject(policy); }
    }

    private static IPolicyConfig CreatePolicy() => (IPolicyConfig)Activator.CreateInstance(Type.GetTypeFromCLSID(
        new Guid("870af99c-171d-4f9e-af0d-e63df40c2bc9"), true)!)!;
    internal static SessionMicrophoneRoute? TryCaptureBaseline()
    {
        try { return Capture(); }
        catch (Exception error) when (error is COMException or InvalidOperationException) { return null; }
    }

    internal static SessionMicrophoneRoute? Capture()
    {
        using var devices = new MMDeviceEnumerator();
        if (RemoteMicrophoneOutput.FindEndpoints(devices) is not { } pair) return null;
        var original = new Dictionary<Role,string>();
        foreach (var role in Roles) {
            try {
                using var endpoint = devices.GetDefaultAudioEndpoint(DataFlow.Capture, role);
                if (endpoint.ID == pair.Capture || VirtualMicrophoneDevice.OwnsEndpoint(endpoint.ID)) continue;
                original.Add(role, endpoint.ID);
            } catch (COMException e) when (e.HResult == unchecked((int)0x80070490)) { /* No default yet. */ }
        }
        return new(pair.Capture, original);
    }

    internal static string? ResolveRestoreEndpoint(
        string virtualEndpoint,
        string? originalId,
        bool originalActive,
        string? firstActivePhysicalId) =>
        SpeakerRestorePolicy.ResolveMicrophoneRestoreEndpoint(virtualEndpoint, originalId, originalActive, firstActivePhysicalId);

    internal bool Switch(bool restore)
    {
        using var devices = new MMDeviceEnumerator();
        var policy = CreatePolicy();
        try {
            if (!restore) {
                // Snapshot the roles before writing. Windows may couple Console and Multimedia.
                var eligible = new List<Role>();
                foreach (var (role, old) in Original) {
                    if (old == Endpoint) continue;
                    try {
                        using var current = devices.GetDefaultAudioEndpoint(DataFlow.Capture, role);
                        if (current.ID == old) eligible.Add(role);
                    } catch (COMException e) when (e.HResult == unchecked((int)0x80070490)) { }
                }
                foreach (var role in eligible) {
                    Marshal.ThrowExceptionForHR(policy.SetDefaultEndpoint(Endpoint, role));
                }
                return true;
            }

            var restoreRoles = new List<Role>();
            foreach (var role in Roles) {
                try {
                    using var current = devices.GetDefaultAudioEndpoint(DataFlow.Capture, role);
                    if (current.ID == Endpoint) restoreRoles.Add(role);
                } catch (COMException e) when (e.HResult == unchecked((int)0x80070490)) {
                    // If the virtual mic disappeared before restore, still attempt to restore the original role.
                    if (Original.ContainsKey(role)) restoreRoles.Add(role);
                }
            }

            string? fallbackPhysicalId = null;
            var fallbackResolved = false;
            Exception? failure = null;
            foreach (var role in restoreRoles) {
                Original.TryGetValue(role, out var old);
                var originalActive = false;
                if (!string.IsNullOrWhiteSpace(old) && old != Endpoint) {
                    try {
                        using var previous = devices.GetDevice(old);
                        originalActive = previous.State == DeviceState.Active;
                    } catch (COMException error) when (error.HResult == unchecked((int)0x80070490)) { }
                }
                if (!originalActive && !fallbackResolved) {
                    fallbackPhysicalId = FindFirstActivePhysicalCaptureId(devices, Endpoint);
                    fallbackResolved = true;
                }
                var target = ResolveRestoreEndpoint(Endpoint, old, originalActive, fallbackPhysicalId);
                if (target is null) continue;
                try { Marshal.ThrowExceptionForHR(policy.SetDefaultEndpoint(target, role)); }
                catch (COMException error) { failure ??= error; }
            }
            return failure == null;
        } finally { Marshal.ReleaseComObject(policy); }
    }

    private static string? FindFirstActivePhysicalCaptureId(MMDeviceEnumerator devices, string virtualEndpoint)
    {
        try {
            foreach (var candidate in devices.EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active)) {
                using (candidate) {
                    if (!string.IsNullOrWhiteSpace(candidate.ID) &&
                        candidate.ID != virtualEndpoint &&
                        !VirtualMicrophoneDevice.OwnsEndpoint(candidate.ID))
                        return candidate.ID;
                }
            }
        } catch (COMException) { }
        return null;
    }

    // Same PolicyConfig interface used by the bundled Sunshine Windows audio backend.
    [ComImport, Guid("f8679f50-850a-41cf-9c72-430f290290c8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IPolicyConfig
    {
        void GetMixFormat(); void GetDeviceFormat(); void ResetDeviceFormat(); void SetDeviceFormat();
        void GetProcessingPeriod(); void SetProcessingPeriod(); void GetShareMode(); void SetShareMode();
        void GetPropertyValue(); void SetPropertyValue();
        [PreserveSig] int SetDefaultEndpoint([MarshalAs(UnmanagedType.LPWStr)] string id, Role role);
    }
}
