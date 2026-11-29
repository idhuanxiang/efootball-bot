namespace EfootballBot.Core;

/// <summary>
/// 游戏进程名的唯一来源（挂机引擎与工具层共用）。
/// 以前写在 BotEngine 与 GameWindow 两处，工具层要判断「游戏是否已在运行」就得引用挂机引擎——
/// 那就是工具依赖挂机的口子。
/// </summary>
public static class GameProcesses
{
    /// <summary>eFootball 国际服（Steam 版）。</summary>
    public const string Intl = "eFootball";
}
