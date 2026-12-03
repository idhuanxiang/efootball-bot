using EfootballBot.Core;

namespace EfootballBot.ViewModels;

/// <summary>首页「最近事件」的一行。</summary>
public sealed record HomeEvent(string Time, string Text, LogLevel Level);

/// <summary>
/// 首页的 ViewModel：就绪检查四项状态 + 最近事件列表。
/// 页面/宿主只负责把状态画成颜色与文字，判定口径集中在这里。
/// </summary>
public sealed class HomeViewModel
{
    public const int EventLimit = 8;

    /// <summary>信息级里值得上首页的流程关键词（其余 Info 多为界面切换/机械流水）。</summary>
    private static readonly string[] EventKeywords =
    {
        "满级", "换人", "连接", "实力评分", "开赛", "终场", "开始挂机", "已停止", "断开", "组别",
    };

    private readonly List<HomeEvent> _events = new();

    public IReadOnlyList<HomeEvent> Events => _events;

    public bool PadOk { get; set; } = true;
    public bool CaptureOk { get; set; } = true;
    public bool OcrOk { get; set; } = true;
    public bool GameFound { get; set; }

    /// <summary>这条日志是否值得进首页事件板（成功/提醒/报错，或命中流程关键词）。</summary>
    public static bool IsNotable(string text, LogLevel level)
        => level is LogLevel.Success or LogLevel.Warn or LogLevel.Error
           || EventKeywords.Any(k => text.Contains(k, StringComparison.Ordinal));

    public void AddEvent(string time, string text, LogLevel level)
    {
        if (_events.Count > 0 && string.Equals(_events[0].Text, text, StringComparison.Ordinal)) return;
        _events.Insert(0, new HomeEvent(time, text, level));
        if (_events.Count > EventLimit) _events.RemoveAt(_events.Count - 1);
    }

    /// <summary>就绪结论：是否全部就绪、是否硬故障（捕获/OCR）、问题汇总文案。</summary>
    public (bool AllOk, bool Hard, string Message) Readiness()
    {
        var problems = new List<string>();
        if (!CaptureOk) problems.Add("后台捕获不可用");
        if (!OcrOk) problems.Add("OCR 不可用");
        if (!PadOk) problems.Add("ViGEmBus 驱动未安装（开始时自动安装）");
        if (!GameFound) problems.Add("未找到 eFootball 窗口，请先启动游戏");

        bool allOk = problems.Count == 0;
        bool hard = !CaptureOk || !OcrOk;
        return (allOk, hard, allOk ? "环境就绪，可以开始挂机。" : string.Join(" · ", problems));
    }
}
