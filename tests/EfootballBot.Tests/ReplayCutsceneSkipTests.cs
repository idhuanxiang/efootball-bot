using EfootballBot.Core.Bot.Match;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Vision;
using EfootballBot.Core.Vision.Yolo;
using Xunit;

namespace EfootballBot.Tests;

// 回放 / 过场动画自动跳过（2026-12 用户回报「比赛回放、过场动画不会自动按 A 跳过」）。
//
// 这一批用例盯的是四个具体落点：
//   ① Unknown 分支词数 > 5 或 ≥ 8 拍就掉进 Wait(4000) 干等（过场字幕带球员名/比分条就超 5 词）；
//   ② Unknown / InMatch / HasConfirm 三个分支都缺「标题词」判据（跳过提示被 OCR 漏读时无兜底）；
//   ③ quickAdvance 的 skipReady 在 frame 非空时只做像素核验、不要求「跳过比赛」词，
//      球场/回放帧右上角的草绿就能把 200ms 快通道静默关掉；
//   ④ 安全边界必须原样保留：黑屏 0 词只等待、开赛水印页不乱按、多按钮弹窗不盲按、真在踢不走快按。
public class ReplayCutsceneSkipTests
{
    private static OcrWord W(string text, double cx, double cy, double w = 0.1, double h = 0.03)
        => new(text, cx - w / 2, cy - h / 2, w, h);

    private static OcrResult Ocr(params OcrWord[] words) => new(words, 1280, 720);

    private static FrameData Frame(int w = 640, int h = 360) => new(new byte[w * h * 4], w, h, 0);

    private static void PaintGreen(FrameData f, double x0, double x1, double y0, double y1)
    {
        for (int y = (int)(f.Height * y0); y < (int)(f.Height * y1); y += 2)
            for (int x = (int)(f.Width * x0); x < (int)(f.Width * x1); x += 2)
            {
                int i = (y * f.Width + x) * 4;
                f.Bgra[i] = 40; f.Bgra[i + 1] = 200; f.Bgra[i + 2] = 40;
            }
    }

    // ---------------- ① 判据本身 ----------------

    [Theory]
    [InlineData("今天的进球")]   // 赛后集锦入口
    [InlineData("比赛回放")]     // 进球回放页标题
    [InlineData("精彩回放")]
    [InlineData("进球回放")]
    [InlineData("集锦")]
    [InlineData("全场最佳")]     // 中场数据页标题
    public void IsReplayCutscene_RecognizesTitleWords(string word)
        => Assert.True(MatchBrain.IsReplayCutscene(Ocr(W(word, 0.5, 0.2))), word);

    [Fact]
    public void IsReplayCutscene_ExcludesPauseMenuAndSkipBanner()
    {
        // 暂停菜单左列同屏印着「跳过比赛 / 比赛回放 / 重新开始 / 放弃」：那一页按 A 会落在
        // 「比赛回放」上直接重播比赛，因此只要读到其中任一菜单词，本判据一律不成立。
        Assert.False(MatchBrain.IsReplayCutscene(Ocr(W("跳过比赛", 0.14, 0.13), W("比赛回放", 0.14, 0.35))));
        Assert.False(MatchBrain.IsReplayCutscene(Ocr(W("重新开始", 0.14, 0.28), W("比赛回放", 0.14, 0.35))));
        Assert.False(MatchBrain.IsReplayCutscene(Ocr(W("放弃", 0.14, 0.45), W("比赛回放", 0.14, 0.35))));
        // 普通比赛帧（队名/球员名）不得被误认
        Assert.False(MatchBrain.IsReplayCutscene(Ocr(W("REAL MADRID", 0.30, 0.40), W("BARCELONA", 0.60, 0.40))));
    }

    // ---------------- ② Unknown：词多 / 拍数多也不许干等 ----------------

    [Fact]
    public void Decide_Unknown_InMatch_ReplayCutsceneManyWords_TapsFast()
    {
        // 实机过场帧形态：标题字 + 队名缩写 + 比分钟 + 球员名（词数远超旧版 5 词上限），
        // 且 screenStreak 已过旧版 8 拍窗口。旧实现到这里就 Wait(4000) 干等，整段动画照播。
        var ocr = Ocr(
            W("精彩回放", 0.50, 0.12),
            W("FRA", 0.06, 0.055),
            W("ALB", 0.20, 0.055),
            W("38:28", 0.27, 0.055),
            W("Kylian Mbappe", 0.55, 0.62),
            W("控球率", 0.30, 0.78),
            W("射门", 0.62, 0.78));
        var action = MatchBrain.Decide(MatchScreen.Unknown, ocr, 12, inMatchRecently: true);
        Assert.Equal(MatchActionKind.PadConfirm, action.Kind);
        Assert.True(action.WaitMs <= 600, $"过场帧要快按 A（实际 {action.WaitMs}ms）");
        Assert.Contains("快按 A", action.Target);
    }

    [Fact]
    public void Decide_Unknown_InMatch_ManyWordsNoHint_StillTapsInsteadOfWaiting()
    {
        // 最坏形态：标题词与跳过提示全被 OCR 漏读，只剩一堆统计字。
        // 旧实现掉进 Wait(4000) 干等 4 秒；现按「比赛上下文里的有字画面 = 过场」处理，快按 A。
        // 只按 A：比赛中 A 是传球/跳过，B 是铲球，绝不 B。
        var ocr = Ocr(
            W("控球率", 0.30, 0.30), W("射门次数", 0.62, 0.30),
            W("传球成功率", 0.30, 0.40), W("抢断", 0.62, 0.40),
            W("角球", 0.30, 0.50), W("犯规", 0.62, 0.50),
            W("越位", 0.30, 0.60), W("黄牌", 0.62, 0.60),
            W("FRA", 0.06, 0.055), W("ALB", 0.20, 0.055),
            W("Mbappe", 0.55, 0.72), W("Griezmann", 0.55, 0.80),
            W("教练", 0.30, 0.88));
        var action = MatchBrain.Decide(MatchScreen.Unknown, ocr, 12, inMatchRecently: true);
        Assert.Equal(MatchActionKind.PadConfirm, action.Kind);
        Assert.True(action.WaitMs <= 600, $"有字的过场帧不许干等 4 秒（实际 {action.WaitMs}ms）");
        Assert.NotEqual(4000, action.WaitMs);
    }

    [Fact]
    public void Decide_Unknown_InMatch_BlueAdvanceProbe_TapsFast()
    {
        // 跳过提示被读丢、标题词也没有，只剩右下角那枚蓝底按钮：像素探针兜底（同 InMatch 分支）。
        // 走这条分支的前提是 200ms 快通道已被弹窗按钮判定挡住，所以这里额外造一个按钮框候选。
        var ocr = Ocr(W("FRA", 0.06, 0.055), W("38:28", 0.27, 0.055));
        var frame = Frame();
        for (int y = (int)(360 * 0.86); y < (int)(360 * 0.96); y++)
            for (int x = (int)(640 * 0.74); x < (int)(640 * 0.98); x++)
            {
                int i = (y * 640 + x) * 4;
                frame.Bgra[i] = 240; frame.Bgra[i + 1] = 80; frame.Bgra[i + 2] = 20;
            }
        var action = MatchBrain.Decide(MatchScreen.Unknown, ocr, 12, inMatchRecently: true, frame);
        Assert.Equal(MatchActionKind.PadConfirm, action.Kind);
        Assert.True(action.WaitMs <= 600, $"有推进键像素证据时要快按（实际 {action.WaitMs}ms）");
    }

    // ---------------- ③ InMatch / HasConfirm 补标题词判据 ----------------

    [Theory]
    [InlineData("今天的进球")]
    [InlineData("精彩回放")]
    [InlineData("集锦")]
    [InlineData("全场最佳")]
    public void Decide_InMatch_ReplayTitleWord_TapsFast(string word)
    {
        // 纯回放帧（无比分框、无推进键）：旧逻辑落到 MatchIdleTap（1~4 秒随机点），
        // 提示一闪而过的动画基本照播完。现在按标题词快按 A。
        var ocr = Ocr(W(word, 0.50, 0.12), W("Kylian Mbappe", 0.55, 0.62));
        var action = MatchBrain.Decide(MatchScreen.InMatch, ocr, 5, inMatchRecently: true);
        Assert.Equal(MatchActionKind.PadConfirm, action.Kind);
        Assert.True(action.WaitMs <= 600, $"{word} 帧要快按 A（实际 {action.WaitMs}ms）");
    }

    [Fact]
    public void Decide_HasConfirm_ReplayPopupManyWords_KeepsTappingA()
    {
        // 判成 HasConfirm 的回放页（YOLO 把蓝底按钮判成 btn_confirm）：无取消类按钮时连点 A
        var ocr = Ocr(
            W("全场最佳", 0.50, 0.12),
            W("Kylian Mbappe", 0.50, 0.30),
            W("评分 8.9", 0.50, 0.40),
            W("下一步", 0.86, 0.92));
        var action = MatchBrain.Decide(MatchScreen.HasConfirm, ocr, 3, inMatchRecently: true);
        Assert.Equal(MatchActionKind.PadConfirm, action.Kind);
        Assert.True(action.WaitMs <= 600, $"回放弹窗要快拍连点（实际 {action.WaitMs}ms）");
    }

    // ---------------- ④ 安全边界 ----------------

    [Fact]
    public void Decide_Unknown_InMatch_ZeroWords_StillWaits()
    {
        // 完全无感知（捕获黑屏/驱动异常）：绝不盲按 A/B，只等待（2026-10-10 实机回归的前提）
        var action = MatchBrain.Decide(MatchScreen.Unknown, OcrResult.Empty, 3, inMatchRecently: true);
        Assert.Equal(MatchActionKind.Wait, action.Kind);
    }

    [Fact]
    public void Decide_Unknown_InMatch_WatermarkPage_StillWaits()
    {
        // 开赛加载水印页（只剩游戏名 + 版本号）：即使右下角有蓝色像素也不许按键——
        // 2026-11-20 00:51 在加载页按 A/B 把开赛流程取消、还被输入自检判成「手柄已死」停机。
        var ocr = Ocr(W("eFootball", 0.50, 0.50), W("11.1.0.1", 0.50, 0.55));
        var frame = Frame();
        for (int y = (int)(360 * 0.86); y < (int)(360 * 0.96); y++)
            for (int x = (int)(640 * 0.74); x < (int)(640 * 0.98); x++)
            {
                int i = (y * 640 + x) * 4;
                frame.Bgra[i] = 240; frame.Bgra[i + 1] = 80; frame.Bgra[i + 2] = 20;
            }
        var action = MatchBrain.Decide(MatchScreen.Unknown, ocr, 5, inMatchRecently: true, frame);
        Assert.Equal(MatchActionKind.Wait, action.Kind);
    }

    [Fact]
    public void Decide_HasConfirm_ReplayWithTwoButtons_NotBlindConfirm()
    {
        // 多按钮弹窗（取消 + 确认两枚）里即使带标题词，也不能盲按快跳：交回弹窗阶梯
        var ocr = Ocr(
            W("精彩回放", 0.50, 0.30),
            W("取消", 0.42, 0.72),
            W("确认", 0.58, 0.72));
        var action = MatchBrain.Decide(MatchScreen.HasConfirm, ocr, 3, inMatchRecently: true);
        Assert.Equal(MatchActionKind.Wait, action.Kind);
    }

    [Theory]
    [InlineData(MatchScreen.HasConfirm)]
    [InlineData(MatchScreen.InMatch)]
    [InlineData(MatchScreen.Unknown)]
    public void Decide_ReplayWithMissedConfirmLabel_DoesNotTakeBlindFastPath(MatchScreen screen)
    {
        var ocr = Ocr(W("精彩回放", 0.50, 0.22), W("取消", 0.50, 0.72));
        var action = MatchBrain.Decide(screen, ocr, 99, inMatchRecently: true, frame: Frame());
        Assert.Equal(MatchActionKind.Wait, action.Kind);
    }

    [Fact]
    public void Decide_ReplayWithBothButtonLabelsMissed_TwoSeparateDetectionsVetoA()
    {
        var ocr = Ocr(W("精彩回放", 0.50, 0.22));
        YoloDetection[] buttons =
        [
            new("btn_confirm", 2, 0.90f, 0.40, 0.50, 0.20, 0.06),
            new("btn_back", 1, 0.93f, 0.40, 0.66, 0.20, 0.06),
        ];
        var withBoth = MatchBrain.Decide(MatchScreen.Unknown, ocr, 3, true, Frame(), detections: buttons);
        Assert.Equal(MatchActionKind.Wait, withBoth.Kind);
        var withOne = MatchBrain.Decide(MatchScreen.Unknown, ocr, 3, true, Frame(), detections: [buttons[0]]);
        Assert.Equal(MatchActionKind.PadConfirm, withOne.Kind);
    }

    [Fact]
    public void Decide_ReplayFocusMustChangeBeforeConfirm()
    {
        var ocr = Ocr(W("精彩回放", 0.50, 0.20), W("确认", 0.50, 0.55), W("取消", 0.50, 0.72));
        FrameData Highlight(double y)
        {
            var frame = Frame();
            for (int iy = (int)((y - 0.055) * frame.Height); iy < (y + 0.055) * frame.Height; iy++)
            for (int ix = (int)(frame.Width * 0.30); ix < frame.Width * 0.70; ix++)
            {
                int p = (iy * frame.Width + ix) * 4;
                frame.Bgra[p] = frame.Bgra[p + 1] = frame.Bgra[p + 2] = 250;
            }
            return frame;
        }

        var stillCancel = Highlight(0.72);
        Assert.Equal(MatchActionKind.PadMoveUpForFocus,
            MatchBrain.Decide(MatchScreen.InMatch, ocr, 3, true, stillCancel).Kind);
        Assert.Equal(MatchActionKind.PadMoveUpForFocus,
            MatchBrain.Decide(MatchScreen.InMatch, ocr, 90, true, stillCancel).Kind);
        Assert.Equal(MatchActionKind.PadVerifiedConfirm,
            MatchBrain.Decide(MatchScreen.InMatch, ocr, 4, true, Highlight(0.55)).Kind);
    }

    [Fact]
    public void Decide_InMatch_SkipBanner_StillPressesPause()
    {
        // 「跳过比赛」横幅走暂停键链路，不能被新的标题词快按吃掉（绿勾在右上角固定窗内）
        var ocr = Ocr(W("0:57", 0.20, 0.06), W("跳过比赛", 0.86, 0.055));
        var frame = Frame();
        PaintGreen(frame, 0.930, 0.990, 0.015, 0.095);
        var action = MatchBrain.Decide(MatchScreen.InMatch, ocr, 5, inMatchRecently: true, frame);
        Assert.Equal(MatchActionKind.PadStartPress, action.Kind);
    }

    [Fact]
    public void Decide_InMatch_GrassInBannerWindow_DoesNotBlockQuickAdvance()
    {
        // ③ 的回归：回放/球场帧右上角是一整片草绿，绿像素数就够 SkipBannerHasCheck 的 30 阈值。
        // 旧版 skipReady 在 frame 非空时不做词核验，被这片草绿误置 true，
        // 把右下角「下一步」的 200ms 快通道静默关掉（退到 350~400ms，提示一闪而过就漏点）。
        var ocr = Ocr(
            W("下一步", 0.86, 0.92),
            W("FRA", 0.06, 0.055),
            W("38:28", 0.27, 0.055));
        var frame = Frame();
        PaintGreen(frame, 0.930, 0.990, 0.015, 0.095); // 模拟右上角草地（无「跳过比赛」横幅）
        var action = MatchBrain.Decide(MatchScreen.InMatch, ocr, 0, inMatchRecently: true, frame);
        Assert.Equal(MatchActionKind.PadConfirm, action.Kind);
        Assert.True(action.WaitMs <= 250, $"草绿背景不得关掉 200ms 快通道（实际 {action.WaitMs}ms）");
        Assert.Contains("立刻点", action.Target);
    }

    [Fact]
    public void Decide_InMatch_RealMatchFrame_KeepsIdleTap()
    {
        // 真在踢（有比分框时钟、无任何回放/推进证据）：保持挂机节奏，不退化成全场连点 A
        var ocr = Ocr(W("12:34", 0.15, 0.08), W("RMA", 0.08, 0.08), W("BAR", 0.30, 0.08));
        var action = MatchBrain.Decide(MatchScreen.InMatch, ocr, 0, inMatchRecently: true);
        Assert.Equal(MatchActionKind.MatchIdleTap, action.Kind);
    }

    // ---------------- ⑤ 「比赛中无时钟时刻」快跳（2026-12） ----------------

    [Fact]
    public void Decide_InMatch_NoClockNoHud_FewWords_TapsFast()
    {
        // 进球庆祝 / 中场过渡 / 开球前的球场全景：满屏草地（pitchLike 判进 InMatch），
        // 左上比分框整块不在，也没有跳过提示、推进键、回放标题词可读。
        // 旧逻辑落到最后一行 MatchIdleTap（1~4 秒随机点），提示一闪就过的过场基本照播完。
        var ocr = Ocr(
            W("Ettifaq", 0.50, 0.46),
            W("Al Nassr", 0.50, 0.54),
            W("Wembley", 0.50, 0.86));
        var action = MatchBrain.Decide(MatchScreen.InMatch, ocr, 3, inMatchRecently: true);
        Assert.Equal(MatchActionKind.PadConfirm, action.Kind);
        Assert.Equal(600, action.WaitMs);
        Assert.Contains("无时钟过场", action.Target);
    }

    [Fact]
    public void Decide_InMatch_ClockLostButScoreRowAlive_KeepsIdleTap()
    {
        // 2026-11-25 事故的回归：时钟读丢（全角冒号 / 整条漏读），但队名 + 比分数字排还在。
        // HasSplitHudRow 成立 → 这一屏仍有比赛 HUD → 不许走「无时钟」快跳，保持挂机节奏。
        // 当年那版只看「有没有时钟」，这种帧就会被判成过场、每秒连按 A 把球乱传。
        var ocr = Ocr(
            W("FRA", 0.06, 0.055),
            W("ALB", 0.20, 0.055),
            W("1", 0.10, 0.13),
            W("0", 0.16, 0.13));
        var action = MatchBrain.Decide(MatchScreen.InMatch, ocr, 3, inMatchRecently: true);
        Assert.Equal(MatchActionKind.MatchIdleTap, action.Kind);
    }

    [Fact]
    public void Decide_InMatch_ZeroWords_DoesNotTakeNoClockFastTap()
    {
        // 0 词（黑屏 / 捕获退化）：新判据要求 Words.Count > 0，绝不按键。
        var action = MatchBrain.Decide(MatchScreen.InMatch, Ocr(), 3, inMatchRecently: true);
        Assert.DoesNotContain("无时钟过场", action.Target);
    }

    [Fact]
    public void Decide_InMatch_StatsPageManyWords_DoesNotTakeNoClockFastTap()
    {
        // 中场数据页：词数远超 8，不走「无时钟过场」这条（交标题词与既有路径）。
        var ocr = Ocr(
            W("统计一", 0.20, 0.20), W("统计二", 0.60, 0.20),
            W("统计三", 0.20, 0.26), W("统计四", 0.60, 0.26),
            W("统计五", 0.20, 0.32), W("统计六", 0.60, 0.32),
            W("统计七", 0.20, 0.38), W("统计八", 0.60, 0.38),
            W("统计九", 0.20, 0.44), W("统计十", 0.60, 0.44));
        var action = MatchBrain.Decide(MatchScreen.InMatch, ocr, 3, inMatchRecently: true);
        Assert.DoesNotContain("无时钟过场", action.Target);
    }
}
