using EfootballBot.Core.UI;
using EfootballBot.Shell;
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
}
