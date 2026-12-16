using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using Brush = System.Windows.Media.Brush;
using Brushes = System.Windows.Media.Brushes;
using Color = System.Windows.Media.Color;

namespace PiuLink.Host;

public partial class FirstInstallOnboardingWindow : Window
{
    private const int TotalSteps = 5;

    private static readonly string[] StepTitles =
    [
        "欢迎使用 PiuLink Host · 核心功能一览",
        "第一步先试：局域网（同 Wi-Fi）连接",
        "第二步进阶：异地 P2P 穿透直连",
        "遇到问题别慌：优先使用 AI 诊断工具",
        "如何正确提 Bug 与上传脱敏日志"
    ];

    private static readonly string[] NextButtonLabels =
    [
        "下一步：学习局域网连接 →",
        "下一步：学习异地 P2P 连接 →",
        "下一步：了解 AI 诊断工具 →",
        "下一步：如何提 Bug 与上传日志 →",
        "我已了解，开始使用 PiuLink"
    ];

    private readonly bool _allowSkip;
    private readonly Action? _onExportAiSkill;
    private readonly Action? _onUploadLogs;
    private readonly Action? _onOpenBugGroup;
    private readonly StackPanel[] _stepPanels;
    private readonly Border[] _stepPills;
    private readonly TextBlock[] _stepPillTexts;

    private int _currentStep;
    private bool _allowClose;

    public bool Completed { get; private set; }

    public FirstInstallOnboardingWindow(
        bool allowSkip,
        string? detectedOsSummary = null,
        string? detectedGpuSummary = null,
        Action? onExportAiSkill = null,
        Action? onUploadLogs = null,
        Action? onOpenBugGroup = null)
    {
        InitializeComponent();
        _allowSkip = allowSkip;
        _onExportAiSkill = onExportAiSkill;
        _onUploadLogs = onUploadLogs;
        _onOpenBugGroup = onOpenBugGroup;

        _stepPanels = [StepPanel0, StepPanel1, StepPanel2, StepPanel3, StepPanel4];
        _stepPills = [Pill0, Pill1, Pill2, Pill3, Pill4];
        _stepPillTexts = [PillText0, PillText1, PillText2, PillText3, PillText4];

        if (_allowSkip)
        {
            SkipButton.Visibility = Visibility.Visible;
            MandatoryBadgeText.Text = "随时可跳过 · 可在设置菜单重看";
            _allowClose = true;
        }
        else
        {
            SkipButton.Visibility = Visibility.Collapsed;
            MandatoryBadgeText.Text = "首次安装必读 · 完成后不再弹出";
            _allowClose = false;
        }

        BugTemplateBox.Text = BuildBugReportTemplate(detectedOsSummary, detectedGpuSummary);
        PreviewKeyDown += OnPreviewKeyDown;
        Closing += OnWindowClosing;

        RenderStep(0);
    }

    private static string BuildBugReportTemplate(string? osSummary, string? gpuSummary)
    {
        var osLine = string.IsNullOrWhiteSpace(osSummary)
            ? $"Windows（{Environment.OSVersion.Version}）"
            : osSummary.Trim();
        var gpuLine = string.IsNullOrWhiteSpace(gpuSummary)
            ? "（请填写显卡型号，例如：RTX 4070 / RX 7800XT / Intel 核显）"
            : gpuSummary.Trim();

        return
            $"【电脑与系统】电脑品牌/型号（请补充） | 系统：{osLine}\n" +
            $"【显卡信息】{gpuLine}\n" +
            "【连接端设备】手机/平板/电脑型号与 PiuLink 版本（例如：iPad / 小米平板 / Android 0.3.x）\n" +
            "【网络环境】局域网同 Wi-Fi / 异地 P2P / Tailscale（选一个）\n" +
            "【执行的操作】我在执行什么操作时遇到了问题？（例如：点击开始串流桌面 / 切换虚拟屏 / 输入密码后）\n" +
            "【遇到的问题】实际现象或报错提示是什么？（例如：一直转圈 / 黑屏但有声音 / 画面卡顿）\n" +
            "【AI诊断/日志】是否已用 AI 诊断工具排查？上传脱敏日志编号：____";
    }

    private void RenderStep(int index)
    {
        _currentStep = Math.Clamp(index, 0, TotalSteps - 1);

        StepCounterText.Text = $"第 {_currentStep + 1} 步 / 共 {TotalSteps} 步";
        StepTitleText.Text = StepTitles[_currentStep];
        NextButton.Content = NextButtonLabels[_currentStep];
        PrevButton.Visibility = _currentStep > 0 ? Visibility.Visible : Visibility.Collapsed;

        var activeBg = new SolidColorBrush(Color.FromRgb(0x23, 0x4B, 0x53));
        var activeFg = Brushes.White;
        var doneBg = new SolidColorBrush(Color.FromArgb(0x24, 0x16, 0xA3, 0x4A));
        var doneBorder = new SolidColorBrush(Color.FromArgb(0x66, 0x16, 0xA3, 0x4A));
        var doneFg = new SolidColorBrush(Color.FromRgb(0x15, 0x80, 0x3D));
        var idleBg = Brushes.Transparent;
        var idleBorder = TryFindResource("BorderBrush") as Brush ?? Brushes.LightGray;
        var idleFg = TryFindResource("MutedBrush") as Brush ?? Brushes.Gray;

        for (var i = 0; i < TotalSteps; i++)
        {
            _stepPanels[i].Visibility = i == _currentStep ? Visibility.Visible : Visibility.Collapsed;

            if (i == _currentStep)
            {
                _stepPills[i].Background = activeBg;
                _stepPills[i].BorderBrush = activeBg;
                _stepPillTexts[i].Foreground = activeFg;
                _stepPillTexts[i].FontWeight = FontWeights.SemiBold;
            }
            else if (i < _currentStep)
            {
                _stepPills[i].Background = doneBg;
                _stepPills[i].BorderBrush = doneBorder;
                _stepPillTexts[i].Foreground = doneFg;
                _stepPillTexts[i].FontWeight = FontWeights.Normal;
            }
            else
            {
                _stepPills[i].Background = idleBg;
                _stepPills[i].BorderBrush = idleBorder;
                _stepPillTexts[i].Foreground = idleFg;
                _stepPillTexts[i].FontWeight = FontWeights.Normal;
            }
        }

        BodyScrollViewer.ScrollToTop();
    }

    private void PrevButton_Click(object sender, RoutedEventArgs e)
    {
        if (_currentStep > 0)
        {
            RenderStep(_currentStep - 1);
        }
    }

    private void NextButton_Click(object sender, RoutedEventArgs e)
    {
        if (_currentStep < TotalSteps - 1)
        {
            RenderStep(_currentStep + 1);
            return;
        }

        Completed = true;
        _allowClose = true;
        DialogResult = true;
        Close();
    }

    private void SkipButton_Click(object sender, RoutedEventArgs e)
    {
        if (!_allowSkip) return;
        _allowClose = true;
        DialogResult = false;
        Close();
    }

    private void CopyTemplateButton_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            System.Windows.Clipboard.SetText(BugTemplateBox.Text);
            CopyFeedbackText.Text = "已复制提问模板！可直接粘贴到 BUG 反馈群或 GitHub Issue 并补充你的操作细节。";
            CopyFeedbackText.Visibility = Visibility.Visible;
        }
        catch
        {
            CopyFeedbackText.Text = "复制失败，请手动选中上方文本框内容按 Ctrl+C 复制。";
            CopyFeedbackText.Visibility = Visibility.Visible;
        }
    }

    private void ExportAiSkillButton_Click(object sender, RoutedEventArgs e) =>
        _onExportAiSkill?.Invoke();

    private void UploadLogsButton_Click(object sender, RoutedEventArgs e) =>
        _onUploadLogs?.Invoke();

    private void OpenBugGroupButton_Click(object sender, RoutedEventArgs e) =>
        _onOpenBugGroup?.Invoke();

    private void OnPreviewKeyDown(object sender, System.Windows.Input.KeyEventArgs e)
    {
        if (_allowSkip && e.Key == Key.Escape)
        {
            _allowClose = true;
            Close();
            e.Handled = true;
            return;
        }

        if (!_allowClose && e.Key == Key.System && e.SystemKey == Key.F4)
        {
            e.Handled = true;
        }
    }

    private void OnWindowClosing(object? sender, CancelEventArgs e)
    {
        if (!_allowClose)
        {
            e.Cancel = true;
        }
    }
}
