using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace PiuLink.Host.Services;

/// <summary>
/// Hosts an interactive shell process attached to a Windows Pseudo Console (ConPTY).
/// </summary>
public sealed class ConPtyProcess : IDisposable
{
    private const uint EXTENDED_STARTUPINFO_PRESENT = 0x00080000;
    private const int STARTF_USESTDHANDLES = 0x00000100;
    private const int PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE = 0x00020016;
    private const uint INFINITE = 0xFFFFFFFF;
    private const uint STILL_ACTIVE = 259;

    private readonly object _gate = new();
    private IntPtr _pseudoConsole;
    private IntPtr _processHandle;
    private IntPtr _threadHandle;
    private FileStream? _inputStream;
    private FileStream? _outputStream;
    private int _disposed;
    private int _exitCode;
    private bool _hasExited;
    private readonly TaskCompletionSource<int> _exitTcs = new(TaskCreationOptions.RunContinuationsAsynchronously);

    public int ProcessId { get; }
    public Stream InputStream => _inputStream ?? throw new ObjectDisposedException(nameof(ConPtyProcess));
    public Stream OutputStream => _outputStream ?? throw new ObjectDisposedException(nameof(ConPtyProcess));
    public Task<int> ExitTask => _exitTcs.Task;

    private ConPtyProcess(
        IntPtr pseudoConsole,
        IntPtr processHandle,
        IntPtr threadHandle,
        int processId,
        SafeFileHandle inputWriteHandle,
        SafeFileHandle outputReadHandle)
    {
        _pseudoConsole = pseudoConsole;
        _processHandle = processHandle;
        _threadHandle = threadHandle;
        ProcessId = processId;
        _inputStream = new FileStream(inputWriteHandle, FileAccess.Write, bufferSize: 4096, isAsync: false);
        _outputStream = new FileStream(outputReadHandle, FileAccess.Read, bufferSize: 4096, isAsync: false);

        _ = Task.Factory.StartNew(WaitForProcessExit, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
    }

    public static ConPtyProcess Start(string commandLine, int cols, int rows, string? workingDirectory = null)
    {
        var clampedCols = (short)Math.Clamp(cols, 10, 500);
        var clampedRows = (short)Math.Clamp(rows, 4, 500);

        SafeFileHandle? inputReadSide = null;
        SafeFileHandle? inputWriteSide = null;
        SafeFileHandle? outputReadSide = null;
        SafeFileHandle? outputWriteSide = null;
        IntPtr pseudoConsole = IntPtr.Zero;
        IntPtr attributeList = IntPtr.Zero;
        bool attributeListInitialized = false;
        IntPtr processHandle = IntPtr.Zero;
        IntPtr threadHandle = IntPtr.Zero;

        try
        {
            if (!CreatePipe(out inputReadSide, out inputWriteSide, IntPtr.Zero, 0))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), "Failed to create ConPTY input pipe.");
            }
            if (!CreatePipe(out outputReadSide, out outputWriteSide, IntPtr.Zero, 0))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), "Failed to create ConPTY output pipe.");
            }

            var size = new COORD { X = clampedCols, Y = clampedRows };
            var hr = CreatePseudoConsole(size, inputReadSide.DangerousGetHandle(), outputWriteSide.DangerousGetHandle(), 0, out pseudoConsole);
            if (hr != 0)
            {
                throw new Win32Exception(hr, $"CreatePseudoConsole failed with HRESULT 0x{hr:X8}.");
            }

            // Parent no longer needs the ConPTY ends of the pipes; closing them ensures EOF on ConPTY close.
            inputReadSide.Dispose();
            inputReadSide = null;
            outputWriteSide.Dispose();
            outputWriteSide = null;

            var lpSize = IntPtr.Zero;
            InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref lpSize);
            attributeList = Marshal.AllocHGlobal(lpSize);
            if (!InitializeProcThreadAttributeList(attributeList, 1, 0, ref lpSize))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), "InitializeProcThreadAttributeList failed.");
            }
            attributeListInitialized = true;

            if (!UpdateProcThreadAttribute(
                attributeList,
                0,
                (IntPtr)PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                pseudoConsole,
                (IntPtr)IntPtr.Size,
                IntPtr.Zero,
                IntPtr.Zero))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), "UpdateProcThreadAttribute failed.");
            }

            var startupInfo = new STARTUPINFOEX
            {
                StartupInfo = new STARTUPINFO
                {
                    cb = Marshal.SizeOf<STARTUPINFOEX>(),
                    // Prevent inheriting redirected parent stdio pipes when launched from a CLI/test runner,
                    // ensuring the child binds its standard handles to the ConPTY pseudo console.
                    dwFlags = STARTF_USESTDHANDLES,
                    hStdInput = IntPtr.Zero,
                    hStdOutput = IntPtr.Zero,
                    hStdError = IntPtr.Zero
                },
                lpAttributeList = attributeList
            };

            var cwd = !string.IsNullOrWhiteSpace(workingDirectory) && Directory.Exists(workingDirectory)
                ? workingDirectory
                : Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);

            if (!CreateProcessW(
                null,
                commandLine,
                IntPtr.Zero,
                IntPtr.Zero,
                false,
                EXTENDED_STARTUPINFO_PRESENT,
                IntPtr.Zero,
                cwd,
                ref startupInfo,
                out var processInfo))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), $"CreateProcessW failed for '{commandLine}'.");
            }

            processHandle = processInfo.hProcess;
            threadHandle = processInfo.hThread;

            var result = new ConPtyProcess(
                pseudoConsole,
                processHandle,
                threadHandle,
                processInfo.dwProcessId,
                inputWriteSide,
                outputReadSide);

            // Ownership transferred to ConPtyProcess.
            pseudoConsole = IntPtr.Zero;
            processHandle = IntPtr.Zero;
            threadHandle = IntPtr.Zero;
            inputWriteSide = null;
            outputReadSide = null;
            return result;
        }
        finally
        {
            if (attributeListInitialized)
            {
                DeleteProcThreadAttributeList(attributeList);
            }
            if (attributeList != IntPtr.Zero)
            {
                Marshal.FreeHGlobal(attributeList);
            }
            inputReadSide?.Dispose();
            inputWriteSide?.Dispose();
            outputReadSide?.Dispose();
            outputWriteSide?.Dispose();
            if (threadHandle != IntPtr.Zero) CloseHandle(threadHandle);
            if (processHandle != IntPtr.Zero) CloseHandle(processHandle);
            if (pseudoConsole != IntPtr.Zero) ClosePseudoConsole(pseudoConsole);
        }
    }

    public void Resize(int cols, int rows)
    {
        lock (_gate)
        {
            if (_pseudoConsole == IntPtr.Zero || _hasExited) return;
            var size = new COORD
            {
                X = (short)Math.Clamp(cols, 10, 500),
                Y = (short)Math.Clamp(rows, 4, 500)
            };
            ResizePseudoConsole(_pseudoConsole, size);
        }
    }

    public void Terminate()
    {
        IntPtr process;
        IntPtr pseudoConsole;
        lock (_gate)
        {
            process = _processHandle;
            pseudoConsole = _pseudoConsole;
            _pseudoConsole = IntPtr.Zero;
        }
        if (process != IntPtr.Zero)
        {
            try { TerminateProcess(process, 1); } catch { }
        }
        if (pseudoConsole != IntPtr.Zero)
        {
            try { ClosePseudoConsole(pseudoConsole); } catch { }
        }
    }

    private void WaitForProcessExit()
    {
        try
        {
            IntPtr process;
            lock (_gate) process = _processHandle;
            if (process != IntPtr.Zero)
            {
                WaitForSingleObject(process, INFINITE);
                if (GetExitCodeProcess(process, out var code) && code != STILL_ACTIVE)
                {
                    _exitCode = unchecked((int)code);
                }
            }
        }
        catch
        {
            _exitCode = -1;
        }
        finally
        {
            IntPtr pseudoConsole;
            lock (_gate)
            {
                _hasExited = true;
                pseudoConsole = _pseudoConsole;
                _pseudoConsole = IntPtr.Zero;
            }
            // Closing the pseudo console flushes remaining buffered output and closes the output pipe (EOF).
            if (pseudoConsole != IntPtr.Zero)
            {
                try { ClosePseudoConsole(pseudoConsole); } catch { }
            }
            _exitTcs.TrySetResult(_exitCode);
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        Terminate();
        try { _inputStream?.Dispose(); } catch { }
        try { _outputStream?.Dispose(); } catch { }
        _inputStream = null;
        _outputStream = null;
        lock (_gate)
        {
            if (_threadHandle != IntPtr.Zero)
            {
                CloseHandle(_threadHandle);
                _threadHandle = IntPtr.Zero;
            }
            if (_processHandle != IntPtr.Zero)
            {
                CloseHandle(_processHandle);
                _processHandle = IntPtr.Zero;
            }
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct COORD
    {
        public short X;
        public short Y;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct STARTUPINFO
    {
        public int cb;
        public string? lpReserved;
        public string? lpDesktop;
        public string? lpTitle;
        public int dwX;
        public int dwY;
        public int dwXSize;
        public int dwYSize;
        public int dwXCountChars;
        public int dwYCountChars;
        public int dwFillAttribute;
        public int dwFlags;
        public short wShowWindow;
        public short cbReserved2;
        public IntPtr lpReserved2;
        public IntPtr hStdInput;
        public IntPtr hStdOutput;
        public IntPtr hStdError;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct STARTUPINFOEX
    {
        public STARTUPINFO StartupInfo;
        public IntPtr lpAttributeList;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PROCESS_INFORMATION
    {
        public IntPtr hProcess;
        public IntPtr hThread;
        public int dwProcessId;
        public int dwThreadId;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CreatePipe(
        out SafeFileHandle hReadPipe,
        out SafeFileHandle hWritePipe,
        IntPtr lpPipeAttributes,
        int nSize);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern int CreatePseudoConsole(
        COORD size,
        IntPtr hInput,
        IntPtr hOutput,
        uint dwFlags,
        out IntPtr phPC);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern int ResizePseudoConsole(IntPtr hPC, COORD size);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern void ClosePseudoConsole(IntPtr hPC);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool InitializeProcThreadAttributeList(
        IntPtr lpAttributeList,
        int dwAttributeCount,
        int dwFlags,
        ref IntPtr lpSize);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool UpdateProcThreadAttribute(
        IntPtr lpAttributeList,
        uint dwFlags,
        IntPtr Attribute,
        IntPtr lpValue,
        IntPtr cbSize,
        IntPtr lpPreviousValue,
        IntPtr lpReturnSize);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern void DeleteProcThreadAttributeList(IntPtr lpAttributeList);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool CreateProcessW(
        string? lpApplicationName,
        string lpCommandLine,
        IntPtr lpProcessAttributes,
        IntPtr lpThreadAttributes,
        bool bInheritHandles,
        uint dwCreationFlags,
        IntPtr lpEnvironment,
        string? lpCurrentDirectory,
        ref STARTUPINFOEX lpStartupInfo,
        out PROCESS_INFORMATION lpProcessInformation);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern uint WaitForSingleObject(IntPtr hHandle, uint dwMilliseconds);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetExitCodeProcess(IntPtr hProcess, out uint lpExitCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool TerminateProcess(IntPtr hProcess, uint uExitCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(IntPtr hObject);
}
