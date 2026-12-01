using System.IO;
using System.Net;
using System.Net.Http;
using System.Text.Json;
using System.Windows.Interop;
using PiuLink.Client.Core.Networking;
using PiuLink.Desktop;

namespace PiuLink.Client;

public partial class MainWindow
{
    private async Task SyncStreamClipboardAsync(HostEndpoint endpoint, string sessionId, CancellationToken token)
    {
        var window = new WindowInteropHelper(this).Handle;
        var sync = new StreamClipboardSync(DesktopClipboard.Sequence);
        HostCompanionClient.ClipboardSnapshot? ExchangeLocal(uint sequence, string? text) =>
            DesktopClipboard.Exchange(window, sequence, text) is { } value
                ? new(value.Sequence, value.Text, value.Applied) : null;
        try
        {
            using var channel = await _companion.OpenClipboardAsync(endpoint, sessionId, token);
            while (!token.IsCancellationRequested)
            {
                try
                {
                    using var request = CancellationTokenSource.CreateLinkedTokenSource(token);
                    request.CancelAfter(TimeSpan.FromSeconds(3));
                    await sync.PollAsync(DesktopClipboard.Sequence, ExchangeLocal, channel.ExchangeAsync, request.Token);
                }
                catch (HttpRequestException error) when (error.StatusCode == HttpStatusCode.NotFound) { return; }
                catch (HttpRequestException error) when (error.StatusCode is null or HttpStatusCode.Forbidden or HttpStatusCode.ServiceUnavailable) { }
                catch (OperationCanceledException) when (!token.IsCancellationRequested) { }

                await Task.Delay(300, token);
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception error) when (error is IOException or HttpRequestException or JsonException or InvalidOperationException)
        {
            // No clipboard values or request bodies belong in diagnostics.
            await ClientLog.WriteAsync($"Stream clipboard stopped ({error.GetType().Name}).");
        }
    }
}
