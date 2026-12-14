using System.Collections.Concurrent;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using System.Threading.Channels;

namespace PiuLink.Host.Services;

public sealed partial class RemoteTerminalManager : IDisposable
{
    public const int RingBufferCapacityBytes = 256 * 1024;
    public const int PersistedTranscriptMaxBytes = 128 * 1024;
    private const int MaxStoredSessions = 100;

    private readonly string _historyDirectory;
    private readonly string _sessionsIndexPath;
    private readonly object _gate = new();
    private readonly Dictionary<string, LiveTerminalSession> _liveSessions = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, TerminalSessionInfo> _history = new(StringComparer.OrdinalIgnoreCase);
    private readonly CancellationTokenSource _shutdown = new();
    private int _disposed;

    internal Func<TerminalSessionInfo, string, string, bool>? LaunchLocalWindowOverride { get; set; }
    internal Func<string?>? ResolveCliPathOverride { get; set; }

    public event Action? SessionsChanged;

    public RemoteTerminalManager(string? historyDirectory = null)
    {
        _historyDirectory = string.IsNullOrWhiteSpace(historyDirectory)
            ? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "PiuLink", "TerminalHistory")
            : historyDirectory;
        _sessionsIndexPath = Path.Combine(_historyDirectory, "sessions.json");
        LoadHistoryOnStartup();
    }

    public static string DetectDefaultShell() => ResolvePwshExecutable() is not null ? "pwsh" : "powershell";

    public static bool IsCurrentProcessElevated()
    {
        try
        {
            using var identity = WindowsIdentity.GetCurrent();
            var principal = new WindowsPrincipal(identity);
            return principal.IsInRole(WindowsBuiltInRole.Administrator);
        }
        catch
        {
            return false;
        }
    }

    public static (string ShellName, string CommandLine) ResolveShell(string? requestedShell)
    {
        var normalized = string.IsNullOrWhiteSpace(requestedShell)
            ? DetectDefaultShell()
            : requestedShell.Trim().ToLowerInvariant();

        switch (normalized)
        {
            case "pwsh" or "pwsh.exe":
            {
                var pwsh = ResolvePwshExecutable();
                if (pwsh is not null)
                {
                    return ("pwsh", $"\"{pwsh}\" -NoLogo");
                }
                return ("powershell", "powershell.exe -NoLogo");
            }
            case "powershell" or "powershell.exe":
                return ("powershell", "powershell.exe -NoLogo");
            case "cmd" or "cmd.exe":
                return ("cmd", "cmd.exe");
            default:
                throw new ArgumentException($"Unsupported shell '{requestedShell}'. Supported values: pwsh, powershell, cmd.");
        }
    }

    public static string? ResolvePwshExecutable()
    {
        const string defaultInstall = @"C:\Program Files\PowerShell\7\pwsh.exe";
        var fromPath = FindExecutableOnPath("pwsh.exe");
        if (fromPath is not null) return fromPath;
        if (File.Exists(defaultInstall)) return defaultInstall;
        return null;
    }

    public static string? FindExecutableOnPath(string fileName)
    {
        var pathEnv = Environment.GetEnvironmentVariable("PATH");
        if (string.IsNullOrWhiteSpace(pathEnv)) return null;
        foreach (var entry in pathEnv.Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries))
        {
            try
            {
                var candidate = Path.Combine(entry.Trim().Trim('"'), fileName);
                if (File.Exists(candidate)) return candidate;
            }
            catch { }
        }
        return null;
    }

    public static string? ResolveWindowsTerminalExecutable()
    {
        var localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        var windowsApps = Path.Combine(localAppData, "Microsoft", "WindowsApps", "wt.exe");
        if (File.Exists(windowsApps)) return windowsApps;
        return FindExecutableOnPath("wt.exe");
    }

    public string? ResolveCliExecutable()
    {
        if (ResolveCliPathOverride is not null) return ResolveCliPathOverride();
        string[] candidates =
        [
            Path.Combine(AppContext.BaseDirectory, "piulink-host.exe"),
            Path.Combine(AppContext.BaseDirectory, "PiuLink.Host.Cli.exe"),
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "ATIPiu Labs", "PiuLink Host", "piulink-host.exe"),
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "ATIPiu Labs", "PiuLink Host", "PiuLink.Host.Cli.exe")
        ];
        foreach (var candidate in candidates)
        {
            if (File.Exists(candidate)) return candidate;
        }
        return null;
    }

    public TerminalSessionsResponse GetSessionsResponse()
    {
        return new TerminalSessionsResponse(
            ProtocolVersion: TerminalProtocol.ProtocolVersion,
            Platform: "windows",
            DefaultShell: DetectDefaultShell(),
            SupportsAdmin: true,
            Sessions: ListSessions());
    }

    public TerminalSessionInfo[] ListSessions()
    {
        lock (_gate)
        {
            var list = new List<TerminalSessionInfo>(_liveSessions.Count + _history.Count);
            foreach (var live in _liveSessions.Values)
            {
                list.Add(live.GetInfo());
            }
            foreach (var archived in _history.Values)
            {
                if (!_liveSessions.ContainsKey(archived.Id))
                {
                    list.Add(archived);
                }
            }
            return list
                .OrderByDescending(s => s.Status == "live")
                .ThenByDescending(s => s.LastActiveAtUtc)
                .ToArray();
        }
    }

    public TerminalSessionInfo? GetSessionInfo(string id)
    {
        if (string.IsNullOrWhiteSpace(id)) return null;
        lock (_gate)
        {
            if (_liveSessions.TryGetValue(id, out var live)) return live.GetInfo();
            if (_history.TryGetValue(id, out var archived)) return archived;
            return null;
        }
    }

    public async Task<TerminalSessionInfo> CreateSessionAsync(
        CreateTerminalSessionRequest? request,
        CancellationToken cancellationToken = default)
    {
        ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);
        request ??= new CreateTerminalSessionRequest();

        var mode = string.IsNullOrWhiteSpace(request.Mode) ? "standard" : request.Mode.Trim().ToLowerInvariant();
        if (mode is not ("standard" or "admin"))
        {
            throw new ArgumentException("Mode must be 'standard' or 'admin'.");
        }

        var (shellName, commandLine) = ResolveShell(request.Shell);
        var cols = Math.Clamp(request.Cols ?? 120, 20, 500);
        var rows = Math.Clamp(request.Rows ?? 32, 6, 500);
        var openLocalWindow = request.OpenLocalWindow ?? true;

        var id = Guid.NewGuid().ToString("N");
        var shortId = id[..6].ToUpperInvariant();
        var title = string.IsNullOrWhiteSpace(request.Title)
            ? $"PiuLink Terminal #{shortId}"
            : request.Title.Trim();
        if (title.Length > 100) title = title[..100];

        ITerminalBackend backend;
        if (mode == "admin" && !IsCurrentProcessElevated())
        {
            var cliPath = ResolveCliExecutable()
                ?? throw new AdminElevationDeniedException("Could not locate piulink-host.exe to elevate administrator terminal.");
            backend = await ElevatedPipeBackend.StartAsync(cliPath, shellName, cols, rows, cancellationToken);
        }
        else
        {
            var conPty = ConPtyProcess.Start(commandLine, cols, rows);
            backend = new LocalConPtyBackend(conPty);
        }

        var session = new LiveTerminalSession(this, id, shortId, title, shellName, mode, cols, rows, backend);
        lock (_gate)
        {
            _liveSessions[id] = session;
            _history[id] = session.GetInfo();
        }
        session.Start();
        PersistHistoryIndex();
        RaiseSessionsChanged();

        if (openLocalWindow)
        {
            try
            {
                OpenLocalWindow(id);
            }
            catch
            {
                // Keep the remote terminal session alive even if spawning a local desktop window fails.
            }
        }

        return session.GetInfo();
    }

    public TerminalTranscriptResponse? GetTranscript(string id)
    {
        if (string.IsNullOrWhiteSpace(id)) return null;
        byte[] bytes;
        TerminalSessionInfo info;
        lock (_gate)
        {
            if (_liveSessions.TryGetValue(id, out var live))
            {
                info = live.GetInfo();
                bytes = live.SnapshotScrollback();
            }
            else if (_history.TryGetValue(id, out var archived))
            {
                info = archived;
                var logPath = GetTranscriptPath(id);
                bytes = File.Exists(logPath) ? File.ReadAllBytes(logPath) : Array.Empty<byte>();
            }
            else
            {
                return null;
            }
        }

        return new TerminalTranscriptResponse(
            Id: info.Id,
            ShortId: info.ShortId,
            Status: info.Status,
            Mode: info.Mode,
            ExitCode: info.ExitCode,
            TranscriptBase64: Convert.ToBase64String(bytes));
    }

    public (bool Found, bool IsLive, bool LocalWindowOpen) OpenLocalWindow(string id)
    {
        if (string.IsNullOrWhiteSpace(id)) return (false, false, false);
        LiveTerminalSession? live;
        lock (_gate)
        {
            if (!_liveSessions.TryGetValue(id, out live))
            {
                return (_history.ContainsKey(id), false, false);
            }
        }

        if (live.IsExited) return (true, false, false);

        var (pipeName, token) = live.EnsureLocalAttachPipe();
        var info = live.GetInfo();

        if (LaunchLocalWindowOverride is not null)
        {
            var opened = LaunchLocalWindowOverride(info, pipeName, token);
            return (true, true, opened);
        }

        if (info.LocalWindowOpen)
        {
            // A local viewer window is already attached.
            return (true, true, true);
        }

        var cliPath = ResolveCliExecutable();
        if (cliPath is null) return (true, true, false);

        var modeLabel = info.Mode == "admin" ? "管理员" : "标准";
        var windowTitle = $"PiuLink Terminal #{info.ShortId} [{modeLabel}]";
        var attachArgs = $"terminal-attach {info.Id} --pipe {pipeName} --token {token}";

        var wtPath = ResolveWindowsTerminalExecutable();
        if (wtPath is not null)
        {
            try
            {
                var wtArgs = $"--title \"{windowTitle}\" -- \"{cliPath}\" {attachArgs}";
                Process.Start(new ProcessStartInfo(wtPath, wtArgs)
                {
                    UseShellExecute = true
                });
                return (true, true, true);
            }
            catch
            {
                // Fall back to direct console launch below.
            }
        }

        try
        {
            Process.Start(new ProcessStartInfo(cliPath, attachArgs)
            {
                UseShellExecute = true
            });
            return (true, true, true);
        }
        catch
        {
            return (true, true, false);
        }
    }

    public bool DeleteSession(string id, bool removeHistory = false)
    {
        if (string.IsNullOrWhiteSpace(id)) return false;
        LiveTerminalSession? live;
        bool existed;
        lock (_gate)
        {
            existed = _liveSessions.TryGetValue(id, out live) || _history.ContainsKey(id);
            if (!existed) return false;
        }

        if (live is not null)
        {
            live.Terminate();
            if (removeHistory)
            {
                lock (_gate)
                {
                    _liveSessions.Remove(id);
                    _history.Remove(id);
                }
                DeleteTranscriptFile(id);
                PersistHistoryIndex();
                RaiseSessionsChanged();
            }
            return true;
        }

        if (removeHistory)
        {
            lock (_gate)
            {
                _history.Remove(id);
            }
            DeleteTranscriptFile(id);
            PersistHistoryIndex();
            RaiseSessionsChanged();
        }
        return true;
    }

    public async Task<bool> AttachClientAsync(
        string id,
        Stream stream,
        int? initialCols,
        int? initialRows,
        CancellationToken cancellationToken)
    {
        LiveTerminalSession? live;
        TerminalSessionInfo? archived = null;
        lock (_gate)
        {
            _liveSessions.TryGetValue(id, out live);
            if (live is null)
            {
                _history.TryGetValue(id, out archived);
            }
        }

        if (live is null && archived is null) return false;

        using var writeLock = new SemaphoreSlim(1, 1);

        if (live is null && archived is not null)
        {
            // Session already exited: replay persisted transcript, meta, and exit code.
            var logPath = GetTranscriptPath(id);
            var replay = File.Exists(logPath) ? await File.ReadAllBytesAsync(logPath, cancellationToken) : Array.Empty<byte>();
            var metaBytes = JsonSerializer.SerializeToUtf8Bytes(archived, TerminalProtocol.JsonOptions);
            await TerminalProtocol.WriteFrameAsync(stream, TerminalProtocol.FrameMeta, metaBytes, writeLock, cancellationToken);
            if (replay.Length > 0)
            {
                await TerminalProtocol.WriteFrameAsync(stream, TerminalProtocol.FrameOutput, replay, writeLock, cancellationToken);
            }
            await TerminalProtocol.WriteFrameAsync(
                stream,
                TerminalProtocol.FrameExit,
                TerminalProtocol.EncodeExitPayload(archived.ExitCode ?? 0),
                writeLock,
                cancellationToken);
            return true;
        }

        if (initialCols is >= 10 and <= 500 && initialRows is >= 4 and <= 500)
        {
            live!.Resize(initialCols.Value, initialRows.Value);
        }

        await RunAttachedStreamAsync(live!, stream, isLocalWindow: false, cancellationToken);
        return true;
    }

    internal async Task RunAttachedStreamAsync(
        LiveTerminalSession session,
        Stream stream,
        bool isLocalWindow,
        CancellationToken cancellationToken)
    {
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken, _shutdown.Token);
        var token = linked.Token;
        using var writeLock = new SemaphoreSlim(1, 1);

        var (subscription, scrollback, meta, exited, exitCode) = session.Subscribe(isLocalWindow);
        try
        {
            if (!isLocalWindow)
            {
                var metaBytes = JsonSerializer.SerializeToUtf8Bytes(meta, TerminalProtocol.JsonOptions);
                await TerminalProtocol.WriteFrameAsync(stream, TerminalProtocol.FrameMeta, metaBytes, writeLock, token);
            }

            if (scrollback.Length > 0)
            {
                await TerminalProtocol.WriteFrameAsync(stream, TerminalProtocol.FrameOutput, scrollback, writeLock, token);
            }

            if (exited)
            {
                await TerminalProtocol.WriteFrameAsync(
                    stream,
                    TerminalProtocol.FrameExit,
                    TerminalProtocol.EncodeExitPayload(exitCode ?? 0),
                    writeLock,
                    token);
                return;
            }

            var outgoingTask = PumpOutgoingAsync(subscription, stream, writeLock, isLocalWindow, token);
            var incomingTask = PumpIncomingAsync(session, stream, writeLock, token);
            var pingTask = isLocalWindow ? Task.Delay(Timeout.Infinite, token) : PumpPingAsync(stream, writeLock, token);

            await Task.WhenAny(outgoingTask, incomingTask);
            linked.Cancel();
            try { await Task.WhenAll(outgoingTask, incomingTask, pingTask); }
            catch (OperationCanceledException) { }
            catch (IOException) { }
            catch (ObjectDisposedException) { }
        }
        finally
        {
            session.Unsubscribe(subscription, isLocalWindow);
        }
    }

    private static async Task PumpOutgoingAsync(
        TerminalSubscriber subscription,
        Stream stream,
        SemaphoreSlim writeLock,
        bool isLocalWindow,
        CancellationToken token)
    {
        try
        {
            await foreach (var item in subscription.Reader.ReadAllAsync(token))
            {
                if (isLocalWindow && item.Type == TerminalProtocol.FrameMeta) continue;
                await TerminalProtocol.WriteFrameAsync(stream, item.Type, item.Payload, writeLock, token);
                if (item.Type == TerminalProtocol.FrameExit) break;
            }
        }
        catch (OperationCanceledException) { }
        catch (IOException) { }
        catch (ObjectDisposedException) { }
    }

    private static async Task PumpIncomingAsync(
        LiveTerminalSession session,
        Stream stream,
        SemaphoreSlim writeLock,
        CancellationToken token)
    {
        try
        {
            while (!token.IsCancellationRequested)
            {
                var frame = await TerminalProtocol.ReadFrameAsync(stream, token);
                if (frame is null) break;
                switch (frame.Value.Type)
                {
                    case TerminalProtocol.FrameInput:
                        await session.WriteInputAsync(frame.Value.Payload, token);
                        break;
                    case TerminalProtocol.FrameResize:
                        if (TerminalProtocol.TryDecodeResizePayload(frame.Value.Payload, out var cols, out var rows))
                        {
                            session.Resize(cols, rows);
                        }
                        break;
                    case TerminalProtocol.FramePing:
                        await TerminalProtocol.WriteFrameAsync(stream, TerminalProtocol.FramePong, ReadOnlyMemory<byte>.Empty, writeLock, token);
                        break;
                    case TerminalProtocol.FramePong:
                        break;
                }
            }
        }
        catch (OperationCanceledException) { }
        catch (IOException) { }
        catch (InvalidDataException) { }
        catch (ObjectDisposedException) { }
    }

    private static async Task PumpPingAsync(Stream stream, SemaphoreSlim writeLock, CancellationToken token)
    {
        try
        {
            using var timer = new PeriodicTimer(TimeSpan.FromSeconds(15));
            while (await timer.WaitForNextTickAsync(token))
            {
                await TerminalProtocol.WriteFrameAsync(stream, TerminalProtocol.FramePing, ReadOnlyMemory<byte>.Empty, writeLock, token);
            }
        }
        catch (OperationCanceledException) { }
        catch (IOException) { }
        catch (ObjectDisposedException) { }
    }

    internal void OnSessionUpdated(LiveTerminalSession session, bool persistTranscript)
    {
        var info = session.GetInfo();
        lock (_gate)
        {
            _history[info.Id] = info;
            if (info.Status == "exited")
            {
                _liveSessions.Remove(info.Id);
            }
        }
        if (persistTranscript)
        {
            WriteTranscriptTail(info.Id, session.SnapshotTranscriptTail());
        }
        PersistHistoryIndex();
        RaiseSessionsChanged();
    }

    private void RaiseSessionsChanged()
    {
        try { SessionsChanged?.Invoke(); } catch { }
    }

    private string GetTranscriptPath(string id) => Path.Combine(_historyDirectory, $"{id}.log");

    private void WriteTranscriptTail(string id, byte[] tailBytes)
    {
        try
        {
            Directory.CreateDirectory(_historyDirectory);
            var target = GetTranscriptPath(id);
            var tmp = target + ".tmp";
            File.WriteAllBytes(tmp, tailBytes);
            File.Move(tmp, target, overwrite: true);
        }
        catch { }
    }

    private void DeleteTranscriptFile(string id)
    {
        try
        {
            var path = GetTranscriptPath(id);
            if (File.Exists(path)) File.Delete(path);
        }
        catch { }
    }

    private void LoadHistoryOnStartup()
    {
        try
        {
            if (!File.Exists(_sessionsIndexPath)) return;
            var json = File.ReadAllText(_sessionsIndexPath, Encoding.UTF8);
            var items = JsonSerializer.Deserialize<TerminalSessionInfo[]>(json, TerminalProtocol.JsonOptions);
            if (items is null) return;
            var changed = false;
            lock (_gate)
            {
                foreach (var item in items)
                {
                    if (string.IsNullOrWhiteSpace(item.Id)) continue;
                    var normalized = item;
                    if (string.Equals(item.Status, "live", StringComparison.OrdinalIgnoreCase))
                    {
                        normalized = item with
                        {
                            Status = "exited",
                            Pid = null,
                            AttachedClients = 0,
                            LocalWindowOpen = false
                        };
                        changed = true;
                    }
                    else if (item.AttachedClients != 0 || item.LocalWindowOpen)
                    {
                        normalized = item with { AttachedClients = 0, LocalWindowOpen = false };
                        changed = true;
                    }
                    _history[normalized.Id] = normalized;
                }
            }
            if (changed) PersistHistoryIndex();
        }
        catch { }
    }

    private void PersistHistoryIndex()
    {
        try
        {
            Directory.CreateDirectory(_historyDirectory);
            TerminalSessionInfo[] snapshot;
            lock (_gate)
            {
                snapshot = _history.Values
                    .OrderByDescending(s => s.Status == "live")
                    .ThenByDescending(s => s.LastActiveAtUtc)
                    .Take(MaxStoredSessions)
                    .ToArray();

                if (_history.Count > MaxStoredSessions)
                {
                    var keep = new HashSet<string>(snapshot.Select(s => s.Id), StringComparer.OrdinalIgnoreCase);
                    foreach (var staleId in _history.Keys.Where(k => !keep.Contains(k) && !_liveSessions.ContainsKey(k)).ToArray())
                    {
                        _history.Remove(staleId);
                        DeleteTranscriptFile(staleId);
                    }
                }
            }

            var bytes = JsonSerializer.SerializeToUtf8Bytes(snapshot, new JsonSerializerOptions(TerminalProtocol.JsonOptions)
            {
                WriteIndented = true
            });
            var tmp = _sessionsIndexPath + ".tmp";
            File.WriteAllBytes(tmp, bytes);
            File.Move(tmp, _sessionsIndexPath, overwrite: true);
        }
        catch { }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        _shutdown.Cancel();
        LiveTerminalSession[] sessions;
        lock (_gate)
        {
            sessions = _liveSessions.Values.ToArray();
        }
        foreach (var session in sessions)
        {
            try
            {
                WriteTranscriptTail(session.Id, session.SnapshotTranscriptTail());
                session.Dispose();
            }
            catch { }
        }
        PersistHistoryIndex();
        _shutdown.Dispose();
    }

    internal static string ExtractPreview(string currentPreview, ReadOnlySpan<byte> chunk)
    {
        var text = Encoding.UTF8.GetString(chunk);
        var cleaned = AnsiEscapeRegex().Replace(text, "");
        var lines = cleaned.Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries);
        for (var i = lines.Length - 1; i >= 0; i--)
        {
            var candidate = lines[i].Trim();
            if (candidate.Length == 0) continue;
            // Strip remaining control characters.
            var sb = new StringBuilder(Math.Min(candidate.Length, 120));
            foreach (var ch in candidate)
            {
                if (!char.IsControl(ch)) sb.Append(ch);
                if (sb.Length >= 120) break;
            }
            var result = sb.ToString().Trim();
            if (result.Length > 0) return result;
        }
        return currentPreview;
    }

    [GeneratedRegex(@"\x1B(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1B]*(?:\x07|\x1B\\)|[@-Z\\-_])")]
    private static partial Regex AnsiEscapeRegex();

    internal sealed class TerminalSubscriber
    {
        private readonly Channel<TerminalFrame> _channel = Channel.CreateBounded<TerminalFrame>(new BoundedChannelOptions(256)
        {
            FullMode = BoundedChannelFullMode.DropOldest,
            SingleReader = true,
            SingleWriter = false
        });

        public ChannelReader<TerminalFrame> Reader => _channel.Reader;
        public void Enqueue(TerminalFrame frame) => _channel.Writer.TryWrite(frame);
        public void Complete() => _channel.Writer.TryComplete();
    }

    internal sealed class TerminalRingBuffer(int capacity)
    {
        private readonly byte[] _buffer = new byte[capacity];
        private int _start;
        private int _count;

        public void Append(ReadOnlySpan<byte> data)
        {
            if (data.IsEmpty) return;
            if (data.Length >= _buffer.Length)
            {
                data[^_buffer.Length..].CopyTo(_buffer);
                _start = 0;
                _count = _buffer.Length;
                return;
            }

            var writePos = (_start + _count) % _buffer.Length;
            var firstPart = Math.Min(data.Length, _buffer.Length - writePos);
            data[..firstPart].CopyTo(_buffer.AsSpan(writePos, firstPart));
            var remaining = data.Length - firstPart;
            if (remaining > 0)
            {
                data[firstPart..].CopyTo(_buffer.AsSpan(0, remaining));
            }

            var overflow = (_count + data.Length) - _buffer.Length;
            if (overflow > 0)
            {
                _start = (_start + overflow) % _buffer.Length;
                _count = _buffer.Length;
            }
            else
            {
                _count += data.Length;
            }
        }

        public byte[] Snapshot(int? maxTailBytes = null)
        {
            if (_count == 0) return Array.Empty<byte>();
            var take = maxTailBytes.HasValue ? Math.Min(_count, maxTailBytes.Value) : _count;
            var offset = _count - take;
            var start = (_start + offset) % _buffer.Length;
            var result = new byte[take];
            var firstPart = Math.Min(take, _buffer.Length - start);
            Buffer.BlockCopy(_buffer, start, result, 0, firstPart);
            if (take > firstPart)
            {
                Buffer.BlockCopy(_buffer, 0, result, firstPart, take - firstPart);
            }
            return result;
        }
    }

    internal interface ITerminalBackend : IDisposable
    {
        int? ProcessId { get; }
        event Action<byte[]> OutputReceived;
        event Action<int> Exited;
        event Action<int>? PidUpdated;
        void StartReading();
        Task WriteInputAsync(ReadOnlyMemory<byte> data, CancellationToken cancellationToken);
        void Resize(int cols, int rows);
        void Terminate();
    }

    private sealed class LocalConPtyBackend : ITerminalBackend
    {
        private readonly ConPtyProcess _conPty;
        private readonly SemaphoreSlim _writeLock = new(1, 1);
        private int _started;

        public int? ProcessId => _conPty.ProcessId;
        public event Action<byte[]>? OutputReceived;
        public event Action<int>? Exited;
        public event Action<int>? PidUpdated
        {
            add { }
            remove { }
        }

        public LocalConPtyBackend(ConPtyProcess conPty)
        {
            _conPty = conPty;
        }

        public void StartReading()
        {
            if (Interlocked.Exchange(ref _started, 1) != 0) return;
            _ = Task.Factory.StartNew(ReadLoop, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        }

        private void ReadLoop()
        {
            var buffer = new byte[8192];
            try
            {
                var stream = _conPty.OutputStream;
                while (true)
                {
                    var read = stream.Read(buffer, 0, buffer.Length);
                    if (read <= 0) break;
                    var chunk = new byte[read];
                    Buffer.BlockCopy(buffer, 0, chunk, 0, read);
                    OutputReceived?.Invoke(chunk);
                }
            }
            catch { }
            finally
            {
                int exitCode = 0;
                try
                {
                    exitCode = _conPty.ExitTask.Wait(TimeSpan.FromSeconds(3)) ? _conPty.ExitTask.Result : -1;
                }
                catch { exitCode = -1; }
                Exited?.Invoke(exitCode);
            }
        }

        public async Task WriteInputAsync(ReadOnlyMemory<byte> data, CancellationToken cancellationToken)
        {
            if (data.IsEmpty) return;
            await _writeLock.WaitAsync(cancellationToken);
            try
            {
                await _conPty.InputStream.WriteAsync(data, cancellationToken);
                await _conPty.InputStream.FlushAsync(cancellationToken);
            }
            catch (ObjectDisposedException) { }
            catch (IOException) { }
            finally
            {
                _writeLock.Release();
            }
        }

        public void Resize(int cols, int rows) => _conPty.Resize(cols, rows);
        public void Terminate() => _conPty.Terminate();

        public void Dispose()
        {
            _conPty.Dispose();
            _writeLock.Dispose();
        }
    }

    private sealed class ElevatedPipeBackend : ITerminalBackend
    {
        private readonly NamedPipeServerStream _pipe;
        private readonly Process _helperProcess;
        private readonly SemaphoreSlim _writeLock = new(1, 1);
        private readonly CancellationTokenSource _cts = new();
        private int _started;
        private int _disposed;

        public int? ProcessId { get; private set; }
        public event Action<byte[]>? OutputReceived;
        public event Action<int>? Exited;
        public event Action<int>? PidUpdated;

        private ElevatedPipeBackend(NamedPipeServerStream pipe, Process helperProcess)
        {
            _pipe = pipe;
            _helperProcess = helperProcess;
        }

        public static async Task<ElevatedPipeBackend> StartAsync(
            string cliPath,
            string shellName,
            int cols,
            int rows,
            CancellationToken cancellationToken)
        {
            var pipeName = $"piulink-term-helper-{Guid.NewGuid():N}";
            var token = Convert.ToHexString(RandomNumberGenerator.GetBytes(32)).ToLowerInvariant();
            var pipe = TerminalProtocol.CreateProtectedPipeServer(pipeName, maxInstances: 1);
            Process? helper = null;

            try
            {
                var args = $"terminal-helper --pipe {pipeName} --token {token} --shell {shellName} --cols {cols} --rows {rows}";
                try
                {
                    helper = Process.Start(new ProcessStartInfo(cliPath, args)
                    {
                        UseShellExecute = true,
                        Verb = "runas",
                        WindowStyle = ProcessWindowStyle.Hidden
                    });
                }
                catch (Win32Exception ex) when (ex.NativeErrorCode == 1223)
                {
                    throw new AdminElevationDeniedException("Administrator elevation was cancelled by the user.");
                }

                if (helper is null)
                {
                    throw new AdminElevationDeniedException("Failed to launch elevated terminal helper.");
                }

                using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
                timeout.CancelAfter(TimeSpan.FromSeconds(30));

                var connectTask = pipe.WaitForConnectionAsync(timeout.Token);
                var exitTask = helper.WaitForExitAsync(timeout.Token);
                var finished = await Task.WhenAny(connectTask, exitTask);
                if (finished == exitTask && !connectTask.IsCompletedSuccessfully)
                {
                    throw new AdminElevationDeniedException($"Elevated terminal helper exited before connecting (code {helper.ExitCode}).");
                }
                await connectTask;

                var authFrame = await TerminalProtocol.ReadFrameAsync(pipe, timeout.Token, maxPayloadBytes: 1024);
                if (authFrame is null || authFrame.Value.Type != TerminalProtocol.PipeFrameAuth ||
                    !CryptographicOperations.FixedTimeEquals(
                        Encoding.UTF8.GetBytes(token),
                        authFrame.Value.Payload))
                {
                    throw new AdminElevationDeniedException("Elevated terminal helper failed pipe authentication.");
                }

                return new ElevatedPipeBackend(pipe, helper);
            }
            catch (OperationCanceledException) when (!cancellationToken.IsCancellationRequested)
            {
                pipe.Dispose();
                try { helper?.Kill(); } catch { }
                helper?.Dispose();
                throw new AdminElevationDeniedException("Timed out waiting for administrator elevation.");
            }
            catch
            {
                pipe.Dispose();
                try { helper?.Kill(); } catch { }
                helper?.Dispose();
                throw;
            }
        }

        public void StartReading()
        {
            if (Interlocked.Exchange(ref _started, 1) != 0) return;
            _ = Task.Run(ReadLoopAsync);
        }

        private async Task ReadLoopAsync()
        {
            var exitCode = -1;
            var exitReported = false;
            try
            {
                while (!_cts.IsCancellationRequested && _pipe.IsConnected)
                {
                    var frame = await TerminalProtocol.ReadFrameAsync(_pipe, _cts.Token);
                    if (frame is null) break;
                    switch (frame.Value.Type)
                    {
                        case TerminalProtocol.PipeFramePid:
                            if (TerminalProtocol.TryDecodePidPayload(frame.Value.Payload, out var pid))
                            {
                                ProcessId = pid;
                                PidUpdated?.Invoke(pid);
                            }
                            break;
                        case TerminalProtocol.FrameOutput:
                            if (frame.Value.Payload.Length > 0)
                            {
                                OutputReceived?.Invoke(frame.Value.Payload);
                            }
                            break;
                        case TerminalProtocol.FrameExit:
                            if (TerminalProtocol.TryDecodeExitPayload(frame.Value.Payload, out var code))
                            {
                                exitCode = code;
                                exitReported = true;
                            }
                            break;
                    }
                    if (exitReported) break;
                }
            }
            catch { }
            finally
            {
                Exited?.Invoke(exitReported ? exitCode : 0);
            }
        }

        public async Task WriteInputAsync(ReadOnlyMemory<byte> data, CancellationToken cancellationToken)
        {
            if (data.IsEmpty || !_pipe.IsConnected) return;
            try
            {
                await TerminalProtocol.WriteFrameAsync(_pipe, TerminalProtocol.FrameInput, data, _writeLock, cancellationToken);
            }
            catch { }
        }

        public void Resize(int cols, int rows)
        {
            if (!_pipe.IsConnected) return;
            _ = Task.Run(async () =>
            {
                try
                {
                    await TerminalProtocol.WriteFrameAsync(
                        _pipe,
                        TerminalProtocol.FrameResize,
                        TerminalProtocol.EncodeResizePayload(cols, rows),
                        _writeLock,
                        _cts.Token);
                }
                catch { }
            });
        }

        public void Terminate()
        {
            _cts.Cancel();
            try { _pipe.Dispose(); } catch { }
            try { if (!_helperProcess.HasExited) _helperProcess.Kill(); } catch { }
        }

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
            Terminate();
            _helperProcess.Dispose();
            _writeLock.Dispose();
            _cts.Dispose();
        }
    }

    internal sealed class LiveTerminalSession : IDisposable
    {
        private readonly RemoteTerminalManager _manager;
        private readonly ITerminalBackend _backend;
        private readonly TerminalRingBuffer _ring = new(RingBufferCapacityBytes);
        private readonly object _lock = new();
        private readonly List<TerminalSubscriber> _subscribers = new();
        private readonly CancellationTokenSource _localPipeCts = new();
        private readonly DateTimeOffset _createdAtUtc = DateTimeOffset.UtcNow;

        private DateTimeOffset _lastActiveAtUtc;
        private int _cols;
        private int _rows;
        private int? _pid;
        private int? _exitCode;
        private bool _exited;
        private int _remoteClients;
        private int _localWindows;
        private string _preview = "";
        private string? _localPipeName;
        private string? _localPipeToken;
        private int _disposed;

        public string Id { get; }
        public string ShortId { get; }
        public string Title { get; }
        public string Shell { get; }
        public string Mode { get; }
        public bool IsExited { get { lock (_lock) return _exited; } }

        public LiveTerminalSession(
            RemoteTerminalManager manager,
            string id,
            string shortId,
            string title,
            string shell,
            string mode,
            int cols,
            int rows,
            ITerminalBackend backend)
        {
            _manager = manager;
            _backend = backend;
            Id = id;
            ShortId = shortId;
            Title = title;
            Shell = shell;
            Mode = mode;
            _cols = cols;
            _rows = rows;
            _pid = backend.ProcessId;
            _lastActiveAtUtc = _createdAtUtc;

            _backend.OutputReceived += OnOutputReceived;
            _backend.Exited += OnBackendExited;
            _backend.PidUpdated += OnPidUpdated;
        }

        public void Start() => _backend.StartReading();

        public TerminalSessionInfo GetInfo()
        {
            lock (_lock)
            {
                return new TerminalSessionInfo(
                    Id: Id,
                    ShortId: ShortId,
                    Title: Title,
                    Shell: Shell,
                    Mode: Mode,
                    Status: _exited ? "exited" : "live",
                    Pid: _pid,
                    Cols: _cols,
                    Rows: _rows,
                    CreatedAtUtc: _createdAtUtc,
                    LastActiveAtUtc: _lastActiveAtUtc,
                    ExitCode: _exitCode,
                    AttachedClients: _remoteClients,
                    LocalWindowOpen: _localWindows > 0,
                    Preview: _preview);
            }
        }

        public byte[] SnapshotScrollback()
        {
            lock (_lock) return _ring.Snapshot();
        }

        public byte[] SnapshotTranscriptTail()
        {
            lock (_lock) return _ring.Snapshot(PersistedTranscriptMaxBytes);
        }

        public (TerminalSubscriber Subscriber, byte[] Scrollback, TerminalSessionInfo Info, bool Exited, int? ExitCode) Subscribe(bool isLocalWindow)
        {
            var subscriber = new TerminalSubscriber();
            byte[] scrollback;
            TerminalSessionInfo info;
            bool exited;
            int? exitCode;
            lock (_lock)
            {
                scrollback = _ring.Snapshot();
                exited = _exited;
                exitCode = _exitCode;
                if (!exited)
                {
                    _subscribers.Add(subscriber);
                    if (isLocalWindow) _localWindows++;
                    else _remoteClients++;
                }
                _lastActiveAtUtc = DateTimeOffset.UtcNow;
                info = GetInfoLocked();
            }
            BroadcastMeta(info);
            _manager.OnSessionUpdated(this, persistTranscript: false);
            return (subscriber, scrollback, info, exited, exitCode);
        }

        public void Unsubscribe(TerminalSubscriber subscriber, bool isLocalWindow)
        {
            TerminalSessionInfo info;
            bool removed;
            lock (_lock)
            {
                removed = _subscribers.Remove(subscriber);
                if (removed)
                {
                    if (isLocalWindow) _localWindows = Math.Max(0, _localWindows - 1);
                    else _remoteClients = Math.Max(0, _remoteClients - 1);
                }
                info = GetInfoLocked();
            }
            subscriber.Complete();
            if (removed)
            {
                BroadcastMeta(info);
                _manager.OnSessionUpdated(this, persistTranscript: false);
            }
        }

        public Task WriteInputAsync(ReadOnlyMemory<byte> data, CancellationToken cancellationToken)
        {
            lock (_lock)
            {
                if (_exited) return Task.CompletedTask;
                _lastActiveAtUtc = DateTimeOffset.UtcNow;
            }
            return _backend.WriteInputAsync(data, cancellationToken);
        }

        public void Resize(int cols, int rows)
        {
            lock (_lock)
            {
                if (_exited) return;
                _cols = cols;
                _rows = rows;
                _lastActiveAtUtc = DateTimeOffset.UtcNow;
            }
            _backend.Resize(cols, rows);
        }

        public void Terminate()
        {
            _backend.Terminate();
        }

        public (string PipeName, string Token) EnsureLocalAttachPipe()
        {
            bool startLoop = false;
            string pipeName;
            string token;
            lock (_lock)
            {
                if (_localPipeName is null || _localPipeToken is null)
                {
                    _localPipeName = $"piulink-term-attach-{ShortId}-{Guid.NewGuid():N}"[..48];
                    _localPipeToken = Convert.ToHexString(RandomNumberGenerator.GetBytes(24)).ToLowerInvariant();
                    startLoop = true;
                }
                pipeName = _localPipeName;
                token = _localPipeToken;
            }

            if (startLoop)
            {
                _ = Task.Run(() => AcceptLocalAttachLoopAsync(pipeName, token, _localPipeCts.Token));
            }

            return (pipeName, token);
        }

        private async Task AcceptLocalAttachLoopAsync(string pipeName, string token, CancellationToken cancellationToken)
        {
            var expectedBytes = Encoding.UTF8.GetBytes(token);
            while (!cancellationToken.IsCancellationRequested && !IsExited)
            {
                NamedPipeServerStream? pipe = null;
                try
                {
                    pipe = TerminalProtocol.CreateProtectedPipeServer(pipeName, maxInstances: 4);
                    await pipe.WaitForConnectionAsync(cancellationToken);
                    var connectedPipe = pipe;
                    pipe = null;
                    _ = Task.Run(async () =>
                    {
                        using (connectedPipe)
                        {
                            try
                            {
                                using var authTimeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
                                authTimeout.CancelAfter(TimeSpan.FromSeconds(5));
                                var auth = await TerminalProtocol.ReadFrameAsync(connectedPipe, authTimeout.Token, maxPayloadBytes: 512);
                                if (auth is null || auth.Value.Type != TerminalProtocol.PipeFrameAuth ||
                                    !CryptographicOperations.FixedTimeEquals(expectedBytes, auth.Value.Payload))
                                {
                                    return;
                                }
                                await _manager.RunAttachedStreamAsync(this, connectedPipe, isLocalWindow: true, cancellationToken);
                            }
                            catch { }
                        }
                    }, cancellationToken);
                }
                catch (OperationCanceledException)
                {
                    pipe?.Dispose();
                    break;
                }
                catch
                {
                    pipe?.Dispose();
                    try { await Task.Delay(200, cancellationToken); } catch { break; }
                }
            }
        }

        private void OnPidUpdated(int pid)
        {
            TerminalSessionInfo info;
            lock (_lock)
            {
                _pid = pid;
                info = GetInfoLocked();
            }
            BroadcastMeta(info);
            _manager.OnSessionUpdated(this, persistTranscript: false);
        }

        private void OnOutputReceived(byte[] chunk)
        {
            TerminalSubscriber[] targets;
            lock (_lock)
            {
                _ring.Append(chunk);
                _lastActiveAtUtc = DateTimeOffset.UtcNow;
                _preview = ExtractPreview(_preview, chunk);
                targets = _subscribers.ToArray();
            }
            var frame = new TerminalFrame(TerminalProtocol.FrameOutput, chunk);
            foreach (var sub in targets)
            {
                sub.Enqueue(frame);
            }
        }

        private void OnBackendExited(int exitCode)
        {
            TerminalSubscriber[] targets;
            TerminalSessionInfo info;
            lock (_lock)
            {
                if (_exited) return;
                _exited = true;
                _exitCode = exitCode;
                _lastActiveAtUtc = DateTimeOffset.UtcNow;
                _remoteClients = 0;
                _localWindows = 0;
                targets = _subscribers.ToArray();
                _subscribers.Clear();
                info = GetInfoLocked();
            }

            var metaFrame = new TerminalFrame(TerminalProtocol.FrameMeta, JsonSerializer.SerializeToUtf8Bytes(info, TerminalProtocol.JsonOptions));
            var exitFrame = new TerminalFrame(TerminalProtocol.FrameExit, TerminalProtocol.EncodeExitPayload(exitCode));
            foreach (var sub in targets)
            {
                sub.Enqueue(metaFrame);
                sub.Enqueue(exitFrame);
                sub.Complete();
            }

            _localPipeCts.Cancel();
            _manager.OnSessionUpdated(this, persistTranscript: true);
        }

        private void BroadcastMeta(TerminalSessionInfo info)
        {
            TerminalSubscriber[] targets;
            lock (_lock) targets = _subscribers.ToArray();
            if (targets.Length == 0) return;
            var frame = new TerminalFrame(TerminalProtocol.FrameMeta, JsonSerializer.SerializeToUtf8Bytes(info, TerminalProtocol.JsonOptions));
            foreach (var sub in targets) sub.Enqueue(frame);
        }

        private TerminalSessionInfo GetInfoLocked() => new(
            Id: Id,
            ShortId: ShortId,
            Title: Title,
            Shell: Shell,
            Mode: Mode,
            Status: _exited ? "exited" : "live",
            Pid: _pid,
            Cols: _cols,
            Rows: _rows,
            CreatedAtUtc: _createdAtUtc,
            LastActiveAtUtc: _lastActiveAtUtc,
            ExitCode: _exitCode,
            AttachedClients: _remoteClients,
            LocalWindowOpen: _localWindows > 0,
            Preview: _preview);

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
            _localPipeCts.Cancel();
            _backend.Dispose();
            _localPipeCts.Dispose();
        }
    }
}
