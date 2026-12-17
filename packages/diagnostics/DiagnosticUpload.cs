using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;

namespace PiuLink.Diagnostics;

internal static class DiagnosticUpload
{
    private const string Endpoint = "https://47.93.41.226:8443/piulink/v1/diagnostics";
    private const long MinValidTimestamp = 946684800;
    private const long MaxValidTimestamp = 4102444800;
    private const int MaxEvents = 96;
    private static readonly HttpClient Http = new(new HttpClientHandler { AllowAutoRedirect = false, UseCookies = false })
        { Timeout = TimeSpan.FromSeconds(18) };
    private static readonly HttpClient DirectHttp = new(new HttpClientHandler { AllowAutoRedirect = false, UseCookies = false, UseProxy = false })
        { Timeout = TimeSpan.FromSeconds(18) };
    private static bool IsValidTimestamp(long time) => time is >= MinValidTimestamp and <= MaxValidTimestamp;
    private static readonly Regex Symbol = new(@"^[A-Za-z_$][A-Za-z0-9_.$]{0,158}$");
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web)
        { DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull };
    private static readonly Lazy<HashSet<string>> Codes = new(() => {
        using var stream = typeof(DiagnosticUpload).Assembly.GetManifestResourceStream("PiuLink.DiagnosticEvents")!;
        using var reader = new StreamReader(stream);
        return reader.ReadToEnd().Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries).ToHashSet(StringComparer.Ordinal);
    });
    private static readonly string Version = typeof(DiagnosticUpload).Assembly.GetName().Version?.ToString(3) is { } v
        && Regex.IsMatch(v, @"^\d{1,4}\.\d{1,4}\.\d{1,5}$") ? v : "0.0.0";
    private sealed record Event(long Time, string Code, string? Level = null, string? Symbol = null, int? Value = null, string? Build = null, string? Reason = null,
        int? Port = null, int? ElapsedMs = null, int? Status = null);

    private static string? NormalizeLevel(string? raw) => raw?.Trim().ToLowerInvariant() switch {
        "debug" or "dbg" => "debug",
        "info" or "inf" => "info",
        "warn" or "warning" => "warning",
        "err" or "error" or "fatal" or "severe" => "error",
        _ => null
    };

    private static bool IsPriorityEvent(Event e) =>
        e.Level is "error" or "warning"
        || e.Code.StartsWith("connect.", StringComparison.Ordinal)
        || e.Code.StartsWith("crash.", StringComparison.Ordinal)
        || e.Code.StartsWith("exit.", StringComparison.Ordinal)
        || e.Code.EndsWith(".error", StringComparison.Ordinal)
        || e.Code.EndsWith("_failed", StringComparison.Ordinal)
        || e.Code.EndsWith(".failed", StringComparison.Ordinal)
        || e.Code.EndsWith("_unhandled", StringComparison.Ordinal)
        || e.Code == "legacy.severe";

    private static void TrimToLimitPriorityFirst(List<Event> events, int maxCount)
    {
        while (events.Count > maxCount) {
            int dropIdx = events.FindIndex(e => !IsPriorityEvent(e));
            events.RemoveAt(dropIdx >= 0 ? dropIdx : 0);
        }
    }
    private static string directory = "", platform = "";
    private const string CrashName = "diagnostic-crash.json";

    public static void Initialize(string logDirectory, string app)
    {
        directory = logDirectory;
        platform = app;
        AppDomain.CurrentDomain.UnhandledException += (_, args) => {
            if (args.ExceptionObject is Exception error) Capture(error);
        };
    }

    public static void Capture(Exception error)
    {
        try {
            long time = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            var events = new List<Event>();
            for (Exception? cause = error; cause != null && events.Count < 20; cause = cause.InnerException) {
                string? name = cause.GetType().FullName;
                events.Add(new(time, "crash.exception", Level: "error", Symbol: name != null && Symbol.IsMatch(name) ? name : null, Build: Version));
                foreach (var frame in new StackTrace(cause, true).GetFrames().Take(10)) {
                    var method = frame.GetMethod();
                    var site = method?.DeclaringType?.FullName + "." + method?.Name;
                    site = site.Replace('+', '.').Replace('<', '_').Replace('>', '_');
                    if (Symbol.IsMatch(site)) events.Add(new(time, "crash.frame", Level: "error", Symbol: site, Value: frame.GetFileLineNumber()));
                }
            }
            Directory.CreateDirectory(directory);
            var file = Path.Combine(directory, CrashName);
            var temp = file + "." + Environment.ProcessId + ".tmp";
            lock (Json) {
                File.WriteAllText(temp, JsonSerializer.Serialize(events, Json));
                File.Move(temp, file, true);
            }
        } catch { /* The application's original exception handling must still run. */ }
    }

    private const string Connections = "diagnostic-connections.json";

    public static void ConnectionFailure(string stage, Exception? error = null, int? value = null, string? reason = null,
        int? port = null, TimeSpan? elapsed = null)
    {
        string code = "connect." + stage;
        if (directory.Length == 0 || !Codes.Value.Contains(code)) return;
        reason = IsConnectionReason(reason) ? reason : null;
        int? status = null;
        bool transportFailure = false;
        for (var cause = error; cause != null; cause = cause.InnerException) {
            if (cause is HttpRequestException http) {
                transportFailure = true;
                if (http.StatusCode is { } codeValue && (int)codeValue is >= 100 and <= 599)
                    status ??= (int)codeValue;
            }
            reason ??= cause switch {
                TimeoutException or OperationCanceledException => "timeout",
                System.Security.Authentication.AuthenticationException => "tls",
                System.Net.Sockets.SocketException socket => socket.SocketErrorCode switch {
                    System.Net.Sockets.SocketError.TimedOut => "timeout",
                    System.Net.Sockets.SocketError.HostNotFound => "dns",
                    System.Net.Sockets.SocketError.ConnectionRefused => "refused",
                    _ => "unreachable" },
                FormatException or ArgumentException => "invalid",
                InvalidDataException or JsonException => "protocol",
                HttpRequestException { StatusCode: System.Net.HttpStatusCode.NotFound } => "offline",
                HttpRequestException { StatusCode: System.Net.HttpStatusCode.Unauthorized or System.Net.HttpStatusCode.Forbidden } => "rejected",
                HttpRequestException { StatusCode: System.Net.HttpStatusCode.RequestTimeout or System.Net.HttpStatusCode.GatewayTimeout } => "timeout",
                HttpRequestException { StatusCode: not null } => "protocol",
                HttpRequestException { HttpRequestError: HttpRequestError.NameResolutionError } => "dns",
                HttpRequestException { HttpRequestError: HttpRequestError.SecureConnectionError } => "tls",
                _ => null };
        }
        reason ??= transportFailure ? "unreachable" : "unknown";
        int? elapsedMs = elapsed.HasValue ? (int)Math.Clamp(elapsed.Value.TotalMilliseconds, 0, 86400000) : null;
        port = port is > 0 and <= 65535 ? port : null;
        try {
            lock (Json) {
                Directory.CreateDirectory(directory);
                var file = Path.Combine(directory, Connections);
                var rows = SavedConnections(file);
                long time = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
                var last = rows.LastOrDefault();
                if (last?.Code == code && last.Reason == reason && last.Value == value && last.Port == port &&
                    last.Status == status && time - last.Time is >= 0 and < 60) return;
                rows.Add(new(time, code, Value: value, Reason: reason, Port: port, ElapsedMs: elapsedMs, Status: status));
                var pending = file + "." + Environment.ProcessId + ".tmp";
                File.WriteAllText(pending, JsonSerializer.Serialize(rows.TakeLast(8), Json));
                File.Move(pending, file, true);
            }
        } catch { /* A diagnostic failure must not interrupt a connection attempt. */ }
    }

    private static bool IsConnectionReason(string? reason) =>
        reason is "timeout" or "tls" or "dns" or "refused" or "offline" or "unreachable"
            or "unknown" or "invalid" or "protocol" or "rejected";

    private static List<Event> SavedConnections(string file)
    {
        var info = new FileInfo(file);
        if (!info.Exists || info.LinkTarget != null || info.Length > 4096) return [];
        try {
            var stored = JsonSerializer.Deserialize<List<Event>>(File.ReadAllText(file), Json) ?? [];
            return stored.Where(e => e?.Code != null && e.Code.StartsWith("connect.", StringComparison.Ordinal) && Codes.Value.Contains(e.Code)
                && IsValidTimestamp(e.Time) && IsConnectionReason(e.Reason))
                .TakeLast(8).Select(e => new Event(e.Time, e.Code, Value: e.Value, Reason: e.Reason,
                    Port: e.Port is > 0 and <= 65535 ? e.Port : null,
                    ElapsedMs: e.ElapsedMs is >= 0 and <= 86400000 ? e.ElapsedMs : null,
                    Status: e.Status is >= 100 and <= 599 ? e.Status : null)).ToList();
        } catch (JsonException) { return []; }
    }

    private static Event? Project(string line, bool plain)
    {
        if (plain) {
            var space = line.IndexOf(' ');
            if (space < 1 || !DateTimeOffset.TryParse(line[..space], out var stamp)) return null;
            var message = line[(space + 1)..];
            var code = message.EndsWith(" client started", StringComparison.Ordinal) ? "app.start" :
                       message.StartsWith("One-time owner approval result", StringComparison.Ordinal) ||
                       message.StartsWith("Host rejected ", StringComparison.Ordinal) ? "connect.auth" :
                       message.StartsWith("External P2P ", StringComparison.Ordinal) ||
                       message.StartsWith("P2P ", StringComparison.Ordinal) ? "connect.p2p" :
                       message.StartsWith("New connection failed", StringComparison.Ordinal) ? "connect.host" :
                       message.StartsWith("Operation failed: ", StringComparison.Ordinal) ||
                       message.StartsWith("Could not ", StringComparison.Ordinal) ||
                       message.Contains(" failed", StringComparison.OrdinalIgnoreCase) ||
                       message.Contains("timed out", StringComparison.OrdinalIgnoreCase) ? "app.error" : null;
            long unix = stamp.ToUnixTimeSeconds();
            return code == null || !IsValidTimestamp(unix) ? null : new(unix, code, Level: code == "app.start" ? "info" : "error");
        }
        try {
            using var doc = JsonDocument.Parse(line);
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object || !root.TryGetProperty("ts", out var ts) ||
                ts.ValueKind != JsonValueKind.String || !ts.TryGetDateTimeOffset(out var date) ||
                !root.TryGetProperty("event", out var id) || id.ValueKind != JsonValueKind.String) return null;
            long unix = date.ToUnixTimeSeconds();
            if (!IsValidTimestamp(unix)) return null;
            var code = id.GetString()!;
            string? level = root.TryGetProperty("level", out var lvl) && lvl.ValueKind == JsonValueKind.String
                ? NormalizeLevel(lvl.GetString()) : null;
            return new(unix, Codes.Value.Contains(code) ? code : "app.event", Level: level);
        } catch (JsonException) { return null; }
    }

    private static List<Event> Collect()
    {
        var recent = new List<Event>();
        bool plain = platform is "macos-client" or "linux-client";
        var pattern = plain ? "piulink-*.log" : platform.EndsWith("-host", StringComparison.Ordinal) ? "piulink-host-*.jsonl" : "piulink-client-*.jsonl";
        if (!Directory.Exists(directory)) return [];
        foreach (var file in new DirectoryInfo(directory).EnumerateFiles(pattern)
                     .Where(f => f.LinkTarget == null).OrderBy(f => f.LastWriteTimeUtc).TakeLast(2)) {
            using var data = new FileStream(file.FullName, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            // Snapshot a bounded tail even when the log writer is still appending.
            var tail = new byte[(int)Math.Min(65536L, data.Length)];
            var start = data.Length - tail.Length;
            data.Position = start;
            int length = data.ReadAtLeast(tail, tail.Length, throwOnEndOfStream: false);
            foreach (var line in Encoding.UTF8.GetString(tail, 0, length).Split('\n').Skip(start > 0 ? 1 : 0)) {
                var item = Project(line.TrimStart('\uFEFF'), plain);
                if (item == null) continue;
                recent.Add(item);
            }
        }
        TrimToLimitPriorityFirst(recent, 48);
        var events = recent;
        events.AddRange(SavedConnections(Path.Combine(directory, Connections)));
        var crash = new FileInfo(Path.Combine(directory, CrashName));
        if (crash.Exists && crash.LinkTarget == null && crash.Length <= 24000) {
            try {
                var saved = JsonSerializer.Deserialize<List<Event>>(File.ReadAllText(crash.FullName), Json);
                if (saved != null) events.AddRange(saved.Where(e => e?.Code is "crash.exception" or "crash.frame"
                    && IsValidTimestamp(e.Time)
                    && (e.Symbol == null || Symbol.IsMatch(e.Symbol))
                    && (e.Build == null || Regex.IsMatch(e.Build, @"^\d{1,4}\.\d{1,4}\.\d{1,5}$")))
                    .Take(40).Select(e => new Event(e.Time, e.Code, Level: "error", Symbol: e.Symbol,
                        Value: e.Value is >= 0 and <= 1000000 ? e.Value : null, Build: e.Build)));
            } catch (JsonException) { /* Keep other valid events when crash data is incomplete. */ }
        }
        return events;
    }

    internal const int MaxDescriptionLength = 500;

    internal static string CollectDeviceSummary()
    {
        var parts = new List<string>
        {
            $"{Environment.OSVersion.Version} {System.Runtime.InteropServices.RuntimeInformation.OSArchitecture}",
            $"{Environment.ProcessorCount}C"
        };
        if (OperatingSystem.IsWindows())
        {
            try
            {
                using var key = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(
                    @"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}");
                if (key is not null)
                {
                    var gpus = new List<string>();
                    foreach (var sub in key.GetSubKeyNames().Where(n => n.Length == 4 && n.All(char.IsDigit)).Take(4))
                    {
                        using var card = key.OpenSubKey(sub);
                        var name = (card?.GetValue("DriverDesc") as string)?.Trim();
                        if (!string.IsNullOrEmpty(name) && !gpus.Contains(name, StringComparer.OrdinalIgnoreCase))
                            gpus.Add(name);
                    }
                    if (gpus.Count > 0) parts.Add("GPU:" + string.Join("/", gpus.Take(2)));
                }
            }
            catch { /* Best-effort hardware summary only. */ }
        }
        var raw = "[env: " + string.Join(" | ", parts) + "]";
        var clean = new string(raw.Where(c => !char.IsControl(c)).ToArray());
        return SafeTruncate(clean, 140);
    }

    private static string SafeTruncate(string value, int maxLen)
    {
        if (value.Length <= maxLen) return value;
        if (maxLen <= 0) return string.Empty;
        int len = maxLen;
        if (char.IsHighSurrogate(value[len - 1])) len--;
        return value[..len];
    }

    internal static string AttachDeviceSummary(string? userDescription)
    {
        var env = CollectDeviceSummary();
        if (string.IsNullOrWhiteSpace(userDescription)) return env;
        var budget = MaxDescriptionLength - env.Length - 1;
        if (budget <= 0) return env;
        var trimmed = SafeTruncate(userDescription, budget);
        return trimmed + "\n" + env;
    }

    internal static string SanitizeDescription(string? input)
    {
        if (string.IsNullOrWhiteSpace(input)) return string.Empty;
        var text = input.ReplaceLineEndings("\n");
        text = Regex.Replace(text, @"(?:piulink|https?)://\S+", "[url]", RegexOptions.IgnoreCase);
        text = Regex.Replace(text, @"(?:[A-Za-z]:[/\\]Users[/\\][^\s""']+|/(?:Users|home)/[^\s""']+)", "[path]", RegexOptions.IgnoreCase);
        text = Regex.Replace(text, @"(?:\b(?:password|passwd|secret|token|pin)\b\s*[:=]\s*\S+)", "[redacted]", RegexOptions.IgnoreCase);
        text = Regex.Replace(text, @"\[[0-9a-fA-F:]+\](?::\d+)?", "[ip]");
        text = Regex.Replace(text, @"\b\d{1,3}(?:\.\d{1,3}){3}(?::\d{1,5})?\b", "[ip]");
        return text.Trim();
    }

    internal static async Task<JsonElement> PrepareAsync(string? description = null)
    {
        var cleaned = SanitizeDescription(description);
        if (cleaned.Length > MaxDescriptionLength ||
            cleaned.Any(c => char.IsControl(c) && c is not ('\n' or '\t')))
            throw new ArgumentException("请将问题描述控制在 500 字以内，并删除不可显示的控制字符。");
        var finalDescription = AttachDeviceSummary(string.IsNullOrEmpty(cleaned) ? null : cleaned);
        var events = (await Task.Run(Collect).ConfigureAwait(false)).ToList();
        TrimToLimitPriorityFirst(events, MaxEvents);
        var payloadObj = new { schema = 1, platform, version = Version, description = finalDescription, events };
        while (events.Count > 1 && JsonSerializer.SerializeToUtf8Bytes(payloadObj, Json).Length > 16384) {
            int dropIdx = events.FindIndex(e => !IsPriorityEvent(e));
            events.RemoveAt(dropIdx >= 0 ? dropIdx : 0);
        }
        return JsonSerializer.SerializeToElement(payloadObj, Json);
    }

    internal static string Preview(JsonElement report) =>
        JsonSerializer.Serialize(report, new JsonSerializerOptions(Json) { WriteIndented = true });

    public static async Task<string> SendAsync(string? description = null) =>
        await SendPreparedAsync(await PrepareAsync(description).ConfigureAwait(false)).ConfigureAwait(false);

    private static async Task<HttpResponseMessage> PostWithFallbackAsync(byte[] payload, HttpClient? customClient)
    {
        HttpClient[] clients = customClient is not null ? [customClient] : [DirectHttp, Http];
        Exception? lastError = null;
        HttpResponseMessage? lastResponse = null;
        for (int i = 0; i < clients.Length; i++)
        {
            using var body = new ByteArrayContent(payload);
            body.Headers.ContentType = new System.Net.Http.Headers.MediaTypeHeaderValue("application/json");
            try
            {
                var response = await clients[i].PostAsync(Endpoint, body).ConfigureAwait(false);
                int status = (int)response.StatusCode;
                if (i + 1 < clients.Length && status is 502 or 503 or 504)
                {
                    lastResponse?.Dispose();
                    lastResponse = response;
                    continue;
                }
                lastResponse?.Dispose();
                return response;
            }
            catch (Exception ex) when (i + 1 < clients.Length && (ex is HttpRequestException or TaskCanceledException or TimeoutException))
            {
                lastError = ex;
            }
        }
        if (lastResponse is not null) return lastResponse;
        throw lastError ?? new IOException("无法连接诊断服务器，请稍后重试。");
    }

    internal static async Task<string> SendPreparedAsync(JsonElement report, HttpClient? http = null)
    {
        if (report.GetProperty("events").GetArrayLength() == 0) throw new InvalidOperationException("没有可上传的诊断记录。");
        var payload = JsonSerializer.SerializeToUtf8Bytes(report, Json);
        if (payload.Length > 16384) throw new IOException("摘要超出上传大小限制。");
        using var response = await PostWithFallbackAsync(payload, http).ConfigureAwait(false);
        int status = (int)response.StatusCode;
        if (status == 429) throw new IOException("提交过于频繁，请稍后重试。");
        if (status != 201) throw new IOException($"服务器未确认接收（HTTP {status}），请稍后重试。");
        var id = await response.Content.ReadAsStringAsync().ConfigureAwait(false);
        if (!Regex.IsMatch(id, "^[a-f0-9]{20}\\z")) throw new IOException("服务器回执无效。");
        return id;
    }
}
