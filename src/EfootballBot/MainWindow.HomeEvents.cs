using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using EfootballBot.Core;
using EfootballBot.Core.UI;
using EfootballBot.Shell;

// ===========================================================================
// 首页「最近事件」：从 GUI 日志里挑出里程碑行（成功/提醒/报错 + 少量关键流程），
// 保留最近 8 条，首页可见时即时刷新，离开首页时只记脏、回来再渲染。
// 只是日志的另一种视图，不新增任何事件总线，也不影响日志过滤与落盘。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private const int HomeEventLimit = 8;

    private readonly List<(string Time, string Text, LogLevel Lv)> _recentEvents = new();

    /// <summary>信息级里值得上首页的流程关键词（其余 Info 多为界面切换/机械流水，不进事件板）。</summary>
    private static readonly string[] HomeEventKeywords =
    {
        "满级", "换人", "弹窗", "连接", "实力评分", "开赛", "终场", "开始挂机", "已停止", "断开", "组别",
    };

    private void TrackRecentEvent(string displayMsg, LogLevel lv)
    {
        try
        {
            var m = LogPrefixRegex.Match(displayMsg);
            string time = m.Success ? m.Groups["t"].Value : DateTime.Now.ToString("HH:mm:ss");
            string text = m.Success ? m.Groups["rest"].Value.Trim() : displayMsg.Trim();
            if (text.Length == 0) return;

            bool notable = lv is LogLevel.Success or LogLevel.Warn or LogLevel.Error
                           || HomeEventKeywords.Any(k => text.Contains(k, StringComparison.Ordinal));
            if (!notable) return;

            _recentEvents.Insert(0, (time, text, lv));
            if (_recentEvents.Count > HomeEventLimit)
                _recentEvents.RemoveAt(_recentEvents.Count - 1);

            if (_currentNav == NavMode.Home) RefreshHomeEvents();
        }
        catch { /* 事件板失败不影响挂机 */ }
    }

    private void RefreshHomeEvents()
    {
        if (HomeEventList is null) return;
        HomeEventList.Children.Clear();

        if (_recentEvents.Count == 0)
        {
            HomeEventList.Children.Add(new TextBlock
            {
                Text = "暂无事件",
                Style = TryFindResource("CardSub") as Style,
            });
            return;
        }

        foreach (var (time, text, lv) in _recentEvents)
        {
            var row = new DockPanel { Margin = new Thickness(0, 0, 0, 8), LastChildFill = true };
            var tb = new TextBlock
            {
                Text = time,
                Width = 46,
                FontSize = Typography.Size11_5,
                VerticalAlignment = VerticalAlignment.Top,
                Foreground = (Brush)Application.Current.Resources["TextMuted"],
            };
            DockPanel.SetDock(tb, Dock.Left);
            var body = new TextBlock
            {
                Text = text,
                TextWrapping = TextWrapping.Wrap,
                FontSize = Typography.Size12,
                LineHeight = 17,
                VerticalAlignment = VerticalAlignment.Top,
                Foreground = lv switch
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
