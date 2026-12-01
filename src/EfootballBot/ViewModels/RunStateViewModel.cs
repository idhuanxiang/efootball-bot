using EfootballBot.Core.Bot;
using EfootballBot.Core.Bot.Modules;

namespace EfootballBot.ViewModels;

/// <summary>
/// 全局运行状态 ViewModel：唯一运行态数据源，供运行条、右栏统计与状态栏共用。
/// </summary>
public sealed class RunStateViewModel
{
    public bool IsRunning { get; private set; }
    public bool IsPaused { get; private set; }
    public bool IsStarting { get; private set; }
    public bool IsStopping { get; private set; }
    public string ActiveMode { get; private set; } = "";
    public string ModeDisplayName { get; private set; } = "—";
    public int MatchesDone { get; private set; }
    public int KeyMatches { get; private set; }
    public int PlayersMaxed { get; private set; }
    public string ElapsedText { get; private set; } = "";
    public string DivisionText { get; private set; } = "—";
    public string RatingText { get; private set; } = "—";
    public string LastError { get; private set; } = "";
    public string PerfNote { get; private set; } = "";

    public bool IsVisible => IsRunning || IsStarting || IsStopping;

    public string StateText => IsStopping ? "停止中…"
                             : IsStarting ? "启动中…"
                             : IsPaused ? "已暂停"
                             : IsRunning ? "运行中"
                             : "就绪";

    public string DotKey => (IsStopping || IsStarting || IsPaused) ? "Warning"
                          : IsRunning ? "Success"
                          : "ModuleDot";

    public void UpdateLifecycle(bool running, bool paused, bool starting, bool stopping, string activeMode)
    {
        IsRunning = running;
        IsPaused = paused;
        IsStarting = starting;
        IsStopping = stopping;
        ActiveMode = activeMode ?? "";
        ModeDisplayName = string.IsNullOrEmpty(ActiveMode)
            ? "—"
            : (BotModuleCatalog.Find(ActiveMode)?.DisplayName ?? ActiveMode);
    }

    public void UpdateStats(BotStats? s, DateTime now)
    {
        if (s is null) return;
        if (!string.IsNullOrEmpty(s.ActiveMode))
        {
            ActiveMode = s.ActiveMode;
            ModeDisplayName = BotModuleCatalog.Find(ActiveMode)?.DisplayName ?? ActiveMode;
        }
        MatchesDone = s.MatchesDone;
        KeyMatches = s.KeyMatches;
        PlayersMaxed = s.PlayersMaxed;
        ElapsedText = s.StartedAt is { } st ? (now - st).ToString(@"hh\:mm\:ss") : "";
        DivisionText = s.AiLadderDivision is >= 1 and <= 10 ? s.AiLadderDivision.ToString() : "—";
        RatingText = s.AiLadderRating > 0 ? s.AiLadderRating.ToString() : "—";
        LastError = s.LastError ?? "";
        PerfNote = s.PerfNote ?? "";
    }

    public void Reset()
    {
        IsRunning = IsPaused = IsStarting = IsStopping = false;
        ActiveMode = "";
        ModeDisplayName = "—";
        MatchesDone = KeyMatches = PlayersMaxed = 0;
        ElapsedText = "";
        DivisionText = RatingText = "—";
        LastError = PerfNote = "";
    }
}
