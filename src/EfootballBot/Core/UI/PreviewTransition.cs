using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media.Animation;

namespace EfootballBot.Core.UI;

/// <summary>
/// H7 预览区（PreviewFrame）：画面与占位的状态切换淡入。
///
///   · Image 获得新 Source（由空变非空）时 200ms 透明度淡入；
///   · 无信号占位层（PreviewPlaceholder）同步 150ms 淡出；反向（Source 变空）时
///     占位层 150ms 淡入；
///   · 分辨率变化（非空→非空重设 Source）只淡入画面，不碰占位层——占位本就
///     不可见，碰它会闪现；
///   · 绝对不对每帧画面做淡入：WriteableBitmap 原位刷新（MainWindow.xaml.cs
///     ShowPreviewFrame）只在首帧 / 分辨率变化时才重设 Preview.Source，
///     本回调只在 Source 属性真正变化时触发一次，不进 300ms 刷新热路径。
///
/// 占位层由 XAML 的 DataTrigger（Preview.Source == null 时 Visible）控制显隐；
/// 淡出时先用本地 Visibility=Visible 顶住触发器（本地值优先于样式触发器），
/// 播完再 ClearValue 交还给触发器。淡入时触发器已把它置为 Visible，直接播透明度。
/// 找不到占位层时只淡入画面，不报错。
/// 门控：AnimationsEnabled 为 false 时不播，瞬时切换。
/// </summary>
public static class PreviewTransition
{
    public static readonly DependencyProperty FadeOnSourceChangeProperty =
        DependencyProperty.RegisterAttached(
            "FadeOnSourceChange", typeof(bool), typeof(PreviewTransition),
            new PropertyMetadata(false, OnFadeOnSourceChangeChanged));

    public static bool GetFadeOnSourceChange(DependencyObject d)
        => (bool)d.GetValue(FadeOnSourceChangeProperty);

    public static void SetFadeOnSourceChange(DependencyObject d, bool value)
        => d.SetValue(FadeOnSourceChangeProperty, value);

    /// <summary>上一次 Source（区分“占位→画面”与“分辨率变化”）。</summary>
    private static readonly DependencyProperty LastSourceProperty =
        DependencyProperty.RegisterAttached(
            "LastSource", typeof(object), typeof(PreviewTransition),
            new PropertyMetadata(null));

    private static readonly DependencyPropertyDescriptor SourceDescriptor =
        DependencyPropertyDescriptor.FromProperty(Image.SourceProperty, typeof(Image));

    private static void OnFadeOnSourceChangeChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not Image image) return;
        if (e.NewValue is true)
        {
            image.SetValue(LastSourceProperty, image.Source);
            SourceDescriptor.AddValueChanged(image, OnSourceChanged);
        }
        else
        {
            SourceDescriptor.RemoveValueChanged(image, OnSourceChanged);
            image.ClearValue(LastSourceProperty);
        }
    }

    private static void OnSourceChanged(object? sender, EventArgs e)
    {
        if (sender is not Image image) return;
        bool wasNull = image.GetValue(LastSourceProperty) is null;
        bool isNull = image.Source is null;
        image.SetValue(LastSourceProperty, image.Source);

        if (!MotionGate.AnimationsEnabled)
        {
            // 门控关：复位到稳定态，避免残留半透明
            image.BeginAnimation(UIElement.OpacityProperty, null);
            image.Opacity = 1;
            return;
        }

        var placeholder = image.FindName("PreviewPlaceholder") as FrameworkElement;

        if (!isNull)
        {
            // 画面 200ms 淡入（占位→画面与分辨率变化都播；只在首帧/分辨率变化时触发，不进热路径）
            image.BeginAnimation(UIElement.OpacityProperty, null);
            image.Opacity = 0;
            var fadeIn = new DoubleAnimation(1.0, new Duration(TimeSpan.FromMilliseconds(200)))
            {
                EasingFunction = MotionGate.EaseOut(),
            };
            fadeIn.Completed += (_, _) =>
            {
                image.BeginAnimation(UIElement.OpacityProperty, null);
                image.Opacity = 1;
            };
            image.BeginAnimation(UIElement.OpacityProperty, fadeIn);

            // 只有“占位→画面”才淡出占位；分辨率变化时占位本就不可见，不碰
            if (wasNull && placeholder is not null)
            {
                // 本地 Visible 顶住 DataTrigger，播完再交还触发器
                placeholder.BeginAnimation(UIElement.OpacityProperty, null);
                placeholder.Visibility = Visibility.Visible;
                placeholder.Opacity = 1;
                var fadeOut = new DoubleAnimation(0.0, new Duration(TimeSpan.FromMilliseconds(150)))
                {
                    EasingFunction = MotionGate.EaseOut(),
                };
                fadeOut.Completed += (_, _) =>
                {
                    placeholder.BeginAnimation(UIElement.OpacityProperty, null);
                    placeholder.ClearValue(UIElement.VisibilityProperty);
                    placeholder.Opacity = 1;
                };
                placeholder.BeginAnimation(UIElement.OpacityProperty, fadeOut);
            }
        }
        else if (!wasNull)
        {
            // 画面 → 占位：占位 150ms 淡入（触发器已置 Visible）
            image.BeginAnimation(UIElement.OpacityProperty, null);
            image.Opacity = 1;
            if (placeholder is not null)
            {
                placeholder.BeginAnimation(UIElement.OpacityProperty, null);
                placeholder.Opacity = 0;
                var fadeIn = new DoubleAnimation(1.0, new Duration(TimeSpan.FromMilliseconds(150)))
                {
                    EasingFunction = MotionGate.EaseOut(),
                };
                fadeIn.Completed += (_, _) =>
                {
                    placeholder.BeginAnimation(UIElement.OpacityProperty, null);
                    placeholder.Opacity = 1;
                };
                placeholder.BeginAnimation(UIElement.OpacityProperty, fadeIn);
            }
        }
    }
}
