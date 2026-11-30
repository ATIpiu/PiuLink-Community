using System.Windows;
using System.Windows.Controls;
using Button = System.Windows.Controls.Button;
using Control = System.Windows.Controls.Control;
using HorizontalAlignment = System.Windows.HorizontalAlignment;
using MessageBox = System.Windows.MessageBox;

namespace PiuLink.Desktop;

internal static class DesktopDialog
{
    internal static Window Create(Window owner, string title, object content, double width = 460)
    {
        var dialog = new Window
        {
            Title = title,
            Content = content,
            Width = Math.Min(width, SystemParameters.WorkArea.Width),
            MaxHeight = SystemParameters.WorkArea.Height,
            ShowInTaskbar = false,
            ResizeMode = ResizeMode.NoResize,
            SizeToContent = SizeToContent.Height,
            WindowStartupLocation = WindowStartupLocation.CenterScreen,
        };
        if (owner.IsVisible && owner.WindowState != WindowState.Minimized)
        {
            dialog.Owner = owner;
            dialog.WindowStartupLocation = WindowStartupLocation.CenterOwner;
        }
        dialog.SetResourceReference(Control.BackgroundProperty, "BackgroundBrush");
        dialog.SetResourceReference(Control.ForegroundProperty, "TextBrush");
        dialog.SetResourceReference(Control.FontFamilyProperty, "SystemFont");
        return dialog;
    }

    internal static MessageBoxResult Show(
        Window owner, string message, string title, MessageBoxButton buttons = MessageBoxButton.OK,
        MessageBoxImage image = MessageBoxImage.None, MessageBoxResult defaultResult = MessageBoxResult.None,
        string? primaryLabel = null)
    {
        if (SystemParameters.HighContrast || buttons == MessageBoxButton.YesNoCancel)
            return MessageBox.Show(owner, message, title, buttons, image, defaultResult);

        var confirm = buttons is MessageBoxButton.YesNo or MessageBoxButton.OKCancel;
        var accept = buttons == MessageBoxButton.YesNo ? MessageBoxResult.Yes : MessageBoxResult.OK;
        var cancel = buttons == MessageBoxButton.YesNo ? MessageBoxResult.No : MessageBoxResult.Cancel;
        var result = confirm ? cancel : accept;

        var content = new Grid();
        content.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        content.RowDefinitions.Add(new RowDefinition());
        content.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        var heading = new TextBlock { Text = title, FontSize = 21, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap };
        heading.SetResourceReference(TextBlock.ForegroundProperty, image switch
        {
            MessageBoxImage.Error => "ErrorBrush",
            MessageBoxImage.Warning => "WarningBrush",
            _ => "TextBrush",
        });
        content.Children.Add(heading);

        var body = new TextBlock { Text = message, FontSize = 14, LineHeight = 22, TextWrapping = TextWrapping.Wrap };
        body.SetResourceReference(TextBlock.ForegroundProperty, "MutedBrush");
        var scroll = new ScrollViewer { Content = body, Margin = new Thickness(0, 12, 0, 20), MaxHeight = 310 };
        Grid.SetRow(scroll, 1);
        content.Children.Add(scroll);

        var actions = new WrapPanel { HorizontalAlignment = HorizontalAlignment.Right };
        Grid.SetRow(actions, 2);
        content.Children.Add(actions);
        var dialog = Create(owner, title, new Border { Padding = new Thickness(24, 20, 24, 20), Child = content });

        if (confirm)
        {
            var dismiss = new Button { Content = "取消", IsCancel = true, IsDefault = defaultResult != accept, MinWidth = 84, Margin = new Thickness(0, 0, 8, 0) };
            actions.Children.Add(dismiss);
            if (dismiss.IsDefault) dialog.Loaded += (_, _) => dismiss.Focus();
        }
        var proceed = new Button
        {
            Content = primaryLabel ?? "确定",
            IsDefault = !confirm || defaultResult == accept,
            IsCancel = !confirm,
            MinWidth = 84,
        };
        proceed.SetResourceReference(FrameworkElement.StyleProperty, "PrimaryButtonStyle");
        proceed.Click += (_, _) =>
        {
            result = accept;
            dialog.DialogResult = true;
        };
        actions.Children.Add(proceed);
        dialog.ShowDialog();
        return result;
    }
}
