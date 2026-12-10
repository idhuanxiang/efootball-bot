using EfootballBot.Core.Capture;
using EfootballBot.Core.Vision;
using Xunit;

namespace EfootballBot.Tests;

public sealed class SimdPaddle220TierTests
{
    [Theory]
    [InlineData(OcrModelTier.Tiny, "tiny")]
    [InlineData(OcrModelTier.Small, "small")]
    public async Task BothPpOcrV6TiersUseSimdPaddle220WithoutFallback(OcrModelTier tier, string name)
    {
        var version = typeof(Sdcb.SimdPaddleOCR.PaddleOcrAll).Assembly.GetName().Version;
        Assert.NotNull(version);
        Assert.Equal(new Version(2, 2, 0, 0), version);
        using var ocr = new OcrRecognizer(OcrEngineKind.SimdPaddle, tier: tier);
        Assert.Equal(OcrEngineKind.SimdPaddle, ocr.EngineKind);
        Assert.Null(ocr.FallbackNote);
        Assert.Equal($"PP-OCRv6-{name}（SimdPaddle）", ocr.LanguageTag);
        foreach (var (file, expected) in new[]
        {
            ("difficulty_new_ui.png", "选择赛事等级"),
            ("keymatch_p1.png", "关键比赛"),
            ("match_start_page.png", "下一步"),
        })
        {
            string path = Path.Combine(AppContext.BaseDirectory, "TestData", file);
            var pixels = TestFrameLoader.LoadPngBgra(path, out int width, out int height);
            var result = await ocr.RecognizeAsync(new FrameData(pixels, width, height, 0));
            Assert.True(result.ContainsJoined(expected), $"{name}: {file} missed {expected}");
        }
    }
}
