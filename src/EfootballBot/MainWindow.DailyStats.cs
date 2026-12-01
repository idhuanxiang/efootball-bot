using System.IO;
using System.Windows;
using System.Windows.Controls;
using EfootballBot.Core;
using EfootballBot.Core.Bot;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.System;
using EfootballBot.Core.Tools;
using EfootballBot.Shell;

// ===========================================================================
// 首页「今日」看板 + 快速开始（MainWindow.DailyStats.cs）：
//   · 数据源 DailyStatsStore（data\daily-stats.json，本地、不上传）；
//   · 运行中每秒随 UpdateStats 喂入统计快照，结束/关窗时落盘；
//   · 「继续上次配置 / 切换模块 / 赛前设置」只做跳转，不绕过任何既有启停守卫。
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

    private void ObserveDailyStats(BotStats s)
    {
        try
        {
            // 独立会话（满级换人测试 / 手动采样）不计入今日汇总：它们同样会推进 StartedAt 与计时，
            // 若照常喂给 Observe，会把「今日运行时长」和场次一起算进来，与口径相反。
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
        return m < 60 ? $"{m}分" : $"{m / 60}h{m % 60:00}m";
    }

    /// <summary>刷新首页四格今日数字 + 近 7 天柱图 + 「上次模块」；内容没变不重建。</summary>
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
        TxtTodayTime.Text = FormatDur(d.Seconds);

        double cap = _cfg.Schedule.DailyCapHours;
        TxtTodayTimeLabel.Text = cap > 0 ? $"运行 / 上限 {cap:0.#}h" : "运行时长";

        HomeWeekBars.Children.Clear();
        int max = Math.Max(1, week.Max(w => w.Matches));
        for (int i = 0; i < week.Length; i++)
        {
            var day = today.AddDays(i - (week.Length - 1));
            HomeWeekBars.Children.Add(new Border
            {
                Width = 16,
                Height = Math.Max(3, 38.0 * week[i].Matches / max),
                Margin = new Thickness(0, 0, i == week.Length - 1 ? 0 : 8, 0),
                CornerRadius = new CornerRadius(3),
                VerticalAlignment = VerticalAlignment.Bottom,
                Background = (System.Windows.Media.Brush)FindResource(i == week.Length - 1 ? "AccentGlow" : "AccentBorder"),
                ToolTip = $"{day:MM-dd}：{week[i].Matches} 场 · {FormatDur(week[i].Seconds)}",
            });
        }

        string? name = string.IsNullOrEmpty(last) ? null : BotModuleCatalog.Find(last)?.DisplayName;
        TxtHomeLast.Text = name is null ? "上次：暂无记录，先选一个模块开始" : $"上次：{name}";
        RefreshStatusBar(); // 状态栏的「今日已挂机」随汇总刷新
    }

    /// <summary>模块 id → 首页磁贴 Tag（与 BtnHomeTile_Click 的分支保持一致）。</summary>
    private static string HomeTagForMode(string mode) => mode switch
    {
        ModuleIds.IntlWeekly => "Weekly",
        ModuleIds.IntlAiLadder => "AiLadder",
        ModuleIds.IntlStudBuy or ModuleIds.IntlStudTrain => "Stud",
        _ => "League",
    };

    private void BtnHomeContinue_Click(object sender, RoutedEventArgs e)
    {
        string last = Daily.LastMode;
        OpenHomeTarget(string.IsNullOrEmpty(last) ? "League" : HomeTagForMode(last));
    }

    private void BtnHomeSwitch_Click(object sender, RoutedEventArgs e)
    {
        RbIntl.IsChecked = true;
        NavigateTo(NavMode.Game);
        SyncSubTabs();
    }

    private void BtnHomePreMatch_Click(object sender, RoutedEventArgs e)
    {
        RbIntl.IsChecked = true;
        NavigateTo(NavMode.Game);
        RbPreMatch.IsChecked = true;
        SyncSubTabs();
    }

    private async void BtnHomeLaunchGame_Click(object sender, RoutedEventArgs e)
        => await RunToolAsync(ToolIds.PreMatch, ToolAction.LaunchGame, null);
}
