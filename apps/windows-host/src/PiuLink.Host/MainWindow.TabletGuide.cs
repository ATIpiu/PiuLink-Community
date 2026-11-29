using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using PiuLink.Desktop;
using Button = System.Windows.Controls.Button;
using Orientation = System.Windows.Controls.Orientation;

namespace PiuLink.Host;

public partial class MainWindow
{
    private enum TabletStep { Off, Copy, Add, Pin, Open }
    private TabletStep _tabletStep;
    private readonly Border _guidePanel = new() { CornerRadius = new CornerRadius(12), Padding = new Thickness(16), Margin = new Thickness(0, 4, 0, 10) };
    private readonly TextBlock _guideTitle = new() { FontWeight = FontWeights.SemiBold, FontSize = 16 };
    private readonly TextBlock _guideHint = new() { Margin = new Thickness(0,6,0,6), TextWrapping = TextWrapping.Wrap };
    private readonly Button _guideNext = new(), _guideSkip = new(), _guideBack = new(), _guideEnd = new();
    private readonly Border _guideInviteTarget = new(), _guidePinTarget = new();

    private Border BuildTabletGuide()
    {
        var actions = new WrapPanel { Orientation = Orientation.Horizontal };
        foreach (var button in new[]{_guideNext, _guideSkip, _guideBack, _guideEnd}) {
            button.Margin = new Thickness(0,4,8,0);
            actions.Children.Add(button);
        }
        AutomationProperties.SetAutomationId(_guideNext, "TabletGuideNext");
        AutomationProperties.SetAutomationId(_guideSkip, "TabletGuideAlreadyPaired");
        AutomationProperties.SetAutomationId(_guideHint, "TabletGuideHint");
        AutomationProperties.SetLiveSetting(_guideHint, AutomationLiveSetting.Polite);
        _guidePanel.SetResourceReference(Border.BackgroundProperty, "NavigationActiveBrush");
        _guidePanel.Child = Stack(_guideTitle, _guideHint, actions);
        _guideNext.Click += (_,_) => SetTabletStep(_tabletStep == TabletStep.Copy ? TabletStep.Add : TabletStep.Pin);
        _guideSkip.Click += (_,_) => SetTabletStep(TabletStep.Open);
        _guideBack.Click += (_,_) => SetTabletStep(_tabletStep == TabletStep.Pin ? TabletStep.Add : TabletStep.Copy);
        _guideEnd.Click += (_,_) => SetTabletStep(TabletStep.Off);
        InviteLinkFallback.IsVisibleChanged += (_,_) => { if (_tabletStep == TabletStep.Copy) RenderTabletStep(); };
        _guidePanel.IsVisibleChanged += (_,_) => { if (_guidePanel.IsVisible) RenderTabletStep(); };
        SetTabletStep(TabletStep.Off);
        return _guidePanel;
    }

    private void SetTabletStep(TabletStep step)
    {
        _tabletStep = step;
        _guidePanel.Visibility = step == TabletStep.Off ? Visibility.Collapsed : Visibility.Visible;
        RenderTabletStep();
        if (step == TabletStep.Off) return;
        Dispatcher.BeginInvoke(new Action(() => {
            if (!_guidePanel.IsVisible || _tabletStep != step) return;
            _guidePanel.BringIntoView();
            if (step == TabletStep.Pin) PairingPinBox.Focus();
        }));
    }

    private void RenderTabletStep()
    {
        foreach (var (target, step) in new[]{(_guideInviteTarget, TabletStep.Copy), (_guidePinTarget, TabletStep.Pin)}) {
            target.BorderThickness = _tabletStep == step ? new Thickness(3,0,0,0) : new Thickness(0);
            target.Padding = _tabletStep == step ? new Thickness(9,0,0,0) : new Thickness(0);
            target.SetResourceReference(Border.BorderBrushProperty, "PrimaryBrush");
        }
        var t = ConnectionGuideText.Current;
        _guideTitle.Text = _tabletStep == TabletStep.Open ? t.Receive : $"{(int)_tabletStep} / 3   {t.Receive}";
        _guideHint.Text = _tabletStep switch { TabletStep.Copy => t.Copy, TabletStep.Add => t.Add, TabletStep.Pin => t.Pin, TabletStep.Open => t.Open, _ => "" };
        _guideNext.Content = _tabletStep == TabletStep.Copy ? t.ManualCopy : t.HasPin;
        _guideNext.Visibility = _tabletStep == TabletStep.Add || (_tabletStep == TabletStep.Copy && InviteLinkFallback.IsVisible) ? Visibility.Visible : Visibility.Collapsed;
        _guideSkip.Content = t.HasApps;
        _guideSkip.Visibility = _tabletStep == TabletStep.Add ? Visibility.Visible : Visibility.Collapsed;
        _guideBack.Content = t.Back;
        _guideBack.Visibility = _tabletStep is TabletStep.Add or TabletStep.Pin ? Visibility.Visible : Visibility.Collapsed;
        _guideEnd.Content = t.End;
    }
}
