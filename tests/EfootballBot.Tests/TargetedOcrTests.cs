using EfootballBot.Core.Bot;
using EfootballBot.Core.Bot.Match;
using EfootballBot.Core.Capture;
using EfootballBot.Core.Vision;
using EfootballBot.Core.Vision.Yolo;
using Xunit;

namespace EfootballBot.Tests;

public sealed class TargetedOcrTests
{
    private static FrameData Frame(byte value = 95) =>
        new(Enumerable.Repeat(value, 1280 * 720 * 4).ToArray(), 1280, 720, 42);
    private static OcrWord Word(string text, double x, double y, double w = .1) => new(text, x, y, w, .04);
    private static Observation Obs(FrameData frame, params OcrWord[] words) =>
        new(frame, new OcrResult(words, frame.Width, frame.Height), Array.Empty<YoloDetection>());

    [Fact]
    public async Task LiveCropReadsClockOnSameFrameAndMapsBack()
    {
        var obs = Obs(Frame());
        int calls = 0;
        var result = await TargetedOcr.RecoverAsync(obs, MatchScreen.InMatch, true, null, (crop, _) =>
        {
            calls++;
            Assert.Equal(obs.Frame.TimestampMs, crop.TimestampMs);
            Assert.InRange(crop.Width, 90, 100);
            return Task.FromResult(new OcrResult(new[] { Word("32：08", .1, .2), Word("2", .4, .4) },
                crop.Width, crop.Height));
        }, default);
        Assert.Equal(1, calls);
        var clock = Assert.Single(result.Words);
        Assert.Equal("32：08", clock.Text);
        Assert.InRange(clock.CenterX, .223, .297);
        Assert.InRange(clock.CenterY, .052, .124);
        Assert.True(MatchBrain.HasLiveMatchHud(result));
    }

    [Fact]
    public async Task NormalStaleBlackAndUnknownFramesDoNotTriggerCrop()
    {
        Task<OcrResult> Unexpected(FrameData _, CancellationToken __) => throw new InvalidOperationException();
        var read = Obs(Frame(), Word("32:08", .22, .08));
        var stale = Obs(Frame()) with { OcrMatchesFrame = false };
        var black = Obs(Frame(0));
        var unknown = Obs(Frame());
        Assert.Same(read.Ocr, await TargetedOcr.RecoverAsync(read, MatchScreen.InMatch, true, null, Unexpected, default));
        Assert.Same(stale.Ocr, await TargetedOcr.RecoverAsync(stale, MatchScreen.InMatch, true, null, Unexpected, default));
        Assert.Same(black.Ocr, await TargetedOcr.RecoverAsync(black, MatchScreen.InMatch, true, null, Unexpected, default));
        Assert.Same(unknown.Ocr, await TargetedOcr.RecoverAsync(unknown, MatchScreen.Unknown, true,
            new(TargetedOcrField.Hub, "活动"), Unexpected, default));
    }

    [Fact]
    public async Task PauseUsesOneCropAndPreservesAlreadyReadScore()
    {
        var obs = Obs(Frame(), Word("1-2", .56, .10, .04));
        int calls = 0;
        var result = await TargetedOcr.RecoverAsync(obs, MatchScreen.MatchPause, false, null, (crop, _) =>
        {
            calls++;
            return Task.FromResult(new OcrResult(new[] { Word("0-9", .1, .4), Word("45:20", .1, .2) },
                crop.Width, crop.Height));
        }, default);
        Assert.Equal(1, calls);
        Assert.Equal(new[] { "1-2", "45:20" }, result.Words.Select(w => w.Text));
    }

    [Fact]
    public async Task MenuRejectsConflictAndDuplicateReadsAndPreservesSource()
    {
        var existing = Word("组别分布", .6, .4);
        var obs = Obs(Frame(), existing);
        var req = new TargetedOcrRequest(TargetedOcrField.Division);
        Task<OcrResult> Read(params OcrWord[] words) => Task.FromResult(new OcrResult(words, 384, 140));
        var ambiguous = await TargetedOcr.RecoverAsync(obs, MatchScreen.LeaguePage, false, req,
            (_, _) => Read(Word("组别3", .2, .2), Word("组别8", .2, .4)), default);
        Assert.Same(obs.Ocr, ambiguous);
        var outOfRange = await TargetedOcr.RecoverAsync(obs, MatchScreen.LeaguePage, false, req,
            (_, _) => Read(Word("组别11", .2, .2)), default);
        Assert.Same(obs.Ocr, outOfRange);
        var good = await TargetedOcr.RecoverAsync(obs, MatchScreen.LeaguePage, false, req,
            (_, _) => Read(Word("组别6", .2, .2)), default);
        Assert.Same(existing, good.Words[0]);
        Assert.Equal("组别6", good.Words[1].Text);
        Assert.InRange(good.Words[1].CenterY, .01, .22);
    }

    [Fact]
    public async Task HubMapsKnownTargetIntoUnoccupiedCardSlotOnly()
    {
        var frame = Frame(22);
        for (int y = 101; y < 137; y++)
            for (int x = 67; x < 425; x++)
            {
                int i = (y * frame.Width + x) * 4;
                frame.Bgra[i] = frame.Bgra[i + 1] = frame.Bgra[i + 2] = 220;
            }
        var obs = Obs(frame, Word("锦标赛", .10, .72), Word("我的联赛", .73, .42));
        var req = new TargetedOcrRequest(TargetedOcrField.Hub, "活动");
        Assert.Equal(0, HubTileLocator.FindFocusedSlot(frame));
        Task<OcrResult> Read(double x) =>
            Task.FromResult(new OcrResult(new[] { Word("活动", x, .45) }, 1152, 160));
        var conflict = await TargetedOcr.RecoverAsync(obs, MatchScreen.MatchHub, false, req,
            (_, _) => Read(.08), default);
        Assert.Same(obs.Ocr, conflict);
        var target = await TargetedOcr.RecoverAsync(obs, MatchScreen.MatchHub, false, req,
            (_, _) => Read(.45), default);
        Assert.Equal("活动", HubTileLocator.TitleAtSlot(target, 1));
        Assert.Equal(1, HubTileLocator.PlanOneShotMove(target, frame, "活动")?.Delta);
    }

    [Fact]
    public async Task DifficultyRequiresPlausibleRowOrder()
    {
        var obs = Obs(Frame(), Word(MatchBrain.Difficulties[0], .1, .40));
        var wanted = MatchBrain.Difficulties[1];
        var req = new TargetedOcrRequest(TargetedOcrField.Difficulty, wanted);
        Task<OcrResult> Read(double y) => Task.FromResult(new OcrResult(new[] { Word(wanted, .1, y) }, 300, 470));
        var bad = await TargetedOcr.RecoverAsync(obs, MatchScreen.DifficultyPage, false, req,
            (_, _) => Read(.1), default);
        Assert.Same(obs.Ocr, bad);
        var good = await TargetedOcr.RecoverAsync(obs, MatchScreen.DifficultyPage, false, req,
            (_, _) => Read(.5), default);
        Assert.Contains(good.Words, w => w.Text == wanted && w.CenterY > .42);
    }
}
