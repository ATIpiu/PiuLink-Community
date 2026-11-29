using System.Collections.Specialized;
using System.IO;
using System.Security;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Win32;

namespace PiuLink.Client;

public partial class MainWindow
{
    private const string AppearancePath = @"Software\ATIPiu Labs\PiuLink Windows\Appearance";
    private const string PersonalizePath = @"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    private bool _appearanceReady;
    private bool _syncingModes;
    private bool _refreshQueued;
    private ResourceDictionary? _palette;

    private void InitializeAppearance()
    {
        string layout = "A", theme = "System";
        try
        {
            using var saved = Registry.CurrentUser.OpenSubKey(AppearancePath);
            if (saved?.GetValue("Layout") as string is "B") layout = "B";
            if (saved?.GetValue("Theme") is string choice && choice is "Day" or "Night") theme = choice;
        }
        catch (Exception ex) when (ex is IOException or SecurityException or UnauthorizedAccessException)
        {
            AppearanceError.Text = "这次使用默认外观。";
        }

        SelectTag(LayoutChoice, layout);
        SelectTag(ThemeChoice, theme);
        _appearanceReady = true;
        ApplyAppearance();
        foreach (var combo in new[] { ResolutionCombo, FpsCombo })
        {
            ((INotifyCollectionChanged)combo.Items).CollectionChanged += (_, _) => QueueModeRefresh();
            combo.SelectionChanged += (_, _) => QueueModeRefresh();
        }
        SettingsScroll.SizeChanged += (_, _) => QueueModeRefresh();
        SystemEvents.UserPreferenceChanged += SystemAppearanceChanged;
        Closed += (_, _) => SystemEvents.UserPreferenceChanged -= SystemAppearanceChanged;
    }

    private void SystemAppearanceChanged(object sender, UserPreferenceChangedEventArgs e)
    {
        if (!Dispatcher.HasShutdownStarted)
            Dispatcher.BeginInvoke(() => { if (!_closed) ApplyAppearance(); });
    }

    private void AppearanceChoice_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (!_appearanceReady) return;
        ApplyAppearance();
        try
        {
            using var saved = Registry.CurrentUser.CreateSubKey(AppearancePath);
            saved.SetValue("Theme", GetSelectedTag(ThemeChoice));
            saved.SetValue("Layout", GetSelectedTag(LayoutChoice));
            AppearanceError.Text = "";
        }
        catch (Exception ex) when (ex is IOException or SecurityException or UnauthorizedAccessException)
        {
            AppearanceError.Text = "本次外观已切换，无法保存到这台电脑。";
        }
    }

    private static bool SystemUsesDayColors()
    {
        try
        {
            using var key = Registry.CurrentUser.OpenSubKey(PersonalizePath);
            return key?.GetValue("AppsUseLightTheme") is not 0;
        }
        catch (Exception ex) when (ex is IOException or SecurityException or UnauthorizedAccessException)
        {
            return true;
        }
    }

    private void ApplyAppearance()
    {
        var mode = GetSelectedTag(ThemeChoice);
        bool day = mode == "Day" || mode == "System" && SystemUsesDayColors();
        string paletteName = day ? "Day" : "Night";
        var palette = new ResourceDictionary
        {
            Source = new Uri($"/PiuLink.Client;component/Themes/{paletteName}.xaml", UriKind.Relative)
        };
        if (SystemParameters.HighContrast)
        {
            foreach (string key in palette.Keys.OfType<string>().Where(k => k.EndsWith("Brush")).ToArray())
            {
                palette[key] = key switch
                {
                    "PrimaryBrush" or "PrimaryHoverBrush" => SystemColors.HighlightBrush,
                    "OnAccentBrush" => SystemColors.HighlightTextBrush,
                    "TextBrush" or "MutedBrush" or "SubtleBrush" or "DividerBrush" or "BorderBrush" or
                    "SuccessBrush" or "WarningBrush" or "ErrorBrush" => SystemColors.WindowTextBrush,
                    _ => SystemColors.WindowBrush
                };
            }
        }
        var dictionaries = Application.Current.Resources.MergedDictionaries;
        if (_palette == null) dictionaries.Add(palette);
        else dictionaries[dictionaries.IndexOf(_palette)] = palette;
        _palette = palette;
        PiuLink.Desktop.WindowChrome.SetDark(this, !day);
        RefreshModeSelectors();
    }

    private void QueueModeRefresh()
    {
        if (_refreshQueued || !_appearanceReady || _closed) return;
        _refreshQueued = true;
        Dispatcher.BeginInvoke(DispatcherPriority.DataBind, new Action(() =>
        {
            _refreshQueued = false;
            if (!_closed) RefreshModeSelectors();
        }));
    }

    private void RefreshModeSelectors()
    {
        bool segmented = GetSelectedTag(LayoutChoice) == "B";
        bool stacked = segmented || SettingsScroll.ActualWidth is > 0 and < 520;
        LocalSettingsBody.Resources["LocalGroupDock"] = stacked ? Dock.Top : Dock.Left;
        LocalSettingsBody.Resources["LocalGroupWidth"] = stacked ? double.NaN : 108d;
        foreach (var (column, title, rows) in new[]
        {
            (VideoColumn, VideoTitle, VideoRows), (AudioColumn, AudioTitle, AudioRows)
        })
        {
            column.Width = new GridLength(stacked ? 0 : 108);
            Grid.SetColumn(title, stacked ? 1 : 0);
            Grid.SetRow(rows, stacked ? 1 : 0);
        }
        _syncingModes = true;
        try
        {
            SyncSegments(ResolutionCombo, ResolutionSegments, segmented);
            SyncSegments(FpsCombo, FpsSegments, segmented);
        }
        finally { _syncingModes = false; }
    }

    private void SyncSegments(ComboBox source, ListBox bar, bool segmented)
    {
        var modes = source.Items.OfType<ComboBoxItem>().ToArray();
        bool show = segmented && modes.Length is > 0 and <= 5 &&
                    modes.All(m => m.Content?.ToString()?.Length <= 11) &&
                    (SettingsScroll.ActualWidth == 0 || SettingsScroll.ActualWidth >= modes.Length * 67 + 100);
        source.Visibility = show ? Visibility.Collapsed : Visibility.Visible;
        bar.Visibility = show ? Visibility.Visible : Visibility.Collapsed;
        if (!show) return;
        if (!bar.Items.OfType<ListBoxItem>().Select(i => i.Tag).SequenceEqual(modes))
        {
            bar.Items.Clear();
            foreach (var mode in modes)
            {
                string value = mode.Tag?.ToString() ?? "";
                string label = source == FpsCombo ? value : value switch
                {
                    "1280x720" => "720p", "1920x1080" => "1080p",
                    "2560x1440" => "1440p", "3840x2160" => "4K",
                    _ => mode.Content?.ToString() ?? value
                };
                if (source == FpsCombo) label += " 帧";
                bar.Items.Add(new ListBoxItem { Content = label, Tag = mode, ToolTip = mode.Content });
            }
        }
        bar.SelectedIndex = source.SelectedIndex;
    }

    private void ModeSegment_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_syncingModes || sender is not ListBox { SelectedItem: ListBoxItem { Tag: ComboBoxItem mode } } bar)
            return;
        var combo = bar == ResolutionSegments ? ResolutionCombo : FpsCombo;
        if (combo.Items.Contains(mode)) combo.SelectedItem = mode;
    }
}
