using System.IO;
using System.Windows;
using System.Windows.Controls;
using PiuLink.Client.Core.Models;
using PiuLink.Client.Core.Networking;
using PiuLink.Desktop;

namespace PiuLink.Client;

public partial class MainWindow
{
    private sealed record DesktopGrant(HostEndpoint Endpoint, string Permit, long Issued);
    private readonly Dictionary<Guid, DesktopGrant> _desktopGrants = new();

    private async Task<string?> RequestDesktopGrantAsync(HostProfile host, HostEndpoint endpoint, CancellationToken token)
    {
        if (_desktopGrants.Remove(host.Id, out var prior) && prior.Endpoint == endpoint &&
            Environment.TickCount64 - prior.Issued < 30_000) return prior.Permit;
        var target = await WindowsAccessTarget.FindAsync(endpoint, host.InviteLink, token);
        if (target == null) return null;
        if (target.RequiresComparison && PiuLink.Desktop.DesktopDialog.Show(this,
            $"请在对方电脑的「允许连接本机」中核对主机标识 {target.Fingerprint[..16]}。两端一致后再连接。",
            "首次使用 IP 连接", MessageBoxButton.OKCancel, MessageBoxImage.Question, MessageBoxResult.Cancel) != MessageBoxResult.OK)
            throw new OperationCanceledException();
        var result = await target.AuthorizeAsync(null, false, token);
        bool initialDecline = result.Status == "Declined";
        while (initialDecline || result.CanEnterPassword)
        {
            initialDecline = false;
            token.ThrowIfCancellationRequested();
            var decision = ChooseDesktopAuthorization(host.Name, target.Fingerprint, result.Status);
            if (decision == null) throw new OperationCanceledException();
            result = await target.AuthorizeAsync(decision.Value.Password, decision.Value.Once, token);
        }
        if (result.Status != "Authorized" || result.LaunchPermit == null)
            throw new IOException(result.Status == "Declined" ? "对方没有允许本次连接。" : "电脑暂时无法授权这次连接。");
        var method = result.Method switch { "trusted" => "信任设备免密", "once" => "主机仅允许本次", _ => "密码已验证" };
        var note = $"{host.Name} · {target.Fingerprint[..12]} · {method}。反诈骗提醒：请核实对方身份，勿转账或展示验证码。";
        HomeFeedback.Text = note;
        System.Windows.Automation.AutomationProperties.SetHelpText(RemoteButton, note);
        return result.LaunchPermit;
    }

    private (string? Password, bool Once)? ChooseDesktopAuthorization(string name, string fingerprint, string status)
    {
        var panel = new StackPanel { Margin = new Thickness(24, 20, 24, 20) };
        var dialog = DesktopDialog.Create(this, "连接授权", new ScrollViewer { Content = panel });
        panel.Children.Add(new TextBlock { Text = $"{name} · {fingerprint[..12]}", FontSize = 20,
            FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap });
        var prompt = status switch
        {
            "PasswordRejected" => "密码不正确，可重试或请求主机授权。",
            "ApprovalTimedOut" => "等待主机确认已超时。可输入连接密码继续，也可以再次请求主机授权。",
            "ApprovalInterrupted" => "未收到主机的授权回复。可输入连接密码继续，也可以再次请求主机授权。",
            _ => "输入连接密码，或请对方在电脑上仅允许本次连接。"
        };
        var description = new TextBlock { Text = prompt,
            TextWrapping = TextWrapping.Wrap, LineHeight = 22, Margin = new Thickness(0, 8, 0, 16) };
        description.SetResourceReference(TextBlock.ForegroundProperty, "MutedBrush");
        panel.Children.Add(description);
        var label = new Label { Content = "连接密码", Padding = new Thickness(0, 0, 0, 6) };
        panel.Children.Add(label);
        var password = new PasswordBox { MaxLength = 128 };
        password.SetResourceReference(FrameworkElement.StyleProperty, "FormPasswordBoxStyle");
        label.Target = password;
        System.Windows.Automation.AutomationProperties.SetLabeledBy(password, label);
        panel.Children.Add(password);
        var once = new Button { Content = "请求主机授权" };
        var submit = new Button { Content = "使用密码连接", IsDefault = true, IsEnabled = false };
        submit.SetResourceReference(FrameworkElement.StyleProperty, "PrimaryButtonStyle");
        var cancel = new Button { Content = "取消", IsCancel = true };
        var actions = new WrapPanel { Margin = new Thickness(0, 12, 0, 0), HorizontalAlignment = HorizontalAlignment.Right };
        foreach (var button in new[] { cancel, once, submit })
        {
            button.Margin = new Thickness(6, 6, 0, 0);
            actions.Children.Add(button);
        }
        panel.Children.Add(actions);
        bool requested = false;
        dialog.Loaded += (_, _) => password.Focus();
        password.PasswordChanged += (_, _) =>
        {
            using var secret = password.SecurePassword;
            submit.IsEnabled = secret.Length > 0;
        };
        once.Click += (_, _) => { requested = true; dialog.DialogResult = true; };
        submit.Click += (_, _) => dialog.DialogResult = true;
        try
        {
            if (dialog.ShowDialog() != true) return null;
            return (requested ? null : password.Password, requested);
        }
        finally { password.Clear(); }
    }
}
