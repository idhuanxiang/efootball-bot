using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media.Animation;
using EfootballBot.Core;
using EfootballBot.Core.Config;

// ===========================================================================
// 设置搜索与「仅看已修改」（MainWindow.SettingsSearch.cs）：
//   · 关键字搜索（空格分隔多词全命中）→ 列出命中卡片 → 点击切到对应二级页签、滚动并高亮闪烁。
//   · 「仅看已修改」对比当前 _cfg 与 new AppConfig() 默认值，列出已改动项并提供单项「恢复默认」。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private sealed record SettingsHit(string Title, string Section, string Tag, FrameworkElement Card);
    private sealed record ModifiedSetting(string Label, string Current, string Default, Action Reset);

    private void TxtSettingsSearch_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (!IsLoaded || SettingsSearchResults is null) return;
        RefreshSettingsSearchPanel();
    }

    private void ChkSettingsModifiedOnly_Changed(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || SettingsSearchResults is null) return;
        RefreshSettingsSearchPanel();
    }

    private void RefreshSettingsSearchPanel()
    {
        string q = TxtSettingsSearch.Text.Trim();
        TxtSettingsSearchHint.Visibility = TxtSettingsSearch.Text.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        bool modOnly = ChkSettingsModifiedOnly?.IsChecked == true;
        SettingsSearchResults.Children.Clear();

        if (modOnly)
        {
            SaveUiToConfig();
            var diffs = GetModifiedSettings().ToList();
            SettingsSearchResults.Visibility = Visibility.Visible;
            if (diffs.Count == 0)
            {
                SettingsSearchResults.Children.Add(new TextBlock
                {
                    Text = "当前所有常用设置均为默认值。",
                    FontSize = 12,
                    Foreground = (System.Windows.Media.Brush)FindResource("TextMuted"),
                });
                return;
            }
            foreach (var d in diffs)
            {
                var item = d;
                var row = new DockPanel { Margin = new Thickness(0, 0, 0, 4) };
                var resetBtn = new Button
                {
                    Content = "恢复默认",
                    Style = (Style)FindResource("LinkBtn"),
                    Margin = new Thickness(12, 0, 0, 0),
                };
                DockPanel.SetDock(resetBtn, Dock.Right);
                resetBtn.Click += (_, _) =>
                {
                    bool monitorWasEnabled = _cfg.Monitor.Enabled;
                    int monitorOldPort = _cfg.Monitor.Port;
                    string monitorOldToken = _cfg.Monitor.Token;

                    item.Reset();
                    LoadConfigToUi();
                    PersistConfigSafe("恢复默认");
                    ApplyLogCardVisibility();

                    bool monitorChanged = _cfg.Monitor.Enabled != monitorWasEnabled ||
                                          (_cfg.Monitor.Enabled && (_cfg.Monitor.Port != monitorOldPort || _cfg.Monitor.Token != monitorOldToken));
                    if (monitorChanged)
                    {
                        try { _monitor?.Dispose(); } catch { }
                        _monitor = null;
                        if (_cfg.Monitor.Enabled) StartMonitorIfEnabled();
                        else AppendLog("局域网监控页已关闭。", LogLevel.Info);
                    }
                    _ = _workerHost?.SendReloadConfigAsync();

                    RefreshSettingsSearchPanel();
                    AppendLog($"[设置] 已将「{item.Label}」恢复为默认值（{item.Default}）。", LogLevel.Info);
                };
                row.Children.Add(resetBtn);
                row.Children.Add(new TextBlock
                {
                    Text = $"{item.Label}：{item.Current}（默认：{item.Default}）",
                    FontSize = 12,
                    VerticalAlignment = VerticalAlignment.Center,
                    Foreground = (System.Windows.Media.Brush)FindResource("TextSecondary"),
                });
                SettingsSearchResults.Children.Add(row);
            }
            return;
        }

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

    private IEnumerable<ModifiedSetting> GetModifiedSettings()
    {
        var def = new AppConfig();
        static string OnOff(bool b) => b ? "开启" : "关闭";
        static string MotionModeName(MotionPreference m) => m switch
        {
            MotionPreference.ForceOn => "强制开启",
            MotionPreference.ForceOff => "强制关闭",
            _ => "跟随系统",
        };
        if (_cfg.BackgroundParking.Enabled != def.BackgroundParking.Enabled)
            yield return new("后台停靠", OnOff(_cfg.BackgroundParking.Enabled), OnOff(def.BackgroundParking.Enabled), () => _cfg.BackgroundParking.Enabled = def.BackgroundParking.Enabled);
        if (_cfg.Timing.HumanPacingEnabled != def.Timing.HumanPacingEnabled)
            yield return new("拟人节奏", OnOff(_cfg.Timing.HumanPacingEnabled), OnOff(def.Timing.HumanPacingEnabled), () => _cfg.Timing.HumanPacingEnabled = def.Timing.HumanPacingEnabled);
        if (_cfg.VirtualDisplayPark.Enabled != def.VirtualDisplayPark.Enabled)
            yield return new("虚拟显示器后台", OnOff(_cfg.VirtualDisplayPark.Enabled), OnOff(def.VirtualDisplayPark.Enabled), () => _cfg.VirtualDisplayPark.Enabled = def.VirtualDisplayPark.Enabled);
        if (_cfg.Schedule.Enabled != def.Schedule.Enabled)
            yield return new("作息调度", OnOff(_cfg.Schedule.Enabled), OnOff(def.Schedule.Enabled), () => _cfg.Schedule.Enabled = def.Schedule.Enabled);
        if (_cfg.CaptureMode != def.CaptureMode)
            yield return new("画面捕获方式", _cfg.CaptureMode.ToString(), def.CaptureMode.ToString(), () => _cfg.CaptureMode = def.CaptureMode);
        if (_cfg.VisionSidecar.Enabled != def.VisionSidecar.Enabled)
            yield return new("Rust 侧车捕获", OnOff(_cfg.VisionSidecar.Enabled), OnOff(def.VisionSidecar.Enabled), () => _cfg.VisionSidecar.Enabled = def.VisionSidecar.Enabled);
        if (_cfg.OcrEngine != def.OcrEngine)
            yield return new("OCR 识别引擎", _cfg.OcrEngine.ToString(), def.OcrEngine.ToString(), () => _cfg.OcrEngine = def.OcrEngine);
        if (_cfg.Appearance.MotionMode != def.Appearance.MotionMode)
            yield return new("页面切换动效", MotionModeName(_cfg.Appearance.MotionMode), MotionModeName(def.Appearance.MotionMode), () => _cfg.Appearance.MotionMode = def.Appearance.MotionMode);
        if (_cfg.Hotkey.Enabled != def.Hotkey.Enabled)
            yield return new("全局热键", OnOff(_cfg.Hotkey.Enabled), OnOff(def.Hotkey.Enabled), () => _cfg.Hotkey.Enabled = def.Hotkey.Enabled);
        if (_cfg.ShowRuntimeLog != def.ShowRuntimeLog)
            yield return new("右侧运行日志", OnOff(_cfg.ShowRuntimeLog), OnOff(def.ShowRuntimeLog), () => _cfg.ShowRuntimeLog = def.ShowRuntimeLog);
        if (_cfg.AutoCloseWhenDone != def.AutoCloseWhenDone)
            yield return new("完成后自动关机/退出", OnOff(_cfg.AutoCloseWhenDone), OnOff(def.AutoCloseWhenDone), () => _cfg.AutoCloseWhenDone = def.AutoCloseWhenDone);
        if (_cfg.Monitor.Enabled != def.Monitor.Enabled)
            yield return new("局域网监控页", OnOff(_cfg.Monitor.Enabled), OnOff(def.Monitor.Enabled), () => _cfg.Monitor.Enabled = def.Monitor.Enabled);
    }

    private IEnumerable<SettingsHit> FindSettingsHits(string[] terms)
    {
        var sections = new (Panel Tab, string Name, string? FixedTag)[]
        {
            (SetTabImportant, "重要设定", null),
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
        if (target.IsChecked == true) ApplySettingsSection(hit.Tag);
        else target.IsChecked = true;

        Dispatcher.BeginInvoke(() =>
        {
            hit.Card.BringIntoView();
            if (_cfg.Appearance.AnimationsEnabled)
                hit.Card.BeginAnimation(OpacityProperty,
                    new DoubleAnimation(0.35, 1.0, new Duration(TimeSpan.FromMilliseconds(700))));
        }, System.Windows.Threading.DispatcherPriority.Loaded);
    }
}
