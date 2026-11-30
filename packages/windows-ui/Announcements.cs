using System;
using System.Collections.Generic;
using System.IO;
using System.Globalization;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Text.Json;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Automation;

namespace PiuLink.Desktop;

public sealed class Announcements : StackPanel
{
    private static readonly Uri Feed = new("https://atipiu.github.io/PiuLink-Community/announcements.json");
    private static readonly HttpClient Http = new(new HttpClientHandler { AllowAutoRedirect = false, UseCookies = false });
    private DateTimeOffset _lastAttempt;
    private Window? _window;

    public Announcements()
    {
        Visibility = Visibility.Collapsed;
        Loaded += (_, _) =>
        {
            _window = Window.GetWindow(this);
            if (_window is not null) _window.Activated += WindowActivated;
            Refresh();
        };
        Unloaded += (_, _) =>
        {
            if (_window is not null) _window.Activated -= WindowActivated;
            _window = null;
        };
    }

    private void WindowActivated(object? sender, EventArgs args) => Refresh();

    private async void Refresh()
    {
        if (DateTimeOffset.UtcNow - _lastAttempt < TimeSpan.FromMinutes(1)) return;
        _lastAttempt = DateTimeOffset.UtcNow;
        try
        {
            using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(5));
            using var request = new HttpRequestMessage(HttpMethod.Get, Feed);
            request.Headers.CacheControl = new CacheControlHeaderValue { NoCache = true };
            using var response = await Http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, deadline.Token);
            if (!response.IsSuccessStatusCode) return;
            await using var stream = await response.Content.ReadAsStreamAsync(deadline.Token);
            var bytes = new byte[16_385];
            var size = await stream.ReadAtLeastAsync(bytes, bytes.Length, false, deadline.Token);
            if (size == bytes.Length) return;
            using var data = JsonDocument.Parse(bytes.AsMemory(0, size));
            var items = ReadItems(data.RootElement);
            if (items is null || !IsLoaded) return;
            Children.Clear();
            if (items.Count > 0)
            {
                var card = new Border
                {
                    BorderThickness = new Thickness(2, 0, 0, 0),
                    CornerRadius = new CornerRadius(10),
                    Padding = new Thickness(16, 12, 16, 12),
                    Margin = new Thickness(0, 0, 0, 14)
                };
                card.SetResourceReference(Border.BorderBrushProperty, "PrimaryBrush");
                card.SetResourceReference(Border.BackgroundProperty, "ControlBrush");
                var text = new StackPanel();
                var label = new TextBlock
                {
                    Text = CultureInfo.CurrentUICulture.TwoLetterISOLanguageName == "zh" ? "公告" : "Announcements",
                    FontSize = 14, FontWeight = FontWeights.SemiBold
                };
                label.SetResourceReference(TextBlock.ForegroundProperty, "MutedBrush");
                AutomationProperties.SetHeadingLevel(label, AutomationHeadingLevel.Level2);
                text.Children.Add(label);
                foreach (var (title, body) in items)
                {
                    text.Children.Add(new TextBlock { Text = title, Margin = new Thickness(0, 6, 0, 0),
                        FontWeight = FontWeights.SemiBold, FontSize = 15, TextWrapping = TextWrapping.Wrap });
                    var message = new TextBlock { Text = body, Margin = new Thickness(0, 3, 0, 0), TextWrapping = TextWrapping.Wrap };
                    message.SetResourceReference(TextBlock.ForegroundProperty, "MutedBrush");
                    text.Children.Add(message);
                }
                card.Child = text;
                AutomationProperties.SetLiveSetting(card, AutomationLiveSetting.Polite);
                Children.Add(card);
            }
            Visibility = Children.Count == 0 ? Visibility.Collapsed : Visibility.Visible;
        }
        catch (Exception error) when (error is HttpRequestException or IOException or OperationCanceledException or JsonException)
        {
        }
    }

    private static List<(string Title, string Body)>? ReadItems(JsonElement root)
    {
        if (root.ValueKind != JsonValueKind.Object ||
            !root.TryGetProperty("version", out var version) || version.ValueKind != JsonValueKind.Number ||
            !version.TryGetInt32(out var schema) || schema != 1 ||
            !root.TryGetProperty("items", out var items) || items.ValueKind != JsonValueKind.Array) return null;
        var result = new List<(string, string)>();
        int checkedItems = 0;
        foreach (var item in items.EnumerateArray())
        {
            if (++checkedItems > 3) break;
            if (item.ValueKind != JsonValueKind.Object ||
                !item.TryGetProperty("title", out var title) || title.ValueKind != JsonValueKind.String ||
                !item.TryGetProperty("body", out var body) || body.ValueKind != JsonValueKind.String) continue;
            var heading = title.GetString()!;
            var message = body.GetString()!;
            if (heading.Length <= 100 && message.Length <= 600 &&
                !string.IsNullOrWhiteSpace(heading) && !string.IsNullOrWhiteSpace(message))
                result.Add((heading, message));
        }
        return result;
    }
}
