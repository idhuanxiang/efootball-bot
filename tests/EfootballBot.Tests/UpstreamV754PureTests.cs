using EfootballBot.Core.Bot.Match;
using EfootballBot.Core.Bot.Scenarios.Stud;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Vision;
using EfootballBot.Core.Vision.Yolo;
using Xunit;

namespace EfootballBot.Tests;

// 上游纯逻辑与合成帧回归测试（不依赖外部 .png 实机帧）：
// 共享决策层的快通道/水印页/掉线弹窗/磁贴定位/种马计数等纯函数行为。
public class UpstreamV754PureTests
{
    private static OcrWord W(string text, double cx, double cy)
        => new(text, cx - 0.05, cy - 0.015, 0.1, 0.03);

    private static OcrResult Ocr(params OcrWord[] words) => new(words, 1280, 720);

    private static FrameData Frame(int w, int h,
        params (double X0, double Y0, double X1, double Y1)[] whites)
    {
        var bgra = new byte[w * h * 4];
        for (int i = 0; i < bgra.Length; i += 4)
        {
            bgra[i] = 24;
            bgra[i + 1] = 24;
            bgra[i + 2] = 28;
            bgra[i + 3] = 255;
        }
        foreach (var (x0, y0, x1, y1) in whites)
            for (int y = (int)(h * y0); y < (int)(h * y1); y++)
                for (int x = (int)(w * x0); x < (int)(w * x1); x++)
                {
                    int i = (y * w + x) * 4;
                    bgra[i] = 250;
                    bgra[i + 1] = 250;
                    bgra[i + 2] = 253;
                }
        return new FrameData(bgra, w, h, 0);
    }

    [Fact]
    public void PopupBrain_TruncatedBgra_DoesNotThrow()
    {
        var truncated = new FrameData(new byte[16], 1280, 720, 0);
        Assert.False(PopupBrain.IsReconnectDialog(truncated, OcrResult.Empty));
        var ocr = Ocr(W("取消", 0.50, 0.54), W("重试", 0.50, 0.64));
        var action = PopupBrain.DecideReconnect(truncated, ocr, out _);
        Assert.Equal(PopupAction.DownThenConfirm, action);
    }

    [Fact]
    public void MatchBrain_HasLiveMatchHud_FullWidthDigits_DoesNotThrow()
    {
        var ocr = Ocr(W("３８２８", 0.27, 0.055), W("FRA", 0.06, 0.055), W("ALB", 0.20, 0.055));
        Assert.False(MatchBrain.HasLiveMatchHud(ocr));
    }

    [Fact]
    public void MatchBrain_QuickAdvance_DoesNotTriggerOnNonMatchUnknownOrWatermark()
    {
        var menuUnknown = Ocr(W("继续", 0.50, 0.60));
        var a1 = MatchBrain.Decide(MatchScreen.Unknown, menuUnknown, 0, inMatchRecently: false);
        Assert.DoesNotContain("立刻点", a1.Target);

        var watermark = Ocr(W("实况足球", 0.50, 0.50), W("11.1.0.1", 0.50, 0.55));
        // 即使右下角有蓝色像素，水印加载页也不得走快通道
        var blueCorner = Frame(1280, 720);
        for (int y = (int)(720 * 0.86); y < (int)(720 * 0.96); y++)
            for (int x = (int)(1280 * 0.74); x < (int)(1280 * 0.98); x++)
            {
                int i = (y * 1280 + x) * 4;
                blueCorner.Bgra[i] = 240; blueCorner.Bgra[i + 1] = 80; blueCorner.Bgra[i + 2] = 20;
            }
        var a2 = MatchBrain.Decide(MatchScreen.Unknown, watermark, 0, inMatchRecently: true, blueCorner);
        Assert.DoesNotContain("立刻点", a2.Target);
    }

    [Fact]
    public void MatchBrain_QuickAdvance_DoesNotStealInMatchSkipOrOutOfMatchPopup()
    {
        // 1) InMatch 若已出现「跳过比赛」横幅且允许跳过，不得被右下角「继续/下一步」快通道抢占
        var skipOcr = Ocr(
            W("对局获胜", 0.50, 0.25),
            W("跳过比赛", 0.50, 0.30),
            W("继续", 0.88, 0.92));
        var a1 = MatchBrain.Decide(MatchScreen.InMatch, skipOcr, 0, inMatchRecently: true, allowMatchSkip: true);
        Assert.Equal(MatchActionKind.PadStartPress, a1.Kind);

        // 2) 赛外 HasConfirm 若 PopupBrain 识别到按钮框（或非赛中），不得走 200ms 立刻点快通道
        var frame = Frame(1280, 720, (0.42, 0.52, 0.58, 0.58));
        var popupOcr = Ocr(W("确定", 0.50, 0.55), W("继续", 0.50, 0.45));
        var a2 = MatchBrain.Decide(MatchScreen.HasConfirm, popupOcr, 0, inMatchRecently: false, frame: frame);
        Assert.DoesNotContain("立刻点", a2.Target);
    }

    [Fact]
    public void HubTileLocator_TruncatedBgra_DoesNotThrow()
    {
        var truncated = new FrameData(new byte[16], 1280, 720, 0);
        var ocr = Ocr(
            W("eFootball™联赛", 0.30, 0.37),
            W("AI比赛", 0.60, 0.37));
        Assert.Null(HubTileLocator.IsFocusedOnTarget(ocr, truncated, "我的联赛"));
    }

    [Fact]
    public void StudTrainingBrain_ReadVisiblePlayerCount_HandlesSlashAnd4DigitCap()
    {
        Assert.Equal(9, StudTrainingBrain.ReadVisiblePlayerCount(Ocr(W("数量:9/1000", 0.88, 0.08))));
        Assert.Equal(12, StudTrainingBrain.ReadVisiblePlayerCount(Ocr(W("数量:", 0.84, 0.08), W("12/900", 0.91, 0.08))));
        Assert.Equal(9, StudTrainingBrain.ReadVisiblePlayerCount(Ocr(W("球员数量9900储备球员", 0.88, 0.08))));
        // 4 位容量 + 斜杠被吞：「9/1000」→「91000」，末 3 位切片旧算法会读成 91（放大 10 倍）
        Assert.Equal(9, StudTrainingBrain.ReadVisiblePlayerCount(Ocr(W("数量91000", 0.88, 0.08))));
        Assert.Equal(12, StudTrainingBrain.ReadVisiblePlayerCount(Ocr(W("数量12900", 0.88, 0.08))));
    }
}
