using System.Windows;
using System.Windows.Controls;

namespace EfootballBot.Views;

/// <summary>模块开始行：开始 / 暂停 / 发现问题手动停止 / 挂机时静音 / 暂停·终止热键。
/// 我的联赛、周活动、AI 天梯联赛、种马四组共用，差异只通过下面的依赖属性传。</summary>
public partial class ModuleStartRow : UserControl
{
    public ModuleStartRow() => InitializeComponent();

    // 对外暴露的部件（GameModulesPage 用同名属性保持旧字段名，供 MainWindow.PageForwarders 等沿用）。
    public Button StartButton => BtnStart;
    public Button PauseButton => BtnPause;
    public Button ManualButton => BtnManual;
    public CheckBox MuteCheckBox => ChkMute;
    public TextBlock HotkeyTextBlock => TxtHotkey;

    // 转发事件：普通 CLR 事件，触发时 sender 保持为原内部控件
    //（MainWindow.ChkMuteGame_Toggled 读 sender.IsChecked，必须是 CheckBox 本体）。
    public event RoutedEventHandler? StartClicked;
    public event RoutedEventHandler? PauseClicked;
    public event RoutedEventHandler? ManualStopClicked;
    public event RoutedEventHandler? MuteToggled;

    private void On_Start_Click(object sender, RoutedEventArgs e) => StartClicked?.Invoke(BtnStart, e);
    private void On_Pause_Click(object sender, RoutedEventArgs e) => PauseClicked?.Invoke(BtnPause, e);
    private void On_Manual_Click(object sender, RoutedEventArgs e) => ManualStopClicked?.Invoke(BtnManual, e);
    private void On_Mute_Toggled(object sender, RoutedEventArgs e) => MuteToggled?.Invoke(ChkMute, e);

    // 各行差异：开始/手动停止/静音/热键的 ToolTip 与静音字号（不设则保持模板默认）。
    public static readonly DependencyProperty StartToolTipProperty =
        DependencyProperty.Register(nameof(StartToolTip), typeof(object), typeof(ModuleStartRow),
            new PropertyMetadata(null, OnAppearanceChanged));
    public static readonly DependencyProperty ManualToolTipProperty =
        DependencyProperty.Register(nameof(ManualToolTip), typeof(object), typeof(ModuleStartRow),
            new PropertyMetadata(null, OnAppearanceChanged));
    public static readonly DependencyProperty MuteToolTipProperty =
        DependencyProperty.Register(nameof(MuteToolTip), typeof(object), typeof(ModuleStartRow),
            new PropertyMetadata(null, OnAppearanceChanged));
    public static readonly DependencyProperty HotkeyToolTipProperty =
        DependencyProperty.Register(nameof(HotkeyToolTip), typeof(object), typeof(ModuleStartRow),
            new PropertyMetadata(null, OnAppearanceChanged));
    public static readonly DependencyProperty MuteFontSizeProperty =
        DependencyProperty.Register(nameof(MuteFontSize), typeof(double), typeof(ModuleStartRow),
            new PropertyMetadata(0.0, OnAppearanceChanged));

    public object? StartToolTip
    {
        get => GetValue(StartToolTipProperty);
        set => SetValue(StartToolTipProperty, value);
    }

    public object? ManualToolTip
    {
        get => GetValue(ManualToolTipProperty);
        set => SetValue(ManualToolTipProperty, value);
    }

    public object? MuteToolTip
    {
        get => GetValue(MuteToolTipProperty);
        set => SetValue(MuteToolTipProperty, value);
    }

    public object? HotkeyToolTip
    {
        get => GetValue(HotkeyToolTipProperty);
        set => SetValue(HotkeyToolTipProperty, value);
    }

    public double MuteFontSize
    {
        get => (double)GetValue(MuteFontSizeProperty);
        set => SetValue(MuteFontSizeProperty, value);
    }

    private static void OnAppearanceChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is ModuleStartRow row) row.ApplyAppearance();
    }

    private void ApplyAppearance()
    {
        if (BtnStart is null) return; // 构造完成前不碰部件
        BtnStart.ToolTip = StartToolTip;
        BtnManual.ToolTip = ManualToolTip;
        ChkMute.ToolTip = MuteToolTip;
        HotkeyChip.ToolTip = HotkeyToolTip;
        if (MuteFontSize > 0) ChkMute.FontSize = MuteFontSize;
    }
}
