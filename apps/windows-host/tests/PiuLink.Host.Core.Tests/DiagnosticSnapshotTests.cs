using System.Net;
using System.Text.Json;
using System.Text.Json.Nodes;
using PiuLink.Diagnostics;

namespace PiuLink.Host.Core.Tests;

internal static class DiagnosticSnapshotTests
{
    internal static async Task Run()
    {
        var directory = Directory.CreateTempSubdirectory();
        try {
            DiagnosticUpload.Initialize(directory.FullName, "windows-host");
            var path = Path.Combine(directory.FullName, "piulink-host-fixture.jsonl");
            string Entry(string code) => JsonSerializer.Serialize(new { ts = DateTimeOffset.UtcNow, @event = code });
            await File.WriteAllTextAsync(path, Entry("app.start"));
            await File.WriteAllTextAsync(Path.Combine(directory.FullName, "diagnostic-crash.json"), "[");
            await File.WriteAllTextAsync(Path.Combine(directory.FullName, "diagnostic-connections.json"), "[null,{}]");
            var report = await DiagnosticUpload.PrepareAsync("fixture");
            var preview = JsonNode.Parse(DiagnosticUpload.Preview(report));
            await File.WriteAllTextAsync(path, Entry("app.error"));
            var receiver = new Receiver();
            using var client = new HttpClient(receiver);
            await DiagnosticUpload.SendPreparedAsync(report, client);
            if (!JsonNode.DeepEquals(preview, receiver.Body) ||
                receiver.Body?["events"]?[0]?["code"]?.GetValue<string>() != "app.start" ||
                (await DiagnosticUpload.PrepareAsync()).GetProperty("events")[0].GetProperty("code").GetString() != "app.error")
                throw new Exception("Diagnostic payload changed after confirmation.");

            // Verify out-of-range timestamps and invalid crash values are filtered out.
            await File.WriteAllTextAsync(Path.Combine(directory.FullName, "diagnostic-connections.json"),
                "[{\"time\":100,\"code\":\"connect.p2p\",\"reason\":\"timeout\"},{\"time\":1765850000,\"code\":\"connect.p2p\",\"reason\":\"timeout\"}]");
            await File.WriteAllTextAsync(Path.Combine(directory.FullName, "diagnostic-crash.json"),
                "[{\"time\":1765850000,\"code\":\"crash.frame\",\"symbol\":\"App.Run\",\"value\":-5},{\"time\":100,\"code\":\"crash.frame\",\"symbol\":\"App.Old\",\"value\":10}]");
            var sanitized = await DiagnosticUpload.PrepareAsync("sanitized");
            var events = sanitized.GetProperty("events");
            foreach (var ev in events.EnumerateArray()) {
                long t = ev.GetProperty("time").GetInt64();
                if (t < 946684800 || t > 4102444800)
                    throw new Exception($"Out-of-range timestamp leaked: {t}");
                if (ev.GetProperty("code").GetString() == "crash.frame" && ev.TryGetProperty("value", out var v) && v.GetInt32() < 0)
                    throw new Exception("Negative crash.frame value leaked.");
            }
        } finally {
            directory.Delete(recursive: true);
        }
    }

    private sealed class Receiver : HttpMessageHandler
    {
        internal JsonNode? Body { get; private set; }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancel)
        {
            Body = JsonNode.Parse(await request.Content!.ReadAsStringAsync(cancel));
            return new HttpResponseMessage(HttpStatusCode.Created) { Content = new StringContent("0123456789abcdefabcd") };
        }
    }
}
