using Snapshot = PiuLink.Client.Core.Networking.HostCompanionClient.ClipboardSnapshot;

namespace PiuLink.Client.Core.Networking;

public sealed class StreamClipboardSync(uint localSequence)
{
    private uint? remoteSequence;

    // One exchange runs at a time on the caller's clipboard thread.
    public async Task PollAsync(uint currentLocalSequence, Func<uint, string?, Snapshot?> localClipboard,
        Func<uint?, string?, CancellationToken, Task<Snapshot?>> remoteClipboard, CancellationToken token)
    {
        Snapshot? pending = null;
        bool localNonTextCopy = false;
        if (remoteSequence.HasValue && currentLocalSequence != localSequence)
        {
            pending = localClipboard(localSequence, null);
            if (pending is null) return;
            if (pending.Text is null && pending.Sequence != localSequence)
            {
                localSequence = pending.Sequence;
                localNonTextCopy = true;
            }
        }

        var reply = await remoteClipboard(remoteSequence, pending?.Text, token);
        token.ThrowIfCancellationRequested();
        if (reply is null) return;

        if (pending is { Text: not null })
        {
            // If both users copy at once, retry our copy against the new remote
            // revision. Never replace an unacknowledged local copy with it.
            if (reply.Applied) localSequence = pending.Sequence;
        }
        else if (!localNonTextCopy && remoteSequence.HasValue && reply.Sequence != remoteSequence && reply.Text is { } text)
        {
            var applied = localClipboard(localSequence, text);
            if (applied is null) return;
            if (applied.Applied) localSequence = applied.Sequence;
        }
        remoteSequence = reply.Sequence;
    }
}
