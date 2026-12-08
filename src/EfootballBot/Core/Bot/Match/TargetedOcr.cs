using System.Text.RegularExpressions;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Vision;

namespace EfootballBot.Core.Bot.Match;

public enum TargetedOcrField { Hub, Difficulty, Division, AiCategory }

/// <summary>场景已从整帧识别出页面，但缺了这个字段；只允许一块菜单补读。</summary>
public readonly record struct TargetedOcrRequest(TargetedOcrField Field, string Text = "", int Layout = 0);

internal static class TargetedOcr
{
    internal readonly record struct Region(double X0, double Y0, double X1, double Y1)
    {
        internal bool Contains(OcrWord w) => w.CenterX >= X0 && w.CenterX < X1 && w.CenterY >= Y0 && w.CenterY < Y1;
        internal Region Below(double dy) => new(X0, Y0 + dy, X1, Y1 + dy);
    }

    private static readonly Region Live = new(.223, .052, .297, .124);
    private static readonly Region LiveWide = new(.218, .055, .308, .182);
    private static readonly Region Summary = new(.545, .035, .71, .235);
    private static readonly Region CompactLeft = new(.426, .145, .478, .222);
    private static readonly Region CompactRight = new(.516, .145, .565, .222);
    private static readonly Region CompactStripe = new(.465, .226, .535, .258);
    private static readonly Regex Clock = new(@"^[0-9]{1,3}\s*[:：;]\s*[0-5][0-9]$", RegexOptions.CultureInvariant);
    private static readonly Regex Score = new(@"^[0-9]{1,2}\s*[-–−－—]\s*[0-9]{1,2}$", RegexOptions.CultureInvariant);
    private static readonly Regex Single = new(@"^[0-9]{1,2}$", RegexOptions.CultureInvariant);
    private static readonly Regex Division = new(@"^组别(?:10|[1-9])$", RegexOptions.CultureInvariant);

    internal static bool CanRead(Observation observation) =>
        observation.OcrMatchesFrame && observation.Frame.Width >= 100 && observation.Frame.Height >= 100 &&
        observation.Frame.Bgra.LongLength >= 4L * observation.Frame.Width * observation.Frame.Height &&
        !BotEngine.IsMostlyBlack(observation.Frame);

    internal static async Task<OcrResult> RecoverAsync(Observation obs, MatchScreen page, bool pitchLike,
        TargetedOcrRequest? menu, Func<FrameData, CancellationToken, Task<OcrResult>> recognize, CancellationToken ct)
    {
        if (!CanRead(obs)) return obs.Ocr;
        var recovered = new List<OcrWord>(2);
        if (page == MatchScreen.InMatch && pitchLike && !MatchBrain.HasLiveMatchHud(obs.Ocr))
        {
            var word = await ReadOne(obs.Frame, Live, recognize, w => Clock.IsMatch(w.Text.Trim()), ct);
            if (word is null && YellowShare(obs.Frame, LiveWide) > .10)
                word = await ReadOne(obs.Frame, LiveWide, recognize, w => Clock.IsMatch(w.Text.Trim()), ct);
            if (word is not null) recovered.Add(word);
        }
        else if (page is MatchScreen.MatchPause or MatchScreen.FullTime)
        {
            bool wantScore = !obs.Ocr.MergedWords.Any(w => Summary.Contains(w) && Score.IsMatch(w.Text.Trim())) &&
                !obs.Ocr.Words.Any(w => Summary.Contains(w) && Score.IsMatch(w.Text.Trim()));
            bool wantClock = page == MatchScreen.MatchPause &&
                !obs.Ocr.Words.Concat(obs.Ocr.MergedWords).Any(w => Summary.Contains(w) && Clock.IsMatch(w.Text.Trim()));
            if (wantScore || wantClock)
            {
                double? offset = page == MatchScreen.FullTime ? CompactOffset(obs.Frame) : null;
                if (offset is double y)
                {
                    var left = await ReadCompactSide(obs, CompactLeft.Below(y), recognize, ct);
                    if (left is not null)
                    {
                        var right = await ReadCompactSide(obs, CompactRight.Below(y), recognize, ct);
                        if (right is not null)
                        {
                            double x0 = Math.Min(left.X, right.X), y0 = Math.Min(left.Y, right.Y);
                            recovered.Add(new OcrWord($"{left.Text.Trim()}-{right.Text.Trim()}", x0, y0,
                                Math.Max(left.X + left.W, right.X + right.W) - x0,
                                Math.Max(left.Y + left.H, right.Y + right.H) - y0,
                                Math.Min(left.Confidence, right.Confidence)));
                        }
                    }
                }
                else
                {
                    // 决策依然从整帧认页面，两种数值共用一次裁图 OCR。
                    var words = await ReadMapped(obs.Frame, Summary, recognize, ct);
                    if (wantScore && One(words, w => Score.IsMatch(w.Text.Trim())) is { } score) recovered.Add(score);
                    if (wantClock && One(words, w => Clock.IsMatch(w.Text.Trim())) is { } clock) recovered.Add(clock);
                }
            }
        }
        else if (menu is { } request && page is not (MatchScreen.InMatch or MatchScreen.HasConfirm))
        {
            var word = await ReadMenu(obs, page, request, recognize, ct);
            if (word is not null) recovered.Add(word);
        }

        return recovered.Count == 0 ? obs.Ocr :
            new OcrResult(obs.Ocr.Words.Concat(recovered).ToArray(), obs.Ocr.Width, obs.Ocr.Height)
            { OsdMaskRects = obs.Ocr.OsdMaskRects };
    }

    private static async Task<OcrWord?> ReadMenu(Observation obs, MatchScreen page, TargetedOcrRequest request,
        Func<FrameData, CancellationToken, Task<OcrResult>> recognize, CancellationToken ct)
    {
        Region crop;
        Func<OcrWord, bool> accept;
        string target = request.Text;
        switch (request.Field)
        {
            case TargetedOcrField.Hub:
                if (page != MatchScreen.MatchHub ||
                    (HubTileLocator.VisibleTitleCount(obs.Ocr) < 2 &&
                     !obs.Ocr.Lines.Any(l => l.CenterY < .18 && l.Text is "比赛" or "比赛页面")))
                    return null;
                if (Enumerable.Range(0, 3).Any(i => HubTileLocator.TitleAtSlot(obs.Ocr, i) == target) ||
                    HubTileLocator.FindFocusedSlot(obs.Frame) is null)
                    return null;
                crop = target == "我的联赛" ? new(.05, .30, .95, .55) : new(.05, .63, .95, .85);
                accept = w => HubTitle(w) == target &&
                    HubTileLocator.FindSlotForWord(w) is int slot && HubTileLocator.TitleAtSlot(obs.Ocr, slot) is null;
                break;
            case TargetedOcrField.Difficulty:
                int rank = Array.IndexOf(MatchBrain.Difficulties, target);
                if (rank < 0) return null;
                crop = request.Layout switch
                {
                    1 => new(.23, .26, .43, .83),
                    2 => new(.45, .31, .75, .67),
                    _ => new(.01, .20, .25, .89),
                };
                var rows = obs.Ocr.Words.Where(crop.Contains)
                    .Select(w => (Word: w, Rank: Array.IndexOf(MatchBrain.Difficulties, w.NormText)))
                    .Where(row => row.Rank >= 0).ToArray();
                if (rows.Any(row => row.Rank == rank) || rows.Length == 0) return null;
                accept = w => w.NormText == target && rows.All(row =>
                    Math.Abs(w.CenterY - row.Word.CenterY) >= .025 &&
                    (rank > row.Rank) == (w.CenterY > row.Word.CenterY));
                break;
            case TargetedOcrField.Division:
                crop = new(.06, .01, .36, .22);
                accept = w => Division.IsMatch(w.NormText);
                break;
            case TargetedOcrField.AiCategory:
                crop = new(.06, .30, .35, .63);
                accept = w => w.NormText.Equals("对阵AI类别", StringComparison.OrdinalIgnoreCase) ||
                              w.NormText.Equals("AI类别", StringComparison.OrdinalIgnoreCase);
                target = "对阵AI类别";
                break;
            default:
                return null;
        }
        var word = await ReadOne(obs.Frame, crop, recognize, accept, ct);
        return word is null || string.IsNullOrEmpty(target) ? word :
            new OcrWord(target, word.X, word.Y, word.W, word.H, word.Confidence);
    }

    private static string HubTitle(OcrWord w) =>
        Regex.IsMatch(w.NormText, @"^efootball(?:tm|r)?联赛$", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant)
            ? "eFootball联赛" : w.NormText;

    private static OcrWord? One(IReadOnlyList<OcrWord> words, Func<OcrWord, bool> accept)
    {
        OcrWord? found = null;
        foreach (var word in words)
        {
            if (!accept(word)) continue;
            if (found is not null) return null;
            found = word;
        }
        return found;
    }

    private static async Task<OcrWord?> ReadCompactSide(Observation obs, Region area,
        Func<FrameData, CancellationToken, Task<OcrResult>> recognize, CancellationToken ct)
    {
        var existing = obs.Ocr.Words.Where(w => area.Contains(w) && Single.IsMatch(w.Text.Trim())).Take(2).ToArray();
        if (existing.Length > 0) return existing.Length == 1 ? existing[0] : null;
        return await ReadOne(obs.Frame, area, recognize, w => Single.IsMatch(w.Text.Trim()), ct);
    }

    private static async Task<OcrWord?> ReadOne(FrameData frame, Region region,
        Func<FrameData, CancellationToken, Task<OcrResult>> recognize, Func<OcrWord, bool> accept, CancellationToken ct) =>
        One(await ReadMapped(frame, region, recognize, ct), accept);

    private static async Task<IReadOnlyList<OcrWord>> ReadMapped(FrameData frame, Region region,
        Func<FrameData, CancellationToken, Task<OcrResult>> recognize, CancellationToken ct)
    {
        if ((region.X1 - region.X0) * frame.Width < 32 || (region.Y1 - region.Y0) * frame.Height < 20)
            return Array.Empty<OcrWord>();
        ct.ThrowIfCancellationRequested();
        var crop = ImageScaling.CropUpscale(frame, region.X0, region.X1, region.Y0, region.Y1, 1,
            out int x, out int y, out int w, out int h);
        var result = await recognize(crop, ct);
        return result.Words.Where(word =>
                double.IsFinite(word.X) && double.IsFinite(word.Y) && double.IsFinite(word.Confidence) &&
                word.X >= 0 && word.Y >= 0 && word.W > 0 && word.H > 0 &&
                word.X + word.W <= 1.001 && word.Y + word.H <= 1.001)
            .Select(word => new OcrWord(word.Text, (x + word.X * w) / frame.Width,
                (y + word.Y * h) / frame.Height, word.W * w / frame.Width,
                word.H * h / frame.Height, word.Confidence))
            .Where(region.Contains).ToArray();
    }

    private static double? CompactOffset(FrameData f)
    {
        foreach (double dy in new[] { 0d, .041 })
            if (YellowShare(f, CompactStripe.Below(dy)) > .72 &&
                YellowShare(f, CompactLeft.Below(dy)) > .28 && YellowShare(f, CompactRight.Below(dy)) > .28)
                return dy;
        return null;
    }

    private static double YellowShare(FrameData f, Region r)
    {
        int count = 0, total = 0;
        for (int y = (int)(r.Y0 * f.Height); y < r.Y1 * f.Height; y += 3)
            for (int x = (int)(r.X0 * f.Width); x < r.X1 * f.Width; x += 3)
            {
                int i = (y * f.Width + x) * 4;
                total++;
                if (f.Bgra[i + 2] >= 165 && f.Bgra[i + 1] >= 155 && f.Bgra[i] < 100) count++;
            }
        return count / (double)Math.Max(total, 1);
    }
}
