namespace PiuLink.Client;

internal static class StreamHostCleanup
{
    // Host quit and display recovery use the same route as the stream.
    // Keep the route usable until both requests have completed.
    public static async Task<bool> RunAsync(Func<Task>? quit, Func<Task>? abortDisplay, Func<Task>? disconnectInvite,
        Func<string, Task> log)
    {
        var quitTask = TryAsync(quit, "Host session cleanup failed");
        var displayTask = TryAsync(abortDisplay, "Display lease cleanup failed");
        var confirmed = await Task.WhenAll(quitTask, displayTask);
        await TryAsync(disconnectInvite, "P2P route cleanup failed");
        return confirmed[0] && confirmed[1];

        async Task<bool> TryAsync(Func<Task>? action, string message)
        {
            if (action == null) return true;
            try
            {
                await action();
                return true;
            }
            catch (Exception error)
            {
                await log($"{message}: {error.Message}");
                return false;
            }
        }
    }
}
