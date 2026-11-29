namespace EfootballBot.Core.Bot;

/// <summary>
/// 后台停靠期间「这组捕获到底看不看得见屏外窗口」的判定。
///
/// 背景（2026-11-29 实机）：窗口移出屏幕后，只有进程内 WGC 还能拿到画面——窗口捕获走 DWM 合成，
/// 与窗口在不在屏幕上无关。其余链路都要求"屏幕上有这个窗口"：GDI PrintWindow 取不到屏外 D3D 内容；
/// 桌面复制（进程内 DXGI / 侧车 dxgi）拍的是整屏，屏外窗口根本不在画面里；侧车 WGC 依赖 DWM，
/// 窗口离屏后同样常拿不到新帧。现场表现是停靠后捕获连续全黑、挂机整夜空转。
///
/// 判据用"连续 N 帧全黑"而不是单帧：加载/切页会闪出真实黑屏（比赛过场、切场景），
/// 单帧就把窗口拉回屏幕会让用户莫名其妙。N=3 且每次观察间隔 ≥1s，约 3 秒。
/// </summary>
internal sealed class ParkedBlindWatch
{
    private readonly int _limit;
    private int _streak;

    public ParkedBlindWatch(int limit = 3) => _limit = Math.Max(1, limit);

    /// <summary>当前连续全黑帧数（0 = 上一帧有画面）。</summary>
    public int Streak => _streak;

    /// <summary>
    /// 喂一帧观察结果。返回 true = 连续 <c>limit</c> 帧全黑、判定这组捕获看不见屏外窗口
    /// （返回后计数归零，同一次停靠不会连发）。
    /// 未停靠 / 进程内 WGC / 这一帧有画面，都会把计数清零。
    /// </summary>
    public bool Observe(bool isParked, bool windowCaptureProvider, bool frameIsBlack)
    {
        if (!isParked || windowCaptureProvider || !frameIsBlack)
        {
            _streak = 0;
            return false;
        }
        if (++_streak < _limit) return false;
        _streak = 0;
        return true;
    }
}
