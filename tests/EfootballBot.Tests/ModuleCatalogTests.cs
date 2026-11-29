using System.Reflection;
using EfootballBot.Core.Bot;
using EfootballBot.Core.Bot.Modules;
using Xunit;

namespace EfootballBot.Tests;

// 挂机模块注册表契约（v7.2 模块化）：加模块只改 ModuleIds + BotModuleCatalog，别处零改动。
// 注册表写错在运行期只表现为「点了没反应」，日志里看不出来——
// 这几条断言把结构性错误挡在编译/测试阶段。
public class ModuleCatalogTests
{
    [Fact]
    public void 注册表结构自检通过()
    {
        var problems = BotModuleCatalog.SelfCheck();
        Assert.True(problems.Count == 0, string.Join("；", problems));
    }

    [Fact]
    public void ModuleIds_里的每个常量都已登记()
    {
        var consts = typeof(ModuleIds)
            .GetFields(BindingFlags.Public | BindingFlags.Static)
            .Where(f => f.IsLiteral && f.FieldType == typeof(string))
            .Select(f => (string)f.GetRawConstantValue()!)
            .ToArray();

        Assert.NotEmpty(consts);
        foreach (var id in consts)
            Assert.True(BotModuleCatalog.Find(id) is not null, $"ModuleIds.{id} 未在 BotModuleCatalog 登记");
    }

    [Fact]
    public void 注册表里的每个模块都有唯一小写_id_与名字()
    {
        var ids = BotModuleCatalog.All.Select(d => d.Id).ToArray();
        Assert.Equal(ids.Length, ids.Distinct().Count());
        Assert.All(BotModuleCatalog.All, d =>
        {
            Assert.False(string.IsNullOrWhiteSpace(d.Id));
            Assert.Equal(d.Id.ToLowerInvariant(), d.Id);
            Assert.False(string.IsNullOrWhiteSpace(d.DisplayName));
        });
    }

    [Fact]
    public void 模块清单包含我的联赛_周活动_AI天梯_种马_赛前设置()
    {
        var ids = BotModuleCatalog.All.Select(d => d.Id).ToArray();
        Assert.Contains(ModuleIds.IntlMyLeague, ids);
        Assert.Contains(ModuleIds.IntlWeekly, ids);
        Assert.Contains(ModuleIds.IntlAiLadder, ids);
        Assert.Contains(ModuleIds.IntlStudBuy, ids);
        Assert.Contains(ModuleIds.IntlStudTrain, ids);
        Assert.Contains(ModuleIds.IntlPreMatch, ids);
    }

    [Fact]
    public void 赛前设置是工具页_引擎不接管手柄()
    {
        Assert.False(BotModuleCatalog.IsScenarioMode(ModuleIds.IntlPreMatch));
        // 工具页/未知 id 一律造不出场景（绝不静默跑成别的模块）
        Assert.Null(BotModuleCatalog.Create(null!, ModuleIds.IntlPreMatch, (_, _) => { }));
    }

    [Theory]
    [InlineData(EngineModes.Observe)]
    [InlineData("")]
    [InlineData("nonsense")]
    [InlineData("Intl")]
    public void 未注册或纯观察模式不算挂机场景(string id)
        => Assert.False(BotModuleCatalog.IsScenarioMode(id));

    [Fact]
    public void 全部挂机场景都有工厂_且都算场景模式()
    {
        foreach (var d in BotModuleCatalog.All.Where(d => d.Kind == ModuleKind.Scenario))
        {
            Assert.NotNull(d.Factory);
            Assert.True(BotModuleCatalog.IsScenarioMode(d.Id), $"{d.Id} 应被识别为挂机场景");
        }
    }

    [Theory]
    [InlineData(ModuleIds.IntlMyLeague, true)]
    [InlineData(ModuleIds.IntlAiLadder, true)]
    [InlineData(ModuleIds.IntlWeekly, false)]
    [InlineData(ModuleIds.IntlStudBuy, false)]
    [InlineData(ModuleIds.IntlSwapTest, false)]
    [InlineData(ModuleIds.IntlPreMatch, false)]
    [InlineData(EngineModes.Observe, false)]
    [InlineData("", false)]
    public void 接力白名单只含可接力场景(string id, bool expected)
        => Assert.Equal(expected, BotModuleCatalog.IsHandoffTarget(id));

    [Fact]
    public void 接力候选是可接力模块_且排除自己()
    {
        var list = BotModuleCatalog.HandoffCandidates(ModuleIds.IntlWeekly);
        Assert.All(list, d => Assert.True(d.HandoffEligible));
        Assert.DoesNotContain(list, d => d.Id == ModuleIds.IntlWeekly);
        Assert.Contains(list, d => d.Id == ModuleIds.IntlMyLeague);
        Assert.Contains(list, d => d.Id == ModuleIds.IntlAiLadder);
    }

    [Fact]
    public void 引擎的接力校验与注册表一致()
    {
        // 引擎不再自带白名单，只有一层委托：可接力的场景通过，其余一律拒绝
        Assert.True(BotEngine.IsHandoffTarget(ModuleIds.IntlMyLeague));
        Assert.True(BotEngine.IsHandoffTarget(ModuleIds.IntlAiLadder));
        Assert.False(BotEngine.IsHandoffTarget(ModuleIds.IntlWeekly));
        Assert.False(BotEngine.IsHandoffTarget(ModuleIds.IntlPreMatch));
    }
}
