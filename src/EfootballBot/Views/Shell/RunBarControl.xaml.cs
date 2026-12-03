using System;
using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Shapes;
using EfootballBot.Core.UI;

namespace EfootballBot.Views.Shell;

// H4 运行条动效（只动 Opacity 与 RenderTransform；场次 / 时长等数字 Text 直接替换，不做动画）：
//   · 胶囊显隐：MainWindow.RunBar.cs 直接改 Visibility，本文件监听自身 Visibility 变化——
//     出现：150ms 淡入 + 4px 下浮（Y 4→0，与切页同款位移量）；消失：先撤回折叠，播 120ms 淡出再真正折叠。
//   · 状态点变色：外部直接改 RunBarDot.Fill，监听 Fill 变化做 150ms 两层交叉淡化
//     （旧色后层淡出、新色前层淡入，避开冻结画笔的 ColorAnimation 问题）；
//     变为 Warn / Bad 时宿主再做一次 200ms 透明度脉冲（1→0.6→1，仅一次，不循环）。
//   · 同一画笔实例重复赋值不会触发 DP 通知，所以每秒刷新的 RefreshRunBar 不会反复播动画。
public partial class RunBarControl : UserControl
{
    public event RoutedEventHandler? SwitchClicked;
    public event RoutedEventHandler? PauseClicked;
    public event RoutedEventHandler? StopClicked;

    private static readonly Duration DotFade = new(TimeSpan.FromMilliseconds(150));
    private static readonly Duration ShowFade = new(TimeSpan.FromMilliseconds(150));
    private static readonly Duration HideFade = new(TimeSpan.FromMilliseconds(120));

    private bool _suppressVisibility;
    private bool _hiding;
    private bool _hasBeenShown;
    private int _hideGen;

    public RunBarControl()
    {
        InitializeComponent();
        AttachDotFade(RunBarDot, RunBarDotBack, RunBarDotHost);
        DependencyPropertyDescriptor.FromProperty(VisibilityProperty, typeof(UIElement))
            ?.AddValueChanged(this, (_, _) => OnVisibilityChanged());
    }

    internal void SetPaused(bool paused)
    {
        IconRunBarPause.Visibility = paused ? Visibility.Collapsed : Visibility.Visible;
        IconRunBarPlay.Visibility = paused ? Visibility.Visible : Visibility.Collapsed;
    }

    private void OnSwitch(object sender, RoutedEventArgs e) => SwitchClicked?.Invoke(sender, e);
    private void OnPause(object sender, RoutedEventArgs e) => PauseClicked?.Invoke(sender, e);
    private void OnStop(object sender, RoutedEventArgs e) => StopClicked?.Invoke(sender, e);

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
                var ease = MotionGate.EaseOut();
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

    public void SetRunBarVisible(bool visible)
    {
        if (visible)
        {
            if (_hiding)
            {
                _hideGen++;
                _hiding = false;
                BeginAnimation(OpacityProperty, null);
                PlayShow();
                return;
            }
            Visibility = Visibility.Visible;
        }
        else
        {
            Visibility = Visibility.Collapsed;
        }
    }

    private void OnVisibilityChanged()
    {
        if (_suppressVisibility) return;
        if (Visibility == Visibility.Visible)
        {
            _hideGen++;
            _hiding = false;
            if (!IsLoaded)
            {
                // 窗口未加载完就显示：直接落到稳定态，不播动画。
                _hasBeenShown = true;
                BeginAnimation(OpacityProperty, null);
                Opacity = 1;
                RunBarSlide.Y = 0;
                return;
            }
            PlayShow();
        }
        else if (Visibility == Visibility.Collapsed)
        {
            // 从未显示过、未加载、或正在淡出：直接折叠，不拦截。
            if (!IsLoaded || !_hasBeenShown || _hiding) return;
            // H9：减弱动态时不拦截折叠、不播淡出。
            if (!MotionGate.AnimationsEnabled) return;
            _hiding = true;
            int gen = ++_hideGen;
            // 撤回折叠，先播 120ms 淡出，播完再真正折叠（Visibility 已变，动画跑在可见元素上才有效）。
            _suppressVisibility = true;
            Visibility = Visibility.Visible;
            _suppressVisibility = false;
            var fade = new DoubleAnimation(0, HideFade) { EasingFunction = MotionGate.EaseOut() };
            fade.Completed += (_, _) =>
            {
                if (gen != _hideGen || !_hiding) return;
                _hiding = false;
                _suppressVisibility = true;
                Visibility = Visibility.Collapsed;
                _suppressVisibility = false;
                BeginAnimation(OpacityProperty, null);
                Opacity = 1;
                RunBarSlide.Y = 0;
            };
            BeginAnimation(OpacityProperty, fade);
        }
        // Hidden：本项目不用，原样透传。
    }

    private void PlayShow()
    {
        _hasBeenShown = true;
        if (!MotionGate.AnimationsEnabled)
        {
            // H9：减弱动态时直接落到终态，不起动画。
            BeginAnimation(OpacityProperty, null);
            Opacity = 1;
            RunBarSlide.Y = 0;
            return;
        }
        var ease = MotionGate.EaseOut();
        BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, ShowFade) { EasingFunction = ease });
        RunBarSlide.BeginAnimation(TranslateTransform.YProperty,
            new DoubleAnimation(4, 0, ShowFade) { EasingFunction = ease });
    }
}
