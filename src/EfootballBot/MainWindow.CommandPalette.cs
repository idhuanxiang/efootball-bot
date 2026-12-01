using System.Windows;
using EfootballBot.Core;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.Tools;
using EfootballBot.Shell;
using EfootballBot.Views;

// ===========================================================================
// 命令面板接线（MainWindow.CommandPalette.cs）：
//   Ctrl+K 呼出，汇总导航页面、挂机模块、设置项与常用动作；
//   所有动作只调用既有方法（严禁在此写 Process.Start）。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private void OpenCommandPalette()
    {
        if (CommandPalette is null) return;
        if (CommandPalette.IsOpen)
        {
            CommandPalette.Close();
            return;
        }
        CommandPalette.Open(BuildCommandEntries());
    }

    private IReadOnlyList<CommandEntry> BuildCommandEntries()
    {
        var list = new List<CommandEntry>
        {
            new("首页（状态看板）", "页面", "home index dashboard", () => NavigateTo(NavMode.Home)),
            new("设置", "页面", "settings config", () => { _devMode = false; NavigateTo(NavMode.Settings); }),
            new("开发者选项", "页面", "dev tools sample", () => { _devMode = true; NavigateTo(NavMode.Settings); }),
            new("网络监测与加速", "页面", "network ping monitor", () => NavigateTo(NavMode.Network)),
            new("GitHub 访问加速", "页面", "github fastgithub", () => NavigateTo(NavMode.GitHub)),
            new("日志历史", "页面", "logs history", () => NavigateTo(NavMode.LogViewer)),
            new("自动更新", "页面", "update version", () => NavigateTo(NavMode.Update)),
            new("反馈与诊断报告", "页面", "feedback diag", () => NavigateTo(NavMode.Feedback)),
            new("关于", "页面", "about", () => NavigateTo(NavMode.About)),
            new("法律与隐私", "页面", "legal privacy", () => NavigateTo(NavMode.Legal)),
        };

        // 挂机模块（名称来自 BotModuleCatalog）
        foreach (var (id, tag) in new[]
        {
            (ModuleIds.IntlMyLeague, "League"),
            (ModuleIds.IntlWeekly, "Weekly"),
            (ModuleIds.IntlAiLadder, "AiLadder"),
            (ModuleIds.IntlStudBuy, "Stud"),
        })
        {
            string name = BotModuleCatalog.Find(id)?.DisplayName ?? id;
            string t = tag;
            list.Add(new CommandEntry(name, "挂机模块", id, () => OpenHomeTarget(t)));
        }

        // 设置卡片直达（复用设置搜索索引）
        foreach (var hit in FindSettingsHits(Array.Empty<string>()))
        {
            var h = hit;
            list.Add(new CommandEntry($"设置 › {h.Title}", h.Section, h.Section, () =>
            {
                _devMode = false;
                NavigateTo(NavMode.Settings);
                GoToSettingsHit(h);
            }));
        }

        // 常用动作
        list.Add(new CommandEntry("重新检测环境", "动作", "env check pad ocr", RunEnvChecks));
        list.Add(new CommandEntry("窗口防卡死（拉回游戏窗口）", "动作", "rescue window", () => _ = RunToolAsync(ToolIds.WindowRescue, ToolAction.RescueWindow)));
        list.Add(new CommandEntry("切换主题与外观", "动作", "theme glass fluent", () => ShowThemeOverlay(_cfg.Theme, _cfg.Appearance.World)));
        list.Add(new CommandEntry("展开 / 收起右侧实时栏", "动作", "drawer preview log", () =>
        {
            if (RightRail.Visibility == Visibility.Visible) BtnRightExpand_Click(this, new RoutedEventArgs());
            else BtnRightCollapse_Click(this, new RoutedEventArgs());
        }));

        return list;
    }
}
