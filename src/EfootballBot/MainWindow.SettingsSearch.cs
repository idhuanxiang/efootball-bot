using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media.Animation;
using EfootballBot.Core;

// ===========================================================================
// 设置搜索（MainWindow.SettingsSearch.cs）：
//   设置页内容是手写卡片（控件按名字绑到 Settings.cs），不改结构，只在其上加「搜索 → 跳转」：
//   输入关键字（空格分隔，须全部命中）→ 在 4 个设置分区的卡片文字里匹配 → 列出命中卡片 →
//   点击后切到对应二级页签、滚动到该卡片并闪一下。不隐藏任何卡片，因此不影响现有页签状态机。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private sealed record SettingsHit(string Title, string Section, string Tag, FrameworkElement Card);

    private void TxtSettingsSearch_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (!IsLoaded || SettingsSearchResults is null) return;
        string q = TxtSettingsSearch.Text.Trim();
        TxtSettingsSearchHint.Visibility = TxtSettingsSearch.Text.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        SettingsSearchResults.Children.Clear();
        if (q.Length == 0) { SettingsSearchResults.Visibility = Visibility.Collapsed; return; }

        var terms = q.Split(' ', StringSplitOptions.RemoveEmptyEntries);
        var hits = FindSettingsHits(terms).Take(8).ToList();
        SettingsSearchResults.Visibility = Visibility.Visible;
        if (hits.Count == 0)
        {
            SettingsSearchResults.Children.Add(new TextBlock
            {
                Text = "没有匹配的设置项，换个关键字试试（如：热键、OCR、节奏）",
                FontSize = 12,
                Foreground = (System.Windows.Media.Brush)FindResource("TextMuted"),
                Margin = new Thickness(2, 0, 0, 0),
            });
            return;
        }
        foreach (var h in hits)
        {
            var hit = h;
            var btn = new Button
            {
                Content = $"{hit.Title}　·　{hit.Section}",
                Style = (Style)FindResource("LinkBtn"),
                HorizontalAlignment = HorizontalAlignment.Left,
                Margin = new Thickness(0, 0, 0, 2),
            };
            btn.Click += (_, _) => GoToSettingsHit(hit);
            SettingsSearchResults.Children.Add(btn);
        }
    }

    private IEnumerable<SettingsHit> FindSettingsHits(string[] terms)
    {
        var sections = new (Panel Tab, string Name, string? FixedTag)[]
        {
            (SetTabImportant, "重要设定", null),   // 卡片自带 Imp1/2/3 标签
            (SetTabDisplay, "画面与性能", "RbSetDisplay"),
            (SetTabInput, "手柄与输入", "RbSetInput"),
            (SetTabDaily, "挂机与日志", "RbSetDaily"),
        };
        foreach (var (tab, name, fixedTag) in sections)
        {
            foreach (UIElement child in tab.Children)
            {
                if (child is not FrameworkElement card) continue;
                string text = CollectText(card);
                if (text.Length == 0) continue;
                if (!terms.All(t => text.Contains(t, StringComparison.OrdinalIgnoreCase))) continue;
                string tag = fixedTag ?? (card.Tag as string ?? "Imp1");
                string sec = tag switch { "Imp1" => "防检测", "Imp2" => "赛后活动任务", "Imp3" => "挂机节奏", _ => name };
                yield return new SettingsHit(CardTitle(card), sec, tag, card);
            }
        }
    }

    /// <summary>收集卡片内所有文字（走逻辑树，含折叠项）。</summary>
    private static string CollectText(DependencyObject root)
    {
        var sb = new StringBuilder();
        void Walk(DependencyObject d)
        {
            switch (d)
            {
                case TextBlock tb: sb.Append(tb.Text).Append(' '); break;
                case ContentControl { Content: string s }: sb.Append(s).Append(' '); break;
            }
            foreach (var c in LogicalTreeHelper.GetChildren(d))
                if (c is DependencyObject dc) Walk(dc);
        }
        Walk(root);
        return sb.ToString();
    }

    /// <summary>卡片标题：优先 H2 样式的标题，否则取第一段文字。</summary>
    private string CardTitle(DependencyObject card)
    {
        string? first = null;
        string? h2 = null;
        var h2Style = TryFindResource("H2") as Style;
        void Walk(DependencyObject d)
        {
            if (h2 is not null) return;
            if (d is TextBlock tb && !string.IsNullOrWhiteSpace(tb.Text))
            {
                first ??= tb.Text.Trim();
                if (h2Style is not null && ReferenceEquals(tb.Style, h2Style)) { h2 = tb.Text.Trim(); return; }
            }
            else if (d is ContentControl { Content: string s } && !string.IsNullOrWhiteSpace(s))
                first ??= s.Trim();
            foreach (var c in LogicalTreeHelper.GetChildren(d))
                if (c is DependencyObject dc) Walk(dc);
        }
        Walk(card);
        string t = h2 ?? first ?? "设置项";
        return t.Length > 28 ? t[..28] + "…" : t;
    }

    private void GoToSettingsHit(SettingsHit hit)
    {
        RadioButton? target = hit.Tag switch
        {
            "Imp1" => SubRbImp1,
            "Imp2" => SubRbImp2,
            "Imp3" => SubRbImp3,
            "RbSetDisplay" => SubRbSetDisplay,
            "RbSetInput" => SubRbSetInput,
            "RbSetDaily" => SubRbSetDaily,
            _ => null,
        };
        if (target is null) return;
        // 已选中时 Checked 不会再触发：直接按标签应用；否则置位让原有状态机接管
        if (target.IsChecked == true) ApplySettingsSection(hit.Tag);
        else target.IsChecked = true;

        // 等布局生效后再滚动并闪一下卡片
        Dispatcher.BeginInvoke(() =>
        {
            hit.Card.BringIntoView();
            hit.Card.BeginAnimation(OpacityProperty,
                new DoubleAnimation(0.35, 1.0, new Duration(TimeSpan.FromMilliseconds(700))));
        }, System.Windows.Threading.DispatcherPriority.Loaded);
    }
}
