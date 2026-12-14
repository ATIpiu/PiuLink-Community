using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace PiuLink.Client.Core.Networking;

/// <summary>
/// Cross-platform raw-mode local console bridge for attaching to a remote <c>piulink-terminal-v1</c> session.
/// </summary>
public static class LocalConsoleTerminalBridge
{
    public static async Task<int> RunAsync(
        HostEndpoint endpoint,
        string sessionId,
        Action<TerminalSessionInfo>? onMeta = null,
        CancellationToken token = default)
    {
        using var client = new HostTerminalClient();
        return await RunAsync(client, endpoint, sessionId, onMeta, token).ConfigureAwait(false);
    }

    public static async Task<int> RunAsync(
        HostTerminalClient client,
        HostEndpoint endpoint,
        string sessionId,
        Action<TerminalSessionInfo>? onMeta = null,
        CancellationToken token = default)
    {
        var (cols, rows) = GetConsoleSize();
        await using var stream = await client.AttachAsync(endpoint, sessionId, cols, rows, token).ConfigureAwait(false);
        return await RunAsync(stream, onMeta, token).ConfigureAwait(false);
    }

    public static async Task<int> RunAsync(
        RemoteTerminalStream stream,
        Action<TerminalSessionInfo>? onMeta = null,
        CancellationToken token = default)
    {
        // Touch Console BEFORE entering raw mode on Unix so .NET's ConsolePal
        // does not overwrite termios after stty raw runs. On Unix we avoid
        // Console.CancelKeyPress and Console.OpenStandardInput() because ConsolePal
        // re-enables ISIG/ICRNL when those are used, swallowing Ctrl+C and translating \r -> \n.
        var (initialCols, initialRows) = GetConsoleSize();
        ConsoleCancelEventHandler? cancelHandler = null;
        if (OperatingSystem.IsWindows())
        {
            cancelHandler = (_, e) => e.Cancel = true;
            Console.CancelKeyPress += cancelHandler;
        }
        using var rawScope = ConsoleRawModeScope.Enter();

        using var sessionCts = CancellationTokenSource.CreateLinkedTokenSource(token);
        var ct = sessionCts.Token;

        try
        {
            using var stdout = OpenRawStandardOutput();
            var exitCode = 0;

            var inputTask = Task.Run(() => PumpStdinAsync(stream, ct), CancellationToken.None);
            var resizeTask = PumpResizeAsync(stream, initialCols, initialRows, ct);

            try
            {
                await foreach (var frame in stream.ReadFramesAsync(ct).ConfigureAwait(false))
                {
                    switch (frame.Type)
                    {
                        case TerminalFrameType.Output:
                            if (frame.Payload.Length > 0)
                            {
                                await stdout.WriteAsync(frame.Payload, ct).ConfigureAwait(false);
                                await stdout.FlushAsync(ct).ConfigureAwait(false);
                            }
                            break;

                        case TerminalFrameType.Exit:
                            if (frame.TryParseExitCode(out var code))
                                exitCode = code;
                            await sessionCts.CancelAsync().ConfigureAwait(false);
                            return exitCode;

                        case TerminalFrameType.Meta:
                            if (onMeta is not null && frame.TryParseMeta() is { } meta)
                                onMeta(meta);
                            break;
                    }
                }
            }
            catch (OperationCanceledException) when (token.IsCancellationRequested || sessionCts.IsCancellationRequested)
            {
                // Clean detach / cancellation.
            }
            finally
            {
                await sessionCts.CancelAsync().ConfigureAwait(false);
                try { await resizeTask.ConfigureAwait(false); }
                catch (OperationCanceledException) { }
                // Note: stdin.Read on a live console may block until a keystroke; do not block exit waiting for it.
                _ = inputTask;
            }

            return exitCode;
        }
        finally
        {
            if (cancelHandler is not null)
                Console.CancelKeyPress -= cancelHandler;
        }
    }

    public static (int Cols, int Rows) GetConsoleSize()
    {
        try
        {
            var cols = Console.WindowWidth;
            var rows = Console.WindowHeight;
            if (cols > 0 && rows > 0)
                return (cols, rows);
        }
        catch (IOException)
        {
            // Redirected or detached console.
        }
        catch (PlatformNotSupportedException)
        {
        }

        return (120, 30);
    }

    private static Stream OpenRawStandardInput() =>
        OperatingSystem.IsWindows()
            ? Console.OpenStandardInput()
            : new FileStream(new SafeFileHandle(0, ownsHandle: false), FileAccess.Read, bufferSize: 1, isAsync: false);

    private static Stream OpenRawStandardOutput() =>
        OperatingSystem.IsWindows()
            ? Console.OpenStandardOutput()
            : new FileStream(new SafeFileHandle(1, ownsHandle: false), FileAccess.Write, bufferSize: 1, isAsync: false);

    private static async Task PumpStdinAsync(RemoteTerminalStream stream, CancellationToken ct)
    {
        try
        {
            using var stdin = OpenRawStandardInput();
            var buffer = new byte[4096];
            while (!ct.IsCancellationRequested)
            {
                var read = await stdin.ReadAsync(buffer, ct).ConfigureAwait(false);
                if (read <= 0)
                    break;
                await stream.SendInputAsync(buffer.AsMemory(0, read), ct).ConfigureAwait(false);
            }
        }
        catch (Exception ex) when (ex is OperationCanceledException or IOException or ObjectDisposedException)
        {
            // Expected on session exit or detach.
        }
    }

    private static async Task PumpResizeAsync(
        RemoteTerminalStream stream,
        int lastCols,
        int lastRows,
        CancellationToken ct)
    {
        if (!OperatingSystem.IsWindows())
        {
            await PumpUnixResizeAsync(stream, lastCols, lastRows, ct).ConfigureAwait(false);
            return;
        }

        using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(150));
        try
        {
            while (await timer.WaitForNextTickAsync(ct).ConfigureAwait(false))
            {
                var (cols, rows) = GetConsoleSize();
                if (cols != lastCols || rows != lastRows)
                {
                    lastCols = cols;
                    lastRows = rows;
                    await stream.ResizeAsync(cols, rows, ct).ConfigureAwait(false);
                }
            }
        }
        catch (Exception ex) when (ex is OperationCanceledException or IOException or ObjectDisposedException)
        {
            // Expected on session exit or detach.
        }
    }

    private static async Task PumpUnixResizeAsync(
        RemoteTerminalStream stream,
        int lastCols,
        int lastRows,
        CancellationToken ct)
    {
        if (OperatingSystem.IsWindows())
            return;

        using var signal = new SemaphoreSlim(0, 1);
        using var registration = PosixSignalRegistration.Create(PosixSignal.SIGWINCH, _ =>
        {
            try
            {
                if (signal.CurrentCount == 0)
                    signal.Release();
            }
            catch (ObjectDisposedException)
            {
            }
        });

        try
        {
            while (!ct.IsCancellationRequested)
            {
                await signal.WaitAsync(ct).ConfigureAwait(false);
                var (cols, rows) = GetConsoleSize();
                if (cols != lastCols || rows != lastRows)
                {
                    lastCols = cols;
                    lastRows = rows;
                    await stream.ResizeAsync(cols, rows, ct).ConfigureAwait(false);
                }
            }
        }
        catch (Exception ex) when (ex is OperationCanceledException or IOException or ObjectDisposedException)
        {
            // Expected on session exit or detach.
        }
    }

    private sealed class ConsoleRawModeScope : IDisposable
    {
        private readonly Encoding? _originalInputEncoding;
        private readonly Encoding? _originalOutputEncoding;

        // Windows state
        private readonly nint _winInHandle;
        private readonly nint _winOutHandle;
        private readonly uint _winOrigInMode;
        private readonly uint _winOrigOutMode;
        private readonly bool _winRestoreIn;
        private readonly bool _winRestoreOut;

        // Unix state
        private readonly string? _unixSavedStty;
        private readonly bool _unixRestoreStty;

        private ConsoleRawModeScope()
        {
            try
            {
                _originalInputEncoding = Console.InputEncoding;
                _originalOutputEncoding = Console.OutputEncoding;
                Console.InputEncoding = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false);
                Console.OutputEncoding = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false);
            }
            catch (IOException)
            {
            }

            if (OperatingSystem.IsWindows())
            {
                _winInHandle = GetStdHandle(StdInputHandle);
                if (_winInHandle != 0 && _winInHandle != InvalidHandleValue &&
                    GetConsoleMode(_winInHandle, out _winOrigInMode))
                {
                    var rawIn = (_winOrigInMode | EnableVirtualTerminalInput) &
                                ~(EnableProcessedInput | EnableLineInput | EnableEchoInput);
                    if (SetConsoleMode(_winInHandle, rawIn))
                        _winRestoreIn = true;
                }

                _winOutHandle = GetStdHandle(StdOutputHandle);
                if (_winOutHandle != 0 && _winOutHandle != InvalidHandleValue &&
                    GetConsoleMode(_winOutHandle, out _winOrigOutMode))
                {
                    var rawOut = _winOrigOutMode | EnableProcessedOutput | EnableVirtualTerminalProcessing | DisableNewlineAutoReturn;
                    if (SetConsoleMode(_winOutHandle, rawOut))
                        _winRestoreOut = true;
                }
            }
            else if (!Console.IsInputRedirected)
            {
                _unixSavedStty = RunStty("-g", captureOutput: true);
                if (!string.IsNullOrWhiteSpace(_unixSavedStty))
                {
                    RunStty("raw -echo -isig -icrnl", captureOutput: false);
                    _unixRestoreStty = true;
                }
            }
        }

        public static ConsoleRawModeScope Enter() => new();

        public void Dispose()
        {
            if (OperatingSystem.IsWindows())
            {
                if (_winRestoreIn)
                    SetConsoleMode(_winInHandle, _winOrigInMode);
                if (_winRestoreOut)
                    SetConsoleMode(_winOutHandle, _winOrigOutMode);
            }
            else if (_unixRestoreStty)
            {
                RunStty(string.IsNullOrWhiteSpace(_unixSavedStty) ? "sane" : _unixSavedStty.Trim(), captureOutput: false);
            }

            try
            {
                if (_originalInputEncoding is not null)
                    Console.InputEncoding = _originalInputEncoding;
                if (_originalOutputEncoding is not null)
                    Console.OutputEncoding = _originalOutputEncoding;
            }
            catch (IOException)
            {
            }
        }

        private static string? RunStty(string arguments, bool captureOutput)
        {
            try
            {
                var sttyPath = File.Exists("/bin/stty") ? "/bin/stty" : "stty";
                using var process = new Process
                {
                    StartInfo = new ProcessStartInfo
                    {
                        FileName = sttyPath,
                        Arguments = arguments,
                        UseShellExecute = false,
                        RedirectStandardInput = false,
                        RedirectStandardOutput = captureOutput,
                        RedirectStandardError = true
                    }
                };
                if (!process.Start())
                    return null;
                var output = captureOutput ? process.StandardOutput.ReadToEnd() : null;
                process.WaitForExit(2000);
                return process.ExitCode == 0 ? output?.Trim() : null;
            }
            catch
            {
                return null;
            }
        }

        private const int StdInputHandle = -10;
        private const int StdOutputHandle = -11;
        private static readonly nint InvalidHandleValue = new(-1);

        private const uint EnableProcessedInput = 0x0001;
        private const uint EnableLineInput = 0x0002;
        private const uint EnableEchoInput = 0x0004;
        private const uint EnableVirtualTerminalInput = 0x0200;

        private const uint EnableProcessedOutput = 0x0001;
        private const uint EnableVirtualTerminalProcessing = 0x0004;
        private const uint DisableNewlineAutoReturn = 0x0008;

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern nint GetStdHandle(int nStdHandle);

        [DllImport("kernel32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool GetConsoleMode(nint hConsoleHandle, out uint lpMode);

        [DllImport("kernel32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool SetConsoleMode(nint hConsoleHandle, uint dwMode);
    }
}
