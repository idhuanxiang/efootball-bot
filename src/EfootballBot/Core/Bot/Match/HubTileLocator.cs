using EfootballBot.Core.Capture;
using EfootballBot.Core.Vision;

namespace EfootballBot.Core.Bot.Match;

/// <summary>一次到位磁贴移动计划：Delta &gt; 0 右移，&lt; 0 左移，0 直接按 A。</summary>
public sealed record HubTileMovePlan(int Delta, bool TargetVisible, string FocusedTitle, string Diag = "");

/// <summary>
/// 比赛页（大活动页）磁贴行的 OCR 动态定位（共享层）：从画面文字认出各磁贴标题并按 x 排序，
/// 返回目标磁贴是第几格（0 起）。
///
/// 背景：磁贴行会随服务器活动增减（用户实机 2026-11-22：活动结束后第一格消失，
/// 「eFootball联赛」从第 3 卡左移到第 2 卡），任何写死"第 N 卡"的导航都会在活动轮换后按错。
/// 周活动/AI天梯都靠这个共享能力实时定位，读不全时返回 null，调用方退回原扫描，绝不瞎猜。
/// </summary>
public static class HubTileLocator
{
    /// <summary>磁贴标题（大字印在卡片下半部；描述句不是整词，不参与）。</summary>
    private static readonly string[] Titles = { "锦标赛", "活动", "初出茅庐", "我的联赛" };

    /// <summary>比赛页国际服板块从左到右的标准物理顺序（目标卡被滚出视野时用于估算跨屏位移）。</summary>
    private static readonly string[] CanonicalOrder = { "锦标赛", "活动", "eFootball联赛", "初出茅庐", "我的联赛" };

    /// <summary>
    /// 目标磁贴在磁贴行的序号（0 起，按屏幕从左到右）。读不全/找不到返回 null。
    /// </summary>
    /// <param name="target">目标标题，如「活动」「eFootball联赛」（归一后的形式）。</param>
    public static int? FindTileOffset(OcrResult ocr, string target)
    {
        var tiles = CollectTiles(ocr);
        if (tiles.Count < 2) return null; // 读不全不猜格位
        tiles.Sort((a, b) => a.X.CompareTo(b.X));
        int idx = tiles.FindIndex(t => t.Title == target);
        return idx >= 0 ? idx : null;
    }

    /// <summary>
    /// 一次到位磁贴移动规划：同帧结合可见磁贴格位与焦点所在格，算出相对偏移量 Delta
    /// （省掉盲目「左×6」与逐格重跑 OCR）。目标卡在屏上时直接返回格位差值——
    /// 这一步只看标题位置与焦点格位，**不要求焦点卡自己的标题读得出**（实机 eFootball联赛卡
    /// 标题经常漏读，但它是第 3 格、目标是它右边一格，照样能一次到位）；
    /// 目标卡被滚出视野时按标准物理顺序估算方向步数；判不出焦点时返回 null 交回退扫描。
    /// </summary>
    public static HubTileMovePlan? PlanOneShotMove(OcrResult ocr, FrameData frame, string target)
    {
        var (focusedSlot, diag) = FindFocusedSlotWithDiag(frame);
        if (focusedSlot is null) return null;
        string focusedTitle = TitleAtSlot(ocr, focusedSlot.Value) ?? "";

        int targetSlot = Array.FindIndex(Slots, s =>
            CollectTilesForFocus(ocr).Any(t => t.Title == target && t.X >= s[0] && t.X < s[1]));
        if (targetSlot >= 0)
            return new HubTileMovePlan(targetSlot - focusedSlot.Value, TargetVisible: true, focusedTitle, diag);

        int curCanonical = Array.IndexOf(CanonicalOrder, focusedTitle);
        int dstCanonical = Array.IndexOf(CanonicalOrder, target);
        if (curCanonical >= 0 && dstCanonical >= 0)
            return new HubTileMovePlan(dstCanonical - curCanonical, TargetVisible: false, focusedTitle, diag);

        return null;
    }

    /// <summary>磁贴行三格的横向区间（按画面宽归一）。</summary>
    private static readonly double[][] Slots =
    {
        new[] { 0.050, 0.340 },  // 第 1 格（锦标赛消失后是活动）
        new[] { 0.355, 0.645 },  // 第 2 格
        new[] { 0.650, 0.950 },  // 第 3 格
    };

    /// <summary>
    /// 焦点是否确实落在目标磁贴上（v8.2.0 起以焦点视觉为准，「标题可见≠光标选中」）。
    /// true = 焦点确认在 target 卡（可安全按 A）；false = 焦点明确在别的卡（继续右移换焦点）；
    /// null = 本帧判不出（白框暗相位 / 焦点卡标题读不出），调用方保持导航不误判。
    /// </summary>
    public static bool? IsFocusedOnTarget(OcrResult ocr, FrameData frame, string target)
    {
        int? slot = FindFocusedSlot(frame);
        if (slot is null) return null;
        string? title = TitleAtSlot(ocr, slot.Value);
        if (title is null) return null; // 焦点位置知道，但那格标题读不出：不能确认也不能否认
        return title == target;
    }

    /// <summary>
    /// 当前焦点在第几格（0 起，按屏幕从左到右）；判不出返回 null。
    ///
    /// 两路判据，几何优先：
    /// ① **聚焦卡更高**（选中卡会放大并上移，卡面伸进磁贴行上方本应只有背景的横带）。
    ///    2026-11-29 四张实机帧标定：聚焦格 12%~37%，其余格一律 0%——比白框亮度稳得多。
    /// ② 白框环近白像素（旧判据，保留兜底）：聚焦卡 151~591，未聚焦 0~41。
    ///
    /// 为什么必须补 ①（用户 2026-11-29 实机）：卡面图案本身就白（锦标赛卡是亮白红底），
    /// 环带采样把卡内白字/亮图算进未聚焦卡，读数倒挂（未聚焦 562 &gt; 真聚焦 410），
    /// 2 倍判据直接失效 → 定位器返回 null → 逐格右移时明明经过目标卡也认不出 →
    /// 一路刷到最右再 B 回主菜单。几何判据与卡面图案无关，不会倒挂。
    /// </summary>
    public static int? FindFocusedSlot(FrameData frame) => FindFocusedSlotWithDiag(frame).Slot;

    internal static (int? Slot, string Diag) FindFocusedSlotWithDiag(FrameData frame)
    {
        if (frame.Width < 100 || frame.Height < 100) return (null, "invalid");
        if (frame.Bgra.Length < frame.Width * frame.Height * 4) return (null, "short-buf");
        var (byShape, shapeDiag) = FocusSlotByProtrusion(frame);
        if (byShape is not null) return (byShape, shapeDiag);
        return FocusSlotByRing(frame);
    }

    internal static int? FindSlotForWord(OcrWord word)
    {
        int slot = Array.FindIndex(Slots, s => word.CenterX >= s[0] && word.CenterX < s[1]);
        return slot >= 0 ? slot : null;
    }

    /// <summary>某一格磁贴的标题（按该格横向区间取读数）；读不出返回 null。</summary>
    public static string? TitleAtSlot(OcrResult ocr, int slot)
    {
        if (slot is < 0 or > 2) return null;
        var inSlot = CollectTilesForFocus(ocr)
            .Where(t => t.X >= Slots[slot][0] && t.X < Slots[slot][1])
            .ToList();
        return inSlot.Count == 0 ? null : inSlot[0].Title;
    }

    // 聚焦卡「更高」的判据：采样磁贴行上方那条本应只有背景的横带（归一化 y）。
    // 实机标定（1273×720 与 1280×720 两种窗口）：聚焦格 12%~37%，其余格 0%。
    private const double ProtrudeBandTop = 0.14;
    private const double ProtrudeBandBottom = 0.19;
    private const int ProtrudeMinPercent = 8;
    private const int ProtrudeGapPercent = 10;

    private static (double TopOffsetPx, double ClientHeight) EstimateClientVerticalBounds(FrameData frame)
    {
        double expectedH = frame.Width * 9.0 / 16.0;
        double extra = frame.Height - expectedH;
        // 仅在多出 12~56px（典型 Windows 标题栏 30~48px）时按标题栏偏移补偿，避免 16:10/4:3 画面被误裁
        return extra is > 12.0 and <= 56.0
            ? (extra, expectedH)
            : (0.0, frame.Height);
    }

    private static (int? Slot, string Diag) FocusSlotByProtrusion(FrameData frame)
    {
        var (topOff, clientH) = EstimateClientVerticalBounds(frame);
        double y0 = (topOff + ProtrudeBandTop * clientH) / frame.Height;
        double y1 = (topOff + ProtrudeBandBottom * clientH) / frame.Height;
        var bands = new int[Slots.Length];
        for (int i = 0; i < Slots.Length; i++)
            bands[i] = BrightPercent(frame, Slots[i][0], Slots[i][1], y0, y1);

        int best = 0;
        for (int i = 1; i < bands.Length; i++)
            if (bands[i] > bands[best]) best = i;
        int second = bands.Where((_, i) => i != best).DefaultIfEmpty(0).Max();
        string diag = $"protrusion[{string.Join(',', bands)}]";
        return bands[best] >= ProtrudeMinPercent && bands[best] - second >= ProtrudeGapPercent
            ? (best, diag)
            : (null, diag);
    }

    /// <summary>矩形内"非近黑"像素占比（%）。</summary>
    private static int BrightPercent(FrameData f, double x0, double x1, double y0, double y1)
    {
        int xa = Math.Clamp((int)(f.Width * x0), 0, f.Width);
        int xb = Math.Clamp((int)(f.Width * x1), 0, f.Width);
        int ya = Math.Clamp((int)(f.Height * y0), 0, f.Height);
        int yb = Math.Clamp((int)(f.Height * y1), 0, f.Height);
        int n = 0, total = 0;
        for (int y = ya; y < yb; y++)
            for (int x = xa; x < xb; x++)
            {
                int i = (y * f.Width + x) * 4;
                int lum = (f.Bgra[i] * 29 + f.Bgra[i + 1] * 150 + f.Bgra[i + 2] * 77) >> 8;
                total++;
                if (lum > 60) n++;
            }
        return total == 0 ? 0 : (int)(100.0 * n / total);
    }

    // 焦点白框阈值（8 张用户实机帧标定：聚焦卡边框环 151~591，未聚焦卡 0~41）
    private const int FocusRingMin = 100;

    private static (int? Slot, string Diag) FocusSlotByRing(FrameData frame)
    {
        var (topOff, clientH) = EstimateClientVerticalBounds(frame);
        double y0 = (topOff + 0.22 * clientH) / frame.Height;
        double y1 = (topOff + 0.78 * clientH) / frame.Height;
        var scores = new List<int>();
        for (int i = 0; i < Slots.Length; i++)
            scores.Add(CountWhiteRing(frame, Slots[i][0], Slots[i][1], y0, y1, 0.005));

        int best = 0;
        for (int i = 1; i < scores.Count; i++)
            if (scores[i] > scores[best]) best = i;
        int restMax = scores.Where((_, i) => i != best).DefaultIfEmpty(0).Max();
        string diag = $"ring[{string.Join(',', scores)}]";
        return scores[best] >= FocusRingMin && scores[best] >= restMax * 2 ? (best, diag) : (null, diag);
    }

    /// <summary>卡片矩形边框环上的近白像素数（r/g/b 都高且彼此接近 = 白色亮边）。</summary>
    private static int CountWhiteRing(FrameData f, double x0, double x1, double y0, double y1, double ring)
    {
        if (f.Width <= 0 || f.Height <= 0 || f.Bgra.Length < f.Width * f.Height * 4)
            return 0;
        int count = 0;
        int xa = Math.Clamp((int)(f.Width * x0), 0, f.Width);
        int xb = Math.Clamp((int)(f.Width * x1), 0, f.Width);
        int ya = Math.Clamp((int)(f.Height * y0), 0, f.Height);
        int yb = Math.Clamp((int)(f.Height * y1), 0, f.Height);
        if (xb <= xa || yb <= ya) return 0;
        int rx = Math.Max(1, (int)(f.Width * ring));
        int ry = Math.Max(1, (int)(f.Height * ring));

        int CountStrip(int xStart, int xEnd, int yStart, int yEnd)
        {
            int c = 0;
            for (int y = yStart; y < yEnd; y++)
                for (int x = xStart; x < xEnd; x++)
                {
                    int i = (y * f.Width + x) * 4;
                    int b = f.Bgra[i], g = f.Bgra[i + 1], r = f.Bgra[i + 2];
                    int mx = Math.Max(r, Math.Max(g, b)), mn = Math.Min(r, Math.Min(g, b));
                    if (mx >= 215 && mx - mn <= 35) c++;
                }
            return c;
        }

        int topEnd = Math.Min(yb, ya + ry);
        int botStart = Math.Max(topEnd, yb - ry);
        count += CountStrip(xa, xb, ya, topEnd);
        count += CountStrip(xa, xb, botStart, yb);
        if (botStart > topEnd)
        {
            int leftEnd = Math.Min(xb, xa + rx);
            int rightStart = Math.Max(leftEnd, xb - rx);
            count += CountStrip(xa, leftEnd, topEnd, botStart);
            count += CountStrip(rightStart, xb, topEnd, botStart);
        }
        return count;
    }

    /// <summary>焦点检测专用标题收集：与 CollectTiles 同样归一标题，但 y 下限放宽到 0.30
    /// （聚焦卡滚入后标题大字在卡面中部 y≈0.37，常规 CollectTiles 的 0.40 下限会漏掉）。</summary>
    private static List<(double X, string Title)> CollectTilesForFocus(OcrResult ocr)
    {
        var tiles = new List<(double X, string Title)>();
        foreach (var w in ocr.Words)
        {
            if (w.CenterY is < 0.30 or > 0.90 || w.CenterX > 0.99) continue;
            string? title = NormalizeTitle(w.NormText);
            if (title is null) continue;
            if (tiles.Any(t => Math.Abs(t.X - w.CenterX) < 0.02)) continue;
            tiles.Add((w.CenterX, title));
        }
        return tiles;
    }

    /// <summary>
    /// 这一帧认出几枚磁贴标题。用途：判断"画面真的是比赛页磁贴行"——从别的页（如锦标赛子页）
    /// 按 B 退回时，单看分类可能仍判 MatchHub，但那一页只有一枚「锦标赛」标题，凑不出磁贴行。
    /// </summary>
    public static int VisibleTitleCount(OcrResult ocr) => CollectTiles(ocr).Count;

    /// <summary>
    /// 确认当前真的是多卡比赛页（至少读出 2 枚磁贴标题，或含「我的联赛」磁贴词），
    /// 避免单卡「锦标赛」子页被共享分类误判成 MatchHub 提前终止退回引导。
    /// </summary>
    public static bool IsRealMatchHub(MatchScreen screen, OcrResult ocr) =>
        screen == MatchScreen.MatchHub &&
        (VisibleTitleCount(ocr) >= 2 ||
         ocr.Lines.Any(l => l.Text.Replace(" ", "").Contains("我的联赛")));

    /// <summary>磁贴行里能认出的标题（x 升序未排序；同一格的碎词/合并整行只留第一次命中）。</summary>
    private static List<(double X, string Title)> CollectTiles(OcrResult ocr)
    {
        var tiles = new List<(double X, string Title)>();
        foreach (var w in ocr.Words)
        {
            if (w.CenterY is < 0.40 or > 0.90 || w.CenterX > 0.99) continue;
            string? title = NormalizeTitle(w.NormText);
            if (title is null) continue;
            // 同一格的碎词/合并整行只保留第一次命中
            if (tiles.Any(t => Math.Abs(t.X - w.CenterX) < 0.02)) continue;
            tiles.Add((w.CenterX, title));
        }
        return tiles;
    }

    /// <summary>磁贴标题归一：「eFootball™联赛」被拆写时也归为「eFootball联赛」，排除「自定义锦标赛」。</summary>
    private static string? NormalizeTitle(string norm)
    {
        if (norm.Contains("自定义", StringComparison.Ordinal)) return null;
        if (Titles.Contains(norm)) return norm;
        if (norm.Contains("eFootball", StringComparison.OrdinalIgnoreCase) && norm.Contains("联赛"))
            return "eFootball联赛";
        if (norm.Contains("初出", StringComparison.Ordinal) &&
            (norm.Contains("茅", StringComparison.Ordinal) || norm.Contains("庐", StringComparison.Ordinal)))
            return "初出茅庐";
        return null;
    }

    // ---------------- 主菜单底部磁贴行定位 ----------------
    /// <summary>主菜单底部卡片行的固定标签词（用户实机 2026-11-23 截图：
    /// 比赛 / 我的球队 / 合约 / 任务 / 每日小游戏，横向排列，文字在图标下方）。</summary>
    private static readonly string[] MainMenuLabels =
        { "比赛", "我的球队", "合约", "任务", "每日小游戏" };

    /// <summary>
    /// 底部磁贴行是否已进入视野（宽松版，供「按需下移」迭代使用）：
    /// 在 y≈0.62~0.92 认出 ≥1 个固定标签即认为已到底部行，不必读全 5 个。
    /// 与严格版 FindMainMenuMatchOffset 的分工：本函数只判断"到了没"，格位仍交给严格版。
    /// </summary>
    public static bool IsMainMenuBottomRowVisible(OcrResult ocr)
    {
        foreach (var w in ocr.Words)
        {
            if (w.CenterY is < 0.62 or > 0.92) continue;
            string norm = w.NormText.Replace(" ", "");
            if (MainMenuLabels.Any(l => norm == l)) return true;
        }
        return false;
    }

    /// <summary>
    /// 主菜单「比赛」磁贴在底部卡片行的格位（0 起，按屏幕从左到右）。
    /// 只在底部行 y≈0.62~0.92 且认出 ≥3 个不同标签时才可信；否则返回 null 让调用方
    /// 回退原「下×2→左×6」饱和归位——主菜单标签 OCR 偶发读不全，绝不瞎猜格位。
    /// </summary>
    public static int? FindMainMenuMatchOffset(OcrResult ocr) => FindMainMenuTileOffset(ocr, "比赛");

    /// <summary>
    /// 主菜单指定磁贴在底部卡片行的格位（0 起，按屏幕从左到右）。
    /// 只在底部行 y≈0.62~0.92 且认出 ≥3 个不同标签时才可信；否则返回 null 让调用方回退固定归位。
    /// </summary>
    public static int? FindMainMenuTileOffset(OcrResult ocr, string targetLabel)
    {
        var tiles = new List<(double X, string Label)>();
        foreach (var w in ocr.Words)
        {
            // 底部卡片行：标签文字在图标下方，实机 y≈0.75~0.88；放宽到 0.62~0.92
            if (w.CenterY is < 0.62 or > 0.92) continue;
            string norm = w.NormText.Replace(" ", "");
            // 精确匹配固定标签（"比赛"须整词，避免"比赛记录/前往比赛"混入——那些 y 更高）
            string? label = MainMenuLabels.FirstOrDefault(l => norm == l);
            if (label is null) continue;
            if (tiles.Any(t => Math.Abs(t.X - w.CenterX) < 0.02)) continue;
            tiles.Add((w.CenterX, label));
        }
        // 交叉验证：至少认出 3 个不同标签，才认为这帧的底部行读全了
        if (tiles.Select(t => t.Label).Distinct().Count() < 3) return null;
        tiles.Sort((a, b) => a.X.CompareTo(b.X));
        if (tiles[0].X > 0.28) return null;
        int idx = tiles.FindIndex(t => t.Label == targetLabel);
        return idx >= 0 ? idx : null;
    }
}
