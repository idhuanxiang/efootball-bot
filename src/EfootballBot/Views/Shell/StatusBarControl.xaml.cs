using System;
using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Shapes;
using EfootballBot.Core.UI;

namespace EfootballBot.Views.Shell;

// H4 状态点动效（只动 Opacity；不碰数字与文字）：
//   · 五个状态点（四个环境点 + 作息调度点）均为两层叠加，外部仍直接改 Fill
//     （MainWindow.StatusBar.cs 直接赋值 / SetScheduleState 用 SetResourceReference），
//     本文件监听 Fill 变化做 150ms 交叉淡化（旧色后层淡出、新色前层淡入，
//     避开冻结画笔的 ColorAnimation 问题）；变为 Warn / Bad 时宿主再做一次
//     200ms 透明度脉冲（1→0.6→1，仅一次，不循环）。
//   · 同一画笔实例重复赋值不会触发 DP 通知，所以每秒刷新的 RefreshStatusBar 不会反复播动画。
public partial class StatusBarControl : UserControl
{
    public event MouseButtonEventHandler? EnvClicked;
    public event MouseButtonEventHandler? ScheduleClicked;
    public event MouseButtonEventHandler? VersionClicked;

    private static readonly Duration DotFade = new(TimeSpan.FromMilliseconds(150));

    public StatusBarControl()
    {
        InitializeComponent();
        AttachDotFade(SbDotPad, SbDotPadBack, SbDotPadHost);
        AttachDotFade(SbDotCapture, SbDotCaptureBack, SbDotCaptureHost);
        AttachDotFade(SbDotOcr, SbDotOcrBack, SbDotOcrHost);
        AttachDotFade(SbDotGame, SbDotGameBack, SbDotGameHost);
        AttachDotFade(DotStatusSchedule, DotStatusScheduleBack, DotStatusScheduleHost);
    }

    internal void SetScheduleState(bool enabled, string tooltip)
    {
        TxtStatusSchedule.Text = enabled ? "已开启" : "未启用";
        DotStatusSchedule.SetResourceReference(Shape.FillProperty, enabled ? "Success" : "ModuleDot");
        TxtStatusSchedule.SetResourceReference(TextBlock.ForegroundProperty, enabled ? "Success" : "TextMuted");
        SchedulePill.ToolTip = tooltip;
    }

    internal void SetVersion(string versionNumber, bool isBeta)
    {
        TxtVersionChip.Text = versionNumber;
        var betaVis = isBeta ? Visibility.Visible : Visibility.Collapsed;
        VersionBetaSep.Visibility = betaVis;
        TxtVersionBeta.Visibility = betaVis;
    }

    private void OnEnvClick(object sender, MouseButtonEventArgs e) => EnvClicked?.Invoke(sender, e);
    private void OnScheduleClick(object sender, MouseButtonEventArgs e) => ScheduleClicked?.Invoke(sender, e);
    private void OnVersionClick(object sender, MouseButtonEventArgs e) => VersionClicked?.Invoke(sender, e);

    /// <summary>监听单个状态点 Fill 的变化，做 150ms 两层交叉淡化；变为 Warn / Bad 时宿主脉冲一次。</summary>
    private void AttachDotFade(Ellipse front, Ellipse back, FrameworkElement host)
    {
        // AddValueChanged 持有 handler 强引用；控件与应用同寿，无需摘除。
        Brush? last = front.Fill;
        DependencyPropertyDescriptor.FromProperty(Shape.FillProperty, typeof(Shape))
            ?.AddValueChanged(front, (_, _) =>
            {
                var next = front.Fill;
                if (next is null || ReferenceEquals(next, last)) { last = next; return; }
                var prev = last;
                last = next;
                if (prev is not null) back.Fill = prev;
                if (!MotionGate.AnimationsEnabled)
                {
                    // H9：减弱动态时直接落到终态、不播动画、不脉冲。
                    front.BeginAnimation(OpacityProperty, null);
                    back.BeginAnimation(OpacityProperty, null);
                    front.Opacity = 1;
                    back.Opacity = 0;
                    return;
                }
                var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
                front.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, DotFade) { EasingFunction = ease });
                back.BeginAnimation(OpacityProperty, new DoubleAnimation(1, 0, DotFade) { EasingFunction = ease });
                if (IsWarnOrBad(next)) PulseOnce(host);
            });
    }

    private bool IsWarnOrBad(Brush brush)
    {
        if (ReferenceEquals(brush, TryFindResource("Warning")) || ReferenceEquals(brush, TryFindResource("Danger"))) return true;
        if (brush is not SolidColorBrush sc) return false;
        return (TryFindResource("Warning") is SolidColorBrush w && sc.Color == w.Color)
            || (TryFindResource("Danger") is SolidColorBrush d && sc.Color == d.Color);
    }

    /// <summary>200ms 透明度脉冲 1→0.6→1，仅一次，不循环；只动宿主 Opacity。</summary>
    private static void PulseOnce(FrameworkElement host)
    {
        var pulse = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromMilliseconds(200) };
        pulse.KeyFrames.Add(new LinearDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.Zero)));
        pulse.KeyFrames.Add(new LinearDoubleKeyFrame(0.6, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(100))));
        pulse.KeyFrames.Add(new LinearDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(200))));
        host.BeginAnimation(OpacityProperty, pulse);
    }
}
