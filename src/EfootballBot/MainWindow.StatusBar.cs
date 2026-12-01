using System.Windows;
using System.Windows.Input;
using System.Windows.Media;

// ===========================================================================
// 底部状态栏：环境四项（手柄驱动 / 后台捕获 / OCR / 游戏窗口）常驻显示，
// 不必切回首页或左栏就能看到；右侧显示作息调度（启用时：活跃时段 + 今日已挂机/每日上限）。
// 数据全部来自 HomeViewModel 与每日汇总、配置，本文件只负责显示，不做任何检测。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    private void RefreshStatusBar()
    {
        if (StatusBar is null) return;
        StatusBar.SbDotPad.Fill = _homeVm.PadOk ? BrushOk : BrushWarn;   // 缺驱动：开始挂机时自动安装，黄灯而非红灯
        StatusBar.SbDotCapture.Fill = _homeVm.CaptureOk ? BrushOk : BrushBad;
        StatusBar.SbDotOcr.Fill = _homeVm.OcrOk ? BrushOk : BrushBad;
        StatusBar.SbDotGame.Fill = _homeVm.GameFound ? BrushOk : BrushIdle;
        StatusBar.TxtStatusGame.Text = _homeVm.GameFound ? "游戏窗口" : "游戏窗口（未找到）";

        var sch = _cfg?.Schedule;
        if (sch is null || !sch.Enabled)
        {
            StatusBar.TxtStatusSchedule.Text = "作息调度：未启用";
            return;
        }
        string done = FormatDur(Daily.GetDay(DateTime.Now).Seconds);
        string cap = sch.DailyCapHours > 0 ? $" / {sch.DailyCapHours:0.#} 小时" : "（不限）";
        StatusBar.TxtStatusSchedule.Text = $"作息 {sch.StartTime}–{sch.EndTime} · 今日已挂机 {done}{cap}";
    }

    /// <summary>点击状态栏环境区：等同左栏「重新检测」。</summary>
    private void StatusBarEnv_Click(object sender, MouseButtonEventArgs e) => RunEnvChecks();
}
