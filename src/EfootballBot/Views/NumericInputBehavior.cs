using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Shapes;
using System.Windows.Threading;
using EfootballBot.Core.UI;

namespace EfootballBot.Views;

/// <summary>
/// 整数输入框行为：仅允许输入 0-9 数字，拦截非法字符输入/粘贴并在输入框上方弹出非阻塞提示「仅支持输入数字」。
/// </summary>
public static class NumericInputBehavior
{
    public static readonly DependencyProperty DigitsOnlyProperty = DependencyProperty.RegisterAttached(
        "DigitsOnly",
        typeof(bool),
        typeof(NumericInputBehavior),
        new PropertyMetadata(false, OnDigitsOnlyChanged));

    public static bool GetDigitsOnly(DependencyObject obj) => (bool)obj.GetValue(DigitsOnlyProperty);
    public static void SetDigitsOnly(DependencyObject obj, bool value) => obj.SetValue(DigitsOnlyProperty, value);

    private static Popup? _hintPopup;
    private static DispatcherTimer? _hintTimer;
    private static bool _sanitizing;

    internal static bool IsAllDigits(string? input)
    {
        if (string.IsNullOrEmpty(input)) return true;
        foreach (char c in input)
        {
            if (c is < '0' or > '9') return false;
        }
        return true;
    }

    internal static string FilterDigits(string? input)
    {
        if (string.IsNullOrEmpty(input)) return "";
        var chars = new char[input.Length];
        int len = 0;
        foreach (char c in input)
        {
            if (c is >= '0' and <= '9') chars[len++] = c;
        }
        return new string(chars, 0, len);
    }

    private static void OnDigitsOnlyChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not TextBox tb) return;
        bool enable = e.NewValue is true;

        tb.PreviewTextInput -= OnPreviewTextInput;
        tb.PreviewKeyDown -= OnPreviewKeyDown;
        tb.TextChanged -= OnTextChanged;
        tb.LostKeyboardFocus -= OnCloseTrigger;
        tb.Unloaded -= OnCloseTrigger;
        DataObject.RemovePastingHandler(tb, OnPaste);

        if (!enable) return;

        InputMethod.SetIsInputMethodEnabled(tb, false);
        tb.PreviewTextInput += OnPreviewTextInput;
        tb.PreviewKeyDown += OnPreviewKeyDown;
        tb.TextChanged += OnTextChanged;
        tb.LostKeyboardFocus += OnCloseTrigger;
        tb.Unloaded += OnCloseTrigger;
        DataObject.AddPastingHandler(tb, OnPaste);
    }

    private static void OnPreviewTextInput(object sender, TextCompositionEventArgs e)
    {
        if (sender is not TextBox tb) return;
        if (string.IsNullOrEmpty(e.Text) || !IsAllDigits(e.Text))
        {
            e.Handled = true;
            ShowHint(tb);
        }
    }

    private static void OnPreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (sender is not TextBox tb) return;
        if (e.Key == Key.Space)
        {
            e.Handled = true;
            ShowHint(tb);
        }
    }

    private static void OnPaste(object sender, DataObjectPastingEventArgs e)
    {
        if (sender is not TextBox tb) return;
        if (e.DataObject.GetDataPresent(DataFormats.UnicodeText) &&
            e.DataObject.GetData(DataFormats.UnicodeText) is string text)
        {
            if (!IsAllDigits(text))
            {
                e.CancelCommand();
                ShowHint(tb);
            }
            return;
        }
        e.CancelCommand();
        ShowHint(tb);
    }

    private static void OnTextChanged(object sender, TextChangedEventArgs e)
    {
        if (_sanitizing || sender is not TextBox tb) return;
        if (IsAllDigits(tb.Text)) return;

        _sanitizing = true;
        try
        {
            int caret = tb.CaretIndex;
            string filtered = FilterDigits(tb.Text);
            tb.Text = filtered;
            tb.CaretIndex = Math.Min(caret, filtered.Length);
        }
        finally
        {
            _sanitizing = false;
        }
        ShowHint(tb);
    }

    private static void OnCloseTrigger(object sender, RoutedEventArgs e)
    {
        if (_hintPopup is { IsOpen: true } && ReferenceEquals(_hintPopup.PlacementTarget, sender))
        {
            _hintPopup.IsOpen = false;
            _hintTimer?.Stop();
        }
    }

    private static void ShowHint(TextBox target)
    {
        if (!target.IsLoaded || !target.IsVisible) return;

        if (_hintPopup is null)
        {
            var dot = new Ellipse { Width = 6, Height = 6, Margin = new Thickness(0, 0, 6, 0) };
            dot.SetResourceReference(Shape.FillProperty, "Danger");

            var label = new TextBlock
            {
                Text = "仅支持输入数字",
                FontSize = Typography.Size11_5,
                FontWeight = FontWeights.SemiBold,
                VerticalAlignment = VerticalAlignment.Center
            };
            label.SetResourceReference(TextBlock.ForegroundProperty, "DangerText");

            var row = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            row.Children.Add(dot);
            row.Children.Add(label);

            var card = new Border
            {
                CornerRadius = new CornerRadius(8),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(10, 6, 10, 6),
                Child = row
            };
            card.SetResourceReference(Border.BackgroundProperty, "DangerSoft");
            card.SetResourceReference(Border.BorderBrushProperty, "DangerBorder");

            _hintPopup = new Popup
            {
                AllowsTransparency = true,
                StaysOpen = false,
                Focusable = false,
                Placement = PlacementMode.Top,
                VerticalOffset = -6,
                Child = card
            };
        }

        _hintPopup.PlacementTarget = target;
        _hintPopup.IsOpen = false;
        _hintPopup.IsOpen = true;

        _hintTimer ??= new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(1800) };
        _hintTimer.Tick -= OnHintTimerTick;
        _hintTimer.Tick += OnHintTimerTick;
        _hintTimer.Stop();
        _hintTimer.Start();
    }

    private static void OnHintTimerTick(object? sender, EventArgs e)
    {
        _hintTimer?.Stop();
        if (_hintPopup is not null) _hintPopup.IsOpen = false;
    }
}
