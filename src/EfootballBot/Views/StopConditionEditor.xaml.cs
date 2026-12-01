using System.Windows;
using System.Windows.Controls;

namespace EfootballBot.Views;

/// <summary>
/// 通用停止条件编辑器：快捷档 Chip（无限 / 3 / 5 / 10 / 20）+ 自定义正整数输入框。
/// 替代各模块页重复的「下拉 + 隐藏文本框」组合。
/// </summary>
public partial class StopConditionEditor : UserControl
{
    public static readonly DependencyProperty ValueProperty = DependencyProperty.Register(
        nameof(Value), typeof(int), typeof(StopConditionEditor),
        new FrameworkPropertyMetadata(0, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault, OnValueChanged));

    public event EventHandler<int>? ValueChanged;

    private bool _syncing;
    private readonly string _groupName = "StopChip_" + Guid.NewGuid().ToString("N");

    public StopConditionEditor()
    {
        InitializeComponent();
        Rb0.GroupName = Rb3.GroupName = Rb5.GroupName = Rb10.GroupName = Rb20.GroupName = _groupName;
        SyncUi(Value);
    }

    public int Value
    {
        get => (int)GetValue(ValueProperty);
        set => SetValue(ValueProperty, Math.Max(0, value));
    }

    private static void OnValueChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is StopConditionEditor ed)
        {
            ed.SyncUi((int)e.NewValue);
            ed.ValueChanged?.Invoke(ed, (int)e.NewValue);
        }
    }

    private void SyncUi(int val)
    {
        if (_syncing) return;
        _syncing = true;
        try
        {
            RadioButton? match = val switch
            {
                0 => Rb0,
                3 => Rb3,
                5 => Rb5,
                10 => Rb10,
                20 => Rb20,
                _ => null,
            };
            Rb0.IsChecked = match == Rb0;
            Rb3.IsChecked = match == Rb3;
            Rb5.IsChecked = match == Rb5;
            Rb10.IsChecked = match == Rb10;
            Rb20.IsChecked = match == Rb20;
            bool customActive = match is null && val > 0;
            TxtCustom.Text = customActive ? val.ToString() : "";
            UpdateCustomHighlight(customActive);
        }
        finally { _syncing = false; }
    }

    private void UpdateCustomHighlight(bool active)
    {
        if (active)
        {
            TxtCustom.SetResourceReference(BorderBrushProperty, "AccentBorderStrong");
            TxtCustom.SetResourceReference(BackgroundProperty, "SelectFill");
            TxtCustom.SetResourceReference(ForegroundProperty, "SelectFg");
            TxtCustom.FontWeight = FontWeights.SemiBold;
        }
        else
        {
            TxtCustom.ClearValue(BorderBrushProperty);
            TxtCustom.ClearValue(BackgroundProperty);
            TxtCustom.ClearValue(ForegroundProperty);
            TxtCustom.ClearValue(FontWeightProperty);
        }
    }

    private void Chip_Checked(object sender, RoutedEventArgs e)
    {
        if (_syncing || sender is not RadioButton { Tag: string s } || !int.TryParse(s, out int v)) return;
        _syncing = true;
        try
        {
            TxtCustom.Text = "";
            UpdateCustomHighlight(false);
            Value = v;
        }
        finally { _syncing = false; }
    }

    private void TxtCustom_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_syncing) return;
        string raw = TxtCustom.Text.Trim();
        if (raw.Length == 0)
        {
            if (Rb0.IsChecked != true && Rb3.IsChecked != true && Rb5.IsChecked != true
                && Rb10.IsChecked != true && Rb20.IsChecked != true)
            {
                _syncing = true;
                try { Rb0.IsChecked = true; UpdateCustomHighlight(false); Value = 0; }
                finally { _syncing = false; }
            }
            return;
        }
        if (int.TryParse(raw, out int v) && v >= 0)
        {
            _syncing = true;
            try
            {
                Rb0.IsChecked = Rb3.IsChecked = Rb5.IsChecked = Rb10.IsChecked = Rb20.IsChecked = false;
                UpdateCustomHighlight(v > 0);
                Value = v;
            }
            finally { _syncing = false; }
        }
    }
}
