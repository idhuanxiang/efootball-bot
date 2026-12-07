using EfootballBot.Core.Bot.Match;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Inference;
using EfootballBot.Core.Vision;
using EfootballBot.Core.Vision.Yolo;
using OpenCvSharp;
using Xunit;

namespace EfootballBot.Tests;

/// <summary>
/// 比赛页磁贴焦点白框检测回归（v8.2.0）。
///
/// 起因（用户 2026-11-23 实机）：旧逻辑拿「我的联赛标题可见」当「焦点在目标卡」，
/// 但卡排滚动后标题可见、焦点仍停在第一张锦标赛卡上时按 A → 误进锦标赛 →
/// B 退回 → 标题又可见 → 死循环。修复后以焦点卡的闪烁白框为准：
/// 聚焦卡边框白像素是未聚焦卡的数倍（实机标定 2000+ vs 250~800）。
///
/// 用仓库内两张对照实机帧锁定：「焦点锦标赛」与「焦点我的联赛」。
/// 断言与模型权重解耦——只喂 OCR + 像素，不跑 ONNX。
/// </summary>
public class HubTileFocusTests
{
    private static string FramePath(string name) => Path.Combine(
        AppContext.BaseDirectory, "..", "..", "..", "TestData", name);

    private static (FrameData Frame, OcrResult Ocr) Load(string name)
    {
        string png = FramePath(name);
        Assert.True(File.Exists(png), $"缺实机帧 {png}");
        using var mat = Cv2.ImRead(png, ImreadModes.Color);
        Assert.False(mat.Empty());
        using var bgra = new Mat();
        Cv2.CvtColor(mat, bgra, ColorConversionCodes.BGR2BGRA);
        var data = new byte[(int)(bgra.Total() * bgra.ElemSize())];
        System.Runtime.InteropServices.Marshal.Copy(bgra.Data, data, 0, data.Length);
        var frame = new FrameData(data, mat.Width, mat.Height, 0);
        var recognizer = TestOcr.Shared;
        return (frame, TestOcr.Run(recognizer, frame));
    }

    [Fact]
    public void 焦点在锦标赛卡_只有锦标赛被确认()
    {
        var (frame, ocr) = Load("matchhub_user_1.png");
        Assert.True(HubTileLocator.IsFocusedOnTarget(ocr, frame, "锦标赛"));
        Assert.False(HubTileLocator.IsFocusedOnTarget(ocr, frame, "活动"));
        Assert.False(HubTileLocator.IsFocusedOnTarget(ocr, frame, "我的联赛"));
    }

    [Fact]
    public void 旧UI帧_选中卡是我的联赛_几何判据能确认焦点()
    {
        // matchhub_user_2.png 的选中卡确实是「我的联赛」（卡四周有一圈白框），但旧的白框环
        // 采样口径（槽位矩形 y 0.22~0.78）对不上这张卡的真实边界——该卡更高、更靠上，
        // 环带落在卡面内 → 读数不足 → 旧检测器返回 null（v8.2.0 的用例就此写成"绝不返回 true"）。
        // 2026-11-29 增加几何判据（选中卡更高，卡面伸进行上方的横带）后能稳定读出焦点在第 3 格，
        // 而第 3 格的标题正是「我的联赛」——返回 true 是对的，故用例改为锁定新行为。
        var (frame, ocr) = Load("matchhub_user_2.png");
        Assert.Equal(2, HubTileLocator.FindFocusedSlot(frame));
        Assert.True(HubTileLocator.IsFocusedOnTarget(ocr, frame, "我的联赛"));
    }

    [Fact]
    public void 全黑帧_两路判据都读不出焦点_返回null()
    {
        // 过渡/加载帧：既没有更高的卡、也没有白框，两路判据都该判不出——
        // 此时绝不能返回 true（那会盲按 A 进错卡），也不能返回 false（会触发无意义的右移）。
        var frame = new FrameData(new byte[1280 * 720 * 4], 1280, 720, 0);
        var ocr = MakeHubOcr(("锦标赛", 0.20), ("活动", 0.50), ("我的联赛", 0.80));
        Assert.Null(HubTileLocator.FindFocusedSlot(frame));
        Assert.Null(HubTileLocator.IsFocusedOnTarget(ocr, frame, "我的联赛"));
    }

    [Fact]
    public void 退出联赛类别页后_焦点在eFootball联赛_一次到位算出右移一格()
    {
        // 用户 2026-11-29 实机：在「eFootball™联赛」类别选择页把模块切成我的联赛，
        // B 回比赛页后焦点停在 eFootball联赛 卡、我的联赛 卡被裁在右边缘。
        // 旧定位器的白框判据被锦标赛卡的亮白卡面污染（未聚焦 562 vs 真聚焦 410，2 倍判据失效）
        // → 整帧判 null → 逐格右移 6 次仍认不出 → B 回主菜单重导航（实机就是这样连跑两轮）。
        var (frame, ocr) = Load("matchhub_after_category_exit.png");
        Assert.Equal(2, HubTileLocator.FindFocusedSlot(frame));
        var plan = HubTileLocator.PlanOneShotMove(ocr, frame, "我的联赛");
        Assert.NotNull(plan);
        Assert.Equal(2, plan!.Delta);          // 焦点在 eFootball联赛（新顺序后我的联赛在 +2）
        Assert.False(plan.TargetVisible);      // 目标卡被裁在右边缘，标题读不全
        Assert.Equal("eFootball联赛", plan.FocusedTitle);
    }

    [Fact]
    public void 卡排滚到最右_焦点在友谊赛_我的联赛在左边两格()
    {
        // 同一实机会话里逐格右移 6 次后的帧：卡排已滚到最右（我的联赛/好友对战/友谊赛），
        // 焦点在友谊赛。目标卡可见且在左边，偏移应为 -2。
        var (frame, ocr) = Load("matchhub_focus_friends.png");
        Assert.Equal(2, HubTileLocator.FindFocusedSlot(frame));
        var plan = HubTileLocator.PlanOneShotMove(ocr, frame, "我的联赛");
        Assert.NotNull(plan);
        Assert.Equal(-2, plan!.Delta);
        Assert.True(plan.TargetVisible);
    }

    [Fact]
    public void 焦点检测与标题位置解耦_旧定位器在锦标赛帧认不出我的联赛()
    {
        // 锁定根因：旧 FindTileOffset 在被裁帧上认不出「我的联赛」（返回 null），
        // 而新检测器能明确判出「焦点不在我的联赛」（false）——后者才是按 A 的正确依据。
        var (frame, ocr) = Load("matchhub_user_1.png");
        Assert.Null(HubTileLocator.FindTileOffset(ocr, "我的联赛"));
        Assert.False(HubTileLocator.IsFocusedOnTarget(ocr, frame, "我的联赛"));
    }

    private static FrameData MakeHubWhiteRingFrame(int focusedSlot)
    {
        const int W = 1280, H = 720;
        var px = new byte[W * H * 4];
        if (focusedSlot is >= 0 and <= 2)
        {
            double[][] slots =
            {
                new[] { 0.050, 0.340 },
                new[] { 0.355, 0.645 },
                new[] { 0.650, 0.950 },
            };
            double x0 = slots[focusedSlot][0], x1 = slots[focusedSlot][1];
            int xa = (int)(W * x0), xb = (int)(W * x1);
            int ya = (int)(H * 0.22), yb = (int)(H * 0.78);
            int rx = (int)(W * 0.005), ry = (int)(H * 0.005);
            for (int y = ya; y < yb; y++)
                for (int x = xa; x < xb; x++)
                {
                    if (x < xa + rx || x >= xb - rx || y < ya + ry || y >= yb - ry)
                    {
                        int i = (y * W + x) * 4;
                        px[i] = 245; px[i + 1] = 245; px[i + 2] = 245; px[i + 3] = 255;
                    }
                }
        }
        return new FrameData(px, W, H, 0);
    }

    private static OcrResult MakeHubOcr(params (string Title, double Cx)[] items)
        => new(items.Select(x => new OcrWord(x.Title, x.Cx - 0.05, 0.48, 0.10, 0.04)).ToArray(), 1280, 720);

    [Fact]
    public void PlanOneShotMove_ComputesExactSignedDeltaAndOffscreenFallback()
    {
        // 实机帧1（焦点在锦标赛）：跳到「活动」应一次右移 +1
        var (f1, o1) = Load("matchhub_user_1.png");
        var p1 = HubTileLocator.PlanOneShotMove(o1, f1, "活动");
        Assert.NotNull(p1);
        Assert.Equal("锦标赛", p1!.FocusedTitle);
        Assert.Equal(1, p1.Delta);
        Assert.True(p1.TargetVisible);

        // 合成帧：当前焦点在第 2 格「我的联赛」（索引 2），目标「活动」（索引 0）→ 左移 -2
        var fRight = MakeHubWhiteRingFrame(2);
        var oRight = MakeHubOcr(("活动", 0.20), ("eFootball™联赛", 0.50), ("我的联赛", 0.80));
        var pBack = HubTileLocator.PlanOneShotMove(oRight, fRight, "活动");
        Assert.NotNull(pBack);
        Assert.Equal("我的联赛", pBack!.FocusedTitle);
        Assert.Equal(-2, pBack.Delta);
        Assert.True(pBack.TargetVisible);

        // 已聚焦目标卡 → Delta == 0
        var pSelf = HubTileLocator.PlanOneShotMove(oRight, fRight, "我的联赛");
        Assert.NotNull(pSelf);
        Assert.Equal(0, pSelf!.Delta);

        // 目标卡在屏幕外（当前焦点「锦标赛」0 → 目标「我的联赛」4）→ 跨屏估算 +4
        var fLeft = MakeHubWhiteRingFrame(0);
        var oLeft = MakeHubOcr(("锦标赛", 0.20), ("活动", 0.50), ("eFootball™联赛", 0.80));
        var pOff = HubTileLocator.PlanOneShotMove(oLeft, fLeft, "我的联赛");
        Assert.NotNull(pOff);
        Assert.Equal(4, pOff!.Delta);
        Assert.False(pOff.TargetVisible);

        // 白框灭相（无白框）→ null 交给回退扫描
        Assert.Null(HubTileLocator.PlanOneShotMove(oRight, MakeHubWhiteRingFrame(-1), "活动"));
    }

    [Fact]
    public void MyLeagueNavigation_VisibleTargetRequiresFreshFocusedFrame()
    {
        var ocr = MakeHubOcr(("eFootball™联赛", 0.20), ("初出茅庐", 0.50), ("我的联赛", 0.80));
        var before = MakeHubWhiteRingFrame(0);
        Assert.Equal(2, HubTileLocator.PlanOneShotMove(ocr, before, "我的联赛")!.Delta);
        Assert.False(HubTileLocator.IsFocusedOnTarget(ocr, before, "我的联赛") == true);
        Assert.False(HubTileLocator.IsFocusedOnTarget(ocr, MakeHubWhiteRingFrame(1), "我的联赛") == true);
        Assert.Null(HubTileLocator.IsFocusedOnTarget(ocr, MakeHubWhiteRingFrame(-1), "我的联赛"));
        Assert.True(HubTileLocator.IsFocusedOnTarget(ocr, MakeHubWhiteRingFrame(2), "我的联赛") == true);
    }

    [Fact]
    public void PlanOneShotMove_CompensatesTitleBarOffsetOnWindowedWgcFrame()
    {
        // 1282×759 带 Windows 标题栏窗口帧（顶部多出 ~38px，纯客户区高 721.125px）
        const int W = 1282, H = 759;
        double clientH = W * 9.0 / 16.0;
        int topOff = (int)Math.Round(H - clientH);
        var px = new byte[W * H * 4];

        // 在第 1 格（索引 1：「活动」）画纯客户区坐标的突出横带 + 白色焦点环，并故意在未聚焦的第 0 格放一段干扰白块
        int xa = (int)(W * 0.355), xb = (int)(W * 0.645);
        int ya = topOff + (int)(clientH * 0.22), yb = topOff + (int)(clientH * 0.78);
        for (int y = ya; y < yb; y++)
            for (int x = xa; x < xb; x++)
            {
                bool onRing = x < xa + 4 || x >= xb - 4 || y < ya + 4 || y >= yb - 4;
                if (!onRing) continue;
                int i = (y * W + x) * 4;
                px[i] = px[i + 1] = px[i + 2] = px[i + 3] = 255;
            }
        // 在突出带（客户区 y 0.14..0.19）画上第 1 格放大卡顶部的亮色像素
        int pya = topOff + (int)(clientH * 0.14), pyb = topOff + (int)(clientH * 0.19);
        for (int y = pya; y < pyb; y++)
            for (int x = xa + 20; x < xb - 20; x++)
            {
                int i = (y * W + x) * 4;
                px[i] = px[i + 1] = px[i + 2] = 200;
                px[i + 3] = 255;
            }

        var frame = new FrameData(px, W, H, 0);
        var ocr = MakeHubOcr(("锦标赛", 0.20), ("活动", 0.50), ("eFootball™联赛", 0.80));

        Assert.Equal(1, HubTileLocator.FindFocusedSlot(frame));
        var plan = HubTileLocator.PlanOneShotMove(ocr, frame, "eFootball联赛");
        Assert.NotNull(plan);
        Assert.Equal("活动", plan!.FocusedTitle);
        Assert.Equal(1, plan.Delta);
        Assert.True(plan.TargetVisible);
    }

    [Fact]
    public void PlanOneShotMove_DoesNotMisclassify16By10FrameAsTitleBar()
    {
        // 1280×800（16:10，比 16:9 多出 72px > 56px 上限）不应被误判为超大标题栏
        const int W = 1280, H = 800;
        var px = new byte[W * H * 4];
        int xa = (int)(W * 0.355), xb = (int)(W * 0.645);
        int pya = (int)(H * 0.14), pyb = (int)(H * 0.19);
        for (int y = pya; y < pyb; y++)
            for (int x = xa + 20; x < xb - 20; x++)
            {
                int i = (y * W + x) * 4;
                px[i] = px[i + 1] = px[i + 2] = 200;
                px[i + 3] = 255;
            }

        var frame = new FrameData(px, W, H, 0);
        var ocr = MakeHubOcr(("锦标赛", 0.20), ("活动", 0.50), ("eFootball™联赛", 0.80));
        Assert.Equal(1, HubTileLocator.FindFocusedSlot(frame));
        var plan = HubTileLocator.PlanOneShotMove(ocr, frame, "我的联赛");
        Assert.NotNull(plan);
        Assert.Equal(3, plan!.Delta);

        // 新版 5 卡布局：eFootball™联赛 | 初出茅庐 | 我的联赛（右格下方是自定义锦标赛）
        var oNew = MakeHubOcr(("eFootball™联赛", 0.20), ("初出茅庐", 0.50), ("我的联赛", 0.80), ("自定义锦标赛", 0.80));
        var pNew = HubTileLocator.PlanOneShotMove(oNew, MakeHubWhiteRingFrame(0), "我的联赛");
        Assert.NotNull(pNew);
        Assert.True(pNew!.TargetVisible);
        Assert.Equal(2, pNew.Delta);
        Assert.Equal("eFootball联赛", pNew.FocusedTitle);
    }
}
