using System.Windows;
using System.Windows.Controls;

namespace PiuLink.Host;

public partial class SettingLabel : UserControl
{
    public static readonly DependencyProperty TitleProperty = DependencyProperty.Register(nameof(Title), typeof(string), typeof(SettingLabel));
    public static readonly DependencyProperty ExplanationProperty = DependencyProperty.Register(nameof(Explanation), typeof(string), typeof(SettingLabel));
    public string Title { get => (string)GetValue(TitleProperty); set => SetValue(TitleProperty, value); }
    public string Explanation { get => (string)GetValue(ExplanationProperty); set => SetValue(ExplanationProperty, value); }
    public SettingLabel() => InitializeComponent();
}
