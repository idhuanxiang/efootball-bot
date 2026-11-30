using System.IO;
using System.Windows;
using System.Windows.Controls;
using EfootballBot.Core;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.System;

// ===========================================================================
// 首页「今日」看板（MainWindow.DailyStats.cs）：
//   · 数据源 DailyStatsStore（data\daily-stats.json，本地、不上传）；
//   · 运行中每秒随 UpdateStats 喂入统计快照，结束/关窗时落盘；
//   · 「回到上次模块」只负责跳转到该模块页，不自动开始（开始仍走原有确认流程）。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private DailyStatsStore? _daily;
    private string _homeStatsKey = "";

    private DailyStatsStore Daily => _daily ??= new DailyStatsStore(Path.Combine(AppPaths.DataDir, "daily-stats.json"));

    /// <summary>独立会话（换人测试 / 手动采样）不计入日汇总与「上次模块」。</summary>
    private static bool CountsForDaily(string mode)
        => !string.IsNullOrEmpty(mode)
           && mode != ModuleIds.IntlSwapTest && mode != ModuleIds.IntlManualSample;

    private void ObserveDailyStats(EfootballBot.Core.Bot.BotStats s)
    {
        try
        {
            // 独立会话（满级换人测试 / 手动采样）不计入今日汇总：它们同样会推进 StartedAt 与计时，
            // 若照常喂给 Observe，会把「今日运行时长」和场次一起算进来，与下面的口径注释相反。
            if (!string.IsNullOrEmpty(_activeMode) && !CountsForDaily(_activeMode)) return;
            Daily.Observe(DateTime.Now, s.StartedAt, s.MatchesDone, s.KeyMatches, s.PlayersMaxed, _activeMode);
            RefreshHomeStats();
        }
        catch (Exception ex) { AppendLog($"[汇总] 记录今日数据失败：{ex.Message}", LogLevel.Warn); }
    }

    private void EndDailySession()
    {
        try { Daily.EndSession(DateTime.Now); RefreshHomeStats(); }
        catch (Exception ex) { AppendLog($"[汇总] 保存今日数据失败：{ex.Message}", LogLevel.Warn); }
    }

    private static string FormatDur(double seconds)
    {
        int m = (int)(seconds / 60);
        return m < 60 ? $"{m}分" : $"{m / 60}时{m % 60:00}分";
    }

    /// <summary>刷新首页今日数字 + 近 7 天柱图 + 上次模块；内容没变不重建。</summary>
    private void RefreshHomeStats()
    {
        if (TxtTodayMatches is null) return;
        var today = DateTime.Now.Date;
        var d = Daily.GetDay(today);
        var week = Daily.GetRecent(today, 7);
        string last = Daily.LastMode;
        string key = $"{d.Matches}|{d.KeyMatches}|{d.PlayersMaxed}|{(int)(d.Seconds / 60)}|{string.Join(",", week.Select(w => w.Matches))}|{last}";
        if (key == _homeStatsKey) return;
        _homeStatsKey = key;

        TxtTodayMatches.Text = d.Matches.ToString();
        TxtTodayKey.Text = d.KeyMatches.ToString();
        TxtTodayMaxed.Text = d.PlayersMaxed.ToString();
        TxtTodayTime.Text = d.Seconds < 60 ? "0分" : FormatDur(d.Seconds);

        HomeWeekBars.Children.Clear();
        int max = Math.Max(1, week.Max(w => w.Matches));
        for (int i = 0; i < week.Length; i++)
        {
            var day = today.AddDays(i - (week.Length - 1));
            HomeWeekBars.Children.Add(new Border
            {
                Width = 10,
                Height = Math.Max(3, 34.0 * week[i].Matches / max),
                Margin = new Thickness(0, 0, i == week.Length - 1 ? 0 : 4, 0),
                CornerRadius = new CornerRadius(2),
                VerticalAlignment = VerticalAlignment.Bottom,
                Background = (System.Windows.Media.Brush)FindResource(i == week.Length - 1 ? "AccentGlow" : "AccentBorder"),
                ToolTip = $"{day:MM-dd}：{week[i].Matches} 场 · {FormatDur(week[i].Seconds)}",
            });
        }

        string? name = string.IsNullOrEmpty(last) ? null : BotModuleCatalog.Find(last)?.DisplayName;
        HomeLastRow.Visibility = name is null ? Visibility.Collapsed : Visibility.Visible;
        TxtHomeLast.Text = name is null ? "" : $"上次运行：{name}";
    }

    private void BtnHomeResume_Click(object sender, RoutedEventArgs e)
    {
        string last = Daily.LastMode;
        if (string.IsNullOrEmpty(last)) return;
        string tag = last == ModuleIds.IntlWeekly ? "Weekly"
                   : last == ModuleIds.IntlAiLadder ? "AiLadder"
                   : last is ModuleIds.IntlStudBuy or ModuleIds.IntlStudTrain ? "Stud"
                   : "League";
        OpenHomeTarget(tag);
    }
}
