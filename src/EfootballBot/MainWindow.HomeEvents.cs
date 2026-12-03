using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using EfootballBot.Core;
using EfootballBot.Core.UI;
using EfootballBot.Shell;
using EfootballBot.ViewModels;

// ===========================================================================
// 首页「最近事件」：从 GUI 日志里挑出里程碑行（成功/提醒/报错 + 少量关键流程），
// 保留最近 8 条，首页可见时即时刷新，离开首页时只记脏、回来再渲染。
// 只是日志的另一种视图，不新增任何事件总线，也不影响日志过滤与落盘。
// 状态与筛选口径在 ViewModels/HomeViewModel.cs。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private readonly HomeViewModel _homeVm = new();

    private void TrackRecentEvent(string displayMsg, LogLevel lv)
    {
        try
        {
            var m = LogPrefixRegex.Match(displayMsg);
            string time = m.Success ? m.Groups["t"].Value : DateTime.Now.ToString("HH:mm:ss");
            string text = m.Success ? m.Groups["rest"].Value.Trim() : displayMsg.Trim();
            if (text.Length == 0) return;

            if (!HomeViewModel.IsNotable(text, lv)) return;

            _homeVm.AddEvent(time, text, lv);
            if (_currentNav == NavMode.Home) RefreshHomeEvents();
        }
        catch { /* 事件板失败不影响挂机 */ }
    }

    private HomeEvent[]? _lastRenderedHomeEvents;

    private void RefreshHomeEvents()
    {
        if (HomeEventList is null) return;
        // 未变不重建：每次进首页 OnEnter 都会调一次（切页淡入窗口内）；事件没变时
        // 重建 8 行 DockPanel + TextBlock 纯属白耗 UI 线程。HomeEvent 是 record，
        // SequenceEqual 按值比对，新增/淘汰旧事件都会命中变化。
        if (_lastRenderedHomeEvents is not null && _lastRenderedHomeEvents.SequenceEqual(_homeVm.Events)) return;
        _lastRenderedHomeEvents = _homeVm.Events.ToArray();
        HomeEventList.Children.Clear();

        if (_homeVm.Events.Count == 0)
        {
            HomeEventList.Children.Add(new TextBlock
            {
                Text = "暂无事件",
                Style = TryFindResource("CardSub") as Style,
            });
            return;
        }

        foreach (var ev in _homeVm.Events)
        {
            var row = new DockPanel { Margin = new Thickness(0, 0, 0, 8), LastChildFill = true };
            var tb = new TextBlock
            {
                Text = ev.Time,
                Width = 46,
                FontSize = Typography.Size11_5,
                VerticalAlignment = VerticalAlignment.Top,
                Foreground = ResourceBrush("TextMuted", Brushes.Gray),
            };
            DockPanel.SetDock(tb, Dock.Left);
            var body = new TextBlock
            {
                Text = ev.Text,
                TextWrapping = TextWrapping.Wrap,
                FontSize = Typography.Size12,
                LineHeight = 17,
                VerticalAlignment = VerticalAlignment.Top,
                Foreground = ev.Level switch
                {
                    LogLevel.Success => BrushOk,
                    LogLevel.Warn => BrushWarn,
                    LogLevel.Error => BrushBad,
                    _ => BrushLogInfo,
                },
            };
            row.Children.Add(tb);
            row.Children.Add(body);
            HomeEventList.Children.Add(row);
        }
    }
}
