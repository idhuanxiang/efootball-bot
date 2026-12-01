using System.Windows;
using System.Windows.Controls;

namespace EfootballBot.Views;

/// <summary>
/// 设置页的「左标签 + 右控件」行：统一 104px 标签列、10px 间距与垂直居中。
/// 模板在 Themes/Templates.xaml，隐式套用；特殊宽度用 LabelWidth 覆盖。
/// </summary>
public class SettingRow : ContentControl
{
    public static readonly DependencyProperty LabelProperty = DependencyProperty.Register(
        nameof(Label), typeof(string), typeof(SettingRow), new PropertyMetadata(string.Empty));

    public static readonly DependencyProperty LabelWidthProperty = DependencyProperty.Register(
        nameof(LabelWidth), typeof(double), typeof(SettingRow), new PropertyMetadata(104.0));

    public string Label
    {
        get => (string)GetValue(LabelProperty);
        set => SetValue(LabelProperty, value);
    }

    public double LabelWidth
    {
        get => (double)GetValue(LabelWidthProperty);
        set => SetValue(LabelWidthProperty, value);
    }
}
