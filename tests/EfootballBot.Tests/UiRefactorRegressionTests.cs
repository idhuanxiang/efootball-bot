using System.IO;
using EfootballBot.Core.Config;
using EfootballBot.Core.UI;
using EfootballBot.Core.Vision;
using EfootballBot.Core.Vision.Sidecar;
using EfootballBot.Shell;
using EfootballBot.Views;
using Xunit;

namespace EfootballBot.Tests;

/// <summary>UI 重构回归：页面深链解析、全部主题 Token 完整性与默认主题有效性。</summary>
public class UiRefactorRegressionTests
{
    [Theory]
    [InlineData("home", NavMode.Home, null)]
    [InlineData("game", NavMode.Game, null)]
    [InlineData("settings:important", NavMode.Settings, "important")]
    [InlineData("settings:display", NavMode.Settings, "display")]
    [InlineData("settings:dev", NavMode.Settings, "dev")]
    [InlineData("network:0", NavMode.Network, "0")]
    [InlineData("github:0", NavMode.GitHub, "0")]
    [InlineData("update:0", NavMode.Update, "0")]
    [InlineData("feedback:0", NavMode.Feedback, "0")]
    [InlineData("logs", NavMode.LogViewer, null)]
    [InlineData("about", NavMode.About, null)]
    [InlineData("legal", NavMode.Legal, null)]
    public void NavKey_TryParse_CoversAllCoreRoutes(string raw, NavMode expectedMode, string? expectedSub)
    {
        Assert.True(NavKey.TryParse(raw, out var mode, out var sub));
        Assert.Equal(expectedMode, mode);
        Assert.Equal(expectedSub, sub);
    }

    [Fact]
    public void ThemePalette_Validate_HasZeroMissingTokens()
    {
        var missing = ThemePalette.Validate();
        Assert.Empty(missing);
        Assert.Contains(ThemeManager.ActiveTheme, ThemeManager.All);
    }

    [Fact]
    public void AppConfig_LegacyRapidV6Default_MigratesOnceToSimdPaddle()
    {
        var path = Path.Combine(Path.GetTempPath(), $"efbot-ocr-mig-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, """{ "OcrEngine": 0 }""");
            var cfg = AppConfig.LoadFrom(path, saveOnUpgrade: false);
            Assert.Equal(OcrEngineKind.SimdPaddle, cfg.OcrEngine);
            Assert.True(cfg.OcrEngineMigrated);
        }
        finally
        {
            try { File.Delete(path); } catch { }
        }
    }

    [Fact]
    public void AppConfig_ExplicitRapidV6AfterMigration_IsPreserved()
    {
        var path = Path.Combine(Path.GetTempPath(), $"efbot-ocr-keep-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, """{ "OcrEngine": 0, "OcrEngineMigrated": true }""");
            var cfg = AppConfig.LoadFrom(path, saveOnUpgrade: false);
            Assert.Equal(OcrEngineKind.RapidV6, cfg.OcrEngine);
            Assert.True(cfg.OcrEngineMigrated);
        }
        finally
        {
            try { File.Delete(path); } catch { }
        }
    }

    [Theory]
    [InlineData("", true, "")]
    [InlineData("0", true, "0")]
    [InlineData("1900", true, "1900")]
    [InlineData("12a3", false, "123")]
    [InlineData("中文99", false, "99")]
    [InlineData("-5", false, "5")]
    [InlineData("3.14", false, "314")]
    [InlineData(" 42 ", false, "42")]
    public void NumericInputBehavior_ValidatesAndFiltersDigits(string raw, bool expectedAllDigits, string expectedFiltered)
    {
        Assert.Equal(expectedAllDigits, NumericInputBehavior.IsAllDigits(raw));
        Assert.Equal(expectedFiltered, NumericInputBehavior.FilterDigits(raw));
    }

    [Theory]
    [InlineData("auto", true, "wgc", false)]
    [InlineData("dxgi", true, "wgc", false)]
    [InlineData("wgc", true, "wgc", true)]
    [InlineData("auto", false, "auto", true)]
    [InlineData("dxgi", false, "dxgi", true)]
    public void SidecarCaptureProvider_ResolveEffectiveConfig_LocksWgcWhenParkingEnabled(
        string configuredBackend, bool parkingEnabled, string expectedBackend, bool expectSameRef)
    {
        var cfg = new VisionSidecarConfig { Enabled = true, Backend = configuredBackend };
        var resolved = SidecarCaptureProvider.ResolveEffectiveConfig(cfg, parkingEnabled);
        Assert.Equal(expectedBackend, resolved.Backend);
        Assert.Equal(expectSameRef, ReferenceEquals(cfg, resolved));
        Assert.Equal(configuredBackend, cfg.Backend);
    }
}
