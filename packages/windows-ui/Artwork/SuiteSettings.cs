using System.Windows;

namespace PiuLink.Desktop;

// The desktop window presents the live controls owned by the single background Host.
public interface ILocalSettings
{
    FrameworkElement GetSection(string section);
}

public interface ISuiteNavigation
{
    void OpenSection(string section);
}
