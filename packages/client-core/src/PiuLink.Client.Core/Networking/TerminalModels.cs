using System.Buffers.Binary;
using System.Net;
using System.Text;
using System.Text.Json;

namespace PiuLink.Client.Core.Networking;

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
    string? Preview)
{
    public bool IsAdmin => string.Equals(Mode, "admin", StringComparison.OrdinalIgnoreCase);
    public bool IsLive => string.Equals(Status, "live", StringComparison.OrdinalIgnoreCase);
}

public sealed record TerminalSessionListResponse(
    int ProtocolVersion,
    string Platform,
    string DefaultShell,
    bool SupportsAdmin,
    TerminalSessionInfo[] Sessions);

public sealed record CreateTerminalSessionRequest(
    string Mode = "standard",
    string? Shell = null,
    string? Title = null,
    int Cols = 120,
    int Rows = 30,
    bool OpenLocalWindow = true);

public sealed record TerminalTranscriptResponse(
    string Id,
    string ShortId,
    string Status,
    string Mode,
    int? ExitCode,
    string TranscriptBase64)
{
    public byte[] DecodeBytes() => string.IsNullOrEmpty(TranscriptBase64)
        ? []
        : Convert.FromBase64String(TranscriptBase64);

    public string DecodeUtf8() => Encoding.UTF8.GetString(DecodeBytes());
}

public sealed record TerminalWindowResponse(bool Ok, bool LocalWindowOpen);

public sealed record TerminalOkResponse(bool Ok);

public sealed record TerminalErrorResponse(string? Error, string? Message);

public sealed class HostTerminalException(
    HttpStatusCode statusCode,
    string? errorCode,
    string message,
    Exception? inner = null) : IOException(message, inner)
{
    public HttpStatusCode StatusCode { get; } = statusCode;
    public string? ErrorCode { get; } = errorCode;
}

public enum TerminalFrameType : byte
{
    Output = 0x01,
    Input = 0x02,
    Resize = 0x03,
    Ping = 0x04,
    Pong = 0x05,
    Exit = 0x06,
    Meta = 0x07
}

public readonly record struct TerminalFrame(TerminalFrameType Type, byte[] Payload)
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    public static TerminalFrame Output(byte[] data) => new(TerminalFrameType.Output, data ?? []);

    public static TerminalFrame Input(byte[] data) => new(TerminalFrameType.Input, data ?? []);

    public static TerminalFrame Input(string utf8Text) =>
        new(TerminalFrameType.Input, Encoding.UTF8.GetBytes(utf8Text));

    public static TerminalFrame Resize(int cols, int rows)
    {
        var payload = new byte[4];
        BinaryPrimitives.WriteUInt16BigEndian(payload.AsSpan(0, 2), (ushort)Math.Clamp(cols, 1, ushort.MaxValue));
        BinaryPrimitives.WriteUInt16BigEndian(payload.AsSpan(2, 2), (ushort)Math.Clamp(rows, 1, ushort.MaxValue));
        return new(TerminalFrameType.Resize, payload);
    }

    public static TerminalFrame Ping() => new(TerminalFrameType.Ping, []);

    public static TerminalFrame Pong() => new(TerminalFrameType.Pong, []);

    public static TerminalFrame Exit(int exitCode)
    {
        var payload = new byte[4];
        BinaryPrimitives.WriteInt32BigEndian(payload, exitCode);
        return new(TerminalFrameType.Exit, payload);
    }

    public static TerminalFrame Meta(TerminalSessionInfo info) =>
        new(TerminalFrameType.Meta, JsonSerializer.SerializeToUtf8Bytes(info, Json));

    public bool TryParseResize(out int cols, out int rows)
    {
        if (Type == TerminalFrameType.Resize && Payload is { Length: 4 })
        {
            cols = BinaryPrimitives.ReadUInt16BigEndian(Payload.AsSpan(0, 2));
            rows = BinaryPrimitives.ReadUInt16BigEndian(Payload.AsSpan(2, 2));
            return true;
        }

        cols = 0;
        rows = 0;
        return false;
    }

    public bool TryParseExitCode(out int exitCode)
    {
        if (Type == TerminalFrameType.Exit && Payload is { Length: 4 })
        {
            exitCode = BinaryPrimitives.ReadInt32BigEndian(Payload);
            return true;
        }

        exitCode = 0;
        return false;
    }

    public TerminalSessionInfo? TryParseMeta()
    {
        if (Type != TerminalFrameType.Meta || Payload is null || Payload.Length == 0)
            return null;
        try
        {
            return JsonSerializer.Deserialize<TerminalSessionInfo>(Payload, Json);
        }
        catch (JsonException)
        {
            return null;
        }
    }
}

public static class TerminalFrameCodec
{
    public const int HeaderSize = 5;
    public const int MaxPayloadBytes = 4 * 1024 * 1024;

    public static byte[] Encode(TerminalFrame frame) => Encode(frame.Type, frame.Payload ?? []);

    public static byte[] Encode(TerminalFrameType type, ReadOnlySpan<byte> payload)
    {
        if (payload.Length > MaxPayloadBytes)
            throw new InvalidDataException($"Terminal frame payload exceeds maximum size ({MaxPayloadBytes} bytes).");
        var buffer = new byte[HeaderSize + payload.Length];
        buffer[0] = (byte)type;
        BinaryPrimitives.WriteUInt32BigEndian(buffer.AsSpan(1, 4), (uint)payload.Length);
        payload.CopyTo(buffer.AsSpan(HeaderSize));
        return buffer;
    }

    public static async ValueTask WriteFrameAsync(
        Stream stream,
        TerminalFrameType type,
        ReadOnlyMemory<byte> payload,
        CancellationToken token = default)
    {
        if (payload.Length > MaxPayloadBytes)
            throw new InvalidDataException($"Terminal frame payload exceeds maximum size ({MaxPayloadBytes} bytes).");
        var header = new byte[HeaderSize];
        header[0] = (byte)type;
        BinaryPrimitives.WriteUInt32BigEndian(header.AsSpan(1, 4), (uint)payload.Length);
        await stream.WriteAsync(header, token).ConfigureAwait(false);
        if (!payload.IsEmpty)
            await stream.WriteAsync(payload, token).ConfigureAwait(false);
        await stream.FlushAsync(token).ConfigureAwait(false);
    }

    public static async ValueTask<TerminalFrame?> ReadFrameAsync(Stream stream, CancellationToken token = default)
    {
        var header = new byte[HeaderSize];
        var firstRead = await stream.ReadAsync(header.AsMemory(0, 1), token).ConfigureAwait(false);
        if (firstRead == 0)
            return null;

        await ReadExactAsync(stream, header.AsMemory(1, HeaderSize - 1), token).ConfigureAwait(false);
        var type = (TerminalFrameType)header[0];
        var length = BinaryPrimitives.ReadUInt32BigEndian(header.AsSpan(1, 4));
        if (length > MaxPayloadBytes)
            throw new InvalidDataException($"Terminal frame length {length} exceeds maximum allowed ({MaxPayloadBytes}).");

        var payload = length == 0 ? [] : new byte[length];
        if (length > 0)
            await ReadExactAsync(stream, payload, token).ConfigureAwait(false);

        return new TerminalFrame(type, payload);
    }

    private static async ValueTask ReadExactAsync(Stream stream, Memory<byte> buffer, CancellationToken token)
    {
        var offset = 0;
        while (offset < buffer.Length)
        {
            var read = await stream.ReadAsync(buffer[offset..], token).ConfigureAwait(false);
            if (read == 0)
                throw new EndOfStreamException("Unexpected end of stream while reading terminal frame.");
            offset += read;
        }
    }
}
