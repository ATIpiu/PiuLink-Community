using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Xml.Linq;

namespace PiuLink.Client;

public partial class MainWindow
{
    private void LoadBeginnerGuide()
    {
        bool chinese = CultureInfo.CurrentUICulture.TwoLetterISOLanguageName == "zh";
        var file = chinese ? "beginners.html" : "beginners-en.html";
        using var stream = typeof(MainWindow).Assembly.GetManifestResourceStream("PiuLink.Help." + file)
            ?? throw new InvalidOperationException("Missing embedded guide " + file);
        var guide = XDocument.Load(stream).Root!.Element("body")!.Element("main")!;
        var title = guide.Element("h1")!.Value;
        BeginnerGuide.Header = title;
        GuideFromHome.Content = title;
        GuideIntro.Text = guide.Element("p")!.Value;
        foreach (var topic in guide.Elements("details"))
        {
            var paragraphs = new StackPanel();
            foreach (var paragraph in topic.Elements("p"))
            {
                paragraphs.Children.Add(new TextBlock {
                    Text = paragraph.Value, TextWrapping = TextWrapping.Wrap,
                    Margin = new Thickness(4, 4, 8, 9)
                });
            }
            GuideTopics.Children.Add(new Expander {
                Header = topic.Element("summary")!.Value, Content = paragraphs,
                IsExpanded = topic.Attribute("open") != null,
                Margin = new Thickness(0, 4, 0, 4)
            });
        }
    }

    private void OpenBeginnerGuide_Click(object sender, RoutedEventArgs e)
    {
        OpenSection("Support");
        BeginnerGuide.IsExpanded = true;
        BeginnerGuide.BringIntoView();
        BeginnerGuide.Focus();
    }
}
