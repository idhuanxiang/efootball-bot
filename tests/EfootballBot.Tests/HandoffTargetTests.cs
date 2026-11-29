using EfootballBot.Core.Bot;
using Xunit;

namespace EfootballBot.Tests;

// 周活动「全部完成后接力」的目标校验：只有可接力的场景模块才可能是目标
// （配置手改成别的模式名时，绝不静默跑成另一个模块）。
public class HandoffTargetTests
{
    [Theory]
    [InlineData("intl", true)]
    [InlineData("intlladder", true)]
    [InlineData("intlswaptest", false)]
    [InlineData("intlweekly", false)]
    [InlineData("intlstudbuy", false)]
    [InlineData("", false)]
    public void 只接受可接力的场景模块(string mode, bool expected)
        => Assert.Equal(expected, BotEngine.IsHandoffTarget(mode));

    [Fact]
    public void 周活动配置默认不接力()
        => Assert.Equal("", new EfootballBot.Core.Config.WeeklyConfig().AfterCompleteModule);
}
