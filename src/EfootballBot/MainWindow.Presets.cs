using System.IO;
using System.Windows;
using System.Windows.Controls;
using EfootballBot.Core;
using EfootballBot.Core.Bot.Modules;
using EfootballBot.Core.Config;
using EfootballBot.Core.System;

// ===========================================================================
// 模块预设栏（MainWindow.Presets.cs）：
//   在「我的联赛 / 周活动 / AI 天梯」页头提供预设下拉 + 保存 + 删除，
//   落盘 data\presets.json；切换预设后立即回填 UI 并保存配置。
//   架构锁：模块 id 一律用 ModuleIds.* 常量。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private ModulePresetStore? _presetStore;
    private bool _suppressPresetSelect;

    private ModulePresetStore Presets => _presetStore ??= new ModulePresetStore(Path.Combine(AppPaths.DataDir, "presets.json"));

    private void RefreshAllPresetCombos()
    {
        RefreshPresetCombo(CmbPresetMyLeague, ModuleIds.IntlMyLeague);
        RefreshPresetCombo(CmbPresetWeekly, ModuleIds.IntlWeekly);
        RefreshPresetCombo(CmbPresetAiLadder, ModuleIds.IntlAiLadder);
    }

    private void RefreshPresetCombo(ComboBox? cmb, string moduleId)
    {
        if (cmb is null) return;
        _suppressPresetSelect = true;
        try
        {
            string? cur = cmb.SelectedItem as string;
            cmb.Items.Clear();
            foreach (var name in Presets.ListNames(moduleId))
                cmb.Items.Add(name);
            if (cur is not null && cmb.Items.Contains(cur))
                cmb.SelectedItem = cur;
        }
        finally { _suppressPresetSelect = false; }
    }

    private void CmbPreset_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_suppressPresetSelect || !IsLoaded) return;
        if (sender is not ComboBox { SelectedItem: string name } cmb) return;
        string? moduleId = cmb == CmbPresetMyLeague ? ModuleIds.IntlMyLeague
                         : cmb == CmbPresetWeekly ? ModuleIds.IntlWeekly
                         : cmb == CmbPresetAiLadder ? ModuleIds.IntlAiLadder
                         : null;
        if (moduleId is null) return;

        bool applied = false;
        if (moduleId == ModuleIds.IntlMyLeague && Presets.Load<MyLeagueConfig>(moduleId, name) is { } ml)
        {
            _cfg.MyLeague = ml; applied = true;
        }
        else if (moduleId == ModuleIds.IntlWeekly && Presets.Load<WeeklyConfig>(moduleId, name) is { } wk)
        {
            _cfg.Weekly = wk; applied = true;
        }
        else if (moduleId == ModuleIds.IntlAiLadder && Presets.Load<AiLadderConfig>(moduleId, name) is { } ai)
        {
            _cfg.AiLadder = ai; applied = true;
        }
        if (!applied) return;
        LoadConfigToUi();
        SaveUiToConfig();
        AppendLog($"[预设] 已应用「{name}」", LogLevel.Info);
    }

    private void BtnSavePreset_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement { Tag: string kind }) return;
        string? moduleId = kind switch
        {
            "League" => ModuleIds.IntlMyLeague,
            "Weekly" => ModuleIds.IntlWeekly,
            "AiLadder" => ModuleIds.IntlAiLadder,
            _ => null,
        };
        if (moduleId is null) return;

        string? name = NotePromptWindow.Ask(this, "输入预设名称（同名将覆盖已有预设，例如：夜间长挂 / 只刷关键）：");
        if (string.IsNullOrWhiteSpace(name)) return;

        SaveUiToConfig();
        if (moduleId == ModuleIds.IntlMyLeague) Presets.Save(moduleId, name, _cfg.MyLeague);
        else if (moduleId == ModuleIds.IntlWeekly) Presets.Save(moduleId, name, _cfg.Weekly);
        else if (moduleId == ModuleIds.IntlAiLadder) Presets.Save(moduleId, name, _cfg.AiLadder);

        RefreshAllPresetCombos();
        var cmb = moduleId == ModuleIds.IntlMyLeague ? CmbPresetMyLeague
                : moduleId == ModuleIds.IntlWeekly ? CmbPresetWeekly
                : CmbPresetAiLadder;
        _suppressPresetSelect = true;
        try { cmb.SelectedItem = name.Trim(); }
        finally { _suppressPresetSelect = false; }
        AppendLog($"[预设] 已保存「{name.Trim()}」", LogLevel.Success);
    }

    private void BtnDeletePreset_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement { Tag: string kind }) return;
        var (moduleId, cmb) = kind switch
        {
            "League" => (ModuleIds.IntlMyLeague, CmbPresetMyLeague),
            "Weekly" => (ModuleIds.IntlWeekly, CmbPresetWeekly),
            "AiLadder" => (ModuleIds.IntlAiLadder, CmbPresetAiLadder),
            _ => (null, null),
        };
        if (moduleId is null || cmb?.SelectedItem is not string name) return;
        if (Presets.Delete(moduleId, name))
        {
            RefreshAllPresetCombos();
            AppendLog($"[预设] 已删除「{name}」", LogLevel.Info);
        }
    }
}
