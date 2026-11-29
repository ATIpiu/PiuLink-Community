using PiuLink.Desktop;
using System.IO;
using System.Security;
using System.Windows;
using Microsoft.Win32;

namespace PiuLink.Client;

public partial class MainWindow
{
    private const string GuideKey = @"Software\ATIPiu Labs\PiuLink Client";
    private bool _guideUsed;

    private static bool GuideWasDismissed()
    {
        try
        {
            using var key = Registry.CurrentUser.OpenSubKey(GuideKey);
            return key?.GetValue("FirstConnectionGuideDismissed") is 1;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or SecurityException)
        {
            return false;
        }
    }

    private void Guide_Collapsed(object sender, RoutedEventArgs e)
    {
        _guideUsed = true;
        try
        {
            using var key = Registry.CurrentUser.CreateSubKey(GuideKey);
            key.SetValue("FirstConnectionGuideDismissed", 1);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or SecurityException)
        {
            // The guide still closes for this session if the preference cannot be saved.
        }
    }

    private void GuideEnterAddress_Click(object sender, RoutedEventArgs e)
    {
        FirstConnectionGuide.IsExpanded = false;
        HomeFeedback.Text = ConnectionGuideText.Current.AddressHint;
        ConnectAddress.BringIntoView();
        ConnectAddress.Focus();
    }

    private void ShowGuide_Click(object sender, RoutedEventArgs e)
    {
        _guideUsed = true;
        OpenSection("Home");
        FirstConnectionGuide.IsExpanded = true;
        FirstConnectionGuide.BringIntoView();
        GuideEnterAddress.Focus();
    }

    private void GuideTablet_Click(object sender, RoutedEventArgs e)
    {
        if (_localSettings == null) return;
        OpenSection("Access");
        _localSettings.GetSection("TabletGuide");
    }

    private void RefreshGuideLanguage()
    {
        var copy = ConnectionGuideText.Current;
        ShowFirstConnectionGuide.Content = FirstConnectionGuide.Header = copy.Title;
        GuideEnterAddress.Content = copy.Connect;
        GuideOpenAccess.Content = copy.Receive;
    }
}
