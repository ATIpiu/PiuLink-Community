using System.Text.Json;
using System.Threading.Channels;
using Snapshot = PiuLink.Client.Core.Networking.HostCompanionClient.ClipboardSnapshot;

internal sealed class NativeClientInput
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    private readonly Channel<Answer> _answers = Channel.CreateBounded<Answer>(2);
    private readonly CancellationTokenSource _cancel;
    private long _nextPrompt;

    public NativeClientInput(CancellationTokenSource cancel)
    {
        _cancel = cancel;
        _ = Task.Run(ReadInput);
    }

    public Task<Answer> AskAsync(string kind, string host, string fingerprint, string status, CancellationToken token) =>
        RequestAsync(id => new { id, kind, host, fingerprint, status }, token);

    public async Task<Snapshot?> ClipboardAsync(uint? sequence, string? text, CancellationToken token)
    {
        var reply = await RequestAsync(id => new { id, kind = "clipboard", sequence, text }, token);
        return reply is { Decision: "clipboard", Sequence: { } revision } &&
            reply.Text?.Length is null or <= 32 * 1024
            ? new(revision, reply.Text, reply.Applied) : null;
    }

    private async Task<Answer> RequestAsync<T>(Func<long, T> payload, CancellationToken token)
    {
        var id = ++_nextPrompt;
        Console.WriteLine("PIULINK_UI " + JsonSerializer.Serialize(payload(id), Json));
        Console.Out.Flush();
        try
        {
            while (true)
            {
                var answer = await _answers.Reader.ReadAsync(token);
                if (answer.Id != id) continue;
                if (answer.Decision == "cancel")
                {
                    _cancel.Cancel();
                    token.ThrowIfCancellationRequested();
                }
                return answer;
            }
        }
        catch (ChannelClosedException)
        {
            throw new IOException("The client window closed before approving access.");
        }
    }

    private void ReadInput()
    {
        try
        {
            while (Console.In.ReadLine() is { } line)
            {
                if (line == "cancel") { _cancel.Cancel(); return; }
                if (line.Length > 256 * 1024 || !line.StartsWith("answer ", StringComparison.Ordinal)) continue;
                try
                {
                    var answer = JsonSerializer.Deserialize<Answer>(line.AsSpan(7), Json);
                    if (answer?.Decision is "approve" or "once" or "password" or "cancel" or "clipboard")
                        _answers.Writer.TryWrite(answer);
                }
                catch (JsonException) { }
            }
        }
        catch (IOException) { }
        catch (ObjectDisposedException) { }
        finally { _answers.Writer.TryComplete(); }
    }

    internal sealed record Answer(long Id, string Decision, string? Password, uint? Sequence, string? Text, bool Applied);
}
