using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text.Json;
using PiuLink.Diagnostics;

internal static class HostDiagnosticExtras
{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct DISPLAY_DEVICE
    {
        public int cb;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string DeviceName;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceString;
        public int StateFlags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceID;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceKey;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct DEVMODE
    {
        private const int CCHDEVICENAME = 32;
        private const int CCHFORMNAME = 32;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = CCHDEVICENAME)] public string dmDeviceName;
        public short dmSpecVersion;
        public short dmDriverVersion;
        public short dmSize;
        public short dmDriverExtra;
        public int dmFields;
        public int dmPositionX;
        public int dmPositionY;
        public int dmDisplayOrientation;
        public int dmDisplayFixedOutput;
        public short dmColor;
        public short dmDuplex;
        public short dmYResolution;
        public short dmTTOption;
        public short dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = CCHFORMNAME)] public string dmFormName;
        public short dmLogPixels;
        public int dmBitsPerPel;
        public int dmPelsWidth;
        public int dmPelsHeight;
        public int dmDisplayFlags;
        public int dmDisplayFrequency;
        public int dmICMMethod;
        public int dmICMIntent;
        public int dmMediaType;
        public int dmDitherType;
        public int dmReserved1;
        public int dmReserved2;
        public int dmPanningWidth;
        public int dmPanningHeight;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool EnumDisplayDevices(string? lpDevice, uint iDevNum, ref DISPLAY_DEVICE lpDisplayDevice, uint dwFlags);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool EnumDisplaySettings(string lpszDeviceName, int iModeNum, ref DEVMODE lpDevMode);

    private const int ENUM_CURRENT_SETTINGS = -1;
    private const int DISPLAY_DEVICE_ATTACHED_TO_DESKTOP = 0x1;
    private const int DISPLAY_DEVICE_PRIMARY_DEVICE = 0x4;

    public static int RunDisplays(bool asJson)
    {
        var list = new List<object>();
        for (uint i = 0; ; i++)
        {
            var dev = new DISPLAY_DEVICE { cb = Marshal.SizeOf<DISPLAY_DEVICE>() };
            if (!EnumDisplayDevices(null, i, ref dev, 0)) break;

            var attached = (dev.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) != 0;
            var primary = (dev.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE) != 0;
            var isVirtual = dev.DeviceString.Contains("Virtual", StringComparison.OrdinalIgnoreCase)
                || dev.DeviceString.Contains("IddSample", StringComparison.OrdinalIgnoreCase)
                || dev.DeviceString.Contains("Parsec", StringComparison.OrdinalIgnoreCase)
                || dev.DeviceString.Contains("PiuLink", StringComparison.OrdinalIgnoreCase);

            var dm = new DEVMODE { dmSize = (short)Marshal.SizeOf<DEVMODE>() };
            var hasMode = attached && EnumDisplaySettings(dev.DeviceName, ENUM_CURRENT_SETTINGS, ref dm);

            list.Add(new
            {
                deviceName = dev.DeviceName,
                adapter = dev.DeviceString,
                attached,
                primary,
                isVirtual,
                width = hasMode ? dm.dmPelsWidth : 0,
                height = hasMode ? dm.dmPelsHeight : 0,
                refreshHz = hasMode ? dm.dmDisplayFrequency : 0,
            });
        }

        if (asJson)
        {
            Console.WriteLine(JsonSerializer.Serialize(new { count = list.Count, displays = list }, new JsonSerializerOptions { WriteIndented = true }));
        }
        else
        {
            foreach (dynamic d in list)
            {
                Console.WriteLine($"{d.deviceName}\t{(d.attached ? "Attached" : "Detached")}\t{(d.primary ? "Primary" : "Secondary")}\t{d.width}x{d.height}@{d.refreshHz}Hz\t{d.adapter}");
            }
        }
        return 0;
    }

    public static async Task<int> RunAudioAsync(bool asJson, CancellationToken token)
    {
        var psi = new ProcessStartInfo("powershell.exe", "-NoProfile -Command \"Get-CimInstance Win32_SoundDevice | Select-Object Name,Status,Manufacturer | ConvertTo-Json -Compress\"")
        {
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
        };
        using var proc = Process.Start(psi);
        var output = proc is null ? "[]" : (await proc.StandardOutput.ReadToEndAsync(token)).Trim();
        if (proc is not null) await proc.WaitForExitAsync(token);

        if (string.IsNullOrWhiteSpace(output)) output = "[]";
        if (!output.StartsWith('[')) output = $"[{output}]";

        using var doc = JsonDocument.Parse(output);
        var devices = doc.RootElement.EnumerateArray().Select(e => e.Clone()).ToArray();
        if (asJson)
        {
            Console.WriteLine(JsonSerializer.Serialize(new { count = devices.Length, devices }, new JsonSerializerOptions { WriteIndented = true }));
        }
        else if (devices.Length == 0)
        {
            Console.WriteLine("No audio devices detected.");
        }
        else
        {
            foreach (var d in devices)
            {
                var name = d.TryGetProperty("Name", out var n) ? n.GetString() : "Unknown";
                var status = d.TryGetProperty("Status", out var s) ? s.GetString() : "Unknown";
                Console.WriteLine($"{status}\t{name}");
            }
        }
        return 0;
    }

    public static async Task<int> RunTunnelAsync(bool asJson, CancellationToken token)
    {
        var udpReady = false;
        int localPort = 0;
        try
        {
            using var udp = new UdpClient(0);
            localPort = ((IPEndPoint)udp.Client.LocalEndPoint!).Port;
            udpReady = localPort > 0;
        }
        catch { /* ignore */ }

        var stunReachable = false;
        long stunRttMs = -1;
        try
        {
            using var tcp = new TcpClient();
            var sw = Stopwatch.StartNew();
            using var cts = CancellationTokenSource.CreateLinkedTokenSource(token);
            cts.CancelAfter(TimeSpan.FromSeconds(3));
            await tcp.ConnectAsync("stun.l.google.com", 19302, cts.Token);
            sw.Stop();
            stunReachable = true;
            stunRttMs = sw.ElapsedMilliseconds;
        }
        catch { /* ignore */ }

        if (asJson)
        {
            Console.WriteLine(JsonSerializer.Serialize(new
            {
                udpSocketBindOk = udpReady,
                ephemeralUdpPort = localPort,
                stunTcpProbeOk = stunReachable,
                stunRttMs,
            }, new JsonSerializerOptions { WriteIndented = true }));
        }
        else
        {
            Console.WriteLine($"UDP bind: {(udpReady ? $"OK (port {localPort})" : "FAILED")}");
            Console.WriteLine($"STUN/ICE probe: {(stunReachable ? $"OK ({stunRttMs} ms)" : "UNREACHABLE")}");
        }
        return udpReady ? 0 : 2;
    }

    public static async Task<int> RunStreamStatsAsync(bool asJson, CancellationToken token)
    {
        var logDir = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "ATIPiu Labs", "PiuLink Host", "logs");
        DiagnosticUpload.Initialize(logDir, "windows-host");
        var prepared = await DiagnosticUpload.PrepareAsync(null);
        var preview = DiagnosticUpload.Preview(prepared);
        using var doc = JsonDocument.Parse(preview);

        var streamEvents = doc.RootElement.TryGetProperty("events", out var evProp) && evProp.ValueKind == JsonValueKind.Array
            ? evProp.EnumerateArray()
                .Where(e => e.GetRawText().Contains("stream", StringComparison.OrdinalIgnoreCase)
                         || e.GetRawText().Contains("encode", StringComparison.OrdinalIgnoreCase)
                         || e.GetRawText().Contains("fps", StringComparison.OrdinalIgnoreCase)
                         || e.GetRawText().Contains("bitrate", StringComparison.OrdinalIgnoreCase))
                .TakeLast(20)
                .Select(e => e.Clone())
                .ToArray()
            : Array.Empty<JsonElement>();

        if (asJson)
        {
            Console.WriteLine(JsonSerializer.Serialize(new { count = streamEvents.Length, streamEvents }, new JsonSerializerOptions { WriteIndented = true }));
        }
        else if (streamEvents.Length == 0)
        {
            Console.WriteLine("No recent stream quality events recorded.");
        }
        else
        {
            foreach (var ev in streamEvents) Console.WriteLine(ev.GetRawText());
        }
        return 0;
    }
}
