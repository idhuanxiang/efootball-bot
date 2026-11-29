using EfootballBot.Core.System;
using Xunit;

namespace EfootballBot.Tests;

// 赛前快捷设置：Settings.exe 三级定位中「向上逐级查找」的纯文件系统单测
// 实测目录结构：Settings.exe 可能在游戏根目录，也可能在 {根}\SettingTool\ 子目录
public class GameSettingsLocatorTests : IDisposable
{
    private readonly string _root;

    public GameSettingsLocatorTests()
    {
        _root = Directory.CreateTempSubdirectory("bot-locator-test").FullName;
    }

    public void Dispose()
    {
        try { Directory.Delete(_root, recursive: true); } catch { }
    }

    private string Dir(params string[] parts)
    {
        var path = Path.Combine(new[] { _root }.Concat(parts).ToArray());
        Directory.CreateDirectory(path);
        return path;
    }

    private string TouchDir(params string[] parts)
    {
        var path = Path.Combine(new[] { _root }.Concat(parts).ToArray());
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllText(path, "test");
        return path;
    }

    [Fact]
    public void Finds_Plain_Settings_At_Game_Root_Intl_Layout()
    {
        // 国际服：{根}\Settings.exe，游戏进程在 {根}\eFootball\Binaries\Win64\
        TouchDir("Settings.exe");
        var procDir = Dir("eFootball", "Binaries", "Win64");

        var found = GameSettingsLocator.FindSettingsNear(procDir);

        Assert.Equal(Path.Combine(_root, "Settings.exe"), found);
    }

    [Fact]
    public void Finds_SettingsTool_InSubDir()
    {
        // 子目录版：{根}\SettingTool\Settings.exe，游戏进程在 {根}\eFootball\Binaries\Win64\
        TouchDir("SettingTool", "Settings.exe");
        var procDir = Dir("eFootball", "Binaries", "Win64");

        var found = GameSettingsLocator.FindSettingsNear(procDir);

        Assert.Equal(Path.Combine(_root, "SettingTool", "Settings.exe"), found);
    }

    [Fact]
    public void Prefers_Plain_Over_Subdir_At_Same_Level()
    {
        TouchDir("Settings.exe");
        TouchDir("SettingTool", "Settings.exe");
        var procDir = Dir("eFootball", "Binaries", "Win64");

        var found = GameSettingsLocator.FindSettingsNear(procDir);

        Assert.Equal(Path.Combine(_root, "Settings.exe"), found);
    }

    [Fact]
    public void Returns_Null_When_Nothing_Nearby()
    {
        var procDir = Dir("eFootball", "Binaries", "Win64");

        var found = GameSettingsLocator.FindSettingsNear(procDir);

        Assert.Null(found);
    }

    [Fact]
    public void Handles_Null_And_Missing_Dir()
    {
        Assert.Null(GameSettingsLocator.FindSettingsNear(null));
        Assert.Null(GameSettingsLocator.FindSettingsNear(Path.Combine(_root, "not-exist")));
    }

    [Fact]
    public void Locate_NoProcess_StillFallsBackToSteam()
    {
        // 游戏没开时允许 Steam 库/默认路径回退（与设置工具同链路）
        var found = GameSettingsLocator.Locate("bot-no-such-game-process");
        Assert.True(found is null || File.Exists(found), $"定位到不存在的文件: {found}");
    }

    // ---------------- 游戏本体 exe 定位（快速打开游戏） ----------------

    [Fact]
    public void FindGameExeNear_AtGameRoot()
    {
        // 国际服：{根}\eFootball.exe；线索可以是任一子目录（如设置工具目录），向上逐级命中
        TouchDir("eFootball.exe");
        var hint = Dir("anything");

        var found = GameSettingsLocator.FindGameExeNear(hint);

        Assert.Equal(Path.Combine(_root, "eFootball.exe"), found);
    }

    [Fact]
    public void FindGameExeNear_HandlesNullAndMissing()
    {
        Assert.Null(GameSettingsLocator.FindGameExeNear(null));
        Assert.Null(GameSettingsLocator.FindGameExeNear(Path.Combine(_root, "not-exist")));
    }
}
