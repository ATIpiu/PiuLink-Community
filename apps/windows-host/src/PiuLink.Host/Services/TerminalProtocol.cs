using System.Buffers.Binary;
using System.IO;
using System.IO.Pipes;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Text.Json;

namespace PiuLink.Host.Services;

public static class TerminalProtocol
{
    public const int ProtocolVersion = 1;
    public const string UpgradeProtocol = "piulink-terminal-v1";
    public const int MaxFramePayloadBytes = 2 * 1024 * 1024;

    public const byte FrameOutput = 0x01;
    public const byte FrameInput = 0x02;
    public const byte FrameResize = 0x03;
    public const byte FramePing = 0x04;
    public const byte FramePong = 0x05;
    public const byte FrameExit = 0x06;
    public const byte FrameMeta = 0x07;

    // Internal local-pipe control frames (never emitted over external mTLS).
    internal const byte PipeFrameAuth = 0x10;
    internal const byte PipeFramePid = 0x11;

    public static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true
    };

    public static byte[] EncodeResizePayload(int cols, int rows)
    {
        var clampedCols = (ushort)Math.Clamp(cols, 1, ushort.MaxValue);
        var clampedRows = (ushort)Math.Clamp(rows, 1, ushort.MaxValue);
        var payload = new byte[4];
        BinaryPrimitives.WriteUInt16BigEndian(payload.AsSpan(0, 2), clampedCols);
        BinaryPrimitives.WriteUInt16BigEndian(payload.AsSpan(2, 2), clampedRows);
        return payload;
    }

    public static bool TryDecodeResizePayload(ReadOnlySpan<byte> payload, out int cols, out int rows)
    {
        if (payload.Length != 4)
        {
            cols = 0;
            rows = 0;
            return false;
        }
        cols = BinaryPrimitives.ReadUInt16BigEndian(payload[..2]);
        rows = BinaryPrimitives.ReadUInt16BigEndian(payload[2..4]);
        return cols is >= 1 and <= 500 && rows is >= 1 and <= 500;
    }

    public static byte[] EncodeExitPayload(int exitCode)
    {
        var payload = new byte[4];
        BinaryPrimitives.WriteInt32BigEndian(payload, exitCode);
        return payload;
    }

    public static bool TryDecodeExitPayload(ReadOnlySpan<byte> payload, out int exitCode)
    {
        if (payload.Length != 4)
        {
            exitCode = 0;
            return false;
        }
        exitCode = BinaryPrimitives.ReadInt32BigEndian(payload);
        return true;
    }

    public static byte[] EncodePidPayload(int pid)
    {
        var payload = new byte[4];
        BinaryPrimitives.WriteInt32BigEndian(payload, pid);
        return payload;
    }

    public static bool TryDecodePidPayload(ReadOnlySpan<byte> payload, out int pid)
    {
        if (payload.Length != 4)
        {
            pid = 0;
            return false;
        }
        pid = BinaryPrimitives.ReadInt32BigEndian(payload);
        return true;
    }

    public static byte[] EncodeFrame(byte type, ReadOnlySpan<byte> payload)
    {
        var buffer = new byte[5 + payload.Length];
        buffer[0] = type;
        BinaryPrimitives.WriteUInt32BigEndian(buffer.AsSpan(1, 4), (uint)payload.Length);
        payload.CopyTo(buffer.AsSpan(5));
        return buffer;
    }

    public static async Task WriteFrameAsync(
        Stream stream,
        byte type,
        ReadOnlyMemory<byte> payload,
        SemaphoreSlim? writeLock = null,
        CancellationToken cancellationToken = default)
    {
        var header = new byte[5];
        header[0] = type;
        BinaryPrimitives.WriteUInt32BigEndian(header.AsSpan(1, 4), (uint)payload.Length);
        if (writeLock is not null) await writeLock.WaitAsync(cancellationToken);
        try
        {
            await stream.WriteAsync(header, cancellationToken);
            if (!payload.IsEmpty)
            {
                await stream.WriteAsync(payload, cancellationToken);
            }
            await stream.FlushAsync(cancellationToken);
        }
        finally
        {
            writeLock?.Release();
        }
    }

    public static async Task<TerminalFrame?> ReadFrameAsync(
        Stream stream,
        CancellationToken cancellationToken,
        int maxPayloadBytes = MaxFramePayloadBytes)
    {
        var header = new byte[5];
        var firstRead = await stream.ReadAsync(header.AsMemory(0, 1), cancellationToken);
        if (firstRead == 0) return null;
        await stream.ReadExactlyAsync(header.AsMemory(1, 4), cancellationToken);
        var type = header[0];
        var length = BinaryPrimitives.ReadUInt32BigEndian(header.AsSpan(1, 4));
        if (length > (uint)maxPayloadBytes)
        {
            throw new InvalidDataException($"Terminal frame payload too large: {length} bytes.");
        }
        if (length == 0)
        {
            return new TerminalFrame(type, Array.Empty<byte>());
        }
        var payload = new byte[length];
        await stream.ReadExactlyAsync(payload, cancellationToken);
        return new TerminalFrame(type, payload);
    }

    public static NamedPipeServerStream CreateProtectedPipeServer(string pipeName, int maxInstances = 4)
    {
        var security = new PipeSecurity();
        using var identity = WindowsIdentity.GetCurrent();
        if (identity.User is not null)
        {
            security.AddAccessRule(new PipeAccessRule(
                identity.User,
                PipeAccessRights.FullControl,
                AccessControlType.Allow));
        }
        security.AddAccessRule(new PipeAccessRule(
            new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null),
            PipeAccessRights.FullControl,
            AccessControlType.Allow));

        return NamedPipeServerStreamAcl.Create(
            pipeName,
            PipeDirection.InOut,
            maxInstances,
            PipeTransmissionMode.Byte,
            PipeOptions.Asynchronous,
            inBufferSize: 65536,
            outBufferSize: 65536,
            security);
    }
}

public readonly record struct TerminalFrame(byte Type, byte[] Payload);

public sealed record TerminalSessionInfo(
    string Id,
    string ShortId,
    string Title,
    string Shell,
    string Mode,
    string Status,
    int? Pid,
    int Cols,
    int Rows,
    DateTimeOffset CreatedAtUtc,
    DateTimeOffset LastActiveAtUtc,
    int? ExitCode,
    int AttachedClients,
    bool LocalWindowOpen,
    string Preview);

public sealed record TerminalSessionsResponse(
    int ProtocolVersion,
    string Platform,
    string DefaultShell,
    bool SupportsAdmin,
    TerminalSessionInfo[] Sessions);

public sealed record TerminalTranscriptResponse(
    string Id,
    string ShortId,
    string Status,
    string Mode,
    int? ExitCode,
    string TranscriptBase64);

public sealed record CreateTerminalSessionRequest(
    string? Mode = null,
    string? Shell = null,
    string? Title = null,
    int? Cols = null,
    int? Rows = null,
    bool? OpenLocalWindow = null);

public sealed class AdminElevationDeniedException(string message) : UnauthorizedAccessException(message);
