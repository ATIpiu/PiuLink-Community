using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text;
using PiuLink.Host.Services;

internal static class TerminalCliCommands
{
    private const int STD_INPUT_HANDLE = -10;
    private const int STD_OUTPUT_HANDLE = -11;
    private const uint ENABLE_PROCESSED_INPUT = 0x0001;
    private const uint ENABLE_LINE_INPUT = 0x0002;
    private const uint ENABLE_ECHO_INPUT = 0x0004;
    private const uint ENABLE_VIRTUAL_TERMINAL_INPUT = 0x0200;
    private const uint ENABLE_PROCESSED_OUTPUT = 0x0001;
    private const uint ENABLE_VIRTUAL_TERMINAL_PROCESSING = 0x0004;

    public static async Task<int> RunHelperAsync(string[] args, CancellationToken cancellationToken)
    {
        var pipeName = GetOption(args, "--pipe");
        var token = GetOption(args, "--token");
        var shell = GetOption(args, "--shell");
        var cols = int.TryParse(GetOption(args, "--cols"), out var c) ? Math.Clamp(c, 20, 500) : 120;
        var rows = int.TryParse(GetOption(args, "--rows"), out var r) ? Math.Clamp(r, 6, 500) : 32;

        if (string.IsNullOrWhiteSpace(pipeName) || string.IsNullOrWhiteSpace(token))
        {
            Console.Error.WriteLine("terminal-helper requires --pipe and --token.");
            return 64;
        }

        using var pipe = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut, PipeOptions.Asynchronous);
        await pipe.ConnectAsync(10000, cancellationToken);

        using var writeLock = new SemaphoreSlim(1, 1);
        await TerminalProtocol.WriteFrameAsync(pipe, TerminalProtocol.PipeFrameAuth, Encoding.UTF8.GetBytes(token), writeLock, cancellationToken);

        var (_, commandLine) = RemoteTerminalManager.ResolveShell(shell);
        using var conPty = ConPtyProcess.Start(commandLine, cols, rows);
        await TerminalProtocol.WriteFrameAsync(pipe, TerminalProtocol.PipeFramePid, TerminalProtocol.EncodePidPayload(conPty.ProcessId), writeLock, cancellationToken);

        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        var ct = linked.Token;

        var outputTask = Task.Factory.StartNew(() =>
        {
            var buffer = new byte[8192];
            try
            {
                var stream = conPty.OutputStream;
                while (!ct.IsCancellationRequested)
                {
                    var read = stream.Read(buffer, 0, buffer.Length);
                    if (read <= 0) break;
                    var chunk = new byte[read];
                    Buffer.BlockCopy(buffer, 0, chunk, 0, read);
                    TerminalProtocol.WriteFrameAsync(pipe, TerminalProtocol.FrameOutput, chunk, writeLock, ct)
                        .GetAwaiter().GetResult();
                }
            }
            catch { }
            finally
            {
                int exitCode = 0;
                try
                {
                    exitCode = conPty.ExitTask.Wait(TimeSpan.FromSeconds(3)) ? conPty.ExitTask.Result : -1;
                }
                catch { exitCode = -1; }
                try
                {
                    TerminalProtocol.WriteFrameAsync(pipe, TerminalProtocol.FrameExit, TerminalProtocol.EncodeExitPayload(exitCode), writeLock, CancellationToken.None)
                        .GetAwaiter().GetResult();
                }
                catch { }
                linked.Cancel();
            }
        }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);

        var inputTask = Task.Run(async () =>
        {
            try
            {
                while (!ct.IsCancellationRequested && pipe.IsConnected)
                {
                    var frame = await TerminalProtocol.ReadFrameAsync(pipe, ct);
                    if (frame is null) break;
                    switch (frame.Value.Type)
                    {
                        case TerminalProtocol.FrameInput:
                            if (frame.Value.Payload.Length > 0)
                            {
                                await conPty.InputStream.WriteAsync(frame.Value.Payload, ct);
                                await conPty.InputStream.FlushAsync(ct);
                            }
                            break;
                        case TerminalProtocol.FrameResize:
                            if (TerminalProtocol.TryDecodeResizePayload(frame.Value.Payload, out var newCols, out var newRows))
                            {
                                conPty.Resize(newCols, newRows);
                            }
                            break;
                        case TerminalProtocol.FramePing:
                            await TerminalProtocol.WriteFrameAsync(pipe, TerminalProtocol.FramePong, ReadOnlyMemory<byte>.Empty, writeLock, ct);
                            break;
                    }
                }
            }
            catch { }
            finally
            {
                conPty.Terminate();
                linked.Cancel();
            }
        }, CancellationToken.None);

        await Task.WhenAll(outputTask, inputTask);
        return 0;
    }

    public static async Task<int> RunAttachAsync(string[] args, CancellationToken cancellationToken)
    {
        var pipeName = GetOption(args, "--pipe");
        var token = GetOption(args, "--token");
        if (string.IsNullOrWhiteSpace(pipeName) || string.IsNullOrWhiteSpace(token))
        {
            Console.Error.WriteLine("terminal-attach requires --pipe and --token.");
            return 64;
        }

        var hStdin = GetStdHandle(STD_INPUT_HANDLE);
        var hStdout = GetStdHandle(STD_OUTPUT_HANDLE);
        var hasInMode = GetConsoleMode(hStdin, out var origInMode);
        var hasOutMode = GetConsoleMode(hStdout, out var origOutMode);

        try
        {
            if (hasOutMode)
            {
                SetConsoleMode(hStdout, origOutMode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
            if (hasInMode)
            {
                var rawInMode = (origInMode & ~(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT))
                    | ENABLE_VIRTUAL_TERMINAL_INPUT;
                SetConsoleMode(hStdin, rawInMode);
            }

            using var pipe = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut, PipeOptions.Asynchronous);
            await pipe.ConnectAsync(10000, cancellationToken);

            using var writeLock = new SemaphoreSlim(1, 1);
            await TerminalProtocol.WriteFrameAsync(pipe, TerminalProtocol.PipeFrameAuth, Encoding.UTF8.GetBytes(token), writeLock, cancellationToken);

            var lastCols = TryGetConsoleWidth();
            var lastRows = TryGetConsoleHeight();
            if (lastCols > 0 && lastRows > 0)
            {
                await TerminalProtocol.WriteFrameAsync(
                    pipe,
                    TerminalProtocol.FrameResize,
                    TerminalProtocol.EncodeResizePayload(lastCols, lastRows),
                    writeLock,
                    cancellationToken);
            }

            using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            var ct = linked.Token;
            using var stdout = Console.OpenStandardOutput();

            var pipeReadTask = Task.Run(async () =>
            {
                try
                {
                    while (!ct.IsCancellationRequested && pipe.IsConnected)
                    {
                        var frame = await TerminalProtocol.ReadFrameAsync(pipe, ct);
                        if (frame is null) break;
                        switch (frame.Value.Type)
                        {
                            case TerminalProtocol.FrameOutput:
                                if (frame.Value.Payload.Length > 0)
                                {
                                    await stdout.WriteAsync(frame.Value.Payload, ct);
                                    await stdout.FlushAsync(ct);
                                }
                                break;
                            case TerminalProtocol.FramePing:
                                await TerminalProtocol.WriteFrameAsync(pipe, TerminalProtocol.FramePong, ReadOnlyMemory<byte>.Empty, writeLock, ct);
                                break;
                            case TerminalProtocol.FrameExit:
                                return;
                        }
                    }
                }
                catch { }
                finally
                {
                    linked.Cancel();
                }
            }, CancellationToken.None);

            var resizeTask = Task.Run(async () =>
            {
                try
                {
                    using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(250));
                    while (await timer.WaitForNextTickAsync(ct))
                    {
                        var cols = TryGetConsoleWidth();
                        var rows = TryGetConsoleHeight();
                        if (cols > 0 && rows > 0 && (cols != lastCols || rows != lastRows))
                        {
                            lastCols = cols;
                            lastRows = rows;
                            await TerminalProtocol.WriteFrameAsync(
                                pipe,
                                TerminalProtocol.FrameResize,
                                TerminalProtocol.EncodeResizePayload(cols, rows),
                                writeLock,
                                ct);
                        }
                    }
                }
                catch { }
            }, CancellationToken.None);

            // Background thread for blocking console stdin read; terminates when process exits on pipe close.
            _ = Task.Factory.StartNew(() =>
            {
                var buffer = new byte[1024];
                try
                {
                    while (!ct.IsCancellationRequested)
                    {
                        if (!ReadFile(hStdin, buffer, (uint)buffer.Length, out var bytesRead, IntPtr.Zero) || bytesRead == 0)
                        {
                            break;
                        }
                        var chunk = new byte[bytesRead];
                        Buffer.BlockCopy(buffer, 0, chunk, 0, (int)bytesRead);
                        TerminalProtocol.WriteFrameAsync(pipe, TerminalProtocol.FrameInput, chunk, writeLock, ct)
                            .GetAwaiter().GetResult();
                    }
                }
                catch { }
                finally
                {
                    linked.Cancel();
                }
            }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);

            await pipeReadTask;
            linked.Cancel();
            try { await resizeTask; } catch { }
            return 0;
        }
        finally
        {
            if (hasInMode) SetConsoleMode(hStdin, origInMode);
            if (hasOutMode) SetConsoleMode(hStdout, origOutMode);
        }
    }

    private static string? GetOption(string[] args, string name)
    {
        for (var i = 0; i < args.Length - 1; i++)
        {
            if (string.Equals(args[i], name, StringComparison.OrdinalIgnoreCase))
            {
                return args[i + 1];
            }
        }
        return null;
    }

    private static int TryGetConsoleWidth()
    {
        try { return Console.WindowWidth; } catch { return 0; }
    }

    private static int TryGetConsoleHeight()
    {
        try { return Console.WindowHeight; } catch { return 0; }
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr GetStdHandle(int nStdHandle);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetConsoleMode(IntPtr hConsoleHandle, out uint lpMode);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetConsoleMode(IntPtr hConsoleHandle, uint dwMode);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool ReadFile(
        IntPtr hFile,
        [Out] byte[] lpBuffer,
        uint nNumberOfBytesToRead,
        out uint lpNumberOfBytesRead,
        IntPtr lpOverlapped);
}
