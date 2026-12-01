using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using EfootballBot.Core;
using EfootballBot.Core.Bot.Modules;

// ===========================================================================
// 全局运行条（RunBar）：胶囊形，嵌在顶栏中部空白处；挂机运行期间出现，任何页面都能看到状态并控制。
//   · 只做「显示 + 转发」：暂停/停止/切换全部复用各模块页已有的按钮处理流程
//     （TogglePauseAsync / 当前开始按钮的 Click / 目标模块开始按钮的 Click），
//     不新增第二套启停状态机，避免和 _starting/_stopping 守卫冲突。
//   · 「切换模式」＝直接切，不弹确认：与模块页上的「切换」按钮行为一致
//     （ToggleScenarioAsync 内部会先停掉当前模式再启动目标模式）。
//   · 架构锁：不写模块 id 字面量，名称一律来自 BotModuleCatalog。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    /// <summary>刷新运行条：随 RefreshRunButtons / UpdateStats 调用，幂等。</summary>
    private void RefreshRunBar()
    {
        if (RunBar is null) return;

        bool running = _workerHost is { ScenarioRunning: true };
        bool busy = _starting || _stopping || _manualStopBusy;
        bool visible = running || _starting || _stopping;
        RunBar.Visibility = visible ? Visibility.Visible : Visibility.Collapsed;
        if (!visible) return;

        // 状态文字 + 状态点颜色
        string state;
        string dotKey;
        if (_stopping) { state = "停止中…"; dotKey = "Warning"; }
        else if (_starting) { state = "启动中…"; dotKey = "Warning"; }
        else if (_paused) { state = "已暂停"; dotKey = "Warning"; }
        else { state = "运行中"; dotKey = "Success"; }
        TxtRunBarState.Text = state;
        RunBarDot.Fill = (Brush)FindResource(dotKey);

        // 当前模式名（来自注册表；种马两个子模式共用一枚开始按钮，名称由注册表给出）
        string modeName = string.IsNullOrEmpty(_activeMode)
            ? "—"
            : (BotModuleCatalog.Find(_activeMode)?.DisplayName ?? _activeMode);
        TxtRunBarMode.Text = modeName;

        // 已完成场次 / 运行时长：读 Worker 回报的统计快照
        var s = _workerHost?.LastStats;
        TxtRunBarMatches.Text = s is null ? "" : $"{s.MatchesDone} 场";
        TxtRunBarElapsed.Text = s?.StartedAt is { } st ? (DateTime.Now - st).ToString(@"hh\:mm\:ss") : "";

        // 暂停/继续、停止、切换：与 RefreshRunButtons 的口径一致
        bool orphan = running && _activeStartBtn is null;
        BtnRunBarPause.Content = _paused ? "▶" : "⏸";
        BtnRunBarPause.ToolTip = _paused ? "继续挂机" : "暂停挂机";
        BtnRunBarPause.IsEnabled = !busy && running;
        BtnRunBarStop.IsEnabled = !busy && running;
        BtnRunBarSwitch.IsEnabled = !busy && running && !orphan && GetSwitchTargets().Any();
    }

    /// <summary>可切换的目标模块：能切换、且不是当前正在运行的那个。</summary>
    private IEnumerable<ModuleRun> GetSwitchTargets()
        => _moduleRuns.Where(m => m.CanSwitch && m.Start != _activeStartBtn);

    private string ModuleTitle(ModuleRun m)
        => m.Start == BtnStartStud
            ? "种马培训"                                   // 购买/培训由种马页当前子页签决定
            : (BotModuleCatalog.Find(m.Mode)?.DisplayName ?? m.Mode);

    private void BtnRunBarSwitch_Click(object sender, RoutedEventArgs e)
    {
        if (_starting || _stopping || _manualStopBusy) return;
        var menu = new ContextMenu { PlacementTarget = BtnRunBarSwitch, Placement = PlacementMode.Bottom };
        foreach (var m in GetSwitchTargets())
        {
            var run = m;
            var item = new MenuItem { Header = ModuleTitle(run) };
            item.Click += (_, _) =>
            {
                // 与模块页「切换」按钮完全同一条路径：点目标开始按钮 → ToggleScenarioAsync 先停后启
                AppendLog($"[运行条] 切换模式 → {ModuleTitle(run)}", LogLevel.Info);
                run.Start.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            };
            menu.Items.Add(item);
        }
        if (menu.Items.Count == 0) return;
        menu.IsOpen = true;
    }

    private async void BtnRunBarPause_Click(object sender, RoutedEventArgs e)
    {
        if (_starting || _stopping || _manualStopBusy) return;
        try { await TogglePauseAsync(); }
        catch (Exception ex) { AppendLogError($"[运行条] 暂停/继续失败：{ex.Message}", ex); }
    }

    private async void BtnRunBarStop_Click(object sender, RoutedEventArgs e)
    {
        if (_starting || _stopping || _manualStopBusy) return;
        try
        {
            if (_activeStartBtn is { } btn)
                btn.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent)); // 当前开始按钮=「一键结束」
            else
                await StopScenarioAsync();                                   // 状态不一致时的自愈出口
        }
        catch (Exception ex) { AppendLogError($"[运行条] 停止失败：{ex.Message}", ex); }
    }
}
